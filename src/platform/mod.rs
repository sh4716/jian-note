//! Platform-isolated adapters for Windows, Linux X11, and Linux Wayland.

pub mod file_dialog;
pub mod icon_gen;

#[cfg(target_os = "windows")]
pub mod windows_impl;

#[cfg(target_os = "linux")]
pub mod linux_tray;
#[cfg(target_os = "linux")]
pub mod linux_wayland;
#[cfg(target_os = "linux")]
pub mod linux_x11;

use crate::core::app_info::APP_NAME;
use crate::core::clipboard_manager::ClipboardPayload;
use crate::core::database::ClipboardItem;
use std::collections::{HashMap, HashSet};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Thread-safe shared clipboard fingerprint deduplicator (used across Wayland + XWayland dual channels).
#[derive(Clone, Default)]
pub struct SharedClipDedup {
    last_fp: Arc<Mutex<String>>,
}

impl SharedClipDedup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a fingerprint without emitting (used on initial seed and self-initiated clipboard writes).
    pub fn mark_seen(&self, fp: &str) {
        if let Ok(mut g) = self.last_fp.lock() {
            g.clear();
            g.push_str(fp);
        }
    }

    /// Atomically accept `fp` if it differs from the most recent accepted/seen fingerprint.
    pub fn accept_if_new(&self, fp: &str) -> bool {
        if let Ok(mut g) = self.last_fp.lock() {
            if *g == fp {
                return false;
            }
            g.clear();
            g.push_str(fp);
            return true;
        }
        true
    }
}

/// Standard password-manager / secret clipboard MIME hints (KeePassXC, Firefox, Chrome, KDE, GNOME).
pub fn has_password_manager_mime(mimes: &[String]) -> bool {
    mimes.iter().any(|m| {
        let low = m.trim().to_ascii_lowercase();
        low == "x-kde-passwordmanagerhint"
            || low == "application/x-password-manager-hint"
            || low == "x-special/gnome-copied-password"
    })
}

/// Build an ordered list of `(kind, mime)` candidates with automatic fallback and smart rich-text priority.
///
/// Key rule: When an office/browser app (WPS Writer/Spreadsheets, Firefox, Chrome) advertises BOTH
/// rich markup (`text/html`, `text/rtf`, `application/rtf`) AND plain text alongside an image preview
/// (`image/png`/`image/bmp`), prioritize plain text before images so text/table copies are never
/// hijacked or dropped by slow/empty image targets. Pure screenshots/images (no plain text) still
/// capture as `image`.
pub fn prioritize_clipboard_mimes(mimes: &[String]) -> Vec<(&'static str, String)> {
    if has_password_manager_mime(mimes) {
        return Vec::new();
    }

    let find_ci = |want: &str| -> Option<String> {
        mimes
            .iter()
            .find(|m| m.trim().eq_ignore_ascii_case(want))
            .cloned()
    };

    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut push_unique = |kind: &'static str, mime: String| {
        if !out
            .iter()
            .any(|(_, existing)| existing.eq_ignore_ascii_case(&mime))
        {
            out.push((kind, mime));
        }
    };

    // 1. Files (`text/uri-list`)
    if let Some(m) = find_ci("text/uri-list") {
        push_unique("file", m);
    }

    let plain_wants = [
        "text/plain;charset=utf-8",
        "text/plain; charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "TEXT",
        "STRING",
    ];
    let html_wants = ["text/html;charset=utf-8", "text/html; charset=utf-8", "text/html"];
    let image_wants = ["image/png", "image/bmp", "image/jpeg", "image/webp"];

    let has_plain = plain_wants.iter().any(|w| find_ci(w).is_some());
    let has_rich_markup = html_wants.iter().any(|w| find_ci(w).is_some())
        || mimes.iter().any(|m| {
            let low = m.trim().to_ascii_lowercase();
            low == "text/rtf"
                || low == "application/rtf"
                || low.starts_with("text/_moz_html")
                || low.contains("kingsoft")
                || low.contains("wps")
        });

    if has_plain && has_rich_markup {
        // Rich-text / office / browser text copy: prefer plain text -> html -> image fallback
        for w in plain_wants {
            if let Some(m) = find_ci(w) {
                push_unique("text", m);
            }
        }
        for w in html_wants {
            if let Some(m) = find_ci(w) {
                push_unique("html", m);
            }
        }
        for w in image_wants {
            if let Some(m) = find_ci(w) {
                push_unique("image", m);
            }
        }
    } else {
        // Standard priority: images -> plain text -> html
        for w in image_wants {
            if let Some(m) = find_ci(w) {
                push_unique("image", m);
            }
        }
        for w in plain_wants {
            if let Some(m) = find_ci(w) {
                push_unique("text", m);
            }
        }
        for w in html_wants {
            if let Some(m) = find_ci(w) {
                push_unique("html", m);
            }
        }
    }

    out
}

#[derive(Debug, Clone)]
pub struct PlatformCapabilities {
    pub platform_name: String, // "windows" | "linux-x11" | "linux-wayland"
    pub display_label: String, // "Windows" | "Linux (X11)" | "Linux (Wayland)"
    pub session_type: String,  // "win32" | "x11" | "wayland"
    pub supports_background_clipboard: bool,
    pub clipboard_mode_note: String,
    pub supports_global_hotkey: bool,
    pub hotkey_mode_note: String,
    pub supports_edge_docking: bool,
    pub edge_docking_note: String,
    pub supports_auto_paste: bool,
    pub auto_paste_note: String,
    pub supports_screen_capture: bool,
    pub screen_capture_note: String,
    /// True if OS window compositor supports per-pixel alpha transparency (false on UOS 1043/1060 with effects OFF)
    pub has_compositor: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    TogglePause,
    SyncClipboard,
    OpenSettings,
    OpenAbout,
    Quit,
}

#[derive(Debug, Clone)]
pub enum PlatformEvent {
    ClipboardCaptured(ClipboardPayload),
    ClipboardStatusChanged {
        is_bg_active: bool,
        message: String,
    },
    HotkeyTriggered(String),
    TrayAction(TrayAction),
}

/// Parse hotkey string like "Ctrl + Shift + v" into (modifiers_set, normalized_key).
pub fn parse_hotkey_string(hotkey: &str) -> (HashSet<String>, String) {
    let mut modifiers = HashSet::new();
    let mut key = String::new();
    for raw in hotkey.split('+') {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => {
                modifiers.insert("ctrl".to_string());
            }
            "alt" => {
                modifiers.insert("alt".to_string());
            }
            "shift" => {
                modifiers.insert("shift".to_string());
            }
            "win" | "super" | "meta" | "cmd" => {
                modifiers.insert("meta".to_string());
            }
            _ => {
                if tok.chars().count() == 1 {
                    key = tok.to_uppercase();
                } else {
                    let mut chars = tok.chars();
                    if let Some(first) = chars.next() {
                        key = format!(
                            "{}{}",
                            first.to_uppercase(),
                            chars.as_str().to_ascii_lowercase()
                        );
                    }
                }
            }
        }
    }
    (modifiers, key)
}

/// Build the command string used to invoke single-instance `--toggle`.
pub fn build_toggle_command() -> String {
    #[cfg(not(target_os = "windows"))]
    {
        let opt_bin = PathBuf::from(format!("/opt/{APP_NAME}/{APP_NAME}"));
        if opt_bin.is_file() {
            return format!("{} --toggle", shell_quote(&opt_bin.to_string_lossy()));
        }
        let opt_launcher = PathBuf::from(format!("/opt/{APP_NAME}/launch.sh"));
        if opt_launcher.is_file() {
            return format!("{} --toggle", shell_quote(&opt_launcher.to_string_lossy()));
        }
    }
    let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from(APP_NAME));
    let exe_str = exe.to_string_lossy();
    #[cfg(target_os = "windows")]
    {
        format!("\"{exe_str}\" --toggle")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("{} --toggle", shell_quote(&exe_str))
    }
}

#[cfg(not(target_os = "windows"))]
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:@+=".contains(&b))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// Detect active desktop session platform key: `"windows"`, `"linux-wayland"`, or `"linux-x11"`.
pub fn detect_platform_key_with(env_map: &HashMap<String, String>, os_name: &str) -> &'static str {
    if let Some(forced) = env_map.get("XINCHUANG_FORCE_PLATFORM") {
        match forced.trim().to_ascii_lowercase().as_str() {
            "windows" | "win" | "win32" => return "windows",
            "wayland" | "linux-wayland" => return "linux-wayland",
            "x11" | "linux-x11" => return "linux-x11",
            _ => {}
        }
    }
    if os_name == "windows" || os_name == "win32" {
        return "windows";
    }
    let session = env_map
        .get("XDG_SESSION_TYPE")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if session == "wayland" {
        return "linux-wayland";
    }
    if session == "x11" {
        return "linux-x11";
    }
    if env_map
        .get("WAYLAND_DISPLAY")
        .is_some_and(|v| !v.trim().is_empty())
    {
        return "linux-wayland";
    }
    "linux-x11"
}

pub fn detect_current_platform_key() -> &'static str {
    let map: HashMap<String, String> = env::vars().collect();
    detect_platform_key_with(&map, env::consts::OS)
}

/// Unified thread-safe platform backend trait.
pub trait PlatformBackend: Send + Sync {
    fn capabilities(&self) -> PlatformCapabilities;
    fn start(&self);
    fn set_paused(&self, paused: bool);
    fn sync_clipboard_now(&self) -> Option<ClipboardPayload>;
    fn write_clipboard_text(&self, text: &str) -> bool;
    fn write_clipboard_item(&self, item: &ClipboardItem, image_path: Option<&Path>) -> bool;
    fn register_hotkey(&self, hotkey: &str) -> (bool, String);
    fn unregister_hotkey(&self);
    fn remember_previous_foreground(&self);
    fn simulate_paste(&self) -> bool;
    fn send_notification(&self, title: &str, body: &str);
    /// Play a non-blocking OS notification alert tone when a reminder fires.
    fn play_alert_sound(&self) {}
    fn set_tray_paused(&self, paused: bool);
    fn cursor_position(&self) -> Option<(i32, i32)>;
    fn work_area(&self) -> (i32, i32, i32, i32);
    /// Physical work area `(x, y, w, h)` for the monitor containing physical point `(px, py)`.
    fn work_area_for_point(&self, _px: i32, _py: i32) -> (i32, i32, i32, i32) {
        self.work_area()
    }
    /// Physical outer rect `(x, y, w, h)` of a native window.
    fn window_rect(&self, _raw_window_id: u64) -> Option<(i32, i32, i32, i32)> {
        None
    }
    /// Move a native window to exact physical coordinates `(x, y)` without activating or triggering OS Aero Snap.
    fn set_window_pos_physical(&self, _raw_window_id: u64, _x: i32, _y: i32) {}
    /// Move and resize a native window in exact physical coordinates `(x, y, w, h)` without activating.
    fn set_window_rect_physical(&self, _raw_window_id: u64, _x: i32, _y: i32, _w: i32, _h: i32) {}
    /// True if the primary (left) mouse button is currently held down.
    fn is_left_mouse_down(&self) -> bool {
        false
    }
    /// Strip native OS maximize / Aero Snap capability from a frameless dockable window.
    fn disable_window_maximize(&self, _raw_window_id: u64) {}
    /// Toggle window always-on-top directly at OS level without resetting tool-window flags.
    fn set_window_always_on_top(&self, _raw_window_id: u64, _always_on_top: bool) {}
    /// Register/unregister one of our own native window IDs so focus tracking never targets ourselves.
    fn register_own_window(&self, _raw_window_id: u64) {}
    fn unregister_own_window(&self, _raw_window_id: u64) {}
    fn set_window_skip_taskbar(&self, raw_window_id: u64, always_on_top: bool);
    /// Apply native rounded-rectangle window clip when the windowing backend needs it
    /// (e.g. non-composited / 24-bit X11 via SHAPE extension, or Win32 frameless windows).
    /// `radius_px` is in logical pixels (`0.0` resets to a plain rectangle).
    fn apply_rounded_window_shape(&self, _raw_window_id: u64, _radius_px: f32, _scale_factor: f32) {}
    fn cleanup(&self);
}

pub fn create_platform_backend(
    tx: mpsc::UnboundedSender<PlatformEvent>,
) -> Arc<dyn PlatformBackend> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows_impl::WindowsBackend::new(tx))
    }
    #[cfg(target_os = "linux")]
    {
        match detect_current_platform_key() {
            "linux-wayland" => Arc::new(linux_wayland::LinuxWaylandBackend::new(tx)),
            _ => Arc::new(linux_x11::LinuxX11Backend::new(tx)),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        compile_error!("Unsupported target OS; jian-note targets Windows and Linux.");
    }
}

/// Parse `text/uri-list` payload into local file paths.
pub fn parse_uri_list(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let mut paths = Vec::new();
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if let Some(rest) = s.strip_prefix("file://") {
            let path_part = if let Some(after_host) = rest.strip_prefix("localhost/") {
                format!("/{after_host}")
            } else if rest.starts_with('/') {
                rest.to_string()
            } else if let Some(idx) = rest.find('/') {
                rest[idx..].to_string()
            } else {
                continue;
            };
            let decoded = percent_decode(&path_part);
            if !decoded.is_empty() {
                paths.push(decoded);
            }
        }
    }
    paths
}

pub fn encode_uri_list(paths: &[String]) -> String {
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        for b in p.as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.~:".contains(b) {
                out.push(*b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out.push_str("\r\n");
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Convert any decodable image bytes (PNG/BMP/JPEG/WebP/etc.) to PNG bytes + (width, height).
pub fn normalize_image_to_png(raw: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if raw.len() >= 24 && &raw[..8] == b"\x89PNG\r\n\x1a\n" {
        let (w, h) = crate::core::clipboard_manager::parse_png_dimensions(raw);
        if w > 0 && h > 0 {
            return Some((raw.to_vec(), w, h));
        }
    }
    let img = image::load_from_memory(raw).ok()?;
    let w = img.width();
    let h = img.height();
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some((out.into_inner(), w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_platform_key_matrix() {
        let empty = HashMap::new();
        assert_eq!(detect_platform_key_with(&empty, "win32"), "windows");
        assert_eq!(detect_platform_key_with(&empty, "windows"), "windows");

        let mut m = HashMap::new();
        m.insert("XDG_SESSION_TYPE".into(), "wayland".into());
        assert_eq!(detect_platform_key_with(&m, "linux"), "linux-wayland");

        let mut m2 = HashMap::new();
        m2.insert("WAYLAND_DISPLAY".into(), "wayland-0".into());
        assert_eq!(detect_platform_key_with(&m2, "linux"), "linux-wayland");

        let mut m3 = HashMap::new();
        m3.insert("XDG_SESSION_TYPE".into(), "x11".into());
        m3.insert("WAYLAND_DISPLAY".into(), "wayland-0".into());
        assert_eq!(detect_platform_key_with(&m3, "linux"), "linux-x11");

        let mut m4 = HashMap::new();
        m4.insert("DISPLAY".into(), ":0".into());
        assert_eq!(detect_platform_key_with(&m4, "linux"), "linux-x11");

        let mut m5 = HashMap::new();
        m5.insert("XINCHUANG_FORCE_PLATFORM".into(), "wayland".into());
        assert_eq!(detect_platform_key_with(&m5, "win32"), "linux-wayland");
    }

    #[test]
    fn test_parse_hotkey_and_uri_list() {
        let (mods, key) = parse_hotkey_string("Ctrl + Shift + v");
        assert_eq!(mods.len(), 2);
        assert!(mods.contains("ctrl"));
        assert!(mods.contains("shift"));
        assert_eq!(key, "V");
        assert!(build_toggle_command().contains("--toggle"));

        let uris = b"file:///home/kylin/%E5%85%AC%E6%96%87.ofd\r\n# comment\r\nfile:///tmp/a%20b.pdf\r\n";
        assert_eq!(
            parse_uri_list(uris),
            vec!["/home/kylin/公文.ofd", "/tmp/a b.pdf"]
        );
    }

    #[test]
    fn test_prioritize_clipboard_mimes_and_shared_dedup() {
        // 1. WPS / Firefox rich-text copy with preview image: plain text MUST come before image
        let wps_mimes: Vec<String> = vec![
            "TARGETS".into(),
            "image/png".into(),
            "text/html".into(),
            "text/plain;charset=UTF-8".into(),
            "UTF8_STRING".into(),
        ];
        let ordered = prioritize_clipboard_mimes(&wps_mimes);
        assert_eq!(ordered[0].0, "text");
        assert!(ordered[0].1.eq_ignore_ascii_case("text/plain;charset=utf-8"));
        assert!(ordered.iter().any(|(k, _)| *k == "html"));
        assert!(ordered.iter().any(|(k, _)| *k == "image"));

        // 2. Pure screenshot (no plain text): image MUST come first
        let shot_mimes: Vec<String> = vec!["image/png".into(), "image/bmp".into()];
        let shot_ordered = prioritize_clipboard_mimes(&shot_mimes);
        assert_eq!(shot_ordered[0], ("image", "image/png".to_string()));

        // 3. Password manager hint: must skip completely
        let secret_mimes: Vec<String> = vec![
            "x-kde-passwordManagerHint".into(),
            "text/plain;charset=utf-8".into(),
        ];
        assert!(prioritize_clipboard_mimes(&secret_mimes).is_empty());

        // 4. Shared dual-channel dedup (Wayland + XWayland reporting same copy)
        let dedup = SharedClipDedup::new();
        assert!(dedup.accept_if_new("hash_a"));
        assert!(!dedup.accept_if_new("hash_a"));
        assert!(dedup.accept_if_new("hash_b"));
        dedup.mark_seen("self_write_hash");
        assert!(!dedup.accept_if_new("self_write_hash"));
    }
}

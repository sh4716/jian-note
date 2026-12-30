//! Native Windows platform adapter:
//! - Win32 clipboard sequence polling + CF_HDROP / PNG / CF_DIB / CF_UNICODETEXT / HTML read & write
//! - Win32 RegisterHotKey on a dedicated message-loop thread
//! - Win32 GetForegroundWindow / SetForegroundWindow + SendInput (Ctrl+V auto-paste)
//! - Win32 GetCursorPos + SPI_GETWORKAREA for edge-dock auto-hide
//! - Native system tray via `tray-icon`

use crate::core::app_info::APP_DISPLAY_NAME;
use crate::core::clipboard_manager::ClipboardPayload;
use crate::core::database::ClipboardItem;
use crate::core::text_tools::strip_html_to_plain;
use crate::platform::icon_gen::render_app_icon_rgba;
use crate::platform::{
    PlatformBackend, PlatformCapabilities, PlatformEvent, TrayAction, normalize_image_to_png,
    parse_hotkey_string,
};
use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
};
use windows_sys::Win32::UI::Accessibility::{
    HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, MapVirtualKeyW, RegisterHotKey, SendInput,
    UnregisterHotKey, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{DROPFILES, DragQueryFileW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EVENT_SYSTEM_FOREGROUND, EnumWindows, GWL_EXSTYLE,
    GWL_STYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow,
    IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SPI_GETWORKAREA, SW_HIDE,
    SW_RESTORE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_HOTKEY,
    WM_QUIT, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
};

/// Global 0ms-latency tracker for the most recent external foreground window (updated by WinEventHook).
static LAST_EXTERNAL_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn fg_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: *mut core::ffi::c_void,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND && !hwnd.is_null() {
        let own_pid = unsafe { GetCurrentProcessId() };
        if is_valid_external_paste_target(hwnd, own_pid) {
            LAST_EXTERNAL_HWND.store(hwnd as isize, Ordering::Relaxed);
        }
    }
}

fn find_topmost_external_hwnd(own_pid: u32) -> *mut core::ffi::c_void {
    struct SearchCtx {
        own_pid: u32,
        found: *mut core::ffi::c_void,
    }
    unsafe extern "system" fn enum_proc(
        hwnd: *mut core::ffi::c_void,
        lparam: isize,
    ) -> windows_sys::core::BOOL {
        let ctx = unsafe { &mut *(lparam as *mut SearchCtx) };
        if is_valid_external_paste_target(hwnd, ctx.own_pid) {
            let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            // Skip hidden/floating toolbars & minimized windows when picking Z-order fallback
            if (ex & (WS_EX_TOOLWINDOW as isize)) == 0 && unsafe { IsIconic(hwnd) } == 0 {
                ctx.found = hwnd;
                return 0; // stop enumeration (first match is topmost in Z-order!)
            }
        }
        1
    }
    let mut ctx = SearchCtx {
        own_pid,
        found: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), (&mut ctx as *mut SearchCtx) as isize);
    }
    ctx.found
}

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const HOTKEY_ID: i32 = 0x5843;
const WM_APP_REBIND: u32 = WM_APP + 1;
const WM_APP_UNBIND: u32 = WM_APP + 2;
const WM_APP_TRAY_STATE: u32 = WM_APP + 3;

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn register_clip_format(name: &str) -> u32 {
    let w = to_wide_null(name);
    unsafe { RegisterClipboardFormatW(w.as_ptr()) }
}

fn key_to_vk(key: &str) -> Option<u32> {
    if key.is_empty() {
        return None;
    }
    if key.len() == 1 {
        let b = key.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_alphanumeric() {
            return Some(b as u32);
        }
        if b == b'`' || b == b'~' {
            return Some(0xC0);
        }
    }
    match key {
        "Space" => Some(0x20),
        "Tab" => Some(0x09),
        "Enter" | "Return" => Some(0x0D),
        "Esc" | "Escape" => Some(0x1B),
        "Insert" => Some(0x2D),
        "Delete" => Some(0x2E),
        "Home" => Some(0x24),
        "End" => Some(0x23),
        "Pageup" => Some(0x21),
        "Pagedown" => Some(0x22),
        "Up" => Some(0x26),
        "Down" => Some(0x28),
        "Left" => Some(0x25),
        "Right" => Some(0x27),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        _ => None,
    }
}

struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn open() -> Option<Self> {
        // Retry up to ~240ms total so heavy office apps (WPS/Excel) finishing multi-format
        // clipboard writes don't cause transient OpenClipboard failures.
        for _ in 0..16 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        None
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn read_win32_unicode_text() -> Option<ClipboardPayload> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            let h = GetClipboardData(CF_UNICODETEXT);
            if !h.is_null() {
                let sz = GlobalSize(h);
                let ptr = GlobalLock(h) as *const u16;
                if !ptr.is_null() && sz >= 2 {
                    let slice = std::slice::from_raw_parts(ptr, sz / 2);
                    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    let text = String::from_utf16_lossy(&slice[..end]);
                    GlobalUnlock(h);
                    if !text.trim().is_empty() {
                        return Some(ClipboardPayload::Text(text));
                    }
                }
            }
        }
    }
    None
}

fn read_win32_clipboard() -> Option<ClipboardPayload> {
    let _guard = OpenClipboardGuard::open()?;
    let cf_exclude = register_clip_format("ExcludeClipboardContentFromMonitorProcessing");
    let cf_can_hist = register_clip_format("CanIncludeInClipboardHistory");
    let cf_png = register_clip_format("PNG");
    let cf_html = register_clip_format("HTML Format");
    let cf_rtf = register_clip_format("Rich Text Format");

    unsafe {
        // Respect Windows password-manager / privacy clipboard flags (Bitwarden, KeePass, 1Password, Win10/11)
        if cf_exclude != 0 && IsClipboardFormatAvailable(cf_exclude) != 0 {
            return None;
        }
        if cf_can_hist != 0 && IsClipboardFormatAvailable(cf_can_hist) != 0 {
            let h = GetClipboardData(cf_can_hist);
            if !h.is_null() {
                let sz = GlobalSize(h);
                let ptr = GlobalLock(h) as *const u8;
                let mut allow = true;
                if !ptr.is_null() && sz >= 4 {
                    let bytes = std::slice::from_raw_parts(ptr, 4);
                    if u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0 {
                        allow = false;
                    }
                }
                if !ptr.is_null() {
                    GlobalUnlock(h);
                }
                if !allow {
                    return None;
                }
            }
        }
        // 1. CF_HDROP (copied files from Explorer)
        if IsClipboardFormatAvailable(CF_HDROP) != 0 {
            let h = GetClipboardData(CF_HDROP);
            if !h.is_null() {
                let count = DragQueryFileW(h, u32::MAX, std::ptr::null_mut(), 0);
                if count > 0 && count < 4096 {
                    let mut paths = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        let len = DragQueryFileW(h, i, std::ptr::null_mut(), 0);
                        if len > 0 {
                            let mut buf = vec![0u16; (len + 1) as usize];
                            DragQueryFileW(h, i, buf.as_mut_ptr(), len + 1);
                            let s = std::ffi::OsString::from_wide(&buf[..len as usize])
                                .to_string_lossy()
                                .into_owned();
                            if !s.is_empty() {
                                paths.push(s);
                            }
                        }
                    }
                    if !paths.is_empty() {
                        return Some(ClipboardPayload::Files(paths));
                    }
                }
            }
        }

        // 1.5 Office / WPS / Browser rich-text copy (CF_UNICODETEXT + HTML/RTF alongside optional DIB/PNG):
        // prefer Unicode text so spreadsheet/rich-text copies aren't misread as images or stalled by DIB delayed rendering.
        let has_unicode = IsClipboardFormatAvailable(CF_UNICODETEXT) != 0;
        let has_rich = (cf_html != 0 && IsClipboardFormatAvailable(cf_html) != 0)
            || (cf_rtf != 0 && IsClipboardFormatAvailable(cf_rtf) != 0);
        if has_unicode && has_rich
            && let Some(payload) = read_win32_unicode_text()
        {
            return Some(payload);
        }

        // 2. PNG format
        if cf_png != 0 && IsClipboardFormatAvailable(cf_png) != 0 {
            let h = GetClipboardData(cf_png);
            if !h.is_null() {
                let sz = GlobalSize(h);
                let ptr = GlobalLock(h) as *const u8;
                if !ptr.is_null() && sz > 0 {
                    let bytes = std::slice::from_raw_parts(ptr, sz).to_vec();
                    GlobalUnlock(h);
                    if let Some((png_bytes, width, height)) = normalize_image_to_png(&bytes) {
                        return Some(ClipboardPayload::Image {
                            png_bytes,
                            width,
                            height,
                        });
                    }
                }
            }
        }

        // 3. CF_DIB (screenshots / Snipping Tool / Paint / WeChat)
        if IsClipboardFormatAvailable(CF_DIB) != 0 {
            let h = GetClipboardData(CF_DIB);
            if !h.is_null() {
                let sz = GlobalSize(h);
                let ptr = GlobalLock(h) as *const u8;
                if !ptr.is_null() && sz >= 40 {
                    let dib = std::slice::from_raw_parts(ptr, sz);
                    let bmp_bytes = wrap_dib_as_bmp(dib);
                    GlobalUnlock(h);
                    if let Some(bmp) = bmp_bytes
                        && let Some((png_bytes, width, height)) = normalize_image_to_png(&bmp)
                    {
                        return Some(ClipboardPayload::Image {
                            png_bytes,
                            width,
                            height,
                        });
                    }
                }
            }
        }

        // 4. CF_UNICODETEXT
        if let Some(payload) = read_win32_unicode_text() {
            return Some(payload);
        }

        // 5. HTML Format fallback
        if cf_html != 0 && IsClipboardFormatAvailable(cf_html) != 0 {
            let h = GetClipboardData(cf_html);
            if !h.is_null() {
                let sz = GlobalSize(h);
                let ptr = GlobalLock(h) as *const u8;
                if !ptr.is_null() && sz > 0 {
                    let slice = std::slice::from_raw_parts(ptr, sz);
                    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                    let raw = String::from_utf8_lossy(&slice[..end]).into_owned();
                    GlobalUnlock(h);
                    let plain = strip_html_to_plain(&raw);
                    if !plain.is_empty() {
                        return Some(ClipboardPayload::Text(plain));
                    }
                }
            }
        }
    }
    None
}

fn wrap_dib_as_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);

    let color_table_bytes = if clr_used > 0 {
        clr_used * 4
    } else if bit_count <= 8 {
        (1u32 << bit_count) * 4
    } else if compression == 3 && header_size == 40 {
        // BI_BITFIELDS has 3 DWORD masks after BITMAPINFOHEADER
        12
    } else {
        0
    };
    let pixel_offset = 14u32.checked_add(header_size)?.checked_add(color_table_bytes)?;
    let file_size = 14u32.checked_add(dib.len() as u32)?;

    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

fn set_global_clipboard_bytes(format: u32, data: &[u8]) -> bool {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        GlobalUnlock(hmem);
        !SetClipboardData(format, hmem).is_null()
    }
}

fn write_win32_text(text: &str) -> bool {
    let Some(_guard) = OpenClipboardGuard::open() else {
        return false;
    };
    unsafe {
        if EmptyClipboard() == 0 {
            return false;
        }
    }
    let wide = to_wide_null(text);
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * std::mem::size_of::<u16>())
    };
    set_global_clipboard_bytes(CF_UNICODETEXT, bytes)
}

fn write_win32_image(image_path: &Path) -> bool {
    let Ok(raw_png) = std::fs::read(image_path) else {
        return false;
    };
    let Ok(img) = image::load_from_memory(&raw_png) else {
        return false;
    };
    let mut bmp_buf = std::io::Cursor::new(Vec::new());
    let has_bmp = img.write_to(&mut bmp_buf, image::ImageFormat::Bmp).is_ok();
    let bmp = bmp_buf.into_inner();

    let Some(_guard) = OpenClipboardGuard::open() else {
        return false;
    };
    unsafe {
        if EmptyClipboard() == 0 {
            return false;
        }
    }
    let cf_png = register_clip_format("PNG");
    let mut ok = false;
    if cf_png != 0 {
        ok |= set_global_clipboard_bytes(cf_png, &raw_png);
    }
    if has_bmp && bmp.len() > 14 {
        ok |= set_global_clipboard_bytes(CF_DIB, &bmp[14..]);
    }
    ok
}

fn write_win32_files(paths: &[String]) -> bool {
    let Some(_guard) = OpenClipboardGuard::open() else {
        return false;
    };
    unsafe {
        if EmptyClipboard() == 0 {
            return false;
        }
    }
    let header_size = std::mem::size_of::<DROPFILES>();
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(OsStr::new(p).encode_wide());
        wide_list.push(0);
    }
    wide_list.push(0); // double-null terminated

    let mut payload = vec![0u8; header_size + wide_list.len() * 2];
    let drop_hdr = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            (&drop_hdr as *const DROPFILES) as *const u8,
            payload.as_mut_ptr(),
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide_list.as_ptr() as *const u8,
            payload.as_mut_ptr().add(header_size),
            wide_list.len() * 2,
        );
    }
    let ok = set_global_clipboard_bytes(CF_HDROP, &payload);
    // Also provide plain newline-separated text fallback
    let joined = paths.join("\n");
    let wide = to_wide_null(&joined);
    let text_bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
    };
    let _ = set_global_clipboard_bytes(CF_UNICODETEXT, text_bytes);
    ok
}

struct HotkeyRequest {
    hotkey: String,
    mods: u32,
    vk: u32,
    reply: std::sync::mpsc::Sender<(bool, String)>,
}

pub struct WindowsBackend {
    tx: mpsc::UnboundedSender<PlatformEvent>,
    started: AtomicBool,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    prev_hwnd: Arc<AtomicIsize>,
    hotkey_tid: Arc<AtomicU32>,
    pending_hotkey: Arc<Mutex<Option<HotkeyRequest>>>,
    tray_tid: Arc<AtomicU32>,
    tray_paused_flag: Arc<AtomicBool>,
}

fn is_valid_external_paste_target(hwnd: *mut core::ffi::c_void, own_pid: u32) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == own_pid {
            return false;
        }
        let mut cls = [0u16; 64];
        let len = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        if len > 0 {
            let name = String::from_utf16_lossy(&cls[..len as usize]);
            if matches!(
                name.as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "NotifyIconOverflowWindow"
                    | "Progman"
                    | "WorkerW"
            ) {
                return false;
            }
        }
    }
    true
}

impl WindowsBackend {
    pub fn new(tx: mpsc::UnboundedSender<PlatformEvent>) -> Self {
        Self {
            tx,
            started: AtomicBool::new(false),
            stop: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            prev_hwnd: Arc::new(AtomicIsize::new(0)),
            hotkey_tid: Arc::new(AtomicU32::new(0)),
            pending_hotkey: Arc::new(Mutex::new(None)),
            tray_tid: Arc::new(AtomicU32::new(0)),
            tray_paused_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    fn spawn_clipboard_thread(&self) {
        let stop = self.stop.clone();
        let paused = self.paused.clone();
        let prev_hwnd = self.prev_hwnd.clone();
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new()
            .name("win32-clipboard".into())
            .spawn(move || {
                let own_pid = unsafe { GetCurrentProcessId() };
                let mut last_seq = unsafe { GetClipboardSequenceNumber() };
                let mut retry_seq: u32 = 0;
                let mut retry_count: u8 = 0;
                let _ = tx.send(PlatformEvent::ClipboardStatusChanged {
                    is_bg_active: true,
                    message: "Windows 后台剪贴板实时监听正常".into(),
                });
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(260));
                    // Track last external foreground window so auto-paste works reliably
                    // even when the main window stays permanently visible / pinned / edge-docked!
                    let fg = unsafe { GetForegroundWindow() };
                    if is_valid_external_paste_target(fg, own_pid) {
                        prev_hwnd.store(fg as isize, Ordering::Relaxed);
                        LAST_EXTERNAL_HWND.store(fg as isize, Ordering::Relaxed);
                    }
                    if paused.load(Ordering::Relaxed) {
                        last_seq = unsafe { GetClipboardSequenceNumber() };
                        retry_count = 0;
                        continue;
                    }
                    let seq = unsafe { GetClipboardSequenceNumber() };
                    if seq != 0 && seq != last_seq {
                        if let Some(payload) = read_win32_clipboard() {
                            last_seq = seq;
                            retry_count = 0;
                            let _ = tx.send(PlatformEvent::ClipboardCaptured(payload));
                        } else {
                            // Do NOT immediately drop seq on transient OpenClipboard / EmptyClipboard
                            // contention (e.g., WPS writing rich formats); retry up to 3 ticks.
                            if retry_seq == seq {
                                retry_count = retry_count.saturating_add(1);
                            } else {
                                retry_seq = seq;
                                retry_count = 1;
                            }
                            if retry_count >= 3 {
                                last_seq = seq;
                                retry_count = 0;
                            }
                        }
                    }
                }
            });
    }

    fn spawn_hotkey_thread(&self) {
        let tx = self.tx.clone();
        let tid_slot = self.hotkey_tid.clone();
        let pending = self.pending_hotkey.clone();
        let _ = std::thread::Builder::new()
            .name("win32-hotkey".into())
            .spawn(move || {
                let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
                // Ensure message queue exists
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                unsafe {
                    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                }
                tid_slot.store(tid, Ordering::Release);

                // Install 0ms-latency WinEventHook for external foreground window changes
                // (runs on this existing message loop with zero extra threads and 0% idle CPU).
                let fg_hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        std::ptr::null_mut(),
                        Some(fg_win_event_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };

                let mut active_hk = String::new();
                let mut registered = false;

                loop {
                    let res = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                    if res <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY && msg.wParam as i32 == HOTKEY_ID {
                        let _ = tx.send(PlatformEvent::HotkeyTriggered(active_hk.clone()));
                    } else if msg.message == WM_APP_REBIND {
                        if let Some(req) = pending.lock().unwrap().take() {
                            if registered {
                                unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
                                registered = false;
                            }
                            let ok = unsafe {
                                RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID, req.mods, req.vk) != 0
                            };
                            if ok {
                                registered = true;
                                active_hk = req.hotkey.clone();
                                let _ = req
                                    .reply
                                    .send((true, format!("全局快捷键 {} 已生效", req.hotkey)));
                            } else {
                                let _ = req.reply.send((
                                    false,
                                    format!("快捷键 {} 注册失败（可能与其他软件冲突）", req.hotkey),
                                ));
                            }
                        }
                    } else if msg.message == WM_APP_UNBIND {
                        if registered {
                            unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
                            registered = false;
                            active_hk.clear();
                        }
                    }
                }
                if !fg_hook.is_null() {
                    unsafe {
                        UnhookWinEvent(fg_hook);
                    }
                }
                if registered {
                    unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
                }
            });
    }

    fn spawn_tray_thread(&self) {
        let tx = self.tx.clone();
        let tid_slot = self.tray_tid.clone();
        let paused_flag = self.tray_paused_flag.clone();
        let _ = std::thread::Builder::new()
            .name("win32-tray".into())
            .spawn(move || {
                let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
                tid_slot.store(tid, Ordering::Release);

                let id_toggle = MenuId::new("toggle");
                let id_pause = MenuId::new("pause");
                let id_sync = MenuId::new("sync");
                let id_settings = MenuId::new("settings");
                let id_about = MenuId::new("about");
                let id_quit = MenuId::new("quit");

                let item_toggle = MenuItem::with_id(id_toggle.clone(), "显示 / 隐藏主窗口", true, None);
                let item_pause = CheckMenuItem::with_id(id_pause.clone(), "暂停剪贴板监听", true, false, None);
                let item_sync = MenuItem::with_id(id_sync.clone(), "立即同步当前剪贴板", true, None);
                let item_settings = MenuItem::with_id(id_settings.clone(), "偏好设置...", true, None);
                let item_about = MenuItem::with_id(
                    id_about.clone(),
                    format!("关于{APP_DISPLAY_NAME}..."),
                    true,
                    None,
                );
                let item_quit = MenuItem::with_id(id_quit.clone(), "退出", true, None);

                let menu = Menu::new();
                let _ = menu.append(&item_toggle);
                let _ = menu.append(&item_pause);
                let _ = menu.append(&item_sync);
                let _ = menu.append(&PredefinedMenuItem::separator());
                let _ = menu.append(&item_settings);
                let _ = menu.append(&item_about);
                let _ = menu.append(&PredefinedMenuItem::separator());
                let _ = menu.append(&item_quit);

                let make_icon = |p: bool| {
                    let rgba = render_app_icon_rgba(p, 32);
                    TrayIconImg::from_rgba(rgba, 32, 32).ok()
                };

                let mut builder = TrayIconBuilder::new()
                    .with_menu(Box::new(menu))
                    .with_tooltip(format!("{APP_DISPLAY_NAME} — 剪贴板监听中"));
                if let Some(ic) = make_icon(false) {
                    builder = builder.with_icon(ic);
                }
                let tray: Option<TrayIcon> = builder.build().ok();

                let tx_click = tx.clone();
                TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| match ev {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        let _ = tx_click.send(PlatformEvent::TrayAction(TrayAction::ToggleWindow));
                    }
                    _ => {}
                }));

                let tx_menu = tx.clone();
                MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
                    let action = if ev.id == id_toggle {
                        Some(TrayAction::ToggleWindow)
                    } else if ev.id == id_pause {
                        Some(TrayAction::TogglePause)
                    } else if ev.id == id_sync {
                        Some(TrayAction::SyncClipboard)
                    } else if ev.id == id_settings {
                        Some(TrayAction::OpenSettings)
                    } else if ev.id == id_about {
                        Some(TrayAction::OpenAbout)
                    } else if ev.id == id_quit {
                        Some(TrayAction::Quit)
                    } else {
                        None
                    };
                    if let Some(a) = action {
                        let _ = tx_menu.send(PlatformEvent::TrayAction(a));
                    }
                })));

                let mut msg: MSG = unsafe { std::mem::zeroed() };
                loop {
                    let res = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                    if res <= 0 {
                        break;
                    }
                    if msg.message == WM_APP_TRAY_STATE {
                        let p = paused_flag.load(Ordering::Relaxed);
                        item_pause.set_checked(p);
                        item_pause.set_text(if p {
                            "恢复剪贴板监听"
                        } else {
                            "暂停剪贴板监听"
                        });
                        if let Some(ref t) = tray {
                            if let Some(ic) = make_icon(p) {
                                let _ = t.set_icon(Some(ic));
                            }
                            let status = if p { "已暂停监听" } else { "剪贴板监听中" };
                            let _ = t.set_tooltip(Some(format!("{APP_DISPLAY_NAME} — {status}")));
                        }
                    } else {
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                            windows_sys::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
                        }
                    }
                }
                drop(tray);
            });
    }
}

impl PlatformBackend for WindowsBackend {
    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities {
            platform_name: "windows".into(),
            display_label: "Windows".into(),
            session_type: "win32".into(),
            supports_background_clipboard: true,
            clipboard_mode_note: "Win32 剪贴板序列号实时监听（纯原生零依赖满血模式）".into(),
            supports_global_hotkey: true,
            hotkey_mode_note: "Win32 RegisterHotKey 原生全局快捷键".into(),
            supports_edge_docking: true,
            edge_docking_note: "支持屏幕左/右/顶部边缘贴边吸附自动隐藏与窗口位置记忆".into(),
            supports_auto_paste: true,
            auto_paste_note: "支持点击条目后自动向目标窗口发送 Ctrl+V".into(),
            supports_screen_capture: true,
            screen_capture_note: "支持 Windows 原生全屏截图（V2.0 扩展）".into(),
            has_compositor: true,
        }
    }

    fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.spawn_clipboard_thread();
        self.spawn_hotkey_thread();
        self.spawn_tray_thread();
    }

    fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    fn sync_clipboard_now(&self) -> Option<ClipboardPayload> {
        let payload = read_win32_clipboard()?;
        let _ = self.tx.send(PlatformEvent::ClipboardCaptured(payload.clone()));
        Some(payload)
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        write_win32_text(text)
    }

    fn write_clipboard_item(&self, item: &ClipboardItem, image_path: Option<&Path>) -> bool {
        match item.content_type.as_str() {
            "text" => write_win32_text(&item.text_content),
            "image" => image_path.is_some_and(write_win32_image),
            "file" => {
                let paths: Vec<String> =
                    serde_json::from_str(&item.text_content).unwrap_or_default();
                if paths.is_empty() {
                    false
                } else {
                    write_win32_files(&paths)
                }
            }
            _ => false,
        }
    }

    fn register_hotkey(&self, hotkey: &str) -> (bool, String) {
        let (mods, key) = parse_hotkey_string(hotkey);
        let Some(vk) = key_to_vk(&key) else {
            return (false, format!("不支持的快捷键按键：{hotkey}"));
        };
        if mods.is_empty() {
            return (
                false,
                "全局快捷键必须包含修饰键（Ctrl / Alt / Shift / Win）".into(),
            );
        }
        let mut mod_flags = MOD_NOREPEAT;
        if mods.contains("alt") {
            mod_flags |= MOD_ALT;
        }
        if mods.contains("ctrl") {
            mod_flags |= MOD_CONTROL;
        }
        if mods.contains("shift") {
            mod_flags |= MOD_SHIFT;
        }
        if mods.contains("meta") {
            mod_flags |= MOD_WIN;
        }

        // Wait briefly for hotkey thread to initialize
        for _ in 0..20 {
            if self.hotkey_tid.load(Ordering::Acquire) != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let tid = self.hotkey_tid.load(Ordering::Acquire);
        if tid == 0 {
            return (false, "快捷键后台线程尚未就绪".into());
        }
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        *self.pending_hotkey.lock().unwrap() = Some(HotkeyRequest {
            hotkey: hotkey.to_string(),
            mods: mod_flags,
            vk,
            reply: reply_tx,
        });
        unsafe {
            PostThreadMessageW(tid, WM_APP_REBIND, 0, 0);
        }
        reply_rx
            .recv_timeout(Duration::from_millis(800))
            .unwrap_or_else(|_| (false, format!("快捷键 {hotkey} 注册超时")))
    }

    fn unregister_hotkey(&self) {
        let tid = self.hotkey_tid.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_APP_UNBIND, 0, 0);
            }
        }
    }

    fn remember_previous_foreground(&self) {
        let own_pid = unsafe { GetCurrentProcessId() };
        let hwnd = unsafe { GetForegroundWindow() };
        if is_valid_external_paste_target(hwnd, own_pid) {
            self.prev_hwnd.store(hwnd as isize, Ordering::Relaxed);
            LAST_EXTERNAL_HWND.store(hwnd as isize, Ordering::Relaxed);
        }
    }

    fn simulate_paste(&self) -> bool {
        let own_pid = unsafe { GetCurrentProcessId() };

        // 1. Wait until mouse button & modifier keys (e.g. click release or Alt+1..9) are physically
        //    released! On Windows, SetForegroundWindow is blocked while VK_LBUTTON is held down,
        //    and held Alt/Shift would corrupt Ctrl+V into Ctrl+Alt+V / Ctrl+Shift+V!
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < Duration::from_millis(420) {
            let any_down = unsafe {
                ((GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0)
                    || ((GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0)
                    || ((GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0)
                    || ((GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0)
            };
            if !any_down {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        std::thread::sleep(Duration::from_millis(25));

        // 2. Resolve target external window: prefer 0ms WinEventHook tracker, fallback to prev_hwnd,
        //    then fallback to topmost normal visible external window in Z-order.
        let mut target = LAST_EXTERNAL_HWND.load(Ordering::Relaxed) as *mut core::ffi::c_void;
        if !is_valid_external_paste_target(target, own_pid) {
            target = self.prev_hwnd.load(Ordering::Relaxed) as *mut core::ffi::c_void;
        }
        if !is_valid_external_paste_target(target, own_pid) {
            target = find_topmost_external_hwnd(own_pid);
        }

        // 3. Hand foreground focus reliably to target window even while our main window stays visible!
        if is_valid_external_paste_target(target, own_pid) {
            unsafe {
                // Ensure this worker thread has a Win32 message queue so AttachThreadInput succeeds!
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);

                if IsIconic(target) != 0 {
                    ShowWindow(target, SW_RESTORE);
                }

                let mut target_pid = 0u32;
                let target_tid = GetWindowThreadProcessId(target, &mut target_pid);
                if target_pid != 0 {
                    AllowSetForegroundWindow(target_pid);
                }
                AllowSetForegroundWindow(u32::MAX);

                // Attempt A: Direct handoff
                BringWindowToTop(target);
                SetForegroundWindow(target);

                // Attempt B: AttachThreadInput bridge (works when our UI thread owns foreground)
                if GetForegroundWindow() != target {
                    let cur_fg = GetForegroundWindow();
                    let fg_tid = if !cur_fg.is_null() {
                        GetWindowThreadProcessId(cur_fg, std::ptr::null_mut())
                    } else {
                        0
                    };
                    let my_tid = GetCurrentThreadId();
                    let attach_fg = fg_tid != 0 && fg_tid != my_tid;
                    let attach_tgt =
                        target_tid != 0 && target_tid != my_tid && target_tid != fg_tid;
                    if attach_fg {
                        AttachThreadInput(my_tid, fg_tid, 1);
                    }
                    if attach_tgt {
                        AttachThreadInput(my_tid, target_tid, 1);
                    }
                    BringWindowToTop(target);
                    SetForegroundWindow(target);
                    if attach_tgt {
                        AttachThreadInput(my_tid, target_tid, 0);
                    }
                    if attach_fg {
                        AttachThreadInput(my_tid, fg_tid, 0);
                    }
                }

                // Attempt C: Synthetic Alt-tap unlock (same mechanism winit::force_window_active uses)
                if GetForegroundWindow() != target {
                    let alt_scan = MapVirtualKeyW(VK_MENU as u32, 0) as u16;
                    let alt_tap = [
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_MENU,
                                    wScan: alt_scan,
                                    dwFlags: 0,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_MENU,
                                    wScan: alt_scan,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                    ];
                    SendInput(
                        alt_tap.len() as u32,
                        alt_tap.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                    BringWindowToTop(target);
                    SetForegroundWindow(target);
                }
            }

            // Wait until Windows finishes activating target + inner edit control focus settles
            let focus_wait = std::time::Instant::now();
            while focus_wait.elapsed() < Duration::from_millis(200) {
                if unsafe { GetForegroundWindow() } == target {
                    break;
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            std::thread::sleep(Duration::from_millis(45));
        } else {
            std::thread::sleep(Duration::from_millis(65));
        }

        // 4. Send Ctrl+V with both Virtual Key & Hardware Scan Code for broad app compatibility
        let make_key = |vk: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: unsafe { MapVirtualKeyW(vk as u32, 0) as u16 },
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let events = [
            make_key(VK_CONTROL, 0),
            make_key(b'V' as u16, 0),
            make_key(b'V' as u16, KEYEVENTF_KEYUP),
            make_key(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        let sent = unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        sent == events.len() as u32
    }

    fn send_notification(&self, _title: &str, _body: &str) {
        // Non-blocking top-most ReminderAlertDialog serves as primary visual alert on Windows
    }

    fn play_alert_sound(&self) {
        unsafe {
            // MB_ICONASTERISK (0x40) plays the gentle standard Windows notification chime
            MessageBeep(0x0000_0040);
        }
    }

    fn set_tray_paused(&self, paused: bool) {
        self.tray_paused_flag.store(paused, Ordering::Relaxed);
        let tid = self.tray_tid.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_APP_TRAY_STATE, 0, 0);
            }
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let mut pt = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }

    fn work_area(&self) -> (i32, i32, i32, i32) {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut rc as *mut RECT) as *mut _,
                0,
            );
        }
        (rc.left, rc.top, (rc.right - rc.left).max(320), (rc.bottom - rc.top).max(240))
    }

    fn work_area_for_point(&self, px: i32, py: i32) -> (i32, i32, i32, i32) {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: px, y: py }, MONITOR_DEFAULTTONEAREST);
            if !hmon.is_null() {
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let rc = mi.rcWork;
                    return (
                        rc.left,
                        rc.top,
                        (rc.right - rc.left).max(320),
                        (rc.bottom - rc.top).max(240),
                    );
                }
            }
        }
        self.work_area()
    }

    fn window_rect(&self, raw_window_id: u64) -> Option<(i32, i32, i32, i32)> {
        if raw_window_id == 0 {
            return None;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        let mut rc: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(hwnd, &mut rc) } != 0 {
            Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
        } else {
            None
        }
    }

    fn set_window_pos_physical(&self, raw_window_id: u64, x: i32, y: i32) {
        if raw_window_id == 0 {
            return;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn set_window_rect_physical(&self, raw_window_id: u64, x: i32, y: i32, w: i32, h: i32) {
        if raw_window_id == 0 {
            return;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                w.max(4),
                h.max(4),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn is_left_mouse_down(&self) -> bool {
        unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 }
    }

    fn disable_window_maximize(&self, raw_window_id: u64) {
        if raw_window_id == 0 {
            return;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let new_style = style & !(WS_MAXIMIZEBOX as isize);
            if new_style != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, new_style);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    fn set_window_always_on_top(&self, raw_window_id: u64, always_on_top: bool) {
        if raw_window_id == 0 {
            return;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        let target_z = if always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            SetWindowPos(
                hwnd,
                target_z,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn set_window_skip_taskbar(&self, raw_window_id: u64, always_on_top: bool) {
        if raw_window_id == 0 {
            return;
        }
        let hwnd = raw_window_id as *mut core::ffi::c_void;
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let new_ex = (ex | (WS_EX_TOOLWINDOW as isize)) & !(WS_EX_APPWINDOW as isize);
            let target_z = if always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let cur_topmost = (ex & (WS_EX_TOPMOST as isize)) != 0;
            if new_ex != ex {
                // Win32 Shell only drops an existing taskbar button when a visible window is
                // hidden before switching to WS_EX_TOOLWINDOW & clearing WS_EX_APPWINDOW,
                // then shown again without stealing focus.
                let was_visible = IsWindowVisible(hwnd) != 0;
                if was_visible {
                    ShowWindow(hwnd, SW_HIDE);
                }
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
                SetWindowPos(
                    hwnd,
                    target_z,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                if was_visible {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            } else if cur_topmost != always_on_top {
                SetWindowPos(
                    hwnd,
                    target_z,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn cleanup(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let htid = self.hotkey_tid.load(Ordering::Acquire);
        if htid != 0 {
            unsafe {
                PostThreadMessageW(htid, WM_QUIT, 0, 0);
            }
        }
        let ttid = self.tray_tid.load(Ordering::Acquire);
        if ttid != 0 {
            unsafe {
                PostThreadMessageW(ttid, WM_QUIT, 0, 0);
            }
        }
    }
}

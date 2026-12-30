//! Multi-window `iced::daemon` application orchestrator for jian-note (Rust edition).

pub mod clipboard_tab;
pub mod dialogs;
pub mod floating_note;
pub mod icons;
pub mod messages;
pub mod notes_tab;
pub mod snippets_tab;
pub mod theme;
pub mod toolbox_tab;

use crate::core::app_info::{
    APP_DISPLAY_NAME, APP_HOMEPAGE, APP_NAME, APP_VERSION, get_app_root, home_dir,
};
use crate::core::autostart;
use crate::core::backup_manager::{export_backup, import_backup};
use crate::core::clipboard_manager::{ClipboardManager, ClipboardPayload, compute_text_hash};
use crate::core::database::{
    ClipboardItem, Database, NoteItem, NoteUpdate, SnippetItem, SnippetUpdate,
    compute_next_repeat_ms, now_ms, remind_repeat_label,
};
use crate::core::ipc::{IpcCommand, IpcServerGuard, build_ipc_server_name, start_ipc_server};
use crate::core::logger;
use crate::core::text_tools::{
    TextStats, analyze_text_stats, clean_official_document_text, desensitize_text,
    number_to_rmb_upper, parse_todo_markdown, serialize_todo_markdown, summarize_note_for_alert,
};
use crate::platform::icon_gen::render_app_icon_rgba;
use crate::platform::{
    PlatformBackend, PlatformCapabilities, PlatformEvent, TrayAction, build_toggle_command,
    file_dialog,
};
use crate::ui::floating_note::FLOATING_OPACITIES;
use crate::ui::icons::{app_svg_icon, ui_svg_icon};
use crate::ui::messages::{
    ActiveTab, ClipboardFilter, ConfirmKind, DockedEdge, EdgeDockState, FloatingKey,
    FloatingNoteRuntime, FloatingSessionState, Message, ReminderPickerState, SnippetEditorState,
    TextPreviewState, ToolboxSubTab, WindowKind,
};
use crate::ui::notes_tab::format_remind_short;
use crate::ui::theme::{
    AppThemeKey, ThemePalette, badge_style, detect_preferred_sc_font, divider_style,
    edge_hidden_style, root_container_style, tab_bar_style, tab_btn_style, title_bar_style,
    title_btn_style, toast_style,
};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use iced::futures::SinkExt;
use iced::widget::{
    Row, button, column, container, image, mouse_area, row, space, stack, text, text_editor,
};
use iced::{Alignment, Element, Length, Point, Size, Subscription, Task, Theme, time, window};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

const SNAP_THRESHOLD: f32 = 20.0;
const EDGE_STRIP_PX: f32 = 10.0;
const CLIP_PAGE_SIZE: usize = 60;
const THUMB_MAX_WIDTH: u32 = 320;
const EMBEDDED_WECHAT_QR: &[u8] = include_bytes!("../../assets/wechat_qr.jpg");

/// Reject Windows minimized sentinel coordinates (`-32000` physical / `-21333` logical at 150% DPI)
/// and extreme garbage values so Win+D / minimize never saves off-screen geometry.
fn is_sane_window_pos(pt: Point) -> bool {
    pt.x.is_finite()
        && pt.y.is_finite()
        && pt.x > -8000.0
        && pt.y > -8000.0
        && pt.x < 32000.0
        && pt.y < 32000.0
}

/// DPI-safe initial main window placement (in logical coordinates provided directly by winit).
fn default_main_window_pos(win_size: Size, resolution: Size) -> Point {
    Point::new(
        (resolution.width - win_size.width - 24.0).max(16.0),
        80.0_f32.min((resolution.height - win_size.height).max(16.0)),
    )
}

#[derive(Debug, Clone, Copy)]
struct ActiveDrag {
    window_id: window::Id,
    raw_id: u64,
    offset_x: i32,
    offset_y: i32,
}

pub struct BootConfig {
    pub db: Database,
    pub clipboard_manager: ClipboardManager,
    pub backend: Arc<dyn PlatformBackend>,
    pub platform_rx: mpsc::UnboundedReceiver<PlatformEvent>,
    pub ipc_rx: mpsc::UnboundedReceiver<IpcCommand>,
    pub ipc_tx: mpsc::UnboundedSender<IpcCommand>,
    pub _ipc_guard: Option<IpcServerGuard>,
    pub start_minimized: bool,
}

static BOOT_SLOT: OnceLock<Mutex<Option<BootConfig>>> = OnceLock::new();
static EVENT_RX_SLOT: OnceLock<Mutex<Option<(mpsc::UnboundedReceiver<PlatformEvent>, mpsc::UnboundedReceiver<IpcCommand>)>>> =
    OnceLock::new();

pub fn run_daemon(config: BootConfig) -> iced::Result {
    let BootConfig {
        db,
        clipboard_manager,
        backend,
        platform_rx,
        ipc_rx,
        ipc_tx,
        _ipc_guard,
        start_minimized,
    } = config;

    let _ = EVENT_RX_SLOT.set(Mutex::new(Some((platform_rx, ipc_rx))));
    let _ = BOOT_SLOT.set(Mutex::new(Some(BootConfig {
        db,
        clipboard_manager,
        backend,
        platform_rx: mpsc::unbounded_channel().1,
        ipc_rx: mpsc::unbounded_channel().1,
        ipc_tx,
        _ipc_guard,
        start_minimized,
    })));

    let sc_font = detect_preferred_sc_font();
    iced::daemon(AppState::boot, AppState::update, AppState::view)
        .title(AppState::title)
        .theme(AppState::theme)
        .style(AppState::style)
        .subscription(AppState::subscription)
        .default_font(sc_font)
        .antialiasing(true)
        .run()
}

pub struct AppState {
    db: Database,
    clipboard_manager: ClipboardManager,
    backend: Arc<dyn PlatformBackend>,
    caps: PlatformCapabilities,
    ipc_tx: mpsc::UnboundedSender<IpcCommand>,
    ipc_guard: Option<IpcServerGuard>,

    // Window registry
    windows: BTreeMap<window::Id, WindowKind>,
    window_raw_ids: HashMap<window::Id, u64>,
    window_scales: HashMap<window::Id, f32>,
    pending_x11_show: HashSet<window::Id>,
    main_window_id: Option<window::Id>,
    main_pos: Point,
    has_saved_main_pos: bool,
    main_size: Size,
    always_on_top: bool,
    theme_key: AppThemeKey,
    opacity_pct: u32,
    active_tab: ActiveTab,
    is_bg_active: bool,
    status_note: String,
    is_paused: bool,

    // Edge auto-hide docking & software drag (Windows / X11 only; applies to Main & Floating Notes)
    edge_dock_enabled: bool,
    edge_hide_delay_ms: i64,
    main_dock: EdgeDockState,
    active_drag: Option<ActiveDrag>,
    auto_paste: bool,
    auto_hide_on_paste: bool,

    // Toast overlay
    toast_text: Option<String>,
    toast_seq: u64,

    // Tab 0: Clipboard
    clip_search: String,
    clip_filter: ClipboardFilter,
    clip_items: Vec<ClipboardItem>,
    clip_total_count: usize,
    clip_visible_limit: usize,
    clip_selected_idx: Option<usize>,
    thumb_cache: HashMap<i64, image::Handle>,
    text_preview: Option<TextPreviewState>,

    // Tab 1: Notes / Todos
    note_search: String,
    notes: Vec<NoteItem>,
    selected_note_id: Option<i64>,
    note_title_draft: String,
    note_text_content: text_editor::Content,
    note_todo_rows: Vec<(bool, String)>,
    note_new_todo_input: String,
    note_save_status: String,
    note_dirty_seq: u64,
    last_deleted_note: Option<NoteItem>,

    // Floating sticky note windows
    floating_notes: BTreeMap<FloatingKey, FloatingNoteRuntime>,
    preserving_session: bool,

    // Offline reminders
    notified_reminders: HashMap<i64, i64>,
    active_alerts: HashMap<i64, window::Id>,
    reminder_picker: Option<ReminderPickerState>,

    // Tab 2: Snippets
    snippet_search: String,
    snippet_group: String,
    snippet_groups: Vec<String>,
    snippets: Vec<SnippetItem>,
    snippet_editor: Option<SnippetEditorState>,

    // Tab 3: Toolbox
    toolbox_tab: ToolboxSubTab,
    wash_input: text_editor::Content,
    wash_output: text_editor::Content,
    wash_cjk_spaces: bool,
    wash_para_gap: bool,
    wash_stats: String,
    rmb_input: String,
    rmb_display: String,
    rmb_valid: String,
    mask_input: text_editor::Content,
    mask_output: text_editor::Content,
    mask_info: String,
    stats_input: text_editor::Content,
    stats_val: TextStats,

    // Settings & About state
    autostart_enabled: bool,
    reminder_sound: bool,
    hotkey_draft: String,
    hotkey_feedback: String,
    toggle_cmd: String,
    max_history_items: i64,
    expire_days: i64,
    data_dir_display: String,
    storage_status: String,
    about_env_info: String,
    about_url_copied: bool,
    about_env_copied: bool,
    about_qr_handle: Option<image::Handle>,
}

impl AppState {
    fn boot() -> (Self, Task<Message>) {
        let cfg = BOOT_SLOT
            .get()
            .and_then(|m| m.lock().unwrap().take())
            .expect("BootConfig must be set before running daemon");

        cfg.backend.start();
        let caps = cfg.backend.capabilities();
        let db = cfg.db;
        let clipboard_manager = cfg.clipboard_manager;

        let theme_key = AppThemeKey::from_key(&db.get_setting("theme", "warm_yellow"));
        let opacity_pct = db.get_int_setting("opacity", 96).clamp(50, 100) as u32;
        let always_on_top = db.get_bool_setting("always_on_top", false);
        let edge_dock_enabled =
            caps.supports_edge_docking && db.get_bool_setting("edge_dock_enabled", true);
        let edge_hide_delay_ms = db.get_int_setting("edge_hide_delay_ms", 500).clamp(150, 3000);
        let auto_paste = caps.supports_auto_paste && db.get_bool_setting("auto_paste", false);
        let auto_hide_on_paste = db.get_bool_setting("auto_hide_on_paste", false);
        let max_history_items = db.get_int_setting("max_history_items", 500).clamp(50, 5000);
        let expire_days = db.get_int_setting("expire_days", 0).clamp(0, 3650);
        let reminder_sound = db.get_bool_setting("reminder_sound", true);
        let autostart_enabled = autostart::is_autostart_enabled();
        let saved_hotkey = db.get_setting("hotkey", "Ctrl+Shift+V");

        let mut hotkey_feedback = caps.hotkey_mode_note.clone();
        if caps.supports_global_hotkey && !saved_hotkey.trim().is_empty() {
            let (_ok, msg) = cfg.backend.register_hotkey(&saved_hotkey);
            hotkey_feedback = msg;
        }

        let (init_pos, init_size, has_saved_main_pos) =
            Self::load_saved_main_geometry(&db, cfg.backend.as_ref(), &caps);
        let about_env_info = format!(
            "v{APP_VERSION} / {} {} / {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            caps.display_label
        );
        let about_qr_handle = Self::find_local_qr_handle();

        let data_dir_display = db.data_dir().to_string_lossy().into_owned();
        let mut state = Self {
            db,
            clipboard_manager,
            backend: cfg.backend,
            is_bg_active: caps.supports_background_clipboard,
            status_note: caps.clipboard_mode_note.clone(),
            caps,
            ipc_tx: cfg.ipc_tx,
            ipc_guard: cfg._ipc_guard,

            windows: BTreeMap::new(),
            window_raw_ids: HashMap::new(),
            window_scales: HashMap::new(),
            pending_x11_show: HashSet::new(),
            main_window_id: None,
            main_pos: init_pos,
            has_saved_main_pos,
            main_size: init_size,
            always_on_top,
            theme_key,
            opacity_pct,
            active_tab: ActiveTab::Clipboard,
            is_paused: false,

            edge_dock_enabled,
            edge_hide_delay_ms,
            main_dock: EdgeDockState::default(),
            active_drag: None,
            auto_paste,
            auto_hide_on_paste,

            toast_text: None,
            toast_seq: 0,

            clip_search: String::new(),
            clip_filter: ClipboardFilter::All,
            clip_items: Vec::new(),
            clip_total_count: 0,
            clip_visible_limit: CLIP_PAGE_SIZE,
            clip_selected_idx: None,
            thumb_cache: HashMap::new(),
            text_preview: None,

            note_search: String::new(),
            notes: Vec::new(),
            selected_note_id: None,
            note_title_draft: String::new(),
            note_text_content: text_editor::Content::new(),
            note_todo_rows: Vec::new(),
            note_new_todo_input: String::new(),
            note_save_status: "已自动保存".to_string(),
            note_dirty_seq: 0,
            last_deleted_note: None,

            floating_notes: BTreeMap::new(),
            preserving_session: false,

            notified_reminders: HashMap::new(),
            active_alerts: HashMap::new(),
            reminder_picker: None,

            snippet_search: String::new(),
            snippet_group: "全部".to_string(),
            snippet_groups: Vec::new(),
            snippets: Vec::new(),
            snippet_editor: None,

            toolbox_tab: ToolboxSubTab::PdfWash,
            wash_input: text_editor::Content::new(),
            wash_output: text_editor::Content::new(),
            wash_cjk_spaces: false,
            wash_para_gap: false,
            wash_stats: "纯离线处理：智能合并软换行，保留公文编号与段落层级".to_string(),
            rmb_input: String::new(),
            rmb_display: "等待输入金额...".to_string(),
            rmb_valid: String::new(),
            mask_input: text_editor::Content::new(),
            mask_output: text_editor::Content::new(),
            mask_info: "纯本地正则识别身份证号、手机号、银行卡号并打码".to_string(),
            stats_input: text_editor::Content::new(),
            stats_val: TextStats::default(),

            autostart_enabled,
            reminder_sound,
            hotkey_draft: saved_hotkey,
            hotkey_feedback,
            toggle_cmd: build_toggle_command(),
            max_history_items,
            expire_days,
            data_dir_display,
            storage_status: String::new(),
            about_env_info,
            about_url_copied: false,
            about_env_copied: false,
            about_qr_handle,
        };

        state.refresh_clipboard();
        state.refresh_notes(true);
        state.refresh_snippets();

        let mut tasks: Vec<Task<Message>> = Vec::new();
        if !cfg.start_minimized {
            tasks.push(state.open_main_window());
        }
        tasks.extend(state.restore_floating_session());

        // Startup catch-up reminder check after 1.5s
        tasks.push(Task::perform(
            tokio::time::sleep(Duration::from_millis(1500)),
            |_| Message::ReminderPollTick,
        ));

        (state, Task::batch(tasks))
    }

    fn find_local_qr_handle() -> Option<image::Handle> {
        let app_root = get_app_root();
        let search_dirs = [
            app_root.join("assets"),
            app_root.join("ui").join("assets"),
            app_root,
            PathBuf::from("assets"),
            PathBuf::from("ui").join("assets"),
        ];
        for dir in search_dirs {
            for fname in [
                "wechat_qr.png",
                "wechat_qr.jpg",
                "wechat_qr.jpeg",
                "公众号二维码.jpg",
                "公众号二维码.png",
            ] {
                let p = dir.join(fname);
                if p.is_file()
                    && let Ok(bytes) = std::fs::read(&p)
                    && let Ok(img) = ::image::load_from_memory(&bytes)
                {
                    let rgba = img.into_rgba8();
                    return Some(image::Handle::from_rgba(
                        rgba.width(),
                        rgba.height(),
                        rgba.into_raw(),
                    ));
                }
            }
        }
        // Fallback to built-in compiled WeChat OA QR code (guaranteed available in .deb/.tar.gz/.exe)
        if let Ok(img) = ::image::load_from_memory(EMBEDDED_WECHAT_QR) {
            let rgba = img.into_rgba8();
            return Some(image::Handle::from_rgba(
                rgba.width(),
                rgba.height(),
                rgba.into_raw(),
            ));
        }
        None
    }

    fn load_saved_main_geometry(
        db: &Database,
        backend: &dyn PlatformBackend,
        caps: &PlatformCapabilities,
    ) -> (Point, Size, bool) {
        let default_size = Size::new(396.0, 590.0);
        if !caps.supports_edge_docking {
            return (Point::new(100.0, 80.0), default_size, false);
        }
        let (wl, wt, ww, wh) = backend.work_area();
        let default_pos = Point::new((wl + ww - 396 - 24).max(wl) as f32, (wt + 80) as f32);
        let raw = db.get_setting("window_geometry", "");
        if raw.is_empty() {
            return (default_pos, default_size, false);
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            let w = v.get("w").and_then(|n| n.as_f64()).unwrap_or(396.0).clamp(330.0, 1200.0) as f32;
            let h = v.get("h").and_then(|n| n.as_f64()).unwrap_or(590.0).clamp(440.0, 1200.0) as f32;
            if let (Some(rx), Some(ry)) = (
                v.get("x").and_then(|n| n.as_f64()),
                v.get("y").and_then(|n| n.as_f64()),
            ) {
                let candidate = Point::new(rx as f32, ry as f32);
                if is_sane_window_pos(candidate) {
                    let x = candidate.x.clamp(wl as f32, (wl + ww - 80).max(wl) as f32);
                    let y = candidate.y.clamp(wt as f32, (wt + wh - 80).max(wt) as f32);
                    return (Point::new(x, y), Size::new(w, h), true);
                }
            }
            return (default_pos, Size::new(w, h), false);
        }
        (default_pos, default_size, false)
    }

    fn is_wayland(&self) -> bool {
        self.caps.session_type == "wayland"
    }

    /// True when the rendering backend & windowing system support true per-pixel alpha transparency.
    /// Note: softbuffer 0.4.8 on Wayland allocates `wl_shm::Format::Xrgb8888` (no alpha channel),
    /// so clearing to `Color::TRANSPARENT` on Wayland would render black corner pixels.
    fn supports_transparent_surface(&self) -> bool {
        !self.is_wayland() && self.caps.has_compositor
    }

    /// True when frameless windows should render rounded corners (via 32-bit ARGB alpha on
    /// composited X11/Windows, or via X11 SHAPE extension / Win32 region clipping when needed).
    fn supports_rounded_corners(&self) -> bool {
        !self.is_wayland()
    }

    fn window_corner_radius(&self, id: window::Id) -> Option<f32> {
        match self.windows.get(&id) {
            Some(WindowKind::Main) => Some(if !self.supports_rounded_corners() {
                0.0
            } else if self.main_dock.is_hidden {
                4.0
            } else {
                10.0
            }),
            Some(WindowKind::FloatingNote {
                note_id,
                todo_item_index,
            }) => Some(if !self.supports_rounded_corners() {
                0.0
            } else if self
                .floating_notes
                .get(&(*note_id, *todo_item_index))
                .is_some_and(|rt| rt.dock.is_hidden)
            {
                4.0
            } else {
                8.0
            }),
            _ => None,
        }
    }

    fn sync_window_shape(&self, id: window::Id) {
        if let (Some(&raw_id), Some(radius)) = (
            self.window_raw_ids.get(&id),
            self.window_corner_radius(id),
        ) {
            let scale = self.window_scales.get(&id).copied().unwrap_or(1.0);
            self.backend.apply_rounded_window_shape(raw_id, radius, scale);
        }
    }

    fn app_window_icon(&self) -> Option<window::Icon> {
        let rgba = render_app_icon_rgba(self.is_paused, 32);
        window::icon::from_rgba(rgba, 32, 32).ok()
    }

    fn open_main_window(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window_id {
            if self.main_dock.is_hidden {
                return Task::batch([self.perform_main_edge_show(), window::gain_focus(id)]);
            }
            return window::gain_focus(id);
        }
        self.main_dock.is_hidden = false;
        self.main_dock.is_focused = true;
        self.main_dock.hide_pending = false;
        let pos = if self.is_wayland() {
            window::Position::Centered
        } else if self.has_saved_main_pos && is_sane_window_pos(self.main_pos) {
            window::Position::Specific(self.main_pos)
        } else {
            // Use logical monitor resolution from winit so high-DPI Win10/11 laptops
            // never spawn the window off the right edge of the screen!
            window::Position::SpecificWith(default_main_window_pos)
        };
        let level = if !self.is_wayland() && self.always_on_top {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        };
        let settings = window::Settings {
            size: self.main_size,
            position: pos,
            min_size: Some(Size::new(330.0, 440.0)),
            decorations: false,
            transparent: self.supports_transparent_surface(),
            level,
            icon: self.app_window_icon(),
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        let (id, task) = window::open(settings);
        self.windows.insert(id, WindowKind::Main);
        self.main_window_id = Some(id);
        if !self.is_wayland() {
            // Chain via `.then` so raw_id & scale_factor query AFTER iced_winit creates the window
            task.then(|wid| {
                Task::batch([
                    Task::done(Message::MainWindowOpened(wid)),
                    window::raw_id::<Message>(wid).map(move |raw| Message::WindowRawId(wid, raw)),
                    window::scale_factor(wid).map(move |s| Message::WindowScaleFactor(wid, s)),
                ])
            })
        } else {
            task.map(Message::MainWindowOpened)
        }
    }

    fn open_child_window(&mut self, kind: WindowKind, size: Size, top_most: bool) -> Task<Message> {
        // Reuse already-open singleton dialog if present
        if let Some((&existing_id, _)) = self.windows.iter().find(|(_, k)| **k == kind) {
            return window::gain_focus(existing_id);
        }
        let level = if top_most && !self.is_wayland() {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        };
        let settings = window::Settings {
            size,
            position: window::Position::Centered,
            decorations: true,
            transparent: false,
            level,
            icon: self.app_window_icon(),
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        let (id, task) = window::open(settings);
        self.windows.insert(id, kind.clone());
        task.map(move |wid| Message::ChildWindowOpened(wid, kind.clone()))
    }

    fn show_toast(&mut self, msg: impl Into<String>) -> Task<Message> {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        self.toast_text = Some(msg.into());
        Task::perform(tokio::time::sleep(Duration::from_millis(1800)), move |_| {
            Message::ToastExpired(seq)
        })
    }

    // ------------------------------------------------------------------
    // Data Refresh Helpers
    // ------------------------------------------------------------------
    fn build_downscaled_thumbnail(abs: &std::path::Path) -> Option<image::Handle> {
        let bytes = std::fs::read(abs).ok()?;
        let img = ::image::load_from_memory(&bytes).ok()?;
        let thumb = if img.width() > THUMB_MAX_WIDTH || img.height() > 240 {
            img.resize(
                THUMB_MAX_WIDTH,
                240,
                ::image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        let rgba = thumb.into_rgba8();
        Some(image::Handle::from_rgba(
            rgba.width(),
            rgba.height(),
            rgba.into_raw(),
        ))
    }

    fn refresh_clipboard(&mut self) {
        self.clip_items = self
            .clipboard_manager
            .list_items(&self.clip_search, self.clip_filter.as_db_filter());
        self.clip_total_count = self.db.count_clipboard_items();
        if let Some(idx) = self.clip_selected_idx {
            let max_vis = self.clip_items.len().min(self.clip_visible_limit);
            if max_vis == 0 {
                self.clip_selected_idx = None;
            } else if idx >= max_vis {
                self.clip_selected_idx = Some(max_vis - 1);
            }
        }
        self.populate_visible_thumbnails();
    }

    fn populate_visible_thumbnails(&mut self) {
        // Maintain downscaled thumbnail cache ONLY for currently visible image cards
        // (avoids keeping dozens of uncompressed 4K PNGs in RAM and eliminates CPU tiny-skia lag!)
        let visible_slice = &self.clip_items[..self.clip_items.len().min(self.clip_visible_limit)];
        let live_ids: std::collections::HashSet<i64> = visible_slice
            .iter()
            .filter(|i| i.content_type == "image")
            .map(|i| i.id)
            .collect();
        self.thumb_cache.retain(|id, _| live_ids.contains(id));
        for item in visible_slice {
            if item.content_type == "image" && !self.thumb_cache.contains_key(&item.id) {
                if let Some(abs) = self.clipboard_manager.get_image_abs_path(item)
                    && abs.is_file()
                    && let Some(handle) = Self::build_downscaled_thumbnail(&abs)
                {
                    self.thumb_cache.insert(item.id, handle);
                }
            }
        }
    }

    fn refresh_notes(&mut self, select_first: bool) {
        self.notes = self.db.list_notes(&self.note_search, "all").unwrap_or_default();
        if let Some(cur_id) = self.selected_note_id {
            if let Some(note) = self.notes.iter().find(|n| n.id == cur_id).cloned() {
                self.load_note_into_editor(&note);
                return;
            }
        }
        if !self.notes.is_empty() && (select_first || self.selected_note_id.is_some()) {
            let first = self.notes[0].clone();
            self.load_note_into_editor(&first);
        } else if self.notes.is_empty() {
            self.selected_note_id = None;
            self.note_title_draft.clear();
            self.note_text_content = text_editor::Content::new();
            self.note_todo_rows.clear();
            self.note_save_status = "点击上方「+ 便签」或「+ 待办」开始记录".to_string();
        }
    }

    fn load_note_into_editor(&mut self, note: &NoteItem) {
        self.selected_note_id = Some(note.id);
        self.note_title_draft = note.title.clone();
        if note.note_type == "todo" {
            self.note_todo_rows = parse_todo_markdown(&note.content);
        } else {
            self.note_text_content = text_editor::Content::with_text(&note.content);
        }
        self.note_save_status = match note.remind_at {
            Some(ts) => format!("已自动保存 · 提醒 {}", format_remind_short(ts)),
            None => "已自动保存".to_string(),
        };
    }

    fn persist_current_note(&mut self) {
        let Some(note_id) = self.selected_note_id else {
            return;
        };
        let Some(cur) = self.notes.iter().find(|n| n.id == note_id).cloned() else {
            return;
        };
        let content = if cur.note_type == "todo" {
            serialize_todo_markdown(&self.note_todo_rows)
        } else {
            self.note_text_content.text()
        };
        if let Ok(Some(updated)) = self.db.update_note(
            note_id,
            NoteUpdate {
                title: Some(self.note_title_draft.trim().to_string()),
                content: Some(content),
                ..Default::default()
            },
        ) {
            if let Some(slot) = self.notes.iter_mut().find(|n| n.id == note_id) {
                *slot = updated.clone();
            }
            self.note_save_status = match updated.remind_at {
                Some(ts) => format!("已自动保存 · 提醒 {}", format_remind_short(ts)),
                None => "已自动保存".to_string(),
            };
            self.sync_floating_from_db(note_id, None);
        }
    }

    fn refresh_snippets(&mut self) {
        self.snippet_groups = self.db.list_snippet_groups().unwrap_or_default();
        if self.snippet_group != "全部" && !self.snippet_groups.contains(&self.snippet_group) {
            self.snippet_group = "全部".to_string();
        }
        self.snippets = self
            .db
            .list_snippets(&self.snippet_group, &self.snippet_search)
            .unwrap_or_default();
    }

    // ------------------------------------------------------------------
    // Floating Sticky Notes Management & Session Persistence
    // ------------------------------------------------------------------
    fn open_floating_note(
        &mut self,
        note: &NoteItem,
        todo_item_index: Option<usize>,
        saved_state: Option<&FloatingSessionState>,
        cascade_step: Option<usize>,
    ) -> Task<Message> {
        let key: FloatingKey = (note.id, todo_item_index);
        if let Some(existing) = self.floating_notes.get(&key) {
            return window::gain_focus(existing.window_id);
        }

        let (default_w, default_h, min_w, min_h) = if todo_item_index.is_some() {
            (240.0f32, 140.0f32, 180.0f32, 110.0f32)
        } else {
            (300.0, 340.0, 220.0, 200.0)
        };
        let size = saved_state
            .map(|s| Size::new((s.w as f32).max(min_w), (s.h as f32).max(min_h)))
            .unwrap_or(Size::new(default_w, default_h));

        let (wl, wt, ww, wh) = self.backend.work_area();
        let pos = if let Some(s) = saved_state
            && is_sane_window_pos(Point::new(s.x as f32, s.y as f32))
        {
            let max_x = (wl + ww - size.width as i32).max(wl);
            let max_y = (wt + wh - size.height as i32).max(wt);
            Point::new(
                s.x.clamp(wl, max_x) as f32,
                s.y.clamp(wt, max_y) as f32,
            )
        } else {
            let step = cascade_step.unwrap_or(self.floating_notes.len()) as i32;
            let span_x = ((ww / 2).max(320) - size.width as i32).max(120);
            let span_y = ((wh / 2).max(260) - size.height as i32).max(100);
            let x = 80 + ((step * 28) % span_x);
            let y = 80 + ((step * 32) % span_y);
            Point::new(x as f32, y as f32)
        };

        let always_on_top = saved_state.map(|s| s.always_on_top).unwrap_or(true);
        let opacity_idx = saved_state
            .map(|s| s.opacity_idx.min(FLOATING_OPACITIES.len() - 1))
            .unwrap_or(0);

        let (single_checked, single_text) = if let Some(idx) = todo_item_index {
            let items = parse_todo_markdown(&note.content);
            if let Some((c, t)) = items.get(idx) {
                (*c, t.clone())
            } else {
                return Task::none();
            }
        } else {
            (false, String::new())
        };

        let win_pos = if self.is_wayland() {
            // Silent Wayland degradation: let compositor choose initial placement
            window::Position::Default
        } else {
            window::Position::Specific(pos)
        };
        let win_level = if !self.is_wayland() && always_on_top {
            window::Level::AlwaysOnTop
        } else {
            window::Level::Normal
        };

        #[cfg(target_os = "windows")]
        let platform_specific = window::settings::PlatformSpecific {
            skip_taskbar: true,
            ..Default::default()
        };
        #[cfg(not(target_os = "windows"))]
        let platform_specific = window::settings::PlatformSpecific::default();

        // On Linux X11, open floating notes initially hidden (`visible: false`) so we commit
        // `_NET_WM_WINDOW_TYPE_UTILITY` + `_NET_WM_STATE_SKIP_TASKBAR` on the X server BEFORE
        // the window is mapped (required by UKUI ukwm/marco & UOS deepin-kwin).
        // On Windows, keep `visible: true` so winit finishes its initial `apply_diff` first,
        // then `WindowRawId` immediately cycles `SW_HIDE -> WS_EX_TOOLWINDOW -> SW_SHOWNOACTIVATE`.
        let defer_x11_map = self.caps.session_type == "x11";
        let settings = window::Settings {
            size,
            position: win_pos,
            min_size: Some(Size::new(min_w, min_h)),
            visible: !defer_x11_map,
            decorations: false,
            transparent: self.supports_transparent_surface(),
            level: win_level,
            icon: None,
            exit_on_close_request: false,
            platform_specific,
            ..window::Settings::default()
        };

        let kind = WindowKind::FloatingNote {
            note_id: note.id,
            todo_item_index,
        };
        let (id, open_task) = window::open(settings);
        self.windows.insert(id, kind.clone());
        if defer_x11_map {
            self.pending_x11_show.insert(id);
        }

        let status_text = match note.remind_at {
            Some(ts) => format!("提醒 {}", format_remind_short(ts)),
            None => "已自动保存".to_string(),
        };
        let restored_dock_edge = saved_state
            .and_then(|s| s.docked_edge)
            .filter(|_| self.edge_dock_enabled && !self.is_wayland());
        self.floating_notes.insert(
            key,
            FloatingNoteRuntime {
                window_id: id,
                note_id: note.id,
                todo_item_index,
                title: note.title.clone(),
                note_type: note.note_type.clone(),
                theme_color: note.theme_color.clone(),
                remind_at: note.remind_at,
                text_content: text_editor::Content::with_text(&note.content),
                todo_rows: parse_todo_markdown(&note.content),
                new_todo_input: String::new(),
                single_todo_checked: single_checked,
                single_todo_content: text_editor::Content::with_text(&single_text),
                always_on_top,
                opacity_idx,
                pos,
                size,
                dock: EdgeDockState {
                    docked_edge: restored_dock_edge,
                    is_hidden: false,
                    is_focused: saved_state.is_none(),
                    visible_pos: restored_dock_edge.map(|_| pos),
                    hide_seq: 0,
                    hide_pending: false,
                },
                status_text,
                dirty_seq: 0,
                flashing: false,
                flash_phase: false,
                menu_open: false,
            },
        );

        let kind_cl = kind;
        // On X11 & Windows, chain via `.then` so raw_id & scale_factor run AFTER iced_winit inserts the window!
        if !self.is_wayland() {
            open_task.then(move |wid| {
                Task::batch([
                    Task::done(Message::ChildWindowOpened(wid, kind_cl.clone())),
                    window::raw_id::<Message>(wid).map(move |raw| Message::WindowRawId(wid, raw)),
                    window::scale_factor(wid).map(move |s| Message::WindowScaleFactor(wid, s)),
                ])
            })
        } else {
            open_task.map(move |wid| Message::ChildWindowOpened(wid, kind_cl.clone()))
        }
    }

    fn floating_always_on_top(&self, wid: window::Id) -> Option<bool> {
        if let Some(WindowKind::FloatingNote {
            note_id,
            todo_item_index,
        }) = self.windows.get(&wid)
        {
            return Some(
                self.floating_notes
                    .get(&(*note_id, *todo_item_index))
                    .map(|rt| rt.always_on_top)
                    .unwrap_or(true),
            );
        }
        None
    }

    fn save_floating_session(&self) {
        if self.preserving_session {
            return;
        }
        let states: Vec<FloatingSessionState> = self
            .floating_notes
            .values()
            .map(|rt| {
                let p = if rt.dock.is_hidden {
                    rt.dock.visible_pos.unwrap_or(rt.pos)
                } else {
                    rt.pos
                };
                FloatingSessionState {
                    note_id: rt.note_id,
                    todo_item_index: rt.todo_item_index,
                    x: p.x.round() as i32,
                    y: p.y.round() as i32,
                    w: rt.size.width.round() as i32,
                    h: rt.size.height.round() as i32,
                    always_on_top: rt.always_on_top,
                    opacity_idx: rt.opacity_idx,
                    docked_edge: rt.dock.docked_edge,
                }
            })
            .collect();
        if let Ok(json) = serde_json::to_string(&states) {
            let _ = self.db.set_setting("floating_notes_session", &json);
        }
    }

    fn restore_floating_session(&mut self) -> Vec<Task<Message>> {
        let raw = self.db.get_setting("floating_notes_session", "");
        if raw.is_empty() {
            return Vec::new();
        }
        let Ok(states) = serde_json::from_str::<Vec<FloatingSessionState>>(&raw) else {
            return Vec::new();
        };
        let mut tasks = Vec::new();
        for st in states {
            let Ok(Some(note)) = self.db.get_note(st.note_id) else {
                continue;
            };
            if let Some(idx) = st.todo_item_index {
                let items = parse_todo_markdown(&note.content);
                if note.note_type != "todo" || idx >= items.len() {
                    continue;
                }
            }
            tasks.push(self.open_floating_note(&note, st.todo_item_index, Some(&st), None));
        }
        tasks
    }

    fn sync_floating_from_db(&mut self, note_id: i64, exclude: Option<FloatingKey>) {
        let Ok(Some(fresh)) = self.db.get_note(note_id) else {
            return;
        };
        let todo_items = parse_todo_markdown(&fresh.content);
        for (&key, rt) in self.floating_notes.iter_mut() {
            if key.0 != note_id || Some(key) == exclude {
                continue;
            }
            rt.title = fresh.title.clone();
            rt.note_type = fresh.note_type.clone();
            rt.theme_color = fresh.theme_color.clone();
            rt.remind_at = fresh.remind_at;
            if let Some(idx) = rt.todo_item_index {
                if let Some((c, t)) = todo_items.get(idx) {
                    rt.single_todo_checked = *c;
                    if rt.single_todo_content.text() != *t {
                        rt.single_todo_content = text_editor::Content::with_text(t);
                    }
                }
            } else if fresh.note_type == "todo" {
                rt.todo_rows = todo_items.clone();
            } else if rt.text_content.text() != fresh.content {
                rt.text_content = text_editor::Content::with_text(&fresh.content);
            }
            rt.status_text = if rt.flashing {
                "提醒时间到".to_string()
            } else if let Some(ts) = fresh.remind_at {
                format!("提醒 {}", format_remind_short(ts))
            } else {
                "已自动保存".to_string()
            };
        }
    }

    fn persist_floating_note(&mut self, key: FloatingKey) {
        let Some(rt) = self.floating_notes.get_mut(&key) else {
            return;
        };
        let note_id = rt.note_id;
        let updated = if let Some(idx) = rt.todo_item_index {
            let Ok(Some(latest)) = self.db.get_note(note_id) else {
                return;
            };
            let mut items = parse_todo_markdown(&latest.content);
            if idx >= items.len() {
                return;
            }
            let edited = rt.single_todo_content.text().replace('\n', " ");
            let final_txt = if edited.trim().is_empty() {
                items[idx].1.clone()
            } else {
                edited.trim().to_string()
            };
            items[idx] = (rt.single_todo_checked, final_txt);
            self.db.update_note(
                note_id,
                NoteUpdate {
                    content: Some(serialize_todo_markdown(&items)),
                    theme_color: Some(rt.theme_color.clone()),
                    ..Default::default()
                },
            )
        } else {
            let content = if rt.note_type == "todo" {
                serialize_todo_markdown(&rt.todo_rows)
            } else {
                rt.text_content.text()
            };
            self.db.update_note(
                note_id,
                NoteUpdate {
                    title: Some(rt.title.trim().to_string()),
                    content: Some(content),
                    theme_color: Some(rt.theme_color.clone()),
                    ..Default::default()
                },
            )
        };

        if let Ok(Some(fresh)) = updated {
            rt.status_text = if rt.flashing {
                "提醒时间到".to_string()
            } else if let Some(ts) = fresh.remind_at {
                format!("提醒 {}", format_remind_short(ts))
            } else {
                "已自动保存".to_string()
            };
            if let Some(slot) = self.notes.iter_mut().find(|n| n.id == note_id) {
                *slot = fresh.clone();
            }
            if self.selected_note_id == Some(note_id) {
                self.load_note_into_editor(&fresh);
            }
            self.sync_floating_from_db(note_id, Some(key));
        }
    }

    // ------------------------------------------------------------------
    // Edge Auto-Hide Docking & Software Drag (Windows & X11; Main + Floating Notes)
    // ------------------------------------------------------------------
    fn cursor_inside_window_phys(&self, raw_id: u64, margin_px: i32) -> bool {
        if let (Some((cx, cy)), Some((rx, ry, rw, rh))) =
            (self.backend.cursor_position(), self.backend.window_rect(raw_id))
        {
            cx >= rx - margin_px
                && cx <= rx + rw + margin_px
                && cy >= ry - margin_px
                && cy <= ry + rh + margin_px
        } else {
            false
        }
    }

    fn start_window_drag(&mut self, id: window::Id) -> Task<Message> {
        if self.is_wayland() {
            return window::drag(id);
        }
        // If user clicks a collapsed edge strip, slide it out instead of dragging a 10px bar
        if Some(id) == self.main_window_id && self.main_dock.is_hidden {
            return self.perform_main_edge_show();
        }
        if let Some(WindowKind::FloatingNote {
            note_id,
            todo_item_index,
        }) = self.windows.get(&id).cloned()
            && self
                .floating_notes
                .get(&(note_id, todo_item_index))
                .is_some_and(|rt| rt.dock.is_hidden)
        {
            return self.perform_floating_edge_show((note_id, todo_item_index));
        }

        if let (Some(&raw_id), Some((cx, cy))) =
            (self.window_raw_ids.get(&id), self.backend.cursor_position())
            && let Some((wx, wy, _ww, _wh)) = self.backend.window_rect(raw_id)
        {
            // Cancel any pending retract timer while user actively drags
            if Some(id) == self.main_window_id {
                self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
                self.main_dock.hide_pending = false;
            } else if let Some(WindowKind::FloatingNote {
                note_id,
                todo_item_index,
            }) = self.windows.get(&id).cloned()
                && let Some(rt) = self.floating_notes.get_mut(&(note_id, todo_item_index))
            {
                rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
                rt.dock.hide_pending = false;
            }
            self.active_drag = Some(ActiveDrag {
                window_id: id,
                raw_id,
                offset_x: cx - wx,
                offset_y: cy - wy,
            });
            return Task::none();
        }
        window::drag(id)
    }

    fn finish_window_drag(&mut self, id: window::Id, raw_id: u64) -> Task<Message> {
        let Some((rx, ry, rw, rh)) = self.backend.window_rect(raw_id) else {
            return Task::none();
        };
        let scale = self.window_scales.get(&id).copied().unwrap_or(1.0).max(0.5);
        let (wl, wt, ww, wh) = self.backend.work_area_for_point(rx + rw / 2, ry + rh / 2);
        let snap_px = (SNAP_THRESHOLD * scale).round() as i32;

        let (edge, sx, sy) = if self.edge_dock_enabled && !self.is_wayland() {
            if rx <= wl + snap_px {
                (
                    Some(DockedEdge::Left),
                    wl,
                    ry.clamp(wt, (wt + wh - rh).max(wt)),
                )
            } else if rx + rw >= wl + ww - snap_px {
                (
                    Some(DockedEdge::Right),
                    wl + ww - rw,
                    ry.clamp(wt, (wt + wh - rh).max(wt)),
                )
            } else if ry <= wt + snap_px {
                (
                    Some(DockedEdge::Top),
                    rx.clamp(wl, (wl + ww - rw).max(wl)),
                    wt,
                )
            } else {
                (None, rx, ry)
            }
        } else {
            (None, rx, ry)
        };

        if sx != rx || sy != ry {
            self.backend.set_window_pos_physical(raw_id, sx, sy);
        }
        let logical_pos = Point::new(sx as f32 / scale, sy as f32 / scale);

        if Some(id) == self.main_window_id {
            self.main_pos = logical_pos;
            self.main_dock.docked_edge = edge;
            self.main_dock.is_hidden = false;
            self.main_dock.visible_pos = edge.map(|_| logical_pos);
            self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
            self.main_dock.hide_pending = false;
            if edge.is_none() {
                self.backend.set_window_always_on_top(raw_id, self.always_on_top);
            }
            self.save_main_geometry();
            return Task::none();
        }

        if let Some(WindowKind::FloatingNote {
            note_id,
            todo_item_index,
        }) = self.windows.get(&id).cloned()
            && let Some(rt) = self.floating_notes.get_mut(&(note_id, todo_item_index))
        {
            rt.pos = logical_pos;
            rt.dock.docked_edge = edge;
            rt.dock.is_hidden = false;
            rt.dock.visible_pos = edge.map(|_| logical_pos);
            rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
            rt.dock.hide_pending = false;
            let aot = rt.always_on_top;
            if edge.is_none() {
                self.backend.set_window_always_on_top(raw_id, aot);
            }
            self.save_floating_session();
        }
        Task::none()
    }

    fn compute_strip_geometry(
        &self,
        id: window::Id,
        edge: DockedEdge,
        full_pos: Point,
        full_size: Size,
    ) -> (Point, Size) {
        let scale = self.window_scales.get(&id).copied().unwrap_or(1.0).max(0.5);
        let (rx, ry, rw, rh) = self
            .window_raw_ids
            .get(&id)
            .and_then(|&rid| self.backend.window_rect(rid))
            .unwrap_or((
                (full_pos.x * scale).round() as i32,
                (full_pos.y * scale).round() as i32,
                (full_size.width * scale).round() as i32,
                (full_size.height * scale).round() as i32,
            ));
        let (wl, wt, ww, _wh) = self.backend.work_area_for_point(rx + rw / 2, ry + rh / 2);
        let avail_left = wl as f32 / scale;
        let avail_top = wt as f32 / scale;
        let avail_right = (wl + ww) as f32 / scale;
        let cur_x = rx as f32 / scale;
        let cur_y = ry as f32 / scale;

        match edge {
            DockedEdge::Left => (
                Point::new(avail_left, cur_y),
                Size::new(EDGE_STRIP_PX, full_size.height),
            ),
            DockedEdge::Right => (
                Point::new(avail_right - EDGE_STRIP_PX, cur_y),
                Size::new(EDGE_STRIP_PX, full_size.height),
            ),
            DockedEdge::Top => (
                Point::new(cur_x, avail_top),
                Size::new(full_size.width, EDGE_STRIP_PX),
            ),
        }
    }

    fn schedule_main_edge_hide(&mut self) -> Task<Message> {
        if !self.edge_dock_enabled
            || self.is_wayland()
            || self.main_dock.docked_edge.is_none()
            || self.main_dock.is_hidden
            || self.main_dock.is_focused
        {
            return Task::none();
        }
        self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
        self.main_dock.hide_pending = true;
        let seq = self.main_dock.hide_seq;
        let delay = self.edge_hide_delay_ms.max(150) as u64;
        Task::perform(tokio::time::sleep(Duration::from_millis(delay)), move |_| {
            Message::EdgeHideTimeout(seq)
        })
    }

    fn perform_main_edge_hide(&mut self, force_ignore_cursor: bool) -> Task<Message> {
        self.main_dock.hide_pending = false;
        if !self.edge_dock_enabled || self.is_wayland() || self.main_dock.is_hidden {
            return Task::none();
        }
        let (Some(id), Some(edge)) = (self.main_window_id, self.main_dock.docked_edge) else {
            return Task::none();
        };
        if self.active_drag.is_some_and(|d| d.window_id == id) {
            return Task::none();
        }
        if !force_ignore_cursor {
            if self.main_dock.is_focused {
                return Task::none();
            }
            if let Some(&raw_id) = self.window_raw_ids.get(&id)
                && self.cursor_inside_window_phys(raw_id, 2)
            {
                return Task::none();
            }
        }
        // Snapshot exact logical visible position before collapsing
        let scale = self.window_scales.get(&id).copied().unwrap_or(1.0).max(0.5);
        if let Some(&raw_id) = self.window_raw_ids.get(&id)
            && let Some((rx, ry, _, _)) = self.backend.window_rect(raw_id)
        {
            self.main_pos = Point::new(rx as f32 / scale, ry as f32 / scale);
        }
        self.main_dock.visible_pos = Some(self.main_pos);
        let (strip_pos, strip_size) =
            self.compute_strip_geometry(id, edge, self.main_pos, self.main_size);

        self.main_dock.is_hidden = true;
        if let Some(&raw_id) = self.window_raw_ids.get(&id) {
            self.backend.set_window_always_on_top(raw_id, true);
        }
        self.sync_window_shape(id);
        window::set_min_size(id, Some(Size::new(6.0, 6.0)))
            .chain(window::resize(id, strip_size))
            .chain(window::move_to(id, strip_pos))
    }

    fn perform_main_edge_show(&mut self) -> Task<Message> {
        self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
        self.main_dock.hide_pending = false;
        if !self.main_dock.is_hidden {
            return Task::none();
        }
        self.main_dock.is_hidden = false;
        let Some(id) = self.main_window_id else {
            return Task::none();
        };
        let target = self.main_dock.visible_pos.unwrap_or(self.main_pos);
        self.main_pos = target;
        let full_size = self.main_size;
        self.sync_window_shape(id);
        window::set_min_size(id, Some(Size::new(330.0, 440.0)))
            .chain(window::resize(id, full_size))
            .chain(window::move_to(id, target))
    }

    fn schedule_floating_edge_hide(&mut self, key: FloatingKey) -> Task<Message> {
        if !self.edge_dock_enabled || self.is_wayland() {
            return Task::none();
        }
        let Some(rt) = self.floating_notes.get_mut(&key) else {
            return Task::none();
        };
        if rt.dock.docked_edge.is_none() || rt.dock.is_hidden || rt.dock.is_focused {
            return Task::none();
        }
        rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
        rt.dock.hide_pending = true;
        let seq = rt.dock.hide_seq;
        let delay = self.edge_hide_delay_ms.max(150) as u64;
        Task::perform(tokio::time::sleep(Duration::from_millis(delay)), move |_| {
            Message::FloatingEdgeHideTimeout(key, seq)
        })
    }

    fn perform_floating_edge_hide(&mut self, key: FloatingKey) -> Task<Message> {
        let is_wl = self.is_wayland();
        let dock_en = self.edge_dock_enabled;
        let (wid, edge, full_pos, full_size) = {
            let Some(rt) = self.floating_notes.get_mut(&key) else {
                return Task::none();
            };
            rt.dock.hide_pending = false;
            if !dock_en || is_wl || rt.dock.is_hidden || rt.dock.is_focused {
                return Task::none();
            }
            let Some(edge) = rt.dock.docked_edge else {
                return Task::none();
            };
            (rt.window_id, edge, rt.pos, rt.size)
        };
        if self.active_drag.is_some_and(|d| d.window_id == wid) {
            return Task::none();
        }
        if let Some(&raw_id) = self.window_raw_ids.get(&wid)
            && self.cursor_inside_window_phys(raw_id, 2)
        {
            return Task::none();
        }

        let scale = self.window_scales.get(&wid).copied().unwrap_or(1.0).max(0.5);
        let cur_pos = self
            .window_raw_ids
            .get(&wid)
            .and_then(|&rid| self.backend.window_rect(rid))
            .map(|(rx, ry, _, _)| Point::new(rx as f32 / scale, ry as f32 / scale))
            .unwrap_or(full_pos);

        let (strip_pos, strip_size) = self.compute_strip_geometry(wid, edge, cur_pos, full_size);
        if let Some(rt) = self.floating_notes.get_mut(&key) {
            rt.pos = cur_pos;
            rt.dock.visible_pos = Some(cur_pos);
            rt.dock.is_hidden = true;
            rt.menu_open = false;
        }
        if let Some(&raw_id) = self.window_raw_ids.get(&wid) {
            // Keep the slim edge tab visible on top without losing WS_EX_TOOLWINDOW
            self.backend.set_window_always_on_top(raw_id, true);
        }
        self.sync_window_shape(wid);
        window::set_min_size(wid, Some(Size::new(6.0, 6.0)))
            .chain(window::resize(wid, strip_size))
            .chain(window::move_to(wid, strip_pos))
    }

    fn perform_floating_edge_show(&mut self, key: FloatingKey) -> Task<Message> {
        let (wid, target, full_size, min_size) = {
            let Some(rt) = self.floating_notes.get_mut(&key) else {
                return Task::none();
            };
            rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
            rt.dock.hide_pending = false;
            if !rt.dock.is_hidden {
                return Task::none();
            }
            rt.dock.is_hidden = false;
            let target = rt.dock.visible_pos.unwrap_or(rt.pos);
            rt.pos = target;
            let min_sz = if rt.todo_item_index.is_some() {
                Size::new(210.0, 120.0)
            } else {
                Size::new(220.0, 200.0)
            };
            (rt.window_id, target, rt.size, min_sz)
        };
        self.sync_window_shape(wid);
        window::set_min_size(wid, Some(min_size))
            .chain(window::resize(wid, full_size))
            .chain(window::move_to(wid, target))
    }

    fn save_main_geometry(&self) {
        if !self.caps.supports_edge_docking {
            return;
        }
        let pos = if self.main_dock.is_hidden {
            self.main_dock.visible_pos.unwrap_or(self.main_pos)
        } else {
            self.main_pos
        };
        if !is_sane_window_pos(pos) {
            return;
        }
        let payload = serde_json::json!({
            "x": pos.x.round() as i32,
            "y": pos.y.round() as i32,
            "w": self.main_size.width.round() as i32,
            "h": self.main_size.height.round() as i32,
        });
        let _ = self.db.set_setting("window_geometry", &payload.to_string());
    }

    // ------------------------------------------------------------------
    // Reminders
    // ------------------------------------------------------------------
    fn check_due_reminders(&mut self) -> Task<Message> {
        let Ok(due) = self.db.list_due_reminders(None) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for note in due {
            let Some(ts) = note.remind_at else { continue };
            if self.notified_reminders.get(&note.id) == Some(&ts) {
                continue;
            }
            self.notified_reminders.insert(note.id, ts);

            let title = if note.title.trim().is_empty() {
                "未命名便签"
            } else {
                note.title.trim()
            };
            self.backend
                .send_notification(&format!("便签提醒：{title}"), &summarize_note_for_alert(&note));
            if self.reminder_sound {
                self.backend.play_alert_sound();
            }

            // Flash any open floating windows for this note
            for rt in self.floating_notes.values_mut() {
                if rt.note_id == note.id {
                    rt.flashing = true;
                    rt.flash_phase = true;
                    rt.status_text = "提醒时间到".to_string();
                }
            }

            // Close old alert dialog for same note if open
            if let Some(old_id) = self.active_alerts.remove(&note.id) {
                self.windows.remove(&old_id);
                tasks.push(window::close(old_id));
            }

            // Open non-blocking top-most reminder alert popup (bottom-right cascaded on Win/X11)
            let cascade = self.active_alerts.len() as i32;
            let alert_size = Size::new(360.0, 225.0);
            let pos = if self.is_wayland() {
                window::Position::Default
            } else {
                let (wl, wt, ww, wh) = self.backend.work_area();
                let off = (cascade % 5) * 24;
                let x = (wl + ww - 360 - 20 - off).max(wl + 12) as f32;
                let y = (wt + wh - 225 - 20 - off).max(wt + 12) as f32;
                window::Position::Specific(Point::new(x, y))
            };
            let level = if self.is_wayland() {
                window::Level::Normal
            } else {
                window::Level::AlwaysOnTop
            };
            let settings = window::Settings {
                size: alert_size,
                position: pos,
                decorations: true,
                level,
                icon: self.app_window_icon(),
                exit_on_close_request: false,
                ..window::Settings::default()
            };
            let kind = WindowKind::ReminderAlert { note_id: note.id };
            let (id, open_task) = window::open(settings);
            self.windows.insert(id, kind.clone());
            self.active_alerts.insert(note.id, id);
            tasks.push(open_task.map(move |wid| Message::ChildWindowOpened(wid, kind.clone())));
        }
        Task::batch(tasks)
    }

    fn post_copy_action(&mut self) -> Task<Message> {
        if !self.auto_paste || !self.caps.supports_auto_paste {
            return Task::none();
        }
        let mut tasks = Vec::new();
        let mut hid_or_retracted = false;
        // Option 1 decoupled policy:
        // 1) If edge-docked: cleanly retract to slim edge strip (never banish to tray!)
        // 2) Else if `auto_hide_on_paste` is ON and NOT pinned always-on-top: hide main window to tray
        // 3) Else: keep main window right where it is and hand focus back to previous external app!
        if self.edge_dock_enabled
            && self.main_dock.docked_edge.is_some()
            && !self.main_dock.is_hidden
        {
            self.main_dock.is_focused = false;
            hid_or_retracted = true;
            tasks.push(self.perform_main_edge_hide(true));
        } else if self.auto_hide_on_paste && !self.always_on_top {
            if let Some(id) = self.main_window_id.take() {
                self.save_main_geometry();
                self.main_dock.is_hidden = false;
                self.main_dock.is_focused = false;
                self.windows.remove(&id);
                if let Some(raw_id) = self.window_raw_ids.remove(&id) {
                    self.backend.unregister_own_window(raw_id);
                }
                self.window_scales.remove(&id);
                hid_or_retracted = true;
                tasks.push(window::close(id));
            }
        }
        let backend = self.backend.clone();
        std::thread::spawn(move || {
            if hid_or_retracted {
                std::thread::sleep(Duration::from_millis(45));
            }
            let _ = backend.simulate_paste();
        });
        Task::batch(tasks)
    }

    fn toggle_main_visibility(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window_id {
            if self.main_dock.is_hidden {
                return Task::batch([self.perform_main_edge_show(), window::gain_focus(id)]);
            }
            self.save_main_geometry();
            self.main_dock.is_hidden = false;
            self.main_dock.is_focused = false;
            self.main_window_id = None;
            self.windows.remove(&id);
            if let Some(raw_id) = self.window_raw_ids.remove(&id) {
                self.backend.unregister_own_window(raw_id);
            }
            self.window_scales.remove(&id);
            window::close(id)
        } else {
            self.backend.remember_previous_foreground();
            self.open_main_window()
        }
    }

    fn quit_application(&mut self) -> Task<Message> {
        self.persist_current_note();
        let keys: Vec<FloatingKey> = self.floating_notes.keys().copied().collect();
        for k in keys {
            self.persist_floating_note(k);
        }
        self.save_floating_session();
        self.preserving_session = true;
        self.save_main_geometry();
        self.backend.cleanup();
        self.db.close();
        iced::exit()
    }

    // ------------------------------------------------------------------
    // iced::daemon callbacks
    // ------------------------------------------------------------------
    fn title(&self, window_id: window::Id) -> String {
        match self.windows.get(&window_id) {
            Some(WindowKind::Main) => APP_DISPLAY_NAME.to_string(),
            Some(WindowKind::FloatingNote {
                note_id,
                todo_item_index,
            }) => self
                .floating_notes
                .get(&(*note_id, *todo_item_index))
                .map(|rt| {
                    if rt.title.trim().is_empty() {
                        "桌面便签".to_string()
                    } else {
                        rt.title.clone()
                    }
                })
                .unwrap_or_else(|| "桌面便签".to_string()),
            Some(WindowKind::Settings) => format!("{APP_DISPLAY_NAME} — 偏好设置 (v{APP_VERSION})"),
            Some(WindowKind::About) => format!("关于 {APP_DISPLAY_NAME}"),
            Some(WindowKind::ReminderPicker { .. }) => "设置定时提醒".to_string(),
            Some(WindowKind::ReminderAlert { .. }) => "便签提醒".to_string(),
            Some(WindowKind::SnippetEditor { snippet_id }) => {
                if snippet_id.is_some() {
                    "编辑常用短语".to_string()
                } else {
                    "新增常用短语".to_string()
                }
            }
            Some(WindowKind::ImagePreview { title, .. }) => format!("图片预览 - {title}"),
            Some(WindowKind::TextPreview { .. }) => "剪贴板全文预览与编辑".to_string(),
            Some(WindowKind::Confirm(ConfirmKind::QuitApp)) => "确认退出".to_string(),
            Some(WindowKind::Confirm(_)) => "操作确认".to_string(),
            None => APP_DISPLAY_NAME.to_string(),
        }
    }

    fn theme(&self, _window_id: window::Id) -> Theme {
        self.theme_key.iced_theme()
    }

    fn style(&self, _theme: &Theme) -> iced::theme::Style {
        let p = self.theme_key.palette();
        iced::theme::Style {
            background_color: if self.supports_transparent_surface() {
                iced::Color::TRANSPARENT
            } else {
                p.bg
            },
            text_color: p.fg,
        }
    }

    /// Low-power subscriptions (ZERO 60fps loop! Event-driven + low-frequency timers only when active).
    fn subscription(&self) -> Subscription<Message> {
        let mut subs: Vec<Subscription<Message>> = vec![
            window::events().map(|(id, ev)| Message::WindowEvent(id, ev)),
            // Event-driven keyboard shortcuts (Esc hide/close, Ctrl+F focus search, Ctrl+1..4 tabs, ↑↓/Enter paste)
            iced::event::listen_with(|ev, status, wid| {
                if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key,
                    modifiers,
                    ..
                }) = ev
                {
                    let is_captured = status == iced::event::Status::Captured;
                    Some(Message::KeyboardShortcut(wid, key, modifiers, is_captured))
                } else {
                    None
                }
            }),
            // Platform + IPC async stream (0% CPU when idle)
            Subscription::run(platform_and_ipc_stream),
            // Offline reminder check every 5 seconds
            time::every(Duration::from_secs(5)).map(|_| Message::ReminderPollTick),
        ];

        // Only subscribe 550ms flash toggle timer while at least one floating note is flashing
        if self.floating_notes.values().any(|rt| rt.flashing) {
            subs.push(time::every(Duration::from_millis(550)).map(|_| Message::FlashToggleTick));
        }

        // Only subscribe 16ms software drag tracking while the user is actively holding mouse to drag
        if self.active_drag.is_some() {
            subs.push(time::every(Duration::from_millis(16)).map(|_| Message::DragTick));
        }

        // Only subscribe 250ms physical cursor edge check while Main OR any Floating Note is edge-docked
        let any_docked = (self.main_window_id.is_some() && self.main_dock.docked_edge.is_some())
            || self
                .floating_notes
                .values()
                .any(|rt| rt.dock.docked_edge.is_some());
        if !self.is_wayland() && self.edge_dock_enabled && any_docked {
            subs.push(time::every(Duration::from_millis(250)).map(|_| Message::EdgePollTick));
        }

        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::PlatformEvent(ev) => match ev {
                PlatformEvent::ClipboardCaptured(payload) => {
                    if self
                        .clipboard_manager
                        .ingest_payload(payload, false, None)
                        .is_some()
                    {
                        self.refresh_clipboard();
                    }
                    Task::none()
                }
                PlatformEvent::ClipboardStatusChanged {
                    is_bg_active,
                    message,
                } => {
                    self.is_bg_active = is_bg_active;
                    self.status_note = message;
                    Task::none()
                }
                PlatformEvent::HotkeyTriggered(_) => self.toggle_main_visibility(),
                PlatformEvent::TrayAction(action) => match action {
                    TrayAction::ToggleWindow => self.toggle_main_visibility(),
                    TrayAction::TogglePause => self.update(Message::TogglePause),
                    TrayAction::SyncClipboard => self.update(Message::ClipboardSyncNow),
                    TrayAction::OpenSettings => self.update(Message::OpenSettings),
                    TrayAction::OpenAbout => self.update(Message::OpenAbout),
                    TrayAction::Quit => self.update(Message::RequestQuit),
                },
            },

            Message::IpcCommand(cmd) => match cmd {
                IpcCommand::Toggle => self.toggle_main_visibility(),
                IpcCommand::Show => {
                    self.backend.remember_previous_foreground();
                    self.open_main_window()
                }
                IpcCommand::Quit => self.quit_application(),
            },

            Message::MainWindowOpened(id) => {
                self.main_window_id = Some(id);
                self.sync_window_shape(id);
                Task::none()
            }

            Message::ChildWindowOpened(id, kind) => {
                self.sync_window_shape(id);
                if matches!(kind, WindowKind::FloatingNote { .. })
                    && !self.is_wayland()
                    && !self.pending_x11_show.contains(&id)
                {
                    if let (Some(always_on_top), Some(&raw_id)) = (
                        self.floating_always_on_top(id),
                        self.window_raw_ids.get(&id),
                    ) {
                        self.backend.set_window_skip_taskbar(raw_id, always_on_top);
                    }
                    // Idempotent post-map safety check for Windows / X11 panels
                    return Task::perform(
                        tokio::time::sleep(Duration::from_millis(160)),
                        move |_| Message::FloatingReapplyTaskbarSkip(id),
                    );
                }
                Task::none()
            }

            Message::FloatingReapplyTaskbarSkip(id) => {
                if let (Some(always_on_top), Some(&raw_id)) = (
                    self.floating_always_on_top(id),
                    self.window_raw_ids.get(&id),
                ) {
                    self.backend.set_window_skip_taskbar(raw_id, always_on_top);
                }
                Task::none()
            }

            Message::WindowRawId(id, raw_id) => {
                self.window_raw_ids.insert(id, raw_id);
                self.backend.register_own_window(raw_id);
                if matches!(
                    self.windows.get(&id),
                    Some(WindowKind::Main | WindowKind::FloatingNote { .. })
                ) {
                    // Disable OS maximize / Windows Aero Snap (half-screen / full-screen) on dockable windows
                    self.backend.disable_window_maximize(raw_id);
                }
                self.sync_window_shape(id);
                if let Some(always_on_top) = self.floating_always_on_top(id) {
                    self.backend.set_window_skip_taskbar(raw_id, always_on_top);
                    if self.pending_x11_show.remove(&id) {
                        // X11 properties are now committed via synchronous round-trip; map the window now!
                        return Task::batch([
                            window::set_mode(id, window::Mode::Windowed),
                            Task::perform(
                                tokio::time::sleep(Duration::from_millis(160)),
                                move |_| Message::FloatingReapplyTaskbarSkip(id),
                            ),
                        ]);
                    }
                }
                Task::none()
            }

            Message::WindowScaleFactor(id, scale) => {
                let s = scale.max(0.5);
                self.window_scales.insert(id, s);
                self.sync_window_shape(id);
                // Guard against off-screen restored coordinates on high-DPI monitors or unplugged displays
                if Some(id) == self.main_window_id && !self.main_dock.is_hidden && !self.is_wayland()
                {
                    let (wl, wt, ww, wh) = self.backend.work_area();
                    let min_x = wl as f32 / s;
                    let min_y = wt as f32 / s;
                    let max_x = ((wl + ww) as f32 / s - 80.0).max(min_x);
                    let max_y = ((wt + wh) as f32 / s - 80.0).max(min_y);
                    if !is_sane_window_pos(self.main_pos)
                        || self.main_pos.x < min_x - self.main_size.width + 80.0
                        || self.main_pos.x > max_x
                        || self.main_pos.y < min_y
                        || self.main_pos.y > max_y
                    {
                        let safe = Point::new(
                            ((wl + ww) as f32 / s - self.main_size.width - 24.0).max(min_x + 16.0),
                            (min_y + 80.0).min(max_y),
                        );
                        self.main_pos = safe;
                        self.has_saved_main_pos = true;
                        self.save_main_geometry();
                        return window::move_to(id, safe);
                    }
                }
                Task::none()
            }

            Message::WindowEvent(id, ev) => match ev {
                window::Event::CloseRequested => self.handle_window_close_request(id),
                window::Event::Moved(pt) => {
                    // Ignore Windows minimized off-screen coordinates (-32000 physical / -21333 logical)
                    if !is_sane_window_pos(pt) {
                        return Task::none();
                    }
                    let is_dragging_this = self.active_drag.is_some_and(|d| d.window_id == id);
                    if Some(id) == self.main_window_id && !self.main_dock.is_hidden && !is_dragging_this {
                        self.main_pos = pt;
                        self.has_saved_main_pos = true;
                        self.save_main_geometry();
                    } else if !is_dragging_this
                        && let Some(WindowKind::FloatingNote {
                            note_id,
                            todo_item_index,
                        }) = self.windows.get(&id).copied_or_cloned()
                        && let Some(rt) = self.floating_notes.get_mut(&(note_id, todo_item_index))
                        && !rt.dock.is_hidden
                    {
                        rt.pos = pt;
                        self.save_floating_session();
                    }
                    Task::none()
                }
                window::Event::Resized(sz) => {
                    if Some(id) == self.main_window_id {
                        if !self.main_dock.is_hidden && sz.width >= 180.0 && sz.height >= 180.0 {
                            self.main_size = sz;
                            self.save_main_geometry();
                        }
                        self.sync_window_shape(id);
                    } else if let Some(WindowKind::FloatingNote {
                        note_id,
                        todo_item_index,
                    }) = self.windows.get(&id).cloned()
                        && let Some(rt) = self.floating_notes.get_mut(&(note_id, todo_item_index))
                    {
                        if !rt.dock.is_hidden && sz.width >= 100.0 && sz.height >= 60.0 {
                            rt.size = sz;
                            self.save_floating_session();
                        }
                        self.sync_window_shape(id);
                    }
                    if !self.is_wayland() && self.window_corner_radius(id).is_some() {
                        window::scale_factor(id).map(move |s| Message::WindowScaleFactor(id, s))
                    } else {
                        Task::none()
                    }
                }
                window::Event::Rescaled(scale) => {
                    self.window_scales.insert(id, scale);
                    self.sync_window_shape(id);
                    Task::none()
                }
                window::Event::Focused => {
                    if Some(id) == self.main_window_id {
                        self.main_dock.is_focused = true;
                        self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
                        self.main_dock.hide_pending = false;
                        // Under Wayland degraded mode, sync immediately whenever main window receives focus
                        if !self.is_paused && !self.is_bg_active {
                            if let Some(p) = self.backend.sync_clipboard_now() {
                                if self.clipboard_manager.ingest_payload(p, false, None).is_some() {
                                    self.refresh_clipboard();
                                }
                            }
                        }
                        if self.main_dock.is_hidden {
                            return self.perform_main_edge_show();
                        }
                    } else if let Some(WindowKind::FloatingNote {
                        note_id,
                        todo_item_index,
                    }) = self.windows.get(&id).cloned()
                    {
                        let key = (note_id, todo_item_index);
                        let was_hidden = if let Some(rt) = self.floating_notes.get_mut(&key) {
                            rt.dock.is_focused = true;
                            rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
                            rt.dock.hide_pending = false;
                            rt.dock.is_hidden
                        } else {
                            false
                        };
                        if was_hidden {
                            return self.perform_floating_edge_show(key);
                        }
                    }
                    Task::none()
                }
                window::Event::Unfocused => {
                    // Record newly focused external window on X11/Win so auto-paste always knows target
                    self.backend.remember_previous_foreground();
                    if Some(id) == self.main_window_id {
                        self.main_dock.is_focused = false;
                        if self.active_drag.is_none_or(|d| d.window_id != id) {
                            return self.schedule_main_edge_hide();
                        }
                    } else if let Some(WindowKind::FloatingNote {
                        note_id,
                        todo_item_index,
                    }) = self.windows.get(&id).cloned()
                    {
                        let key = (note_id, todo_item_index);
                        if let Some(rt) = self.floating_notes.get_mut(&key) {
                            rt.dock.is_focused = false;
                            rt.menu_open = false;
                        }
                        if self.active_drag.is_none_or(|d| d.window_id != id) {
                            return self.schedule_floating_edge_hide(key);
                        }
                    }
                    Task::none()
                }
                window::Event::Closed => {
                    if self.active_drag.is_some_and(|d| d.window_id == id) {
                        self.active_drag = None;
                    }
                    if let Some(raw_id) = self.window_raw_ids.remove(&id) {
                        self.backend.unregister_own_window(raw_id);
                    }
                    self.window_scales.remove(&id);
                    self.pending_x11_show.remove(&id);
                    if Some(id) == self.main_window_id {
                        self.main_window_id = None;
                        self.main_dock.is_hidden = false;
                        self.main_dock.is_focused = false;
                    }
                    if let Some(kind) = self.windows.remove(&id) {
                        match kind {
                            WindowKind::FloatingNote {
                                note_id,
                                todo_item_index,
                            } => {
                                self.floating_notes.remove(&(note_id, todo_item_index));
                                self.save_floating_session();
                            }
                            WindowKind::ReminderAlert { note_id } => {
                                self.active_alerts.remove(&note_id);
                            }
                            WindowKind::ReminderPicker { .. } => {
                                self.reminder_picker = None;
                            }
                            WindowKind::SnippetEditor { .. } => {
                                self.snippet_editor = None;
                            }
                            WindowKind::TextPreview { .. } => {
                                self.text_preview = None;
                            }
                            _ => {}
                        }
                    }
                    Task::none()
                }
                _ => Task::none(),
            },

            Message::KeyboardShortcut(wid, key, modifiers, is_captured) => {
                use iced::keyboard::Key;
                use iced::keyboard::key::Named;

                // Escape closes secondary dialogs, clears active search, or hides main window to tray
                if key == Key::Named(Named::Escape) {
                    if Some(wid) == self.main_window_id {
                        if self.active_tab == ActiveTab::Clipboard && !self.clip_search.is_empty() {
                            return self.update(Message::ClipboardSearchClear);
                        }
                        if self.active_tab == ActiveTab::Notes && !self.note_search.is_empty() {
                            return self.update(Message::NoteSearchClear);
                        }
                        if self.active_tab == ActiveTab::Snippets && !self.snippet_search.is_empty() {
                            return self.update(Message::SnippetSearchClear);
                        }
                        return self.update(Message::HideMainToTray);
                    }
                    if let Some(WindowKind::FloatingNote {
                        note_id,
                        todo_item_index,
                    }) = self.windows.get(&wid).cloned()
                    {
                        if let Some(rt) = self.floating_notes.get_mut(&(note_id, todo_item_index)) {
                            rt.menu_open = false;
                        }
                        return Task::none();
                    }
                    return self.handle_window_close_request(wid);
                }

                // Shortcuts below apply only to the main window
                if Some(wid) != self.main_window_id {
                    return Task::none();
                }

                // Ctrl+F focuses the active tab's search input
                if modifiers.command()
                    && matches!(key.as_ref(), Key::Character(c) if c.eq_ignore_ascii_case("f"))
                {
                    let target_id = match self.active_tab {
                        ActiveTab::Clipboard => Some("clip_search"),
                        ActiveTab::Notes => Some("note_search"),
                        ActiveTab::Snippets => Some("snippet_search"),
                        ActiveTab::Toolbox => None,
                    };
                    if let Some(id_str) = target_id {
                        return iced::widget::operation::focus(iced::widget::Id::new(id_str));
                    }
                    return Task::none();
                }

                // Ctrl+1..4 switches main tabs
                if modifiers.command() && !modifiers.alt() && !modifiers.shift() {
                    if let Key::Character(c) = key.as_ref() {
                        match c {
                            "1" => {
                                self.active_tab = ActiveTab::Clipboard;
                                return Task::none();
                            }
                            "2" => {
                                self.active_tab = ActiveTab::Notes;
                                return Task::none();
                            }
                            "3" => {
                                self.active_tab = ActiveTab::Snippets;
                                return Task::none();
                            }
                            "4" => {
                                self.active_tab = ActiveTab::Toolbox;
                                return Task::none();
                            }
                            _ => {}
                        }
                    }
                }

                // Alt+1..9 quick-copies top 1..9 clipboard item
                if modifiers.alt() && !modifiers.command() && self.active_tab == ActiveTab::Clipboard
                {
                    if let Key::Character(c) = key.as_ref()
                        && let Ok(digit) = c.parse::<usize>()
                        && (1..=9).contains(&digit)
                        && let Some(item) = self.clip_items.get(digit - 1)
                    {
                        let id = item.id;
                        return self.update(Message::ClipboardCopyItem(id));
                    }
                }

                // ArrowUp / ArrowDown / Enter navigate & paste clipboard cards (when not typing in a text editor)
                if self.active_tab == ActiveTab::Clipboard && !modifiers.command() && !modifiers.alt() {
                    let vis_len = self.clip_items.len().min(self.clip_visible_limit);
                    if vis_len > 0 {
                        match key {
                            Key::Named(Named::ArrowDown) => {
                                let next = match self.clip_selected_idx {
                                    None => 0,
                                    Some(i) => (i + 1).min(vis_len - 1),
                                };
                                self.clip_selected_idx = Some(next);
                                return Task::none();
                            }
                            Key::Named(Named::ArrowUp) => {
                                let prev = match self.clip_selected_idx {
                                    None => 0,
                                    Some(i) => i.saturating_sub(1),
                                };
                                self.clip_selected_idx = Some(prev);
                                return Task::none();
                            }
                            Key::Named(Named::Enter) if !is_captured => {
                                let idx = self.clip_selected_idx.unwrap_or(0);
                                if let Some(item) = self.clip_items.get(idx) {
                                    let id = item.id;
                                    return self.update(Message::ClipboardCopyItem(id));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Task::none()
            }

            Message::CloseWindow(id) => self.handle_window_close_request(id),

            Message::ReminderPollTick => self.check_due_reminders(),

            Message::FlashToggleTick => {
                for rt in self.floating_notes.values_mut() {
                    if rt.flashing {
                        rt.flash_phase = !rt.flash_phase;
                    }
                }
                Task::none()
            }

            Message::DragTick => {
                if let Some(drag) = self.active_drag {
                    if !self.backend.is_left_mouse_down() {
                        self.active_drag = None;
                        return self.finish_window_drag(drag.window_id, drag.raw_id);
                    }
                    if let Some((cx, cy)) = self.backend.cursor_position() {
                        self.backend.set_window_pos_physical(
                            drag.raw_id,
                            cx - drag.offset_x,
                            cy - drag.offset_y,
                        );
                    }
                }
                Task::none()
            }

            Message::EdgePollTick => {
                let mut tasks: Vec<Task<Message>> = Vec::new();
                // 1. Main window docked check (exact physical coordinates!)
                if let Some(mid) = self.main_window_id
                    && self.main_dock.docked_edge.is_some()
                    && let Some(&raw_id) = self.window_raw_ids.get(&mid)
                {
                    if self.main_dock.is_hidden {
                        if self.cursor_inside_window_phys(raw_id, 4) {
                            tasks.push(self.perform_main_edge_show());
                        }
                    } else if !self.main_dock.is_focused
                        && !self.main_dock.hide_pending
                        && self.active_drag.is_none_or(|d| d.window_id != mid)
                        && !self.cursor_inside_window_phys(raw_id, 2)
                    {
                        tasks.push(self.schedule_main_edge_hide());
                    }
                }

                // 2. Floating sticky notes docked check (exact physical coordinates!)
                let float_checks: Vec<(FloatingKey, window::Id, bool, bool, bool)> = self
                    .floating_notes
                    .iter()
                    .filter(|(_, rt)| rt.dock.docked_edge.is_some())
                    .map(|(&k, rt)| {
                        (
                            k,
                            rt.window_id,
                            rt.dock.is_hidden,
                            rt.dock.is_focused,
                            rt.dock.hide_pending,
                        )
                    })
                    .collect();
                for (key, wid, is_hidden, is_focused, hide_pending) in float_checks {
                    if let Some(&raw_id) = self.window_raw_ids.get(&wid) {
                        if is_hidden {
                            if self.cursor_inside_window_phys(raw_id, 4) {
                                tasks.push(self.perform_floating_edge_show(key));
                            }
                        } else if !is_focused
                            && !hide_pending
                            && self.active_drag.is_none_or(|d| d.window_id != wid)
                            && !self.cursor_inside_window_phys(raw_id, 2)
                        {
                            tasks.push(self.schedule_floating_edge_hide(key));
                        }
                    }
                }

                Task::batch(tasks)
            }

            Message::ToastExpired(seq) => {
                if self.toast_seq == seq {
                    self.toast_text = None;
                }
                Task::none()
            }

            Message::AboutCopyReset(is_url) => {
                if is_url {
                    self.about_url_copied = false;
                } else {
                    self.about_env_copied = false;
                }
                Task::none()
            }

            // Main & floating window chrome
            Message::FocusTextEditor(id) => iced::widget::operation::focus(id),
            Message::DragWindow(id) => self.start_window_drag(id),
            Message::DragResizeWindow(id, dir) => window::drag_resize(id, dir),
            Message::SwitchTab(tab) => {
                self.active_tab = tab;
                Task::none()
            }
            Message::TogglePause => {
                self.is_paused = !self.is_paused;
                self.clipboard_manager.set_paused(self.is_paused);
                self.backend.set_paused(self.is_paused);
                self.backend.set_tray_paused(self.is_paused);
                let mut tasks = Vec::new();
                if let (Some(id), Some(ic)) = (self.main_window_id, self.app_window_icon()) {
                    tasks.push(window::set_icon(id, ic));
                }
                tasks.push(self.show_toast(if self.is_paused {
                    "已暂停剪贴板监听"
                } else {
                    "已恢复剪贴板监听"
                }));
                Task::batch(tasks)
            }
            Message::ToggleMainPin => {
                self.always_on_top = !self.always_on_top;
                let _ = self.db.set_bool_setting("always_on_top", self.always_on_top);
                let mut tasks = Vec::new();
                if let Some(id) = self.main_window_id
                    && !self.is_wayland()
                {
                    if self.caps.session_type == "win32"
                        && let Some(&raw_id) = self.window_raw_ids.get(&id)
                    {
                        self.backend.set_window_always_on_top(raw_id, self.always_on_top);
                    } else {
                        tasks.push(window::set_level(
                            id,
                            if self.always_on_top {
                                window::Level::AlwaysOnTop
                            } else {
                                window::Level::Normal
                            },
                        ));
                    }
                }
                tasks.push(self.show_toast(if self.always_on_top {
                    "已开启窗口置顶"
                } else {
                    "已取消窗口置顶"
                }));
                Task::batch(tasks)
            }
            Message::HideMainToTray => {
                if let Some(id) = self.main_window_id.take() {
                    self.save_main_geometry();
                    self.main_dock.is_hidden = false;
                    self.main_dock.is_focused = false;
                    self.windows.remove(&id);
                    if let Some(raw_id) = self.window_raw_ids.remove(&id) {
                        self.backend.unregister_own_window(raw_id);
                    }
                    self.window_scales.remove(&id);
                    return window::close(id);
                }
                Task::none()
            }
            Message::OpenSettings => {
                self.storage_status.clear();
                let show_task = if self.main_dock.is_hidden {
                    self.perform_main_edge_show()
                } else {
                    Task::none()
                };
                Task::batch([
                    show_task,
                    self.open_child_window(WindowKind::Settings, Size::new(500.0, 640.0), false),
                ])
            }
            Message::OpenAbout => {
                self.open_child_window(WindowKind::About, Size::new(520.0, 560.0), true)
            }
            Message::RequestQuit => self.open_child_window(
                WindowKind::Confirm(ConfirmKind::QuitApp),
                Size::new(390.0, 175.0),
                true,
            ),
            Message::MainWindowHoverEnter => {
                self.main_dock.hide_seq = self.main_dock.hide_seq.wrapping_add(1);
                self.main_dock.hide_pending = false;
                if self.main_dock.is_hidden {
                    self.perform_main_edge_show()
                } else {
                    Task::none()
                }
            }
            Message::MainWindowHoverExit => self.schedule_main_edge_hide(),
            Message::EdgeHideTimeout(seq) => {
                if self.main_dock.hide_seq == seq {
                    self.perform_main_edge_hide(false)
                } else {
                    Task::none()
                }
            }
            Message::MainPositionFetched(pt) => {
                if let Some(p) = pt {
                    self.main_pos = p;
                }
                Task::none()
            }
            Message::MainSizeFetched(sz) => {
                self.main_size = sz;
                Task::none()
            }

            // Tab 0: Clipboard
            Message::ClipboardSearchChanged(s) => {
                self.clip_search = s;
                self.clip_visible_limit = CLIP_PAGE_SIZE;
                self.clip_selected_idx = None;
                self.refresh_clipboard();
                Task::none()
            }
            Message::ClipboardSearchClear => {
                self.clip_search.clear();
                self.clip_visible_limit = CLIP_PAGE_SIZE;
                self.clip_selected_idx = None;
                self.refresh_clipboard();
                Task::none()
            }
            Message::ClipboardFilterChanged(f) => {
                self.clip_filter = f;
                self.clip_visible_limit = CLIP_PAGE_SIZE;
                self.clip_selected_idx = None;
                self.refresh_clipboard();
                Task::none()
            }
            Message::ClipboardLoadMore => {
                self.clip_visible_limit = self.clip_visible_limit.saturating_add(CLIP_PAGE_SIZE);
                self.populate_visible_thumbnails();
                Task::none()
            }
            Message::ClipboardOpenTextPreview(item_id) => {
                if let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned()
                    && item.content_type == "text"
                {
                    let first = item.text_content.lines().next().unwrap_or("剪贴板文本").trim();
                    let title: String = if first.is_empty() {
                        "剪贴板文本预览".to_string()
                    } else {
                        first.chars().take(28).collect()
                    };
                    self.text_preview = Some(TextPreviewState {
                        item_id: item.id,
                        title,
                        content: text_editor::Content::with_text(&item.text_content),
                    });
                    // Close previous preview window if another item was open
                    let old_wid = self
                        .windows
                        .iter()
                        .find(|(_, k)| matches!(k, WindowKind::TextPreview { .. }))
                        .map(|(&w, _)| w);
                    let mut tasks = Vec::new();
                    if let Some(ow) = old_wid {
                        self.windows.remove(&ow);
                        tasks.push(window::close(ow));
                    }
                    tasks.push(self.open_child_window(
                        WindowKind::TextPreview { item_id },
                        Size::new(560.0, 440.0),
                        true,
                    ));
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::TextPreviewAction(action) => {
                if let Some(ref mut st) = self.text_preview {
                    st.content.perform(action);
                }
                Task::none()
            }
            Message::TextPreviewCopy(wid) => {
                let txt = self
                    .text_preview
                    .as_ref()
                    .map(|s| s.content.text())
                    .unwrap_or_default();
                if txt.is_empty() {
                    return self.show_toast("文本内容为空");
                }
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(&txt));
                self.backend.write_clipboard_text(&txt);
                self.text_preview = None;
                self.windows.remove(&wid);
                Task::batch([
                    window::close(wid),
                    self.show_toast("已复制全文到剪贴板"),
                ])
            }
            Message::TextPreviewWashAndCopy(wid) => {
                let txt = self
                    .text_preview
                    .as_ref()
                    .map(|s| s.content.text())
                    .unwrap_or_default();
                let res = clean_official_document_text(&txt, false, false);
                if res.cleaned_text.is_empty() {
                    return self.show_toast("洗稿后内容为空");
                }
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(&res.cleaned_text));
                self.backend.write_clipboard_text(&res.cleaned_text);
                self.text_preview = None;
                self.windows.remove(&wid);
                Task::batch([
                    window::close(wid),
                    self.show_toast(format!(
                        "公文洗稿完成并已复制（合并 {} 处断行）",
                        res.merged_breaks
                    )),
                ])
            }
            Message::TextPreviewToNote(wid) => {
                let (title, txt) = self
                    .text_preview
                    .as_ref()
                    .map(|s| (s.title.clone(), s.content.text()))
                    .unwrap_or_default();
                if txt.trim().is_empty() {
                    return self.show_toast("文本内容为空");
                }
                if let Ok(note) =
                    self.db
                        .create_note(&title, &txt, "text", "#FFF9C4", false, None)
                {
                    self.selected_note_id = Some(note.id);
                    self.refresh_notes(false);
                    self.active_tab = ActiveTab::Notes;
                    self.text_preview = None;
                    self.windows.remove(&wid);
                    return Task::batch([window::close(wid), self.show_toast("已转为桌面便签")]);
                }
                Task::none()
            }
            Message::ClipboardSyncNow => {
                if let Some(payload) = self.backend.sync_clipboard_now() {
                    self.clipboard_manager.ingest_payload(payload, true, None);
                    self.refresh_clipboard();
                    self.show_toast("已同步当前系统剪贴板")
                } else {
                    self.show_toast("当前剪贴板无新增内容")
                }
            }
            Message::ClipboardCopyItem(item_id) => {
                let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned() else {
                    return Task::none();
                };
                self.clipboard_manager
                    .suppress_next_hash(item.content_hash.clone());
                let img_path = if item.content_type == "image" {
                    self.clipboard_manager.get_image_abs_path(&item)
                } else {
                    None
                };
                let ok = self
                    .backend
                    .write_clipboard_item(&item, img_path.as_deref());
                if ok {
                    let msg = if self.auto_paste && self.caps.supports_auto_paste {
                        "已复制并自动粘贴"
                    } else if self.caps.supports_auto_paste {
                        "已复制到剪贴板"
                    } else {
                        "已写入剪贴板，请手动 Ctrl+V 粘贴"
                    };
                    Task::batch([self.show_toast(msg), self.post_copy_action()])
                } else {
                    self.show_toast("复制失败：关联文件或图片不可用")
                }
            }
            Message::ClipboardWashItem(item_id) => {
                let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned() else {
                    return Task::none();
                };
                if item.content_type != "text" {
                    return Task::none();
                }
                let res = clean_official_document_text(&item.text_content, false, false);
                if res.cleaned_text.is_empty() {
                    return self.show_toast("洗稿后内容为空");
                }
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(&res.cleaned_text));
                self.backend.write_clipboard_text(&res.cleaned_text);
                self.show_toast(format!(
                    "公文洗稿完成并已复制（合并 {} 处断行）",
                    res.merged_breaks
                ))
            }
            Message::ClipboardPinItem(item_id) => {
                if let Some(new_state) = self.clipboard_manager.toggle_pin(item_id) {
                    self.refresh_clipboard();
                    return self.show_toast(if new_state {
                        "已收藏置顶"
                    } else {
                        "已取消收藏置顶"
                    });
                }
                Task::none()
            }
            Message::ClipboardDeleteItem(item_id) => {
                self.clipboard_manager.delete_item(item_id);
                self.refresh_clipboard();
                self.show_toast("已删除记录")
            }
            Message::ClipboardPreviewImage(item_id) => {
                if let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned()
                    && let Some(path) = self.clipboard_manager.get_image_abs_path(&item)
                    && path.is_file()
                {
                    let title = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("image.png")
                        .to_string();
                    return self.open_child_window(
                        WindowKind::ImagePreview { path, title },
                        Size::new(640.0, 480.0),
                        false,
                    );
                }
                self.show_toast("图片文件不存在")
            }
            Message::ClipboardOpenInToolbox(item_id) => {
                if let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned()
                    && item.content_type == "text"
                {
                    self.toolbox_tab = ToolboxSubTab::PdfWash;
                    self.wash_input = text_editor::Content::with_text(&item.text_content);
                    self.active_tab = ActiveTab::Toolbox;
                    return self.update(Message::WashRun);
                }
                Task::none()
            }
            Message::ClipboardToNote(item_id) => {
                if let Some(item) = self.clip_items.iter().find(|i| i.id == item_id).cloned() {
                    let first = item
                        .text_content
                        .lines()
                        .next()
                        .unwrap_or("剪贴板摘录")
                        .trim();
                    let title: String = if first.is_empty() {
                        "剪贴板摘录".to_string()
                    } else {
                        first.chars().take(24).collect()
                    };
                    if let Ok(note) = self.db.create_note(
                        &title,
                        &item.text_content,
                        "text",
                        "#FFF9C4",
                        false,
                        None,
                    ) {
                        self.selected_note_id = Some(note.id);
                        self.refresh_notes(false);
                        self.active_tab = ActiveTab::Notes;
                        return self.show_toast("已转为桌面便签");
                    }
                }
                Task::none()
            }
            Message::ClipboardRequestClearUnpinned => self.open_child_window(
                WindowKind::Confirm(ConfirmKind::ClearUnpinnedClipboard),
                Size::new(380.0, 155.0),
                true,
            ),

            // Tab 1: Notes / Todos
            Message::NoteSearchChanged(s) => {
                self.note_search = s;
                self.refresh_notes(false);
                Task::none()
            }
            Message::NoteSearchClear => {
                self.note_search.clear();
                self.refresh_notes(false);
                Task::none()
            }
            Message::NoteCreate(note_type) => {
                self.persist_current_note();
                let (title, color) = if note_type == "todo" {
                    ("新待办清单", "#E8F5E9")
                } else {
                    ("新便签", "#FFF9C4")
                };
                if let Ok(note) = self.db.create_note(title, "", &note_type, color, false, None) {
                    self.selected_note_id = Some(note.id);
                    self.refresh_notes(false);
                    return self.show_toast(format!("已创建{title}"));
                }
                Task::none()
            }
            Message::NoteSelect(note_id) => {
                if self.selected_note_id == Some(note_id) {
                    return Task::none();
                }
                self.persist_current_note();
                if let Some(note) = self.notes.iter().find(|n| n.id == note_id).cloned() {
                    self.load_note_into_editor(&note);
                }
                iced::widget::operation::scroll_to(
                    iced::widget::Id::new("main_note_scroll"),
                    iced::widget::operation::AbsoluteOffset {
                        x: None,
                        y: Some(0.0),
                    },
                )
            }
            Message::NoteTitleChanged(s) => {
                self.note_title_draft = s;
                self.schedule_note_autosave()
            }
            Message::NoteTextAction(action) => {
                let is_edit = action.is_edit();
                self.note_text_content.perform(action);
                if is_edit {
                    self.schedule_note_autosave()
                } else {
                    Task::none()
                }
            }
            Message::NoteToggleMode => {
                self.persist_current_note();
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                if let Ok(Some(cur)) = self.db.get_note(nid) {
                    let new_type = if cur.note_type == "todo" {
                        "text"
                    } else {
                        "todo"
                    };
                    if let Ok(Some(upd)) = self.db.update_note(
                        nid,
                        NoteUpdate {
                            note_type: Some(new_type.to_string()),
                            ..Default::default()
                        },
                    ) {
                        if let Some(slot) = self.notes.iter_mut().find(|n| n.id == nid) {
                            *slot = upd.clone();
                        }
                        self.load_note_into_editor(&upd);
                        self.sync_floating_from_db(nid, None);
                    }
                }
                Task::none()
            }
            Message::NoteSetColor(hex_color) => {
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                if let Ok(Some(upd)) = self.db.update_note(
                    nid,
                    NoteUpdate {
                        theme_color: Some(hex_color),
                        ..Default::default()
                    },
                ) {
                    if let Some(slot) = self.notes.iter_mut().find(|n| n.id == nid) {
                        *slot = upd;
                    }
                    self.sync_floating_from_db(nid, None);
                    return self.show_toast("已更新便签背景色");
                }
                Task::none()
            }
            Message::NoteTogglePin => {
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                let is_pinned = self
                    .notes
                    .iter()
                    .find(|n| n.id == nid)
                    .is_some_and(|n| n.is_pinned);
                if let Ok(Some(upd)) = self.db.update_note(
                    nid,
                    NoteUpdate {
                        is_pinned: Some(!is_pinned),
                        ..Default::default()
                    },
                ) {
                    self.refresh_notes(false);
                    return self.show_toast(if upd.is_pinned {
                        "已置顶便签"
                    } else {
                        "已取消置顶"
                    });
                }
                Task::none()
            }
            Message::NoteOpenReminderPicker(note_id) => {
                self.persist_current_note();
                if let Ok(Some(note)) = self.db.get_note(note_id) {
                    let dt = note
                        .remind_at
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|u| u.with_timezone(&Local))
                        .unwrap_or_else(|| Local::now() + chrono::Duration::minutes(10));
                    self.reminder_picker = Some(ReminderPickerState {
                        note_id: note.id,
                        note_title: note.title.clone(),
                        current_remind_at: note.remind_at,
                        date_str: dt.format("%Y-%m-%d").to_string(),
                        time_str: dt.format("%H:%M").to_string(),
                        repeat_rule: note.remind_repeat.clone(),
                        error_msg: None,
                    });
                    return self.open_child_window(
                        WindowKind::ReminderPicker { note_id: note.id },
                        Size::new(390.0, 360.0),
                        true,
                    );
                }
                Task::none()
            }
            Message::NoteRequestDelete => {
                if let Some(nid) = self.selected_note_id {
                    return self.open_child_window(
                        WindowKind::Confirm(ConfirmKind::DeleteNote(nid)),
                        Size::new(340.0, 145.0),
                        true,
                    );
                }
                Task::none()
            }
            Message::NoteUndoDelete => {
                if let Some(deleted) = self.last_deleted_note.take()
                    && let Ok(restored) = self.db.restore_note(&deleted)
                {
                    self.selected_note_id = Some(restored.id);
                    self.refresh_notes(false);
                    return self.show_toast("已撤销删除并恢复便签");
                }
                Task::none()
            }
            Message::NoteExportCurrent => {
                self.persist_current_note();
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                let title = self
                    .notes
                    .iter()
                    .find(|n| n.id == nid)
                    .map(|n| n.title.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "便签导出".to_string());
                let safe_name: String = title
                    .chars()
                    .map(|c| {
                        if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                            '_'
                        } else {
                            c
                        }
                    })
                    .take(40)
                    .collect();
                let default_name = format!("{safe_name}.md");
                let init_dir = home_dir();
                Task::perform(
                    tokio::task::spawn_blocking(move || {
                        file_dialog::pick_save_markdown("导出便签为 Markdown / 文本", &init_dir, &default_name)
                    }),
                    |r| Message::NoteExportPicked(r.ok().flatten()),
                )
            }
            Message::NoteExportPicked(Some(dest)) => {
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                let Ok(Some(note)) = self.db.get_note(nid) else {
                    return Task::none();
                };
                let body = if note.title.trim().is_empty() {
                    note.content.clone()
                } else {
                    format!("# {}\n\n{}\n", note.title.trim(), note.content)
                };
                match std::fs::write(&dest, body) {
                    Ok(()) => self.show_toast(format!("已导出便签至：{}", dest.display())),
                    Err(e) => {
                        logger::log_error(format!("Note export failed: {e}"));
                        self.show_toast(format!("导出失败：{e}"))
                    }
                }
            }
            Message::NoteExportPicked(None) => Task::none(),
            Message::NotePopoutCurrent => {
                self.persist_current_note();
                let Some(nid) = self.selected_note_id else {
                    return Task::none();
                };
                if let Ok(Some(note)) = self.db.get_note(nid) {
                    let already = self.floating_notes.contains_key(&(note.id, None));
                    let t = self.open_floating_note(&note, None, None, None);
                    if !already {
                        self.save_floating_session();
                        return Task::batch([t, self.show_toast("已拆出独立桌面悬浮便签")]);
                    }
                    return t;
                }
                Task::none()
            }
            Message::NoteSplitCurrentTodos => {
                self.persist_current_note();
                if let Some(nid) = self.selected_note_id {
                    return self.split_note_todos(nid);
                }
                Task::none()
            }
            Message::NoteTodoToggle(idx, checked) => {
                if let Some(row) = self.note_todo_rows.get_mut(idx) {
                    row.0 = checked;
                    return self.schedule_note_autosave();
                }
                Task::none()
            }
            Message::NoteTodoTextChanged(idx, txt) => {
                if let Some(row) = self.note_todo_rows.get_mut(idx) {
                    row.1 = txt;
                    return self.schedule_note_autosave();
                }
                Task::none()
            }
            Message::NoteTodoDelete(idx) => {
                if idx < self.note_todo_rows.len() {
                    self.note_todo_rows.remove(idx);
                    return self.schedule_note_autosave();
                }
                Task::none()
            }
            Message::NoteTodoPopout(idx) => {
                self.persist_current_note();
                if let Some(nid) = self.selected_note_id {
                    return self.open_single_todo(nid, idx);
                }
                Task::none()
            }
            Message::NoteTodoNewInputChanged(s) => {
                self.note_new_todo_input = s;
                Task::none()
            }
            Message::NoteTodoAddItem => {
                let txt = self.note_new_todo_input.trim().to_string();
                if !txt.is_empty() {
                    self.note_todo_rows.push((false, txt));
                    self.note_new_todo_input.clear();
                    return self.schedule_note_autosave();
                }
                Task::none()
            }
            Message::NoteAutoSaveTick(seq) => {
                if self.note_dirty_seq == seq {
                    self.persist_current_note();
                }
                Task::none()
            }

            // Floating sticky notes events
            Message::FloatingTitleChanged(key, title) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.title = title;
                    return self.schedule_floating_autosave(key);
                }
                Task::none()
            }
            Message::FloatingTextAction(key, action) => {
                let is_edit = action.is_edit();
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.text_content.perform(action);
                }
                if is_edit {
                    self.schedule_floating_autosave(key)
                } else {
                    Task::none()
                }
            }
            Message::FloatingTodoToggle(key, idx, checked) => {
                if let Some(rt) = self.floating_notes.get_mut(&key)
                    && let Some(row) = rt.todo_rows.get_mut(idx)
                {
                    row.0 = checked;
                    return self.schedule_floating_autosave(key);
                }
                Task::none()
            }
            Message::FloatingTodoTextChanged(key, idx, txt) => {
                if let Some(rt) = self.floating_notes.get_mut(&key)
                    && let Some(row) = rt.todo_rows.get_mut(idx)
                {
                    row.1 = txt;
                    return self.schedule_floating_autosave(key);
                }
                Task::none()
            }
            Message::FloatingTodoDelete(key, idx) => {
                if let Some(rt) = self.floating_notes.get_mut(&key)
                    && idx < rt.todo_rows.len()
                {
                    rt.todo_rows.remove(idx);
                    return self.schedule_floating_autosave(key);
                }
                Task::none()
            }
            Message::FloatingTodoPopout(key, idx) => {
                self.persist_floating_note(key);
                self.open_single_todo(key.0, idx)
            }
            Message::FloatingTodoNewInputChanged(key, s) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.new_todo_input = s;
                }
                Task::none()
            }
            Message::FloatingTodoAddItem(key) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    let txt = rt.new_todo_input.trim().to_string();
                    if !txt.is_empty() {
                        rt.todo_rows.push((false, txt));
                        rt.new_todo_input.clear();
                        return self.schedule_floating_autosave(key);
                    }
                }
                Task::none()
            }
            Message::FloatingSingleTodoToggle(key, checked) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.single_todo_checked = checked;
                    return self.schedule_floating_autosave(key);
                }
                Task::none()
            }
            Message::FloatingSingleTodoAction(key, action) => {
                let is_edit = action.is_edit();
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.single_todo_content.perform(action);
                }
                if is_edit {
                    self.schedule_floating_autosave(key)
                } else {
                    Task::none()
                }
            }
            Message::FloatingSplitAll(note_id) => {
                if let Some(rt) = self.floating_notes.get_mut(&(note_id, None)) {
                    rt.menu_open = false;
                }
                self.persist_floating_note((note_id, None));
                self.split_note_todos(note_id)
            }
            Message::FloatingTogglePin(key) => {
                let is_wl = self.is_wayland();
                let is_win32 = self.caps.session_type == "win32";
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.menu_open = false;
                    rt.always_on_top = !rt.always_on_top;
                    let wid = rt.window_id;
                    let aot = rt.always_on_top;
                    let level = if !is_wl && aot {
                        window::Level::AlwaysOnTop
                    } else {
                        window::Level::Normal
                    };
                    self.save_floating_session();
                    if is_win32
                        && let Some(&raw_id) = self.window_raw_ids.get(&wid)
                    {
                        // Update Win32 HWND_TOPMOST/HWND_NOTOPMOST directly without triggering
                        // winit's `apply_diff` (which would re-add WS_EX_APPWINDOW to taskbar).
                        self.backend.set_window_skip_taskbar(raw_id, aot);
                        return Task::none();
                    }
                    if !is_wl {
                        return Task::batch([
                            window::set_level(wid, level),
                            Task::perform(
                                tokio::time::sleep(Duration::from_millis(60)),
                                move |_| Message::FloatingReapplyTaskbarSkip(wid),
                            ),
                        ]);
                    }
                }
                Task::none()
            }
            Message::FloatingToggleMenu(key) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.menu_open = !rt.menu_open;
                }
                Task::none()
            }
            Message::FloatingCloseMenu(key) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.menu_open = false;
                }
                Task::none()
            }
            Message::FloatingMenuNoop => Task::none(),
            Message::FloatingOpenReminder(key) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.menu_open = false;
                }
                self.persist_floating_note(key);
                self.update(Message::NoteOpenReminderPicker(key.0))
            }
            Message::FloatingSetOpacity(key, idx) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.opacity_idx = idx.min(FLOATING_OPACITIES.len() - 1);
                    self.save_floating_session();
                }
                Task::none()
            }
            Message::FloatingSetColor(key, color) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.theme_color = color;
                }
                self.persist_floating_note(key);
                Task::none()
            }
            Message::FloatingStopFlash(key) => {
                if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.flashing = false;
                    rt.flash_phase = false;
                    rt.status_text = match rt.remind_at {
                        Some(ts) => format!("提醒 {}", format_remind_short(ts)),
                        None => "已自动保存".to_string(),
                    };
                }
                Task::none()
            }
            Message::FloatingHoverEnter(key) => {
                let was_hidden = if let Some(rt) = self.floating_notes.get_mut(&key) {
                    rt.dock.hide_seq = rt.dock.hide_seq.wrapping_add(1);
                    rt.dock.hide_pending = false;
                    rt.dock.is_hidden
                } else {
                    false
                };
                if was_hidden {
                    self.perform_floating_edge_show(key)
                } else {
                    Task::none()
                }
            }
            Message::FloatingHoverExit(key) => self.schedule_floating_edge_hide(key),
            Message::FloatingEdgeHideTimeout(key, seq) => {
                if self
                    .floating_notes
                    .get(&key)
                    .is_some_and(|rt| rt.dock.hide_seq == seq)
                {
                    self.perform_floating_edge_hide(key)
                } else {
                    Task::none()
                }
            }
            Message::FloatingAutoSaveTick(key, seq) => {
                if self
                    .floating_notes
                    .get(&key)
                    .is_some_and(|rt| rt.dirty_seq == seq)
                {
                    self.persist_floating_note(key);
                }
                Task::none()
            }
            Message::FloatingClose(key) => {
                self.persist_floating_note(key);
                if let Some(rt) = self.floating_notes.remove(&key) {
                    self.windows.remove(&rt.window_id);
                    if let Some(raw_id) = self.window_raw_ids.remove(&rt.window_id) {
                        self.backend.unregister_own_window(raw_id);
                    }
                    self.window_scales.remove(&rt.window_id);
                    self.pending_x11_show.remove(&rt.window_id);
                    self.save_floating_session();
                    return window::close(rt.window_id);
                }
                Task::none()
            }

            // Tab 2: Snippets
            Message::SnippetSearchChanged(s) => {
                self.snippet_search = s;
                self.refresh_snippets();
                Task::none()
            }
            Message::SnippetSearchClear => {
                self.snippet_search.clear();
                self.refresh_snippets();
                Task::none()
            }
            Message::SnippetSelectGroup(grp) => {
                self.snippet_group = grp;
                self.refresh_snippets();
                Task::none()
            }
            Message::SnippetCopy(id) => {
                if let Some(snip) = self.snippets.iter().find(|s| s.id == id).cloned() {
                    self.clipboard_manager
                        .suppress_next_hash(compute_text_hash(&snip.content));
                    self.backend.write_clipboard_text(&snip.content);
                    return Task::batch([
                        self.show_toast(format!("已复制「{}」", snip.title)),
                        self.post_copy_action(),
                    ]);
                }
                Task::none()
            }
            Message::SnippetOpenAdd => {
                self.snippet_editor = Some(SnippetEditorState {
                    snippet_id: None,
                    group_name: "默认分组".to_string(),
                    title: String::new(),
                    content: text_editor::Content::new(),
                    error_msg: None,
                });
                self.open_child_window(
                    WindowKind::SnippetEditor { snippet_id: None },
                    Size::new(410.0, 350.0),
                    true,
                )
            }
            Message::SnippetOpenEdit(id) => {
                if let Ok(Some(snip)) = self.db.get_snippet(id) {
                    self.snippet_editor = Some(SnippetEditorState {
                        snippet_id: Some(snip.id),
                        group_name: snip.group_name,
                        title: snip.title,
                        content: text_editor::Content::with_text(&snip.content),
                        error_msg: None,
                    });
                    return self.open_child_window(
                        WindowKind::SnippetEditor {
                            snippet_id: Some(id),
                        },
                        Size::new(410.0, 350.0),
                        true,
                    );
                }
                Task::none()
            }
            Message::SnippetRequestDelete(id) => {
                if let Some(snip) = self.snippets.iter().find(|s| s.id == id).cloned() {
                    return self.open_child_window(
                        WindowKind::Confirm(ConfirmKind::DeleteSnippet(snip.id, snip.title)),
                        Size::new(360.0, 150.0),
                        true,
                    );
                }
                Task::none()
            }
            Message::SnippetEditorGroupChanged(g) => {
                if let Some(ref mut st) = self.snippet_editor {
                    st.group_name = g;
                }
                Task::none()
            }
            Message::SnippetEditorTitleChanged(t) => {
                if let Some(ref mut st) = self.snippet_editor {
                    st.title = t;
                }
                Task::none()
            }
            Message::SnippetEditorContentAction(a) => {
                if let Some(ref mut st) = self.snippet_editor {
                    st.content.perform(a);
                }
                Task::none()
            }
            Message::SnippetEditorSave => {
                let Some(st) = self.snippet_editor.as_mut() else {
                    return Task::none();
                };
                if st.title.trim().is_empty() {
                    st.error_msg = Some("请填写短语标题".to_string());
                    return Task::none();
                }
                let content = st.content.text();
                if content.trim().is_empty() {
                    st.error_msg = Some("请填写短语内容".to_string());
                    return Task::none();
                }
                let grp = if st.group_name.trim().is_empty() {
                    "默认分组".to_string()
                } else {
                    st.group_name.trim().to_string()
                };
                let title = st.title.trim().to_string();
                let edit_id = st.snippet_id;

                let msg = if let Some(sid) = edit_id {
                    let _ = self.db.update_snippet(
                        sid,
                        SnippetUpdate {
                            group_name: Some(grp),
                            title: Some(title.clone()),
                            content: Some(content),
                            sort_order: None,
                        },
                    );
                    format!("已更新短语「{title}」")
                } else {
                    let _ = self.db.create_snippet(&title, &content, &grp, 0);
                    format!("已新增短语「{title}」")
                };

                self.snippet_editor = None;
                self.refresh_snippets();

                let mut tasks = vec![self.show_toast(msg)];
                if let Some((&wid, _)) = self
                    .windows
                    .iter()
                    .find(|(_, k)| matches!(k, WindowKind::SnippetEditor { .. }))
                {
                    self.windows.remove(&wid);
                    tasks.push(window::close(wid));
                }
                Task::batch(tasks)
            }

            // Tab 3: Toolbox
            Message::ToolboxSelectSubTab(sub) => {
                self.toolbox_tab = sub;
                Task::none()
            }
            Message::WashPasteFromClipboard => {
                if let Some(txt) = self.read_current_clipboard_text() {
                    self.wash_input = text_editor::Content::with_text(&txt);
                    self.update(Message::WashRun)
                } else {
                    self.show_toast("当前剪贴板无文本内容")
                }
            }
            Message::WashRun => {
                let raw = self.wash_input.text();
                if raw.trim().is_empty() {
                    self.wash_output = text_editor::Content::new();
                    return Task::none();
                }
                let res =
                    clean_official_document_text(&raw, self.wash_cjk_spaces, self.wash_para_gap);
                self.wash_output = text_editor::Content::with_text(&res.cleaned_text);
                self.wash_stats = format!(
                    "原 {} 行 → 现 {} 行，智能合并 {} 处断行，清理 {} 处空白",
                    res.original_lines, res.cleaned_lines, res.merged_breaks, res.removed_spaces
                );
                Task::none()
            }
            Message::WashClear => {
                self.wash_input = text_editor::Content::new();
                self.wash_output = text_editor::Content::new();
                self.wash_stats = "已清空".to_string();
                Task::none()
            }
            Message::WashToggleCjkSpaces(v) => {
                self.wash_cjk_spaces = v;
                Task::none()
            }
            Message::WashToggleParaGap(v) => {
                self.wash_para_gap = v;
                Task::none()
            }
            Message::WashInputAction(a) => {
                self.wash_input.perform(a);
                Task::none()
            }
            Message::WashOutputAction(a) => {
                self.wash_output.perform(a);
                Task::none()
            }
            Message::WashCopyOutput => {
                let txt = self.wash_output.text();
                self.copy_toolbox_text(&txt, "洗稿结果")
            }
            Message::RmbInputChanged(s) => {
                self.rmb_input = s;
                if self.rmb_input.trim().is_empty() {
                    self.rmb_valid.clear();
                    self.rmb_display = "等待输入金额...".to_string();
                } else {
                    match number_to_rmb_upper(&self.rmb_input) {
                        Ok(up) => {
                            self.rmb_valid = up.clone();
                            self.rmb_display = up;
                        }
                        Err(e) => {
                            self.rmb_valid.clear();
                            self.rmb_display = e;
                        }
                    }
                }
                Task::none()
            }
            Message::RmbLoadFromClipboard => {
                if let Some(txt) = self.read_current_clipboard_text() {
                    let trimmed: String = txt.trim().chars().take(40).collect();
                    self.update(Message::RmbInputChanged(trimmed))
                } else {
                    self.show_toast("当前剪贴板无文本内容")
                }
            }
            Message::RmbCopyResult => {
                if self.rmb_valid.is_empty() {
                    return self.show_toast("请先输入有效金额");
                }
                let val = self.rmb_valid.clone();
                self.copy_toolbox_text(&val, "大写金额")
            }
            Message::MaskPasteFromClipboard => {
                if let Some(txt) = self.read_current_clipboard_text() {
                    self.mask_input = text_editor::Content::with_text(&txt);
                    self.update(Message::MaskRun)
                } else {
                    self.show_toast("当前剪贴板无文本内容")
                }
            }
            Message::MaskRun => {
                let raw = self.mask_input.text();
                let (masked, counts) = desensitize_text(&raw);
                self.mask_output = text_editor::Content::with_text(&masked);
                self.mask_info = format!(
                    "已脱敏：身份证 {} 处 · 手机号 {} 处 · 银行卡 {} 处",
                    counts.id_card, counts.mobile, counts.bank_card
                );
                Task::none()
            }
            Message::MaskInputAction(a) => {
                self.mask_input.perform(a);
                Task::none()
            }
            Message::MaskOutputAction(a) => {
                self.mask_output.perform(a);
                Task::none()
            }
            Message::MaskCopyOutput => {
                let txt = self.mask_output.text();
                self.copy_toolbox_text(&txt, "脱敏文本")
            }
            Message::StatsPasteFromClipboard => {
                if let Some(txt) = self.read_current_clipboard_text() {
                    self.stats_val = analyze_text_stats(&txt);
                    self.stats_input = text_editor::Content::with_text(&txt);
                }
                Task::none()
            }
            Message::StatsInputAction(a) => {
                let is_edit = a.is_edit();
                self.stats_input.perform(a);
                if is_edit {
                    self.stats_val = analyze_text_stats(&self.stats_input.text());
                }
                Task::none()
            }

            // Settings actions
            Message::SettingsThemeSelected(key) => {
                self.theme_key = AppThemeKey::from_key(&key);
                let _ = self.db.set_setting("theme", self.theme_key.as_key());
                Task::none()
            }
            Message::SettingsOpacityChanged(v) => {
                let pct = v.round().clamp(50.0, 100.0) as u32;
                self.opacity_pct = pct;
                let _ = self.db.set_int_setting("opacity", pct as i64);
                Task::none()
            }
            Message::SettingsAutostartToggled(en) => match autostart::set_autostart_enabled(en) {
                Ok(()) => {
                    self.autostart_enabled = en;
                    logger::log_info(format!("Autostart set to {en}"));
                    self.show_toast(if en {
                        "已开启开机自动启动（后台静默驻留托盘）"
                    } else {
                        "已关闭开机自动启动"
                    })
                }
                Err(e) => {
                    logger::log_warn(format!("Autostart toggle failed: {e}"));
                    self.storage_status = e;
                    Task::none()
                }
            },
            Message::SettingsReminderSoundToggled(en) => {
                self.reminder_sound = en;
                let _ = self.db.set_bool_setting("reminder_sound", en);
                if en {
                    self.backend.play_alert_sound();
                }
                Task::none()
            }
            Message::SettingsOpenLogDir => {
                let dir = logger::current_log_dir().unwrap_or_else(|| self.db.data_dir().join("logs"));
                if logger::open_directory_in_shell(&dir) {
                    self.storage_status = format!("已打开诊断日志目录：{}", dir.display());
                } else {
                    self.storage_status = format!("诊断日志路径：{}", dir.display());
                }
                Task::none()
            }
            Message::SettingsHotkeyInputChanged(s) => {
                self.hotkey_draft = s;
                Task::none()
            }
            Message::SettingsApplyHotkey => {
                let hk = self.hotkey_draft.trim().to_string();
                if hk.is_empty() {
                    return Task::none();
                }
                let _ = self.db.set_setting("hotkey", &hk);
                let (ok, msg) = self.backend.register_hotkey(&hk);
                self.hotkey_feedback = format!("{}{msg}", if ok { "成功：" } else { "提示：" });
                self.show_toast(msg)
            }
            Message::SettingsCopyToggleCmd => {
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(&self.toggle_cmd));
                self.backend.write_clipboard_text(&self.toggle_cmd);
                self.storage_status = format!("已复制呼出命令：{}", self.toggle_cmd);
                self.show_toast("已复制 --toggle 命令到剪贴板")
            }
            Message::SettingsEdgeDockToggled(en) => {
                self.edge_dock_enabled = en && self.caps.supports_edge_docking;
                let _ = self.db.set_bool_setting("edge_dock_enabled", self.edge_dock_enabled);
                if !self.edge_dock_enabled {
                    let mut tasks = Vec::new();
                    self.main_dock.docked_edge = None;
                    if self.main_dock.is_hidden {
                        tasks.push(self.perform_main_edge_show());
                    }
                    if let Some(mid) = self.main_window_id
                        && let Some(&rid) = self.window_raw_ids.get(&mid)
                    {
                        self.backend.set_window_always_on_top(rid, self.always_on_top);
                    }
                    let float_keys: Vec<FloatingKey> = self.floating_notes.keys().copied().collect();
                    for k in float_keys {
                        let (was_hidden, wid, aot) = {
                            let Some(rt) = self.floating_notes.get_mut(&k) else {
                                continue;
                            };
                            rt.dock.docked_edge = None;
                            (rt.dock.is_hidden, rt.window_id, rt.always_on_top)
                        };
                        if was_hidden {
                            tasks.push(self.perform_floating_edge_show(k));
                        }
                        if let Some(&rid) = self.window_raw_ids.get(&wid) {
                            self.backend.set_window_always_on_top(rid, aot);
                        }
                    }
                    self.save_floating_session();
                    return Task::batch(tasks);
                }
                Task::none()
            }
            Message::SettingsHideDelayStep(delta) => {
                self.edge_hide_delay_ms = (self.edge_hide_delay_ms + delta).clamp(150, 3000);
                let _ = self
                    .db
                    .set_int_setting("edge_hide_delay_ms", self.edge_hide_delay_ms);
                Task::none()
            }
            Message::SettingsAutoPasteToggled(en) => {
                self.auto_paste = en && self.caps.supports_auto_paste;
                let _ = self.db.set_bool_setting("auto_paste", self.auto_paste);
                Task::none()
            }
            Message::SettingsAutoHideOnPasteToggled(en) => {
                self.auto_hide_on_paste = en;
                let _ = self
                    .db
                    .set_bool_setting("auto_hide_on_paste", self.auto_hide_on_paste);
                Task::none()
            }
            Message::SettingsMaxItemsStep(delta) => {
                self.max_history_items = (self.max_history_items + delta).clamp(50, 5000);
                let _ = self
                    .db
                    .set_int_setting("max_history_items", self.max_history_items);
                self.clipboard_manager.apply_retention_policy(None);
                self.refresh_clipboard();
                Task::none()
            }
            Message::SettingsExpireDaysStep(delta) => {
                self.expire_days = (self.expire_days + delta).clamp(0, 3650);
                let _ = self.db.set_int_setting("expire_days", self.expire_days);
                self.clipboard_manager.apply_retention_policy(None);
                self.refresh_clipboard();
                Task::none()
            }
            Message::SettingsChangeDataDir => {
                let init = self.db.data_dir();
                Task::perform(
                    tokio::task::spawn_blocking(move || {
                        file_dialog::pick_directory("选择新的本地数据存储目录（可放至非系统盘）", &init)
                    }),
                    |r| Message::SettingsDataDirPicked(r.ok().flatten()),
                )
            }
            Message::SettingsDataDirPicked(Some(target)) => {
                if target == self.db.data_dir() {
                    return Task::none();
                }
                match self.db.relocate(&target, true) {
                    Ok(new_dir) => {
                        // Restart single-instance IPC server & diagnostic logger for the new data_dir
                        // so `--toggle` continues targeting this running instance instead of spawning a duplicate!
                        logger::init_log_dir(&new_dir);
                        self.ipc_guard = None;
                        let new_server = build_ipc_server_name(&new_dir);
                        self.ipc_guard = start_ipc_server(&new_server, self.ipc_tx.clone());
                        logger::log_info(format!(
                            "Data dir relocated to {} (rebound IPC={new_server})",
                            new_dir.display()
                        ));

                        self.data_dir_display = new_dir.to_string_lossy().into_owned();
                        self.storage_status = format!("数据目录已迁移至：{}", new_dir.display());
                        self.reload_all_data();
                        self.show_toast("数据目录迁移完成")
                    }
                    Err(e) => {
                        logger::log_error(format!("Data dir relocate failed: {e}"));
                        self.storage_status = format!("迁移失败：{e}");
                        Task::none()
                    }
                }
            }
            Message::SettingsDataDirPicked(None) => Task::none(),

            Message::SettingsExportBackup => {
                let default_name = format!(
                    "{APP_NAME}-backup-{}.zip",
                    Local::now().format("%Y%m%d-%H%M%S")
                );
                let init_dir = home_dir();
                Task::perform(
                    tokio::task::spawn_blocking(move || {
                        file_dialog::pick_save_zip("导出数据备份", &init_dir, &default_name)
                    }),
                    |r| Message::SettingsExportZipPicked(r.ok().flatten()),
                )
            }
            Message::SettingsExportZipPicked(Some(target)) => {
                match export_backup(&self.db, &target) {
                    Ok(s) => {
                        self.storage_status = format!(
                            "导出成功：{}（剪贴板 {} 条、便签 {} 条、短语 {} 条、图片 {} 张）",
                            s.zip_path.display(),
                            s.clipboard_count,
                            s.notes_count,
                            s.snippets_count,
                            s.image_files
                        );
                        self.show_toast("离线备份导出成功")
                    }
                    Err(e) => {
                        self.storage_status = format!("导出失败：{e}");
                        Task::none()
                    }
                }
            }
            Message::SettingsExportZipPicked(None) => Task::none(),

            Message::SettingsImportBackup => {
                let init_dir = home_dir();
                Task::perform(
                    tokio::task::spawn_blocking(move || {
                        file_dialog::pick_open_zip("选择要恢复的备份包", &init_dir)
                    }),
                    |r| Message::SettingsImportZipPicked(r.ok().flatten()),
                )
            }
            Message::SettingsImportZipPicked(Some(src)) => self.open_child_window(
                WindowKind::Confirm(ConfirmKind::ImportBackup(src)),
                Size::new(430.0, 180.0),
                true,
            ),
            Message::SettingsImportZipPicked(None) => Task::none(),

            // About dialog
            Message::AboutCopyUrl => {
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(APP_HOMEPAGE));
                self.backend.write_clipboard_text(APP_HOMEPAGE);
                self.about_url_copied = true;
                Task::perform(tokio::time::sleep(Duration::from_millis(1800)), |_| {
                    Message::AboutCopyReset(true)
                })
            }
            Message::AboutCopyEnv => {
                self.clipboard_manager
                    .suppress_next_hash(compute_text_hash(&self.about_env_info));
                self.backend.write_clipboard_text(&self.about_env_info);
                self.about_env_copied = true;
                Task::perform(tokio::time::sleep(Duration::from_millis(1800)), |_| {
                    Message::AboutCopyReset(false)
                })
            }

            // Reminder Picker & Alert actions
            Message::ReminderPresetMinutes(mins) => {
                if let Some(ref mut st) = self.reminder_picker {
                    let dt = Local::now() + chrono::Duration::minutes(mins);
                    st.date_str = dt.format("%Y-%m-%d").to_string();
                    st.time_str = dt.format("%H:%M").to_string();
                    st.error_msg = None;
                }
                Task::none()
            }
            Message::ReminderPresetToday1730 => {
                if let Some(ref mut st) = self.reminder_picker {
                    st.date_str = Local::now().format("%Y-%m-%d").to_string();
                    st.time_str = "17:30".to_string();
                    st.error_msg = None;
                }
                Task::none()
            }
            Message::ReminderPresetTomorrow0900 => {
                if let Some(ref mut st) = self.reminder_picker {
                    let tmr = Local::now() + chrono::Duration::days(1);
                    st.date_str = tmr.format("%Y-%m-%d").to_string();
                    st.time_str = "09:00".to_string();
                    st.error_msg = None;
                }
                Task::none()
            }
            Message::ReminderDateChanged(s) => {
                if let Some(ref mut st) = self.reminder_picker {
                    st.date_str = s;
                    st.error_msg = None;
                }
                Task::none()
            }
            Message::ReminderTimeChanged(s) => {
                if let Some(ref mut st) = self.reminder_picker {
                    st.time_str = s;
                    st.error_msg = None;
                }
                Task::none()
            }
            Message::ReminderRepeatSelected(rule) => {
                if let Some(ref mut st) = self.reminder_picker {
                    st.repeat_rule = rule;
                }
                Task::none()
            }
            Message::ReminderConfirmSet => {
                let Some(st) = self.reminder_picker.as_mut() else {
                    return Task::none();
                };
                let parsed_date = NaiveDate::parse_from_str(st.date_str.trim(), "%Y-%m-%d");
                let parsed_time = NaiveTime::parse_from_str(st.time_str.trim(), "%H:%M");
                let (Ok(d), Ok(t)) = (parsed_date, parsed_time) else {
                    st.error_msg = Some("请输入有效日期(YYYY-MM-DD)与时间(HH:MM)".to_string());
                    return Task::none();
                };
                let ndt = NaiveDateTime::new(d, t);
                let Some(local_dt) = Local.from_local_datetime(&ndt).earliest() else {
                    st.error_msg = Some("无法解析本地时间".to_string());
                    return Task::none();
                };
                let ts_ms = local_dt.timestamp_millis();
                let nid = st.note_id;
                let repeat_rule = st.repeat_rule.clone();

                let _ = self.db.update_note(
                    nid,
                    NoteUpdate {
                        remind_at: Some(ts_ms),
                        remind_repeat: Some(repeat_rule.clone()),
                        ..Default::default()
                    },
                );
                self.notified_reminders.remove(&nid);
                self.stop_flash_for_note(nid);
                self.refresh_note_by_id(nid);
                self.reminder_picker = None;

                let rep_suffix = if repeat_rule != "none" && !repeat_rule.is_empty() {
                    format!("（{}）", remind_repeat_label(&repeat_rule))
                } else {
                    String::new()
                };
                let mut tasks = vec![self.show_toast(format!(
                    "已设置提醒：{}{rep_suffix}",
                    format_remind_short(ts_ms)
                ))];
                if let Some((&wid, _)) = self
                    .windows
                    .iter()
                    .find(|(_, k)| matches!(k, WindowKind::ReminderPicker { .. }))
                {
                    self.windows.remove(&wid);
                    tasks.push(window::close(wid));
                }
                Task::batch(tasks)
            }
            Message::ReminderConfirmClear => {
                let Some(st) = self.reminder_picker.take() else {
                    return Task::none();
                };
                let nid = st.note_id;
                let _ = self.db.update_note(
                    nid,
                    NoteUpdate {
                        clear_remind: true,
                        ..Default::default()
                    },
                );
                self.notified_reminders.remove(&nid);
                self.stop_flash_for_note(nid);
                self.refresh_note_by_id(nid);

                let mut tasks = vec![self.show_toast("已清除便签提醒")];
                if let Some((&wid, _)) = self
                    .windows
                    .iter()
                    .find(|(_, k)| matches!(k, WindowKind::ReminderPicker { .. }))
                {
                    self.windows.remove(&wid);
                    tasks.push(window::close(wid));
                }
                Task::batch(tasks)
            }
            Message::ReminderAlertAcknowledge(nid, wid) => {
                let next_ts = self
                    .db
                    .get_note(nid)
                    .ok()
                    .flatten()
                    .and_then(|n| {
                        let cur = n.remind_at?;
                        compute_next_repeat_ms(cur, &n.remind_repeat, now_ms())
                    });
                if let Some(next_ms) = next_ts {
                    let _ = self.db.update_note(
                        nid,
                        NoteUpdate {
                            remind_at: Some(next_ms),
                            ..Default::default()
                        },
                    );
                } else {
                    let _ = self.db.update_note(
                        nid,
                        NoteUpdate {
                            clear_remind: true,
                            ..Default::default()
                        },
                    );
                }
                self.notified_reminders.remove(&nid);
                self.stop_flash_for_note(nid);
                self.refresh_note_by_id(nid);
                self.active_alerts.remove(&nid);
                self.windows.remove(&wid);
                if let Some(next_ms) = next_ts {
                    Task::batch([
                        window::close(wid),
                        self.show_toast(format!("已确认，下次提醒：{}", format_remind_short(next_ms))),
                    ])
                } else {
                    window::close(wid)
                }
            }
            Message::ReminderAlertStopRepeat(nid, wid) => {
                let _ = self.db.update_note(
                    nid,
                    NoteUpdate {
                        clear_remind: true,
                        ..Default::default()
                    },
                );
                self.notified_reminders.remove(&nid);
                self.stop_flash_for_note(nid);
                self.refresh_note_by_id(nid);
                self.active_alerts.remove(&nid);
                self.windows.remove(&wid);
                Task::batch([window::close(wid), self.show_toast("已停止该周期提醒")])
            }
            Message::ReminderAlertSnooze(nid, mins, wid) => {
                let new_ts = now_ms() + mins * 60 * 1000;
                let _ = self.db.update_note(
                    nid,
                    NoteUpdate {
                        remind_at: Some(new_ts),
                        ..Default::default()
                    },
                );
                self.notified_reminders.remove(&nid);
                self.stop_flash_for_note(nid);
                self.refresh_note_by_id(nid);
                self.active_alerts.remove(&nid);
                self.windows.remove(&wid);
                Task::batch([
                    window::close(wid),
                    self.show_toast(format!("已顺延 {mins} 分钟后提醒")),
                ])
            }
            Message::ReminderAlertOpenNote(nid, wid) => {
                self.stop_flash_for_note(nid);
                self.active_alerts.remove(&nid);
                self.windows.remove(&wid);
                let mut tasks = vec![window::close(wid)];
                if let Ok(Some(note)) = self.db.get_note(nid) {
                    tasks.push(self.open_floating_note(&note, None, None, None));
                    self.save_floating_session();
                }
                Task::batch(tasks)
            }

            // Confirm dialog accepted
            Message::ConfirmAccepted(kind, wid) => {
                self.windows.remove(&wid);
                let close_task = window::close(wid);
                match kind {
                    ConfirmKind::QuitApp => self.quit_application(),
                    ConfirmKind::ClearUnpinnedClipboard => {
                        self.clipboard_manager.clear_unpinned();
                        self.refresh_clipboard();
                        Task::batch([close_task, self.show_toast("已清空未收藏的剪贴板记录")])
                    }
                    ConfirmKind::DeleteNote(nid) => {
                        // Snapshot deleted note for 1-click Undo recovery
                        if let Ok(Some(snap)) = self.db.get_note(nid) {
                            self.last_deleted_note = Some(snap);
                        }
                        let keys: Vec<FloatingKey> = self
                            .floating_notes
                            .keys()
                            .copied()
                            .filter(|k| k.0 == nid)
                            .collect();
                        let mut tasks = vec![close_task];
                        for k in keys {
                            if let Some(rt) = self.floating_notes.remove(&k) {
                                self.windows.remove(&rt.window_id);
                                if let Some(raw_id) = self.window_raw_ids.remove(&rt.window_id) {
                                    self.backend.unregister_own_window(raw_id);
                                }
                                self.window_scales.remove(&rt.window_id);
                                self.pending_x11_show.remove(&rt.window_id);
                                tasks.push(window::close(rt.window_id));
                            }
                        }
                        self.save_floating_session();
                        let _ = self.db.delete_note(nid);
                        self.selected_note_id = None;
                        self.refresh_notes(true);
                        tasks.push(self.show_toast("已删除便签（可在便签页一键撤销）"));
                        Task::batch(tasks)
                    }
                    ConfirmKind::DeleteSnippet(sid, _) => {
                        let _ = self.db.delete_snippet(sid);
                        self.refresh_snippets();
                        Task::batch([close_task, self.show_toast("已删除常用短语")])
                    }
                    ConfirmKind::ImportBackup(src) => match import_backup(&self.db, &src) {
                        Ok(s) => {
                            // Close all stale floating notes & alerts BEFORE restoring session from new DB
                            // so old windows can never overwrite records in the restored database!
                            let mut tasks = vec![close_task];
                            self.preserving_session = true;
                            for (_, rt) in std::mem::take(&mut self.floating_notes) {
                                self.windows.remove(&rt.window_id);
                                if let Some(raw_id) = self.window_raw_ids.remove(&rt.window_id) {
                                    self.backend.unregister_own_window(raw_id);
                                }
                                self.window_scales.remove(&rt.window_id);
                                self.pending_x11_show.remove(&rt.window_id);
                                tasks.push(window::close(rt.window_id));
                            }
                            for (_, aid) in std::mem::take(&mut self.active_alerts) {
                                self.windows.remove(&aid);
                                tasks.push(window::close(aid));
                            }
                            self.notified_reminders.clear();
                            self.last_deleted_note = None;
                            self.reload_all_data();
                            self.preserving_session = false;
                            tasks.extend(self.restore_floating_session());

                            logger::log_info(format!(
                                "Backup restored: clip={} notes={} snippets={} images={}",
                                s.clipboard_count, s.notes_count, s.snippets_count, s.image_files
                            ));
                            self.storage_status = format!(
                                "恢复成功！剪贴板 {} 条、便签 {} 条、短语 {} 条、图片 {} 张",
                                s.clipboard_count, s.notes_count, s.snippets_count, s.image_files
                            );
                            tasks.push(self.show_toast("已成功恢复备份数据并重建悬浮便签"));
                            Task::batch(tasks)
                        }
                        Err(e) => {
                            logger::log_error(format!("Backup restore failed: {e}"));
                            self.storage_status = format!("恢复失败（原数据未变动）：{e}");
                            close_task
                        }
                    },
                }
            }
        }
    }

    fn handle_window_close_request(&mut self, id: window::Id) -> Task<Message> {
        if self.active_drag.is_some_and(|d| d.window_id == id) {
            self.active_drag = None;
        }
        if let Some(raw_id) = self.window_raw_ids.remove(&id) {
            self.backend.unregister_own_window(raw_id);
        }
        self.window_scales.remove(&id);
        self.pending_x11_show.remove(&id);
        if Some(id) == self.main_window_id {
            // Closing main window hides to tray (background keeps running)
            self.save_main_geometry();
            self.main_dock.is_hidden = false;
            self.main_dock.is_focused = false;
            self.main_window_id = None;
            self.windows.remove(&id);
            return window::close(id);
        }
        if let Some(kind) = self.windows.remove(&id) {
            match kind {
                WindowKind::FloatingNote {
                    note_id,
                    todo_item_index,
                } => {
                    let key = (note_id, todo_item_index);
                    self.persist_floating_note(key);
                    self.floating_notes.remove(&key);
                    self.save_floating_session();
                }
                WindowKind::ReminderAlert { note_id } => {
                    self.active_alerts.remove(&note_id);
                }
                WindowKind::ReminderPicker { .. } => {
                    self.reminder_picker = None;
                }
                WindowKind::SnippetEditor { .. } => {
                    self.snippet_editor = None;
                }
                WindowKind::TextPreview { .. } => {
                    self.text_preview = None;
                }
                _ => {}
            }
        }
        window::close(id)
    }

    fn schedule_note_autosave(&mut self) -> Task<Message> {
        self.note_dirty_seq = self.note_dirty_seq.wrapping_add(1);
        let seq = self.note_dirty_seq;
        self.note_save_status = "输入中，即将自动保存...".to_string();
        Task::perform(tokio::time::sleep(Duration::from_millis(300)), move |_| {
            Message::NoteAutoSaveTick(seq)
        })
    }

    fn schedule_floating_autosave(&mut self, key: FloatingKey) -> Task<Message> {
        if let Some(rt) = self.floating_notes.get_mut(&key) {
            rt.dirty_seq = rt.dirty_seq.wrapping_add(1);
            let seq = rt.dirty_seq;
            rt.status_text = "保存中...".to_string();
            return Task::perform(tokio::time::sleep(Duration::from_millis(300)), move |_| {
                Message::FloatingAutoSaveTick(key, seq)
            });
        }
        Task::none()
    }

    fn open_single_todo(&mut self, note_id: i64, item_index: usize) -> Task<Message> {
        let Ok(Some(note)) = self.db.get_note(note_id) else {
            return Task::none();
        };
        let items = parse_todo_markdown(&note.content);
        if note.note_type != "todo" || item_index >= items.len() {
            return Task::none();
        }
        let already = self.floating_notes.contains_key(&(note.id, Some(item_index)));
        let step = if already {
            None
        } else {
            Some(self.floating_notes.len())
        };
        let t = self.open_floating_note(&note, Some(item_index), None, step);
        if !already {
            self.save_floating_session();
            return Task::batch([t, self.show_toast("已将单条待办拆出为桌面便签")]);
        }
        t
    }

    fn split_note_todos(&mut self, note_id: i64) -> Task<Message> {
        let Ok(Some(note)) = self.db.get_note(note_id) else {
            return Task::none();
        };
        if note.note_type != "todo" {
            return Task::none();
        }
        let items = parse_todo_markdown(&note.content);
        let pending: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, (checked, _))| !checked)
            .map(|(i, _)| i)
            .collect();
        if pending.is_empty() {
            return self.show_toast("当前待办均已完成，无未完成事项可拆出");
        }
        let mut tasks = Vec::new();
        let mut newly = 0usize;
        let base_step = self.floating_notes.len();
        for (offset, idx) in pending.into_iter().enumerate() {
            let already = self.floating_notes.contains_key(&(note.id, Some(idx)));
            tasks.push(self.open_floating_note(
                &note,
                Some(idx),
                None,
                if already { None } else { Some(base_step + offset) },
            ));
            if !already {
                newly += 1;
            }
        }
        if newly > 0 {
            self.save_floating_session();
            tasks.push(self.show_toast(format!("已拆出 {newly} 张独立待办便签")));
        } else {
            tasks.push(self.show_toast("未完成待办均已在桌面展开"));
        }
        Task::batch(tasks)
    }

    fn stop_flash_for_note(&mut self, note_id: i64) {
        for rt in self.floating_notes.values_mut() {
            if rt.note_id == note_id {
                rt.flashing = false;
                rt.flash_phase = false;
            }
        }
    }

    fn refresh_note_by_id(&mut self, note_id: i64) {
        if let Ok(Some(fresh)) = self.db.get_note(note_id) {
            if let Some(slot) = self.notes.iter_mut().find(|n| n.id == note_id) {
                *slot = fresh.clone();
            }
            if self.selected_note_id == Some(note_id) {
                self.note_save_status = match fresh.remind_at {
                    Some(ts) => format!("已自动保存 · 提醒 {}", format_remind_short(ts)),
                    None => "已自动保存".to_string(),
                };
            }
            self.sync_floating_from_db(note_id, None);
        }
    }

    fn reload_all_data(&mut self) {
        self.theme_key = AppThemeKey::from_key(&self.db.get_setting("theme", "warm_yellow"));
        self.opacity_pct = self.db.get_int_setting("opacity", 96).clamp(50, 100) as u32;
        self.reminder_sound = self.db.get_bool_setting("reminder_sound", true);
        self.edge_dock_enabled =
            self.caps.supports_edge_docking && self.db.get_bool_setting("edge_dock_enabled", true);
        self.edge_hide_delay_ms = self.db.get_int_setting("edge_hide_delay_ms", 500).clamp(150, 3000);
        self.auto_paste =
            self.caps.supports_auto_paste && self.db.get_bool_setting("auto_paste", false);
        self.auto_hide_on_paste = self.db.get_bool_setting("auto_hide_on_paste", false);
        self.max_history_items = self.db.get_int_setting("max_history_items", 500).clamp(50, 5000);
        self.expire_days = self.db.get_int_setting("expire_days", 0).clamp(0, 3650);
        self.clip_visible_limit = CLIP_PAGE_SIZE;
        self.clip_selected_idx = None;
        self.thumb_cache.clear();
        self.refresh_clipboard();
        self.refresh_notes(true);
        self.refresh_snippets();
    }

    fn read_current_clipboard_text(&self) -> Option<String> {
        if let Some(ClipboardPayload::Text(t)) = self.backend.sync_clipboard_now() {
            return Some(t);
        }
        self.clip_items
            .iter()
            .find(|i| i.content_type == "text")
            .map(|i| i.text_content.clone())
    }

    fn copy_toolbox_text(&mut self, txt: &str, label: &str) -> Task<Message> {
        if txt.is_empty() {
            return self.show_toast(format!("{label}为空"));
        }
        self.clipboard_manager
            .suppress_next_hash(compute_text_hash(txt));
        self.backend.write_clipboard_text(txt);
        self.show_toast(format!("已复制{label}到剪贴板"))
    }

    // ------------------------------------------------------------------
    // Views
    // ------------------------------------------------------------------
    fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        let p = self.theme_key.palette();
        match self.windows.get(&window_id) {
            Some(WindowKind::Main) => self.view_main_window(window_id, p),
            Some(WindowKind::FloatingNote {
                note_id,
                todo_item_index,
            }) => {
                if let Some(rt) = self.floating_notes.get(&(*note_id, *todo_item_index)) {
                    floating_note::view(
                        rt,
                        self.is_wayland(),
                        self.supports_transparent_surface(),
                        self.supports_rounded_corners(),
                    )
                } else {
                    space().into()
                }
            }
            Some(WindowKind::Settings) => dialogs::view_settings(
                p,
                window_id,
                &self.caps,
                self.supports_transparent_surface(),
                self.theme_key,
                self.opacity_pct,
                self.autostart_enabled,
                self.reminder_sound,
                &self.hotkey_draft,
                &self.hotkey_feedback,
                &self.toggle_cmd,
                self.edge_dock_enabled,
                self.edge_hide_delay_ms,
                self.auto_paste,
                self.auto_hide_on_paste,
                self.max_history_items,
                self.expire_days,
                &self.data_dir_display,
                &self.storage_status,
            ),
            Some(WindowKind::About) => dialogs::view_about(
                p,
                window_id,
                &self.about_env_info,
                self.about_url_copied,
                self.about_env_copied,
                self.about_qr_handle.as_ref(),
            ),
            Some(WindowKind::ReminderPicker { .. }) => {
                if let Some(ref st) = self.reminder_picker {
                    dialogs::view_reminder_picker(p, window_id, st)
                } else {
                    space().into()
                }
            }
            Some(WindowKind::ReminderAlert { note_id }) => {
                if let Some(note) = self.notes.iter().find(|n| n.id == *note_id) {
                    dialogs::view_reminder_alert(p, window_id, note)
                } else {
                    space().into()
                }
            }
            Some(WindowKind::SnippetEditor { .. }) => {
                if let Some(ref st) = self.snippet_editor {
                    dialogs::view_snippet_editor(p, window_id, st, &self.snippet_groups)
                } else {
                    space().into()
                }
            }
            Some(WindowKind::ImagePreview { path, .. }) => {
                dialogs::view_image_preview(p, window_id, path)
            }
            Some(WindowKind::TextPreview { .. }) => {
                if let Some(ref st) = self.text_preview {
                    dialogs::view_text_preview(p, window_id, st)
                } else {
                    space().into()
                }
            }
            Some(WindowKind::Confirm(kind)) => {
                dialogs::view_confirm(p, window_id, kind, self.floating_notes.len())
            }
            None => space().into(),
        }
    }

    fn view_main_window(&self, win_id: window::Id, p: ThemePalette) -> Element<'_, Message> {
        // Slim glowing hover strip when edge-docked & hidden
        if self.main_dock.is_hidden {
            return mouse_area(
                container(space().width(Length::Fill).height(Length::Fill))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(edge_hidden_style(p)),
            )
            .on_enter(Message::MainWindowHoverEnter)
            .on_press(Message::MainWindowHoverEnter)
            .into();
        }

        let opacity = if self.supports_transparent_surface() {
            (self.opacity_pct as f32 / 100.0).clamp(0.5, 1.0)
        } else {
            1.0
        };
        let rounded = self.supports_rounded_corners();

        // Status badge
        let (badge_txt, badge_bg, badge_fg) = if self.is_paused {
            ("已暂停", p.badge_paused_bg, p.badge_paused_fg)
        } else if !self.is_bg_active {
            ("激活同步", p.badge_degraded_bg, p.badge_degraded_fg)
        } else {
            ("监听中", p.badge_active_bg, p.badge_active_fg)
        };

        let pause_icon = if self.is_paused { "play" } else { "pause" };
        let pause_color = if self.is_paused { "#FFFFFF" } else { p.icon_hex };
        let pin_icon = if self.always_on_top {
            "pin_filled"
        } else {
            "pin"
        };
        let pin_color = if self.always_on_top {
            "#FFFFFF"
        } else {
            p.icon_hex
        };

        let drag_title = mouse_area(
            row![
                app_svg_icon(self.is_paused, 18.0),
                text(APP_DISPLAY_NAME).size(13),
                container(text(badge_txt).size(10.5))
                    .padding([1, 6])
                    .style(badge_style(badge_bg, badge_fg)),
                space::horizontal(),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .on_press(Message::DragWindow(win_id))
        .interaction(iced::mouse::Interaction::Grab);

        let mut title_btns = Row::new().spacing(2).align_y(Alignment::Center);
        title_btns = title_btns.push(
            button(ui_svg_icon(pause_icon, pause_color, 15.0))
                .padding(5)
                .style(title_btn_style(p, self.is_paused, false))
                .on_press(Message::TogglePause),
        );
        if !self.is_wayland() {
            title_btns = title_btns.push(
                button(ui_svg_icon(pin_icon, pin_color, 15.0))
                    .padding(5)
                    .style(title_btn_style(p, self.always_on_top, false))
                    .on_press(Message::ToggleMainPin),
            );
        }
        title_btns = title_btns.push(
            button(ui_svg_icon("settings", p.icon_hex, 15.0))
                .padding(5)
                .style(title_btn_style(p, false, false))
                .on_press(Message::OpenSettings),
        );
        title_btns = title_btns.push(
            button(ui_svg_icon("minimize", p.icon_hex, 15.0))
                .padding(5)
                .style(title_btn_style(p, false, false))
                .on_press(Message::HideMainToTray),
        );
        title_btns = title_btns.push(
            button(ui_svg_icon("close", p.icon_hex, 15.0))
                .padding(5)
                .style(title_btn_style(p, false, true))
                .on_press(Message::HideMainToTray),
        );

        let title_bar = container(
            row![drag_title, title_btns]
                .spacing(4)
                .align_y(Alignment::Center),
        )
        .padding([5, 8])
        .height(Length::Fixed(38.0))
        .width(Length::Fill)
        .style(title_bar_style(p, opacity, rounded));

        // 4-Tab Nav Bar
        let tabs = [
            (ActiveTab::Clipboard, "剪贴板"),
            (ActiveTab::Notes, "便签/待办"),
            (ActiveTab::Snippets, "常用短语"),
            (ActiveTab::Toolbox, "工具箱"),
        ];
        let mut tab_row = Row::new().spacing(2).padding([2, 4]);
        for (tk, label) in tabs {
            tab_row = tab_row.push(
                button(container(text(label).size(12.5)).center_x(Length::Fill))
                    .width(Length::FillPortion(1))
                    .padding([6, 4])
                    .style(tab_btn_style(p, self.active_tab == tk))
                    .on_press(Message::SwitchTab(tk)),
            );
        }
        let tab_bar = container(tab_row)
            .width(Length::Fill)
            .style(tab_bar_style(p, opacity));

        // Active Tab Content
        let tab_content: Element<'_, Message> = match self.active_tab {
            ActiveTab::Clipboard => clipboard_tab::view(
                p,
                &self.clip_items,
                self.clip_total_count,
                self.clip_visible_limit,
                self.clip_selected_idx,
                &self.clip_search,
                self.clip_filter,
                self.is_bg_active,
                &self.status_note,
                &self.thumb_cache,
            ),
            ActiveTab::Notes => {
                let sel_note = self
                    .selected_note_id
                    .and_then(|id| self.notes.iter().find(|n| n.id == id));
                notes_tab::view(
                    p,
                    &self.notes,
                    &self.note_search,
                    sel_note,
                    &self.note_title_draft,
                    &self.note_text_content,
                    &self.note_todo_rows,
                    &self.note_new_todo_input,
                    &self.note_save_status,
                    self.last_deleted_note.as_ref().map(|n| n.title.as_str()),
                )
            }
            ActiveTab::Snippets => snippets_tab::view(
                p,
                &self.snippets,
                &self.snippet_groups,
                &self.snippet_group,
                &self.snippet_search,
            ),
            ActiveTab::Toolbox => toolbox_tab::view(
                p,
                self.toolbox_tab,
                &self.wash_input,
                &self.wash_output,
                self.wash_cjk_spaces,
                self.wash_para_gap,
                &self.wash_stats,
                &self.rmb_input,
                &self.rmb_display,
                &self.mask_input,
                &self.mask_output,
                &self.mask_info,
                &self.stats_input,
                self.stats_val,
            ),
        };

        // Crisp 1px bottom dividers matching Python QSS (no outer double border, no 4px inset gap!)
        let title_divider = container(space().width(Length::Fill).height(Length::Fixed(1.0)))
            .width(Length::Fill)
            .style(divider_style(p.title_border, opacity));
        let tab_divider = container(space().width(Length::Fill).height(Length::Fixed(1.0)))
            .width(Length::Fill)
            .style(divider_style(p.tab_border, opacity));

        let framed = container(
            column![title_bar, title_divider, tab_bar, tab_divider, tab_content]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(1)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(root_container_style(p, opacity, rounded));

        // Transparent 8-way frameless resize edge overlay (zero layout inset / zero backing gap!)
        let resize_overlay = column![
            row![
                mouse_area(space().width(Length::Fixed(10.0)).height(Length::Fixed(4.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::NorthWest))
                    .interaction(iced::mouse::Interaction::ResizingDiagonallyDown),
                mouse_area(space().width(Length::Fill).height(Length::Fixed(4.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::North))
                    .interaction(iced::mouse::Interaction::ResizingVertically),
                mouse_area(space().width(Length::Fixed(10.0)).height(Length::Fixed(4.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::NorthEast))
                    .interaction(iced::mouse::Interaction::ResizingDiagonallyUp),
            ],
            row![
                mouse_area(space().width(Length::Fixed(4.0)).height(Length::Fill))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::West))
                    .interaction(iced::mouse::Interaction::ResizingHorizontally),
                space().width(Length::Fill).height(Length::Fill),
                mouse_area(space().width(Length::Fixed(4.0)).height(Length::Fill))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::East))
                    .interaction(iced::mouse::Interaction::ResizingHorizontally),
            ]
            .height(Length::Fill),
            row![
                mouse_area(space().width(Length::Fixed(10.0)).height(Length::Fixed(5.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::SouthWest))
                    .interaction(iced::mouse::Interaction::ResizingDiagonallyUp),
                mouse_area(space().width(Length::Fill).height(Length::Fixed(5.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::South))
                    .interaction(iced::mouse::Interaction::ResizingVertically),
                mouse_area(space().width(Length::Fixed(12.0)).height(Length::Fixed(5.0)))
                    .on_press(Message::DragResizeWindow(win_id, window::Direction::SouthEast))
                    .interaction(iced::mouse::Interaction::ResizingDiagonallyDown),
            ],
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        let with_resize: Element<'_, Message> = stack![framed, resize_overlay].into();

        let with_hover = mouse_area(with_resize)
            .on_enter(Message::MainWindowHoverEnter)
            .on_exit(Message::MainWindowHoverExit);

        if let Some(ref toast_msg) = self.toast_text {
            let toast_pill = container(
                container(text(toast_msg).size(12))
                    .padding([6, 14])
                    .style(toast_style()),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .padding(iced::Padding {
                top: 0.0,
                right: 16.0,
                bottom: 20.0,
                left: 16.0,
            });
            stack![with_hover, toast_pill].into()
        } else {
            with_hover.into()
        }
    }
}

trait CopiedOrCloned<T> {
    fn copied_or_cloned(self) -> Option<T>;
}

impl<T: Clone> CopiedOrCloned<T> for Option<&T> {
    fn copied_or_cloned(self) -> Option<T> {
        self.cloned()
    }
}

/// Async stream bridging background platform events (clipboard/hotkey/tray) and IPC commands into iced.
fn platform_and_ipc_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(
        64,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let receivers = EVENT_RX_SLOT
                .get()
                .and_then(|m| m.lock().unwrap().take());
            let Some((mut plat_rx, mut ipc_rx)) = receivers else {
                std::future::pending::<()>().await;
                return;
            };
            loop {
                tokio::select! {
                    Some(ev) = plat_rx.recv() => {
                        let _ = output.send(Message::PlatformEvent(ev)).await;
                    }
                    Some(cmd) = ipc_rx.recv() => {
                        let _ = output.send(Message::IpcCommand(cmd)).await;
                    }
                    else => break,
                }
            }
        },
    )
}

#[cfg(test)]
mod editor_scroll_tests {
    use super::*;
    use crate::ui::theme::{ScrollableEditorColors, scrollable_text_editor};
    use iced::advanced::widget::{Operation, Tree};
    use iced::advanced::{Clipboard, Layout, Shell, layout, mouse};
    use iced::widget::{container, mouse_area, stack, text_editor};
    use std::time::Instant;

    struct DummyClipboard;
    impl Clipboard for DummyClipboard {
        fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
    }

    struct FocusAll;
    impl Operation<()> for FocusAll {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
            operate(self);
        }
        fn focusable(
            &mut self,
            _id: Option<&iced::widget::Id>,
            _bounds: iced::Rectangle,
            state: &mut dyn iced::advanced::widget::operation::Focusable,
        ) {
            state.focus();
        }
    }

    struct ReadScroll {
        y: f32,
        vp_h: f32,
        content_h: f32,
    }
    impl Operation<()> for ReadScroll {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            _id: Option<&iced::widget::Id>,
            bounds: iced::Rectangle,
            content_bounds: iced::Rectangle,
            translation: iced::Vector,
            _state: &mut dyn iced::advanced::widget::operation::Scrollable,
        ) {
            self.y = translation.y;
            self.vp_h = bounds.height;
            self.content_h = content_bounds.height;
        }
    }

    #[test]
    fn test_auto_follow_caret_scroll_enter_and_wrapped_paragraph() {
        let p = AppThemeKey::WarmYellow.palette();
        let renderer = iced::Renderer::new(iced::Font::DEFAULT, iced::Pixels(14.0));
        let size = iced::Size::new(300.0, 180.0);
        let limits = layout::Limits::new(iced::Size::ZERO, size);
        let vp_rect = iced::Rectangle::with_size(size);

        fn make_el<'a>(c: &'a text_editor::Content, p: ThemePalette) -> Element<'a, Message> {
            let ed_id = iced::widget::Id::new("main_note_editor");
            let sc_id = iced::widget::Id::new("main_note_scroll");
            let body = scrollable_text_editor(
                c,
                "",
                13.0,
                Length::Fill,
                ScrollableEditorColors::from_palette(p),
                Some(ed_id.clone()),
                Some(sc_id),
                Message::NoteTextAction,
                Some(Message::FocusTextEditor(ed_id)),
                None,
            );
            mouse_area(stack![container(body).width(Length::Fill).height(Length::Fill)]).into()
        }

        // Case 1: Single long wrapped Chinese paragraph (400 chars -> ~20 visual lines).
        // Pressing Enter near the top must NOT jump to the last line!
        let long_para = "这是一段用于测试自动折行与回车跟随滚动的长便签内容。".repeat(16);
        let mut content = text_editor::Content::with_text(&long_para);
        let mut el = make_el(&content, p);
        let mut tree = Tree::new(&el);
        let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        el.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut FocusAll);
        drop(el);

        // Move right 10 chars (still on top visual row) and press Enter
        for _ in 0..10 {
            content.perform(text_editor::Action::Move(text_editor::Motion::Right));
        }
        content.perform(text_editor::Action::Edit(text_editor::Edit::Enter));

        let mut el = make_el(&content, p);
        tree.diff(&el);
        let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let mut msgs = Vec::new();
        let mut shell = Shell::new(&mut msgs);
        let mut cb = DummyClipboard;
        let redraw = iced::Event::Window(iced::window::Event::RedrawRequested(Instant::now()));
        el.as_widget_mut().update(
            &mut tree,
            &redraw,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &renderer,
            &mut cb,
            &mut shell,
            &vp_rect,
        );
        let mut r1 = ReadScroll { y: -1.0, vp_h: 0.0, content_h: 0.0 };
        el.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut r1);
        drop(el);
        assert!(
            r1.content_h > r1.vp_h + 100.0,
            "wrapped paragraph should overflow viewport: {:?}",
            (r1.vp_h, r1.content_h)
        );
        assert!(
            r1.y <= 5.0,
            "Enter near top of wrapped paragraph must NOT jump to end! got y={}",
            r1.y
        );

        // Case 2: Keep pressing Enter 15 times so the caret pushes past the bottom of viewport.
        // Viewport must smoothly follow the caret WITHOUT jumping all the way to max_scroll!
        for _ in 0..15 {
            content.perform(text_editor::Action::Edit(text_editor::Edit::Enter));
            let mut el = make_el(&content, p);
            tree.diff(&el);
            let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
            let mut msgs = Vec::new();
            let mut shell = Shell::new(&mut msgs);
            el.as_widget_mut().update(
                &mut tree,
                &redraw,
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &renderer,
                &mut cb,
                &mut shell,
                &vp_rect,
            );
            drop(el);
        }
        let mut el = make_el(&content, p);
        tree.diff(&el);
        let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let mut r2 = ReadScroll { y: -1.0, vp_h: 0.0, content_h: 0.0 };
        el.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut r2);
        let max_scroll = (r2.content_h - r2.vp_h).max(0.0);
        assert!(
            r2.y > 50.0 && r2.y < max_scroll - 50.0,
            "15 Enters in middle should scroll smoothly with caret (not stuck at 0, not jumped to max_scroll): y={} max_scroll={}",
            r2.y,
            max_scroll
        );
        drop(el);

        // Case 3: Move to DocumentEnd and press Enter -> must scroll to bottom!
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        content.perform(text_editor::Action::Edit(text_editor::Edit::Enter));
        let mut el = make_el(&content, p);
        tree.diff(&el);
        let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let mut msgs = Vec::new();
        let mut shell = Shell::new(&mut msgs);
        el.as_widget_mut().update(
            &mut tree,
            &redraw,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &renderer,
            &mut cb,
            &mut shell,
            &vp_rect,
        );
        let mut r3 = ReadScroll { y: -1.0, vp_h: 0.0, content_h: 0.0 };
        el.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut r3);
        let max_scroll3 = (r3.content_h - r3.vp_h).max(0.0);
        assert!(
            (r3.y - max_scroll3).abs() <= 15.0,
            "Enter at DocumentEnd must follow caret to bottom: y={} max_scroll={}",
            r3.y,
            max_scroll3
        );
        drop(el);

        // Case 4: Move to DocumentStart -> must scroll back up to top (y == 0)!
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentStart));
        let mut el = make_el(&content, p);
        tree.diff(&el);
        let node = el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let mut msgs = Vec::new();
        let mut shell = Shell::new(&mut msgs);
        el.as_widget_mut().update(
            &mut tree,
            &redraw,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &renderer,
            &mut cb,
            &mut shell,
            &vp_rect,
        );
        let mut r4 = ReadScroll { y: -1.0, vp_h: 0.0, content_h: 0.0 };
        el.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut r4);
        assert!(
            r4.y <= 5.0,
            "Move to DocumentStart must follow caret back to top: y={}",
            r4.y
        );
    }
}

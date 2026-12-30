//! 剪笺 (jian-note) — Rust Native Edition
//! Pure-offline, zero-dependency, pure-CPU tiny-skia rendering, X11/Wayland dual-mode desktop tool.

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

pub mod core;
pub mod platform;
pub mod ui;

use crate::core::app_info::{APP_DISPLAY_NAME, APP_NAME, APP_VERSION, resolve_data_dir};
use crate::core::clipboard_manager::ClipboardManager;
use crate::core::database::Database;
use crate::core::ipc::{IpcCommand, build_ipc_server_name, send_ipc_command, start_ipc_server};
use crate::core::logger;
use crate::platform::create_platform_backend;
use crate::ui::{BootConfig, run_daemon};
use clap::Parser;
use tokio::sync::mpsc;

#[derive(Parser, Debug)]
#[command(
    name = "jian-note",
    about = "剪笺 — 纯离线桌面剪贴板、悬浮便签与公文效率工具（Rust 原生零依赖版）",
    disable_version_flag = true
)]
struct CliArgs {
    /// 单实例唤醒或隐藏主窗口（适用于系统快捷键与 Wayland 环境）
    #[arg(long)]
    toggle: bool,

    /// 强制纯 CPU 软件渲染兜底（Rust 版默认已启用 tiny-skia 纯 CPU 软件渲染，此参数保持兼容）
    #[arg(long)]
    software: bool,

    /// 启动后直接最小化驻留系统托盘
    #[arg(long)]
    minimized: bool,

    /// 指定自定义本地数据存储目录（覆盖默认路径）
    #[arg(long = "data-dir")]
    data_dir: Option<String>,

    /// 显示程序版本信息并退出
    #[arg(long)]
    version: bool,
}

#[cfg(target_os = "windows")]
fn show_windows_fatal_dialog(title: &str, body: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let t: Vec<u16> = OsStr::new(title).encode_wide().chain(std::iter::once(0)).collect();
    let b: Vec<u16> = OsStr::new(body).encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), b.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

fn main() -> std::process::ExitCode {
    let args = CliArgs::parse();

    if args.version {
        println!("{APP_DISPLAY_NAME} ({APP_NAME}) v{APP_VERSION} [Rust/tiny-skia]");
        return std::process::ExitCode::SUCCESS;
    }

    // Rust build uses pure-CPU tiny-skia unconditionally; also set env hint for consistency.
    if args.software {
        // SAFETY: called at process startup before spawning worker threads.
        unsafe {
            std::env::set_var("ICED_BACKEND", "tiny-skia");
        }
    }

    let data_dir = resolve_data_dir(args.data_dir.as_deref());
    let server_name = build_ipc_server_name(&data_dir);

    // Single-instance check: forward --toggle or SHOW to existing instance via local IPC
    let ipc_cmd = if args.toggle {
        IpcCommand::Toggle
    } else {
        IpcCommand::Show
    };
    if send_ipc_command(&server_name, ipc_cmd) {
        return std::process::ExitCode::SUCCESS;
    }

    logger::init_log_dir(&data_dir);
    logger::log_info(format!(
        "Startup {APP_NAME} v{APP_VERSION} ({}/{}) data_dir={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        data_dir.display()
    ));

    let (ipc_tx, ipc_rx) = mpsc::unbounded_channel();
    let ipc_guard = start_ipc_server(&server_name, ipc_tx.clone());

    let db = match Database::open_at(&data_dir) {
        Ok(d) => d,
        Err(e) => {
            let msg = format!("无法初始化本地数据库（{}）：{e}", data_dir.display());
            logger::log_error(format!("Database init failed: {e}"));
            eprintln!("{msg}");
            #[cfg(target_os = "windows")]
            show_windows_fatal_dialog("剪笺启动失败", &msg);
            return std::process::ExitCode::FAILURE;
        }
    };

    let clipboard_manager = ClipboardManager::new(db.clone());
    let (plat_tx, plat_rx) = mpsc::unbounded_channel();
    let backend = create_platform_backend(plat_tx);
    let caps = backend.capabilities();
    logger::log_info(format!(
        "Platform={} session={} compositor={} bg_clip={}",
        caps.platform_name,
        caps.session_type,
        caps.has_compositor,
        caps.supports_background_clipboard
    ));

    let config = BootConfig {
        db,
        clipboard_manager,
        backend,
        platform_rx: plat_rx,
        ipc_rx,
        ipc_tx,
        _ipc_guard: ipc_guard,
        start_minimized: args.minimized,
    };

    match run_daemon(config) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            let msg = format!("程序运行异常：{e}");
            logger::log_error(format!("Daemon exited with error: {e}"));
            eprintln!("{msg}");
            #[cfg(target_os = "windows")]
            show_windows_fatal_dialog("剪笺运行异常", &msg);
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use crate::core::database::{Database, NoteUpdate};
    use crate::core::text_tools::{
        parse_todo_markdown, serialize_todo_markdown, summarize_note_for_alert,
    };
    use crate::platform::icon_gen::render_app_icon_rgba;
    use crate::platform::normalize_image_to_png;
    use crate::ui::messages::FloatingSessionState;
    use crate::ui::theme::{AppThemeKey, detect_preferred_sc_font, is_dark_hex};
    use tempfile::TempDir;

    #[test]
    fn test_todo_markdown_and_reminder_summary() {
        let md = "- [ ] 核对报销单\n- [x] 备份数据\n* [ ] 提交周报\n普通行";
        let items = parse_todo_markdown(md);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], (false, "核对报销单".into()));
        assert_eq!(items[1], (true, "备份数据".into()));
        assert_eq!(items[2], (false, "提交周报".into()));
        assert_eq!(items[3], (false, "普通行".into()));

        let back = serialize_todo_markdown(&items);
        assert!(back.contains("- [ ] 核对报销单"));
        assert!(back.contains("- [x] 备份数据"));

        let tmp = TempDir::new().unwrap();
        let db = Database::open_at(tmp.path().join("d")).unwrap();
        let note = db
            .create_note("提醒测试", &back, "todo", "#E8F5E9", false, Some(1000))
            .unwrap();
        let due = db.list_due_reminders(Some(2000)).unwrap();
        assert!(due.iter().any(|n| n.id == note.id));
        let summary = summarize_note_for_alert(&note);
        assert!(summary.contains("[ ] 核对报销单"));
        assert!(!summary.contains("备份数据"));

        db.update_note(
            note.id,
            NoteUpdate {
                clear_remind: true,
                ..Default::default()
            },
        )
        .unwrap();
        let due2 = db.list_due_reminders(Some(2000)).unwrap();
        assert!(!due2.iter().any(|n| n.id == note.id));
    }

    #[test]
    fn test_theme_font_icon_and_image_decode() {
        assert_eq!(AppThemeKey::from_key("dark"), AppThemeKey::Dark);
        assert!(AppThemeKey::Dark.is_dark());
        assert!(is_dark_hex("#2D3139"));
        assert!(!is_dark_hex("#FFF9C4"));

        // Verify preferred SC font detection never panics
        let _font = detect_preferred_sc_font();

        // Verify procedural sticky-note icon has visible pixels & encodes cleanly to PNG
        let rgba = render_app_icon_rgba(false, 32);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(rgba.chunks_exact(4).any(|px| px[3] == 255));

        let img = image::RgbaImage::from_raw(32, 32, rgba).unwrap();
        let mut png_buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png_buf, image::ImageFormat::Png).unwrap();
        let (norm, w, h) = normalize_image_to_png(&png_buf.into_inner()).unwrap();
        assert_eq!((w, h), (32, 32));
        assert!(norm.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Verify embedded WeChat OA QR code JPEG decodes cleanly
        let qr_bytes = include_bytes!("../assets/wechat_qr.jpg");
        let qr_img = image::load_from_memory(qr_bytes).expect("embedded wechat_qr.jpg must decode");
        assert!(qr_img.width() >= 100 && qr_img.height() >= 100);

        // Verify repeating reminder schedule calculation
        let base_ms = 1_735_689_600_000i64;
        assert!(crate::core::database::compute_next_repeat_ms(base_ms, "none", base_ms).is_none());
        let daily = crate::core::database::compute_next_repeat_ms(base_ms, "daily", base_ms).unwrap();
        assert!(daily > base_ms);
        let weekly = crate::core::database::compute_next_repeat_ms(base_ms, "weekly", base_ms).unwrap();
        assert!(weekly > daily);
        let monthly = crate::core::database::compute_next_repeat_ms(base_ms, "monthly", base_ms).unwrap();
        assert!(monthly > weekly);
        let weekdays = crate::core::database::compute_next_repeat_ms(base_ms, "weekdays", base_ms).unwrap();
        assert!(weekdays > base_ms);

        // Verify FloatingSessionState JSON schema stays backwards-compatible with Python & supports docked_edge
        let st = FloatingSessionState {
            note_id: 7,
            todo_item_index: Some(2),
            x: 120,
            y: 240,
            w: 240,
            h: 140,
            always_on_top: true,
            opacity_idx: 1,
            docked_edge: Some(crate::ui::messages::DockedEdge::Right),
        };
        let raw = serde_json::to_string(&st).unwrap();
        let back: FloatingSessionState = serde_json::from_str(&raw).unwrap();
        assert_eq!(back.note_id, 7);
        assert_eq!(back.todo_item_index, Some(2));
        assert_eq!(back.opacity_idx, 1);
        assert_eq!(back.docked_edge, Some(crate::ui::messages::DockedEdge::Right));

        // Legacy Python JSON without `docked_edge` must still deserialize cleanly
        let legacy = r#"{"note_id":9,"todo_item_index":null,"x":50,"y":60,"w":260,"h":240,"always_on_top":true,"opacity_idx":0}"#;
        let back_legacy: FloatingSessionState = serde_json::from_str(legacy).unwrap();
        assert_eq!(back_legacy.note_id, 9);
        assert_eq!(back_legacy.docked_edge, None);
    }
}

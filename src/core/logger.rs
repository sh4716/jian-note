//! Lightweight rolling local diagnostic logger (strictly sanitized — NEVER logs user text/clipboard/notes).
//! Rotates automatically at 1 MB into `xinchuang-note.log` + `xinchuang-note.log.1`.

use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

const MAX_LOG_BYTES: u64 = 1024 * 1024; // 1 MB
const LOG_FILENAME: &str = "xinchuang-note.log";

static LOG_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<PathBuf>> {
    LOG_DIR.get_or_init(|| Mutex::new(None))
}

/// Initialize (or re-point after data_dir relocation) the rolling diagnostic log directory.
pub fn init_log_dir(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    if let Ok(mut g) = slot().lock() {
        *g = Some(dir);
    }
}

pub fn current_log_dir() -> Option<PathBuf> {
    slot().lock().ok().and_then(|g| g.clone())
}

fn write_line(level: &str, msg: &str) {
    let Some(dir) = current_log_dir() else {
        return;
    };
    let path = dir.join(LOG_FILENAME);
    if let Ok(meta) = fs::metadata(&path)
        && meta.len() >= MAX_LOG_BYTES
    {
        let backup = dir.join(format!("{LOG_FILENAME}.1"));
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(&path, &backup);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
        let sanitized = msg.replace(['\r', '\n'], " ");
        let _ = writeln!(file, "[{ts}] [{level}] {sanitized}");
    }
}

pub fn log_info(msg: impl AsRef<str>) {
    write_line("INFO", msg.as_ref());
}

pub fn log_warn(msg: impl AsRef<str>) {
    write_line("WARN", msg.as_ref());
}

pub fn log_error(msg: impl AsRef<str>) {
    write_line("ERROR", msg.as_ref());
}

/// Open a local directory in the OS file manager (Explorer on Windows, xdg-open on Linux).
pub fn open_directory_in_shell(dir: &Path) -> bool {
    let _ = fs::create_dir_all(dir);
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe")
            .arg(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
}

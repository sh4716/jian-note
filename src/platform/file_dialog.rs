//! Zero-GTK cross-platform file/folder dialogs:
//! - Windows: native Win32 IFileDialog via `rfd`
//! - Linux: pure-Rust xdg-desktop-portal via `rfd` -> automatic fallback to `zenity` / `kdialog`
//!   (critical for older UOS 1043 / 1060 systems that may not run xdg-desktop-portal!)

use std::path::{Path, PathBuf};

pub fn pick_directory(title: &str, initial_dir: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .pick_folder()
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(p) = linux_cli_pick_directory(title, initial_dir) {
            return Some(p);
        }
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .pick_folder()
    }
}

pub fn pick_save_zip(title: &str, default_dir: &Path, default_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("ZIP 备份文件", &["zip"])
            .save_file()
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(p) = linux_cli_save_zip(title, default_dir, default_name) {
            return Some(p);
        }
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("ZIP 备份文件", &["zip"])
            .save_file()
    }
}

pub fn pick_open_zip(title: &str, initial_dir: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .add_filter("ZIP 备份文件", &["zip"])
            .pick_file()
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(p) = linux_cli_open_zip(title, initial_dir) {
            return Some(p);
        }
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .add_filter("ZIP 备份文件", &["zip"])
            .pick_file()
    }
}

pub fn pick_save_markdown(title: &str, default_dir: &Path, default_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("Markdown / 文本文件", &["md", "txt"])
            .save_file()
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(p) = linux_cli_save_markdown(title, default_dir, default_name) {
            return Some(p);
        }
        rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("Markdown / 文本文件", &["md", "txt"])
            .save_file()
    }
}

#[cfg(target_os = "linux")]
fn which_cmd(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// On Linux: prefer xdg-desktop-portal if Wayland or portal is running, otherwise zenity/kdialog
/// (on UOS 1043/1060 DDE and Kylin V10 UKUI, kdialog/zenity are pre-installed and never pull GTK into our ELF!).
#[cfg(target_os = "linux")]
fn prefer_portal() -> bool {
    std::env::var("XDG_SESSION_TYPE")
        .map(|s| s.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || std::env::var("WAYLAND_DISPLAY")
            .map(|s| !s.is_empty())
            .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn linux_cli_pick_directory(title: &str, initial_dir: &Path) -> Option<PathBuf> {
    if prefer_portal() {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .pick_folder()
        {
            return Some(p);
        }
    }
    if let Some(kdialog) = which_cmd("kdialog") {
        if let Ok(out) = std::process::Command::new(kdialog)
            .arg("--title")
            .arg(title)
            .arg("--getexistingdirectory")
            .arg(initial_dir)
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    if let Some(zenity) = which_cmd("zenity") {
        let init = format!("{}/", initial_dir.to_string_lossy().trim_end_matches('/'));
        if let Ok(out) = std::process::Command::new(zenity)
            .arg("--file-selection")
            .arg("--directory")
            .arg("--title")
            .arg(title)
            .arg(format!("--filename={init}"))
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_cli_save_zip(title: &str, default_dir: &Path, default_name: &str) -> Option<PathBuf> {
    if prefer_portal() {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("ZIP 备份文件", &["zip"])
            .save_file()
        {
            return Some(p);
        }
    }
    let suggested = default_dir.join(default_name);
    if let Some(kdialog) = which_cmd("kdialog") {
        if let Ok(out) = std::process::Command::new(kdialog)
            .arg("--title")
            .arg(title)
            .arg("--getsavefilename")
            .arg(&suggested)
            .arg("*.zip|ZIP 备份文件")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    if let Some(zenity) = which_cmd("zenity") {
        if let Ok(out) = std::process::Command::new(zenity)
            .arg("--file-selection")
            .arg("--save")
            .arg("--confirm-overwrite")
            .arg("--title")
            .arg(title)
            .arg(format!("--filename={}", suggested.to_string_lossy()))
            .arg("--file-filter=ZIP 备份文件 | *.zip")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_cli_open_zip(title: &str, initial_dir: &Path) -> Option<PathBuf> {
    if prefer_portal() {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(title)
            .set_directory(initial_dir)
            .add_filter("ZIP 备份文件", &["zip"])
            .pick_file()
        {
            return Some(p);
        }
    }
    if let Some(kdialog) = which_cmd("kdialog") {
        if let Ok(out) = std::process::Command::new(kdialog)
            .arg("--title")
            .arg(title)
            .arg("--getopenfilename")
            .arg(initial_dir)
            .arg("*.zip|ZIP 备份文件")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    if let Some(zenity) = which_cmd("zenity") {
        let init = format!("{}/", initial_dir.to_string_lossy().trim_end_matches('/'));
        if let Ok(out) = std::process::Command::new(zenity)
            .arg("--file-selection")
            .arg("--title")
            .arg(title)
            .arg(format!("--filename={init}"))
            .arg("--file-filter=ZIP 备份文件 | *.zip")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_cli_save_markdown(title: &str, default_dir: &Path, default_name: &str) -> Option<PathBuf> {
    if prefer_portal() {
        if let Some(p) = rfd::FileDialog::new()
            .set_title(title)
            .set_directory(default_dir)
            .set_file_name(default_name)
            .add_filter("Markdown / 文本文件", &["md", "txt"])
            .save_file()
        {
            return Some(p);
        }
    }
    let suggested = default_dir.join(default_name);
    if let Some(kdialog) = which_cmd("kdialog") {
        if let Ok(out) = std::process::Command::new(kdialog)
            .arg("--title")
            .arg(title)
            .arg("--getsavefilename")
            .arg(&suggested)
            .arg("*.md *.txt|Markdown / 文本文件")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    if let Some(zenity) = which_cmd("zenity") {
        if let Ok(out) = std::process::Command::new(zenity)
            .arg("--file-selection")
            .arg("--save")
            .arg("--confirm-overwrite")
            .arg("--title")
            .arg(title)
            .arg(format!("--filename={}", suggested.to_string_lossy()))
            .arg("--file-filter=Markdown / 文本文件 | *.md *.txt")
            .output()
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        return None;
    }
    None
}

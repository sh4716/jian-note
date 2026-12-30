//! Application metadata, constants, default settings, and bootstrap path helpers.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "jian-note";
pub const APP_DISPLAY_NAME: &str = "剪笺";
pub const APP_VERSION: &str = "1.0.1";
pub const APP_ORG: &str = "JianNote";
pub const APP_AUTHOR: &str = "老沈";
pub const APP_WECHAT_OA: &str = "老沈折腾记";
pub const APP_HOMEPAGE: &str = "https://github.com/sh4716/jian-note";
pub const APP_LICENSE: &str = "MIT";

pub const DB_FILENAME: &str = "jian_note.db";
pub const IMAGES_DIRNAME: &str = "images";
pub const BOOTSTRAP_FILENAME: &str = "bootstrap.json";

pub const DEFAULT_SETTINGS: &[(&str, &str)] = &[
    ("theme", "warm_yellow"),
    ("opacity", "96"),
    ("max_history_items", "500"),
    ("expire_days", "0"),
    ("hotkey", "Ctrl+Shift+V"),
    ("edge_dock_enabled", "1"),
    ("edge_hide_delay_ms", "500"),
    ("auto_paste", "0"),
    ("auto_hide_on_paste", "0"),
    ("always_on_top", "0"),
    ("reminder_sound", "1"),
    ("window_geometry", ""),
    ("seeded_defaults", "0"),
];

pub const NOTE_COLORS: &[(&str, &str)] = &[
    ("米黄", "#FFF9C4"),
    ("护眼绿", "#E8F5E9"),
    ("晴空蓝", "#E3F2FD"),
    ("淡樱粉", "#FCE4EC"),
    ("雅灰白", "#F3F4F6"),
    ("暮夜灰", "#2D3139"),
];

pub fn default_settings_map() -> HashMap<String, String> {
    DEFAULT_SETTINGS
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

pub fn default_setting_value(key: &str) -> Option<&'static str> {
    DEFAULT_SETTINGS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
}

/// Return the directory containing the current executable.
pub fn get_app_root() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn home_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(profile) = env::var("USERPROFILE")
            && !profile.is_empty()
        {
            return PathBuf::from(profile);
        }
        if let (Ok(drive), Ok(path)) = (env::var("HOMEDRIVE"), env::var("HOMEPATH")) {
            return PathBuf::from(format!("{drive}{path}"));
        }
    }
    if let Ok(home) = env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home);
    }
    PathBuf::from(".")
}

/// Expand leading `~` and normalize path.
pub fn expand_user_path(raw: &Path) -> PathBuf {
    let s = raw.to_string_lossy();
    if s == "~" {
        return home_dir();
    }
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        return home_dir().join(rest);
    }
    raw.to_path_buf()
}

pub fn normalize_path(path: &Path) -> PathBuf {
    let expanded = expand_user_path(path);
    let p = fs::canonicalize(&expanded).unwrap_or_else(|_| {
        if expanded.is_absolute() {
            expanded
        } else {
            env::current_dir()
                .map(|cwd| cwd.join(&expanded))
                .unwrap_or(expanded)
        }
    });
    #[cfg(target_os = "windows")]
    {
        let s = p.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    p
}

/// Return OS-appropriate user config directory (used for bootstrap.json).
pub fn get_config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = env::var("APPDATA")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"));
        return base.join(APP_NAME);
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join(APP_NAME);
        }
        home_dir().join(".config").join(APP_NAME)
    }
}

/// Return OS-appropriate default data directory.
pub fn get_default_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let base = env::var("LOCALAPPDATA")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
        return base.join(APP_NAME).join("data");
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(xdg) = env::var("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join(APP_NAME);
        }
        home_dir().join(".local").join("share").join(APP_NAME)
    }
}

pub fn get_bootstrap_config_path() -> PathBuf {
    get_config_dir().join(BOOTSTRAP_FILENAME)
}

#[derive(Debug, Serialize, Deserialize)]
struct BootstrapPayload {
    data_dir: String,
}

/// Resolve active data directory: CLI override > env var > bootstrap.json > default.
pub fn resolve_data_dir(cli_override: Option<&str>) -> PathBuf {
    if let Some(cli) = cli_override
        && !cli.trim().is_empty()
    {
        return normalize_path(Path::new(cli.trim()));
    }
    if let Ok(env_override) = env::var("JIAN_NOTE_DATA_DIR").or_else(|_| env::var("XINCHUANG_NOTE_DATA_DIR"))
        && !env_override.trim().is_empty()
    {
        return normalize_path(Path::new(env_override.trim()));
    }
    let bootstrap = get_bootstrap_config_path();
    if bootstrap.is_file()
        && let Ok(text) = fs::read_to_string(&bootstrap)
        && let Ok(payload) = serde_json::from_str::<BootstrapPayload>(&text)
        && !payload.data_dir.trim().is_empty()
    {
        return normalize_path(Path::new(payload.data_dir.trim()));
    }
    normalize_path(&get_default_data_dir())
}

/// Persist custom data directory location in bootstrap.json.
pub fn save_configured_data_dir(data_dir: &Path) -> std::io::Result<()> {
    let bootstrap = get_bootstrap_config_path();
    if let Some(parent) = bootstrap.parent() {
        fs::create_dir_all(parent)?;
    }
    let payload = BootstrapPayload {
        data_dir: normalize_path(data_dir).to_string_lossy().into_owned(),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(bootstrap, json)
}

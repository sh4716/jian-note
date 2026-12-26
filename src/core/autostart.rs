//! Cross-platform login autostart management (`--minimized` tray startup):
//! - Windows: HKCU\Software\Microsoft\Windows\CurrentVersion\Run\XinchuangNote (native Win32 Registry API)
//! - Linux: ~/.config/autostart/xinchuang-note.desktop (XDG Autostart spec; works on Kylin UKUI & UOS DDE)

#[cfg(not(target_os = "windows"))]
use crate::core::app_info::APP_DISPLAY_NAME;
use crate::core::app_info::APP_NAME;
use std::env;
use std::path::PathBuf;

fn autostart_exe_path() -> PathBuf {
    #[cfg(not(target_os = "windows"))]
    {
        let opt_bin = PathBuf::from(format!("/opt/{APP_NAME}/{APP_NAME}"));
        if opt_bin.is_file() {
            return opt_bin;
        }
    }
    env::current_exe().unwrap_or_else(|_| PathBuf::from(APP_NAME))
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "XinchuangNote";

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn is_enabled() -> bool {
        let subkey = to_wide_null(RUN_SUBKEY);
        let name = to_wide_null(VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            ) != 0
            {
                return false;
            }
            let mut size: u32 = 0;
            let rc = RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            );
            RegCloseKey(hkey);
            rc == 0 && size > 2
        }
    }

    pub fn set_enabled(enable: bool) -> Result<(), String> {
        let subkey = to_wide_null(RUN_SUBKEY);
        let name = to_wide_null(VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            let rc = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if rc != 0 {
                return Err(format!("无法打开开机自启注册表项（错误码 {rc}）"));
            }
            let res = if enable {
                let exe = autostart_exe_path();
                let cmd = format!("\"{}\" --minimized", exe.to_string_lossy());
                let wide = to_wide_null(&cmd);
                let byte_len = (wide.len() * std::mem::size_of::<u16>()) as u32;
                let wrc = RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    byte_len,
                );
                if wrc == 0 {
                    Ok(())
                } else {
                    Err(format!("写入开机自启项失败（错误码 {wrc}）"))
                }
            } else {
                let drc = RegDeleteValueW(hkey, name.as_ptr());
                // ERROR_FILE_NOT_FOUND (2) is fine when already disabled
                if drc == 0 || drc == 2 {
                    Ok(())
                } else {
                    Err(format!("移除开机自启项失败（错误码 {drc}）"))
                }
            };
            RegCloseKey(hkey);
            res
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::*;
    use crate::core::app_info::home_dir;
    use std::fs;

    fn desktop_entry_path() -> PathBuf {
        let base = env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config"));
        base.join("autostart").join(format!("{APP_NAME}.desktop"))
    }

    pub fn is_enabled() -> bool {
        let p = desktop_entry_path();
        if !p.is_file() {
            return false;
        }
        let Ok(txt) = fs::read_to_string(&p) else {
            return true;
        };
        for line in txt.lines() {
            let low = line.trim().to_ascii_lowercase();
            if low == "hidden=true" || low == "x-gnome-autostart-enabled=false" {
                return false;
            }
        }
        true
    }

    pub fn set_enabled(enable: bool) -> Result<(), String> {
        let p = desktop_entry_path();
        if !enable {
            if p.exists() {
                fs::remove_file(&p).map_err(|e| format!("删除自启配置失败：{e}"))?;
            }
            return Ok(());
        }
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建自启目录失败：{e}"))?;
        }
        let exe = autostart_exe_path();
        let exe_str = exe.to_string_lossy();
        let exec_line = if exe_str.contains(' ') {
            format!("\"{exe_str}\" --minimized")
        } else {
            format!("{exe_str} --minimized")
        };
        let icon_line = {
            let opt_svg = PathBuf::from(format!("/opt/{APP_NAME}/{APP_NAME}.svg"));
            if opt_svg.is_file() {
                opt_svg.to_string_lossy().into_owned()
            } else {
                APP_NAME.to_string()
            }
        };
        let content = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name={APP_DISPLAY_NAME}\n\
             Comment=离线剪贴板历史、桌面便签与公文效率工具\n\
             Exec={exec_line}\n\
             Icon={icon_line}\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n\
             X-KDE-autostart-after=panel\n"
        );
        fs::write(&p, content).map_err(|e| format!("写入自启配置失败：{e}"))?;
        Ok(())
    }
}

pub fn is_autostart_enabled() -> bool {
    imp::is_enabled()
}

pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    imp::set_enabled(enable)
}

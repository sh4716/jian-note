//! Pure-Rust Linux D-Bus system tray (`ksni` StatusNotifierItem) and desktop notifications (`zbus`).
//! Zero GTK3, zero libappindicator, zero libdbus-1.so dependency — works on UOS 1043/1060/1070 (DDE)
//! and Kylin V10/V11 (UKUI) on both X11 and Wayland!

use crate::core::app_info::{APP_DISPLAY_NAME, APP_NAME};
use crate::platform::icon_gen::{render_app_icon_rgba, rgba_to_argb_network};
use crate::platform::{PlatformEvent, TrayAction};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use ksni::{Category, Icon as KsniIcon, ToolTip, Tray};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use tokio::sync::mpsc;

struct XcTray {
    paused: bool,
    tx: mpsc::UnboundedSender<PlatformEvent>,
    icon_active: Vec<u8>,
    icon_paused: Vec<u8>,
}

impl Tray for XcTray {
    fn id(&self) -> String {
        APP_NAME.to_string()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn title(&self) -> String {
        APP_DISPLAY_NAME.to_string()
    }

    fn icon_pixmap(&self) -> Vec<KsniIcon> {
        let data = if self.paused {
            self.icon_paused.clone()
        } else {
            self.icon_active.clone()
        };
        vec![KsniIcon {
            width: 32,
            height: 32,
            data,
        }]
    }

    fn tool_tip(&self) -> ToolTip {
        let status = if self.paused {
            "已暂停监听"
        } else {
            "剪贴板监听中"
        };
        ToolTip {
            title: format!("{APP_DISPLAY_NAME} — {status}"),
            description: String::new(),
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
        let _ = self
            .tx
            .send(PlatformEvent::TrayAction(TrayAction::ToggleWindow));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let pause_label = if self.paused {
            "恢复剪贴板监听"
        } else {
            "暂停剪贴板监听"
        };
        vec![
            StandardItem {
                label: "显示 / 隐藏主窗口".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this
                        .tx
                        .send(PlatformEvent::TrayAction(TrayAction::ToggleWindow));
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: pause_label.into(),
                checked: self.paused,
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this
                        .tx
                        .send(PlatformEvent::TrayAction(TrayAction::TogglePause));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "立即同步当前剪贴板".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this
                        .tx
                        .send(PlatformEvent::TrayAction(TrayAction::SyncClipboard));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "偏好设置...".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this
                        .tx
                        .send(PlatformEvent::TrayAction(TrayAction::OpenSettings));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: format!("关于{APP_DISPLAY_NAME}..."),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this
                        .tx
                        .send(PlatformEvent::TrayAction(TrayAction::OpenAbout));
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "退出".into(),
                activate: Box::new(|this: &mut Self, _| {
                    let _ = this.tx.send(PlatformEvent::TrayAction(TrayAction::Quit));
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct LinuxTrayHandle {
    handle: Mutex<Option<Handle<XcTray>>>,
}

impl LinuxTrayHandle {
    pub fn spawn(tx: mpsc::UnboundedSender<PlatformEvent>) -> Self {
        let tray = XcTray {
            paused: false,
            tx,
            icon_active: rgba_to_argb_network(&render_app_icon_rgba(false, 32)),
            icon_paused: rgba_to_argb_network(&render_app_icon_rgba(true, 32)),
        };
        // assume_sni_available(true) ensures autostart works even before dde-dock/ukui-panel finishes booting
        let handle = tray.assume_sni_available(true).spawn().ok();
        Self {
            handle: Mutex::new(handle),
        }
    }

    pub fn set_paused(&self, paused: bool) {
        if let Some(ref h) = *self.handle.lock().unwrap() {
            let _ = h.update(move |t| {
                t.paused = paused;
            });
        }
    }

    pub fn shutdown(&self) {
        if let Some(h) = self.handle.lock().unwrap().take() {
            let _ = h.shutdown();
        }
    }
}

/// Send desktop notification via pure-Rust `zbus` (org.freedesktop.Notifications), with `notify-send` fallback.
pub fn send_linux_notification(title: &str, body: &str) {
    let title_owned = title.to_string();
    let body_owned = body.to_string();
    std::thread::spawn(move || {
        let ok = send_dbus_notification(&title_owned, &body_owned);
        if !ok {
            let _ = Command::new("notify-send")
                .arg(&title_owned)
                .arg(&body_owned)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

fn send_dbus_notification(title: &str, body: &str) -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    rt.block_on(async {
        let Ok(conn) = zbus::Connection::session().await else {
            return false;
        };
        let actions: Vec<&str> = Vec::new();
        let hints: HashMap<&str, zbus::Variant<'_>> = HashMap::new();
        let res = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(APP_DISPLAY_NAME, 0u32, "", title, body, actions, hints, 5000i32),
            )
            .await;
        res.is_ok()
    })
}

/// Probe whether `org.freedesktop.portal.GlobalShortcuts` exists on the session D-Bus.
pub fn probe_portal_global_shortcuts() -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    rt.block_on(async {
        let Ok(conn) = zbus::Connection::session().await else {
            return false;
        };
        let Ok(reply) = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.DBus.Introspectable"),
                "Introspect",
                &(),
            )
            .await
        else {
            return false;
        };
        let xml: String = reply.body().deserialize().unwrap_or_default();
        xml.contains("org.freedesktop.portal.GlobalShortcuts")
    })
}

/// Play a gentle OS alert sound on Linux (non-blocking, zero dynamic audio library deps).
pub fn play_linux_alert_sound() {
    std::thread::spawn(|| {
        // 1. Try PulseAudio / PipeWire standard freedesktop theme sound
        for candidate in [
            "/usr/share/sounds/freedesktop/stereo/message-new-instant.oga",
            "/usr/share/sounds/freedesktop/stereo/bell.oga",
            "/usr/share/sounds/freedesktop/stereo/complete.oga",
        ] {
            if std::path::Path::new(candidate).is_file() {
                if Command::new("paplay")
                    .arg(candidate)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    return;
                }
            }
        }
        // 2. Fallback: canberra-gtk-play if installed on UKUI/DDE
        let _ = Command::new("canberra-gtk-play")
            .args(["-i", "bell"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

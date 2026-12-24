"""Linux X11 platform adapter: QClipboard + poll fallback, python-xlib hotkeys, XTest/xdotool."""

from __future__ import annotations

import hashlib
import shutil
import subprocess
import threading
import time
from typing import Optional, Tuple

from PySide6.QtCore import QBuffer, QByteArray, QIODevice, QTimer
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import QApplication

from core.clipboard_manager import ClipboardPayload
from platform_adapter.base import (
    BaseClipboardWatcher,
    BaseHotkeyManager,
    BaseScreenCapture,
    BaseWindowHelper,
    PlatformAdapter,
    PlatformCapabilities,
    extract_qt_clipboard_payload,
    parse_hotkey_string,
)


def _payload_fingerprint(payload: ClipboardPayload) -> str:
    h = hashlib.sha256()
    h.update(payload.content_type.encode("utf-8"))
    if payload.content_type == "text":
        h.update(payload.text.encode("utf-8"))
    elif payload.content_type == "image":
        h.update(payload.image_bytes)
    elif payload.content_type == "file":
        h.update("\n".join(payload.file_paths or []).encode("utf-8"))
    return h.hexdigest()


class LinuxX11ClipboardWatcher(BaseClipboardWatcher):
    """QClipboard.dataChanged + lightweight polling fallback for UKUI/DDE X11 desktops."""

    def __init__(self, app: QApplication) -> None:
        super().__init__(app)
        self._app = app
        self._clipboard = app.clipboard()
        self._last_fp: str = ""
        self._poll_timer = QTimer(self)
        self._poll_timer.setInterval(900)
        self._poll_timer.timeout.connect(self._on_poll)
        self._running = False

    def start(self) -> None:
        if self._running:
            return
        self._running = True
        initial = extract_qt_clipboard_payload(self._clipboard)
        if initial is not None:
            self._last_fp = _payload_fingerprint(initial)
        self._clipboard.dataChanged.connect(self._on_data_changed)
        self._poll_timer.start()
        self.status_changed.emit(True, "Linux X11 后台剪贴板实时监听正常")

    def stop(self) -> None:
        if not self._running:
            return
        self._running = False
        self._poll_timer.stop()
        try:
            self._clipboard.dataChanged.disconnect(self._on_data_changed)
        except Exception:
            pass

    def _on_data_changed(self) -> None:
        if not self._paused:
            self._check_and_emit()

    def _on_poll(self) -> None:
        if not self._paused:
            self._check_and_emit()

    def _check_and_emit(self) -> Optional[ClipboardPayload]:
        payload = extract_qt_clipboard_payload(self._clipboard)
        if payload is None:
            return None
        fp = _payload_fingerprint(payload)
        if fp != self._last_fp:
            self._last_fp = fp
            self.payload_captured.emit(payload)
            return payload
        return None

    def sync_now(self) -> Optional[ClipboardPayload]:
        payload = extract_qt_clipboard_payload(self._clipboard)
        if payload is not None:
            self._last_fp = _payload_fingerprint(payload)
            self.payload_captured.emit(payload)
        return payload


class LinuxX11HotkeyManager(BaseHotkeyManager):
    """Global X11 hotkey grabbing via python-xlib with graceful fallback to --toggle."""

    def __init__(self, app: QApplication) -> None:
        super().__init__(app)
        self._stop_event = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._display = None
        self._grabbed: Optional[Tuple[int, int]] = None
        self._hotkey_str = ""
        self._xlib_available = self._check_xlib()

    @staticmethod
    def _check_xlib() -> bool:
        try:
            import Xlib.display  # noqa: F401
            import Xlib.XK  # noqa: F401
            return True
        except Exception:
            return False

    def supports_native_hotkey(self) -> bool:
        return self._xlib_available

    def register(self, hotkey: str) -> Tuple[bool, str]:
        self.unregister()
        if not self._xlib_available:
            return (
                False,
                "未检测到 python-xlib，可在系统快捷键设置中绑定 --toggle 命令呼出",
            )

        try:
            from Xlib import X, XK, display as xdisplay

            mods, key_name = parse_hotkey_string(hotkey)
            if not mods or not key_name:
                return False, f"无效的快捷键格式：{hotkey}"

            disp = xdisplay.Display()
            root = disp.screen().root

            keysym = XK.string_to_keysym(key_name)
            if not keysym:
                keysym = XK.string_to_keysym(key_name.lower())
            if not keysym:
                disp.close()
                return False, f"X11 无法识别按键：{key_name}"

            keycode = disp.keysym_to_keycode(keysym)
            if not keycode:
                disp.close()
                return False, f"当前键盘布局未映射按键：{key_name}"

            mod_mask = 0
            if "ctrl" in mods:
                mod_mask |= X.ControlMask
            if "alt" in mods:
                mod_mask |= X.Mod1Mask
            if "shift" in mods:
                mod_mask |= X.ShiftMask
            if "meta" in mods:
                mod_mask |= X.Mod4Mask

            # Grab with CapsLock / NumLock combinations so shortcut works regardless of lock state
            lock_masks = (0, X.LockMask, X.Mod2Mask, X.LockMask | X.Mod2Mask)
            root.change_attributes(event_mask=X.KeyPressMask)
            for lm in lock_masks:
                root.grab_key(
                    keycode,
                    mod_mask | lm,
                    True,
                    X.GrabModeAsync,
                    X.GrabModeAsync,
                )
            disp.sync()

            self._display = disp
            self._grabbed = (keycode, mod_mask)
            self._hotkey_str = hotkey
            self._stop_event.clear()
            self._thread = threading.Thread(
                target=self._event_loop,
                args=(keycode, mod_mask),
                name="x11-hotkey-loop",
                daemon=True,
            )
            self._thread.start()
            return True, f"X11 全局快捷键 {hotkey} 已生效"
        except Exception as exc:
            self.unregister()
            return False, f"X11 快捷键注册失败（{exc}），可改用系统快捷键绑定 --toggle"

    def _event_loop(self, target_keycode: int, target_mod_mask: int) -> None:
        from Xlib import X

        ignore_mask = X.LockMask | X.Mod2Mask
        while not self._stop_event.is_set() and self._display is not None:
            try:
                if self._display.pending_events():
                    ev = self._display.next_event()
                    if ev.type == X.KeyPress:
                        clean_state = ev.state & ~ignore_mask
                        if ev.detail == target_keycode and (clean_state & target_mod_mask) == target_mod_mask:
                            self.hotkey_triggered.emit(self._hotkey_str)
                else:
                    time.sleep(0.05)
            except Exception:
                break

    def unregister(self) -> None:
        self._stop_event.set()
        if self._thread is not None and self._thread.is_alive():
            self._thread.join(timeout=0.3)
        self._thread = None

        if self._display is not None:
            try:
                from Xlib import X

                root = self._display.screen().root
                if self._grabbed is not None:
                    keycode, mod_mask = self._grabbed
                    for lm in (0, X.LockMask, X.Mod2Mask, X.LockMask | X.Mod2Mask):
                        root.ungrab_key(keycode, mod_mask | lm)
                    self._display.sync()
                self._display.close()
            except Exception:
                pass
        self._display = None
        self._grabbed = None
        self._hotkey_str = ""


class LinuxX11WindowHelper(BaseWindowHelper):
    """X11 edge docking, auto-paste (XTest or xdotool), and Freedesktop notifications."""

    def can_edge_dock(self) -> bool:
        return True

    def can_auto_paste(self) -> bool:
        return True

    def simulate_paste(self) -> bool:
        time.sleep(0.08)
        # Try python-xlib XTest first (zero external binary dependency)
        try:
            from Xlib import X, XK, display as xdisplay
            from Xlib.ext import xtest

            disp = xdisplay.Display()
            ctrl_code = disp.keysym_to_keycode(XK.XK_Control_L)
            v_code = disp.keysym_to_keycode(XK.XK_v)
            xtest.fake_input(disp, X.KeyPress, ctrl_code)
            xtest.fake_input(disp, X.KeyPress, v_code)
            xtest.fake_input(disp, X.KeyRelease, v_code)
            xtest.fake_input(disp, X.KeyRelease, ctrl_code)
            disp.sync()
            disp.close()
            return True
        except Exception:
            pass

        # Fallback to xdotool if present
        xdotool = shutil.which("xdotool")
        if xdotool:
            try:
                subprocess.run(
                    [xdotool, "key", "--clearmodifiers", "ctrl+v"],
                    check=True,
                    timeout=2,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                return True
            except Exception:
                return False
        return False

    def send_notification(self, title: str, body: str, tray_icon=None) -> None:
        if tray_icon is not None:
            super().send_notification(title, body, tray_icon)
            return
        notify_send = shutil.which("notify-send")
        if notify_send:
            try:
                subprocess.Popen(
                    [notify_send, title, body],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
            except Exception:
                pass


class LinuxX11ScreenCapture(BaseScreenCapture):
    """X11 full-screen grab via QScreen.grabWindow(0)."""

    def supports_capture(self) -> bool:
        return True

    def capture_fullscreen(self) -> Optional[bytes]:
        screen = QGuiApplication.primaryScreen()
        if screen is None:
            return None
        pixmap = screen.grabWindow(0)
        if pixmap.isNull():
            return None
        ba = QByteArray()
        buf = QBuffer(ba)
        buf.open(QIODevice.OpenModeFlag.WriteOnly)
        ok = pixmap.save(buf, "PNG")
        buf.close()
        return bytes(ba.data()) if ok else None

    def get_capture_method_note(self) -> str:
        return "使用 X11 原生 QScreen.grabWindow(0) 截屏（V2.0 识字插件可用）"


def create_linux_x11_adapter(app: QApplication) -> PlatformAdapter:
    hotkey_mgr = LinuxX11HotkeyManager(app)
    caps = PlatformCapabilities(
        platform_name="linux-x11",
        display_label="Linux (X11)",
        session_type="x11",
        supports_background_clipboard=True,
        clipboard_mode_note="QClipboard 信号 + 轻量轮询兜底（适配银河麒麟 UKUI / 统信 DDE）",
        supports_global_hotkey=hotkey_mgr.supports_native_hotkey(),
        hotkey_mode_note=(
            "使用 python-xlib 原生抓取全局快捷键，并支持 --toggle 命令兜底"
            if hotkey_mgr.supports_native_hotkey()
            else "未安装 python-xlib，请通过系统快捷键绑定 --toggle 命令"
        ),
        supports_edge_docking=True,
        edge_docking_note="支持屏幕左/右/顶部边缘贴边吸附自动隐藏与窗口位置记忆",
        supports_auto_paste=True,
        auto_paste_note="支持通过 XTest / xdotool 模拟 Ctrl+V 自动粘贴",
        supports_screen_capture=True,
        screen_capture_note="支持 X11 原生全屏截图（V2.0 扩展）",
    )
    return PlatformAdapter(
        capabilities=caps,
        clipboard_watcher=LinuxX11ClipboardWatcher(app),
        hotkey_manager=hotkey_mgr,
        window_helper=LinuxX11WindowHelper(),
        screen_capture=LinuxX11ScreenCapture(),
    )

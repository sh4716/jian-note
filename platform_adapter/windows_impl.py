"""Windows platform adapter: Win32 clipboard sequence polling, RegisterHotKey, SendInput."""

from __future__ import annotations

import ctypes
import sys
import time
from typing import Dict, Optional, Tuple

from PySide6.QtCore import QAbstractNativeEventFilter, QBuffer, QByteArray, QIODevice, QTimer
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

IS_WIN32 = sys.platform == "win32"

WM_HOTKEY = 0x0312
MOD_ALT = 0x0001
MOD_CONTROL = 0x0002
MOD_SHIFT = 0x0004
MOD_WIN = 0x0008
MOD_NOREPEAT = 0x4000

INPUT_KEYBOARD = 1
KEYEVENTF_KEYUP = 0x0002
VK_CONTROL = 0x11
VK_V = 0x56

_SPECIAL_VKS: Dict[str, int] = {
    "Space": 0x20,
    "Tab": 0x09,
    "Enter": 0x0D,
    "Return": 0x0D,
    "Esc": 0x1B,
    "Escape": 0x1B,
    "Insert": 0x2D,
    "Delete": 0x2E,
    "Home": 0x24,
    "End": 0x23,
    "Pageup": 0x21,
    "Pagedown": 0x22,
    "Up": 0x26,
    "Down": 0x28,
    "Left": 0x25,
    "Right": 0x27,
    "`": 0xC0,
    "~": 0xC0,
}
for _i in range(1, 13):
    _SPECIAL_VKS[f"F{_i}"] = 0x6F + _i


def _key_to_vk(key: str) -> Optional[int]:
    if not key:
        return None
    if len(key) == 1 and key.isascii() and key.isalnum():
        return ord(key.upper())
    return _SPECIAL_VKS.get(key)


if IS_WIN32:
    from ctypes import wintypes

    ULONG_PTR = ctypes.c_uint64 if ctypes.sizeof(ctypes.c_void_p) == 8 else ctypes.c_uint32

    class _KEYBDINPUT(ctypes.Structure):
        _fields_ = [
            ("wVk", wintypes.WORD),
            ("wScan", wintypes.WORD),
            ("dwFlags", wintypes.DWORD),
            ("time", wintypes.DWORD),
            ("dwExtraInfo", ULONG_PTR),
        ]

    class _MOUSEINPUT(ctypes.Structure):
        _fields_ = [
            ("dx", wintypes.LONG),
            ("dy", wintypes.LONG),
            ("mouseData", wintypes.DWORD),
            ("dwFlags", wintypes.DWORD),
            ("time", wintypes.DWORD),
            ("dwExtraInfo", ULONG_PTR),
        ]

    class _HARDWAREINPUT(ctypes.Structure):
        _fields_ = [
            ("uMsg", wintypes.DWORD),
            ("wParamL", wintypes.WORD),
            ("wParamH", wintypes.WORD),
        ]

    class _INPUT_UNION(ctypes.Union):
        _fields_ = [
            ("ki", _KEYBDINPUT),
            ("mi", _MOUSEINPUT),
            ("hi", _HARDWAREINPUT),
        ]

    class _INPUT(ctypes.Structure):
        _fields_ = [
            ("type", wintypes.DWORD),
            ("union", _INPUT_UNION),
        ]


class WindowsClipboardWatcher(BaseClipboardWatcher):
    """Uses QClipboard.dataChanged + Win32 GetClipboardSequenceNumber fallback polling."""

    def __init__(self, app: QApplication) -> None:
        super().__init__(app)
        self._app = app
        self._clipboard = app.clipboard()
        self._last_seq: int = self._get_seq()
        self._poll_timer = QTimer(self)
        self._poll_timer.setInterval(700)
        self._poll_timer.timeout.connect(self._on_poll)
        self._running = False

    @staticmethod
    def _get_seq() -> int:
        if IS_WIN32:
            try:
                return int(ctypes.windll.user32.GetClipboardSequenceNumber())
            except Exception:
                return 0
        return 0

    def start(self) -> None:
        if self._running:
            return
        self._running = True
        self._last_seq = self._get_seq()
        self._clipboard.dataChanged.connect(self._on_data_changed)
        self._poll_timer.start()
        self.status_changed.emit(True, "Windows 后台剪贴板实时监听正常")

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
        self._last_seq = self._get_seq()
        if not self._paused:
            self._emit_current()

    def _on_poll(self) -> None:
        if self._paused:
            return
        seq = self._get_seq()
        if seq != 0 and seq != self._last_seq:
            self._last_seq = seq
            self._emit_current()

    def _emit_current(self) -> Optional[ClipboardPayload]:
        payload = extract_qt_clipboard_payload(self._clipboard)
        if payload is not None:
            self.payload_captured.emit(payload)
        return payload

    def sync_now(self) -> Optional[ClipboardPayload]:
        self._last_seq = self._get_seq()
        return self._emit_current()


class _WinHotkeyEventFilter(QAbstractNativeEventFilter):
    def __init__(self, hotkey_id: int, callback) -> None:
        super().__init__()
        self._hotkey_id = hotkey_id
        self._callback = callback

    def nativeEventFilter(self, eventType, message):  # noqa: N802
        if IS_WIN32 and bytes(eventType) in (b"windows_generic_MSG", b"windows_dispatcher_MSG"):
            try:
                msg = ctypes.wintypes.MSG.from_address(int(message))
                if msg.message == WM_HOTKEY and int(msg.wParam) == self._hotkey_id:
                    self._callback()
                    return True, 0
            except Exception:
                pass
        return False, 0


class WindowsHotkeyManager(BaseHotkeyManager):
    """Registers system-wide hotkey via Win32 RegisterHotKey."""

    HOTKEY_ID = 0x5843  # 'XC'

    def __init__(self, app: QApplication) -> None:
        super().__init__(app)
        self._app = app
        self._registered = False
        self._current_hotkey = ""
        self._event_filter: Optional[_WinHotkeyEventFilter] = None

    def supports_native_hotkey(self) -> bool:
        return IS_WIN32

    def register(self, hotkey: str) -> Tuple[bool, str]:
        self.unregister()
        if not IS_WIN32:
            return False, "非 Windows 环境"

        mods, key = parse_hotkey_string(hotkey)
        vk = _key_to_vk(key)
        if vk is None:
            return False, f"不支持的快捷键按键：{hotkey}"
        if not mods:
            return False, "全局快捷键必须包含修饰键（Ctrl / Alt / Shift / Win）"

        mod_flags = MOD_NOREPEAT
        if "alt" in mods:
            mod_flags |= MOD_ALT
        if "ctrl" in mods:
            mod_flags |= MOD_CONTROL
        if "shift" in mods:
            mod_flags |= MOD_SHIFT
        if "meta" in mods:
            mod_flags |= MOD_WIN

        ok = bool(ctypes.windll.user32.RegisterHotKey(None, self.HOTKEY_ID, mod_flags, vk))
        if not ok:
            return False, f"快捷键 {hotkey} 注册失败（可能与其他软件冲突）"

        self._registered = True
        self._current_hotkey = hotkey
        self._event_filter = _WinHotkeyEventFilter(
            self.HOTKEY_ID,
            lambda: self.hotkey_triggered.emit(self._current_hotkey),
        )
        self._app.installNativeEventFilter(self._event_filter)
        return True, f"全局快捷键 {hotkey} 已生效"

    def unregister(self) -> None:
        if self._event_filter is not None:
            try:
                self._app.removeNativeEventFilter(self._event_filter)
            except Exception:
                pass
            self._event_filter = None
        if self._registered and IS_WIN32:
            try:
                ctypes.windll.user32.UnregisterHotKey(None, self.HOTKEY_ID)
            except Exception:
                pass
        self._registered = False
        self._current_hotkey = ""


class WindowsWindowHelper(BaseWindowHelper):
    """Windows docking, foreground tracking, and SendInput Ctrl+V auto-paste."""

    def __init__(self) -> None:
        self._prev_hwnd: Optional[int] = None

    def can_edge_dock(self) -> bool:
        return True

    def can_auto_paste(self) -> bool:
        return IS_WIN32

    def remember_previous_foreground(self) -> None:
        if IS_WIN32:
            try:
                hwnd = int(ctypes.windll.user32.GetForegroundWindow())
                if hwnd:
                    self._prev_hwnd = hwnd
            except Exception:
                pass

    def simulate_paste(self) -> bool:
        if not IS_WIN32:
            return False
        try:
            user32 = ctypes.windll.user32
            if self._prev_hwnd:
                try:
                    user32.SetForegroundWindow(self._prev_hwnd)
                except Exception:
                    pass
            time.sleep(0.06)

            def _make_key(vk: int, flags: int = 0) -> _INPUT:
                inp = _INPUT()
                inp.type = INPUT_KEYBOARD
                inp.union.ki = _KEYBDINPUT(wVk=vk, wScan=0, dwFlags=flags, time=0, dwExtraInfo=0)
                return inp

            events = (_INPUT * 4)(
                _make_key(VK_CONTROL, 0),
                _make_key(VK_V, 0),
                _make_key(VK_V, KEYEVENTF_KEYUP),
                _make_key(VK_CONTROL, KEYEVENTF_KEYUP),
            )
            sent = user32.SendInput(4, ctypes.byref(events), ctypes.sizeof(_INPUT))
            return int(sent) == 4
        except Exception:
            return False


class WindowsScreenCapture(BaseScreenCapture):
    """Screen capture via QScreen.grabWindow(0) on Windows."""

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
        return "使用 Qt 原生 QScreen.grabWindow(0) 截屏（V2.0 识字插件可用）"


def create_windows_adapter(app: QApplication) -> PlatformAdapter:
    caps = PlatformCapabilities(
        platform_name="windows",
        display_label="Windows",
        session_type="win32",
        supports_background_clipboard=True,
        clipboard_mode_note="QClipboard 信号 + Win32 序列号轮询兜底（满血模式）",
        supports_global_hotkey=True,
        hotkey_mode_note="Win32 RegisterHotKey 原生全局快捷键",
        supports_edge_docking=True,
        edge_docking_note="支持屏幕左/右/顶部边缘贴边吸附自动隐藏",
        supports_auto_paste=True,
        auto_paste_note="支持点击条目后自动向目标窗口发送 Ctrl+V",
        supports_screen_capture=True,
        screen_capture_note="支持原生全屏截图（V2.0 扩展）",
    )
    return PlatformAdapter(
        capabilities=caps,
        clipboard_watcher=WindowsClipboardWatcher(app),
        hotkey_manager=WindowsHotkeyManager(app),
        window_helper=WindowsWindowHelper(),
        screen_capture=WindowsScreenCapture(),
    )

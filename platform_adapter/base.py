"""Abstract base classes and shared Qt clipboard helpers for platform adapters."""

from __future__ import annotations

import json
import os
import shlex
import sys
from abc import ABC, abstractmethod
from dataclasses import dataclass
from pathlib import Path
from typing import Optional, Set, Tuple

from PySide6.QtCore import QBuffer, QByteArray, QIODevice, QMimeData, QObject, QUrl, Qt, Signal
from PySide6.QtGui import QClipboard, QImage, QTextDocument
from PySide6.QtWidgets import QWidget

from core.app_info import APP_NAME, get_app_root
from core.clipboard_manager import ClipboardPayload
from core.database import ClipboardItem


@dataclass
class PlatformCapabilities:
    """Runtime capabilities and human-readable degradation notices."""

    platform_name: str  # 'windows' | 'linux-x11' | 'linux-wayland'
    display_label: str  # e.g. 'Windows', 'Linux (X11)', 'Linux (Wayland)'
    session_type: str  # 'win32' | 'x11' | 'wayland'
    supports_background_clipboard: bool
    clipboard_mode_note: str
    supports_global_hotkey: bool
    hotkey_mode_note: str
    supports_edge_docking: bool
    edge_docking_note: str
    supports_auto_paste: bool
    auto_paste_note: str
    supports_screen_capture: bool
    screen_capture_note: str


def parse_hotkey_string(hotkey: str) -> Tuple[Set[str], str]:
    """Parse hotkey string like 'Ctrl+Shift+V' into (modifiers_set, key_name)."""
    tokens = [t.strip() for t in hotkey.replace(" ", "").split("+") if t.strip()]
    modifiers: Set[str] = set()
    key = ""
    mod_aliases = {
        "ctrl": "ctrl",
        "control": "ctrl",
        "alt": "alt",
        "shift": "shift",
        "win": "meta",
        "super": "meta",
        "meta": "meta",
        "cmd": "meta",
    }
    for tok in tokens:
        low = tok.lower()
        if low in mod_aliases:
            modifiers.add(mod_aliases[low])
        else:
            key = tok.upper() if len(tok) == 1 else tok.capitalize()
    return modifiers, key


def build_toggle_command() -> str:
    """Build the command string used to invoke single-instance --toggle."""
    opt_launcher = Path(f"/opt/{APP_NAME}/launch.sh")
    if sys.platform != "win32" and opt_launcher.exists():
        return f"{shlex.quote(str(opt_launcher))} --toggle"

    app_root = get_app_root()
    local_launcher = app_root / "launch.sh"
    if sys.platform != "win32" and local_launcher.exists():
        return f"{shlex.quote(str(local_launcher))} --toggle"

    if getattr(sys, "frozen", False):
        exe = sys.executable
        return f'"{exe}" --toggle' if sys.platform == "win32" else f"{shlex.quote(exe)} --toggle"

    main_py = app_root / "main.py"
    if sys.platform == "win32":
        return f'"{sys.executable}" "{main_py}" --toggle'
    return f"{shlex.quote(sys.executable)} {shlex.quote(str(main_py))} --toggle"


def extract_qt_clipboard_payload(clipboard: QClipboard) -> Optional[ClipboardPayload]:
    """Extract a normalized ClipboardPayload from QClipboard (text, rich text, image, or files)."""
    try:
        mime = clipboard.mimeData()
    except Exception:
        return None
    if mime is None:
        return None

    # 1. File URLs (local files copied from file manager)
    if mime.hasUrls():
        local_paths = []
        for url in mime.urls():
            if url.isLocalFile():
                local_file = url.toLocalFile()
                if local_file:
                    local_paths.append(local_file)
        if local_paths:
            return ClipboardPayload(content_type="file", file_paths=local_paths)

    # 2. Image content (screenshots or copied images)
    if mime.hasImage():
        image = clipboard.image()
        if not image.isNull():
            buf_bytes = QByteArray()
            buffer = QBuffer(buf_bytes)
            buffer.open(QIODevice.OpenModeFlag.WriteOnly)
            saved = image.save(buffer, "PNG")
            buffer.close()
            if saved and len(buf_bytes) > 0:
                return ClipboardPayload(
                    content_type="image",
                    image_bytes=bytes(buf_bytes.data()),
                    image_width=image.width(),
                    image_height=image.height(),
                )

    # 3. Text or Rich Text (extract plain text preview)
    if mime.hasText():
        text = mime.text()
        if text and text.strip():
            return ClipboardPayload(content_type="text", text=text)

    if mime.hasHtml():
        doc = QTextDocument()
        doc.setHtml(mime.html())
        plain = doc.toPlainText()
        if plain and plain.strip():
            return ClipboardPayload(content_type="text", text=plain)

    return None


def write_item_to_qt_clipboard(
    clipboard: QClipboard,
    item: ClipboardItem,
    image_abs_path: Optional[Path] = None,
) -> bool:
    """Write a stored ClipboardItem back into the system clipboard via Qt."""
    if item.content_type == "text":
        clipboard.setText(item.text_content)
        return True

    if item.content_type == "file":
        try:
            paths = json.loads(item.text_content)
        except ValueError:
            paths = []
        if not isinstance(paths, list) or not paths:
            return False
        mime = QMimeData()
        mime.setUrls([QUrl.fromLocalFile(str(p)) for p in paths])
        mime.setText("\n".join(str(p) for p in paths))
        clipboard.setMimeData(mime)
        return True

    if item.content_type == "image":
        if image_abs_path is None or not image_abs_path.is_file():
            return False
        image = QImage(str(image_abs_path))
        if image.isNull():
            return False
        clipboard.setImage(image)
        return True

    return False


class BaseClipboardWatcher(QObject):
    """Abstract base for platform-specific clipboard monitoring."""

    payload_captured = Signal(object)  # emits ClipboardPayload
    status_changed = Signal(bool, str)  # emits (is_background_active, status_note)

    def __init__(self, parent: Optional[QObject] = None) -> None:
        super().__init__(parent)
        self._paused = False

    @property
    def is_paused(self) -> bool:
        return self._paused

    def set_paused(self, paused: bool) -> None:
        self._paused = paused

    def start(self) -> None:
        raise NotImplementedError

    def stop(self) -> None:
        raise NotImplementedError

    def sync_now(self) -> Optional[ClipboardPayload]:
        """Force an immediate clipboard read (useful when window activates on Wayland)."""
        return None

    def on_window_activated(self) -> None:
        """Hook called by main window on activation."""
        pass


class BaseHotkeyManager(QObject):
    """Abstract base for global shortcut registration."""

    hotkey_triggered = Signal(str)

    def __init__(self, parent: Optional[QObject] = None) -> None:
        super().__init__(parent)

    def supports_native_hotkey(self) -> bool:
        return False

    def register(self, hotkey: str) -> Tuple[bool, str]:
        return False, "当前环境不支持应用内全局快捷键，请使用系统快捷键绑定 --toggle 命令"

    def unregister(self) -> None:
        pass

    def get_toggle_command(self) -> str:
        return build_toggle_command()


class BaseWindowHelper(ABC):
    """Abstract helper for window positioning, docking, auto-paste, and notifications."""

    @abstractmethod
    def can_edge_dock(self) -> bool:
        ...

    @abstractmethod
    def can_auto_paste(self) -> bool:
        ...

    def set_always_on_top(self, widget: QWidget, enabled: bool) -> None:
        was_visible = widget.isVisible()
        was_translucent = widget.testAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        pos = widget.pos()
        flags = widget.windowFlags()
        if enabled:
            flags |= Qt.WindowType.WindowStaysOnTopHint
        else:
            flags &= ~Qt.WindowType.WindowStaysOnTopHint
        widget.setWindowFlags(flags)
        if was_translucent:
            widget.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
            widget.move(pos)
        if was_visible:
            widget.show()

    def activate_window(self, widget: QWidget) -> None:
        widget.show()
        widget.raise_()
        widget.activateWindow()

    def remember_previous_foreground(self) -> None:
        """Save previously focused OS window handle if supported (for auto-paste)."""
        pass

    def simulate_paste(self) -> bool:
        """Optionally inject Ctrl+V into the active window (unsupported on Wayland)."""
        return False

    def send_notification(self, title: str, body: str, tray_icon=None) -> None:
        if tray_icon is not None:
            try:
                tray_icon.showMessage(title, body)
            except Exception:
                pass


class BaseScreenCapture(ABC):
    """Abstract screen capture interface (reserved for V2.0 OCR & Pin screenshot)."""

    @abstractmethod
    def supports_capture(self) -> bool:
        ...

    @abstractmethod
    def capture_fullscreen(self) -> Optional[bytes]:
        ...

    @abstractmethod
    def get_capture_method_note(self) -> str:
        ...


class PlatformAdapter:
    """Facade grouping all platform-isolated subsystems."""

    def __init__(
        self,
        capabilities: PlatformCapabilities,
        clipboard_watcher: BaseClipboardWatcher,
        hotkey_manager: BaseHotkeyManager,
        window_helper: BaseWindowHelper,
        screen_capture: BaseScreenCapture,
    ) -> None:
        self.capabilities = capabilities
        self.clipboard_watcher = clipboard_watcher
        self.hotkey_manager = hotkey_manager
        self.window_helper = window_helper
        self.screen_capture = screen_capture

    def cleanup(self) -> None:
        try:
            self.clipboard_watcher.stop()
        except Exception:
            pass
        try:
            self.hotkey_manager.unregister()
        except Exception:
            pass

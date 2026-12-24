"""Linux Wayland platform adapter with wl-paste background watcher & graceful degradation."""

from __future__ import annotations

import hashlib
import shutil
import struct
import subprocess
import threading
import time
from pathlib import Path
from typing import List, Optional, Tuple
from urllib.parse import unquote, urlparse

from PySide6.QtWidgets import QApplication

from core.app_info import get_app_root
from core.clipboard_manager import ClipboardPayload
from platform_adapter.base import (
    BaseClipboardWatcher,
    BaseHotkeyManager,
    BaseScreenCapture,
    BaseWindowHelper,
    PlatformAdapter,
    PlatformCapabilities,
    extract_qt_clipboard_payload,
)


def _find_wl_paste() -> Optional[str]:
    """Prefer bundled wl-paste inside app bin/, fallback to host PATH."""
    app_root = get_app_root()
    candidates = [
        app_root / "bin" / "wl-paste",
        app_root.parent / "bin" / "wl-paste",
    ]
    for path in candidates:
        if path.is_file():
            return str(path)
    return shutil.which("wl-paste")


def _png_dimensions(png_bytes: bytes) -> Tuple[int, int]:
    """Parse PNG IHDR width/height without needing QtGui in worker threads."""
    if len(png_bytes) >= 24 and png_bytes[:8] == b"\x89PNG\r\n\x1a\n":
        try:
            width, height = struct.unpack(">II", png_bytes[16:24])
            return int(width), int(height)
        except struct.error:
            pass
    return 0, 0


def _parse_uri_list(raw: bytes) -> List[str]:
    paths: List[str] = []
    for line in raw.decode("utf-8", errors="ignore").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parsed = urlparse(line)
        if parsed.scheme == "file" and parsed.path:
            paths.append(unquote(parsed.path))
    return paths


class LinuxWaylandClipboardWatcher(BaseClipboardWatcher):
    """
    Wayland clipboard watcher:
    1. Attempts background sync using bundled/system `wl-paste --watch`
       (wlr-data-control / ext-data-control protocol).
    2. If `wl-paste` is missing or the compositor rejects data-control protocol,
       degrades transparently to focus-time sync and emits an explicit UI warning.
       Never fails silently.
    """

    DEGRADED_MESSAGE = (
        "当前 Wayland 合成器不支持后台剪贴板协议（wlr-data-control），"
        "已自动切换为“窗口激活时同步”模式"
    )
    NO_WL_PASTE_MESSAGE = (
        "未检测到 wl-paste 工具，当前处于 Wayland 受限模式：仅在窗口激活时同步剪贴板"
    )
    ACTIVE_MESSAGE = "Wayland 后台剪贴板监听正常（wl-paste data-control 协议）"

    def __init__(self, app: QApplication, capabilities: PlatformCapabilities) -> None:
        super().__init__(app)
        self._app = app
        self._clipboard = app.clipboard()
        self._capabilities = capabilities
        self._wl_paste = _find_wl_paste()
        self._proc: Optional[subprocess.Popen] = None
        self._thread: Optional[threading.Thread] = None
        self._stop_event = threading.Event()
        self._last_fp: str = ""
        self._running = False

    def start(self) -> None:
        if self._running:
            return
        self._running = True
        self._stop_event.clear()
        self._clipboard.dataChanged.connect(self._on_qt_data_changed)

        if not self._wl_paste:
            self._set_degraded(self.NO_WL_PASTE_MESSAGE)
            return

        self._thread = threading.Thread(
            target=self._run_wl_paste_watch,
            name="wayland-wl-paste-watcher",
            daemon=True,
        )
        self._thread.start()

    def stop(self) -> None:
        if not self._running:
            return
        self._running = False
        self._stop_event.set()
        try:
            self._clipboard.dataChanged.disconnect(self._on_qt_data_changed)
        except Exception:
            pass
        if self._proc is not None:
            try:
                self._proc.terminate()
                self._proc.wait(timeout=1.0)
            except Exception:
                try:
                    self._proc.kill()
                except Exception:
                    pass
            self._proc = None

    def _set_degraded(self, message: str) -> None:
        self._capabilities.supports_background_clipboard = False
        self._capabilities.clipboard_mode_note = message
        self.status_changed.emit(False, message)

    def _set_active(self, message: str) -> None:
        self._capabilities.supports_background_clipboard = True
        self._capabilities.clipboard_mode_note = message
        self.status_changed.emit(True, message)

    def _run_wl_paste_watch(self) -> None:
        assert self._wl_paste is not None
        cmd = [
            self._wl_paste,
            "--watch",
            "sh",
            "-c",
            "printf '__XC_WL_CHANGED__\\n'",
        ]
        try:
            self._proc = subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                bufsize=1,
            )
        except OSError:
            self._set_degraded(self.NO_WL_PASTE_MESSAGE)
            return

        # Give wl-paste a brief moment to report unsupported compositor errors
        time.sleep(0.25)
        if self._proc.poll() is not None:
            stderr_msg = ""
            if self._proc.stderr:
                stderr_msg = self._proc.stderr.read().strip()
            detail = self.DEGRADED_MESSAGE
            if stderr_msg:
                detail = f"{self.DEGRADED_MESSAGE}（{stderr_msg[:80]}）"
            self._set_degraded(detail)
            return

        self._set_active(self.ACTIVE_MESSAGE)

        assert self._proc.stdout is not None
        for line in self._proc.stdout:
            if self._stop_event.is_set():
                break
            if "__XC_WL_CHANGED__" in line and not self._paused:
                payload = self._read_via_wl_paste()
                if payload is not None:
                    self._emit_if_new(payload)

        # If process exited unexpectedly while still running, notify degradation
        if not self._stop_event.is_set():
            self._set_degraded(self.DEGRADED_MESSAGE)

    def _read_via_wl_paste(self) -> Optional[ClipboardPayload]:
        if not self._wl_paste:
            return None
        try:
            types_proc = subprocess.run(
                [self._wl_paste, "--list-types"],
                capture_output=True,
                timeout=1.5,
                check=False,
            )
            if types_proc.returncode != 0:
                return None
            mime_types = [
                t.strip().lower()
                for t in types_proc.stdout.decode("utf-8", errors="ignore").splitlines()
                if t.strip()
            ]

            if "text/uri-list" in mime_types:
                res = subprocess.run(
                    [self._wl_paste, "--type", "text/uri-list"],
                    capture_output=True,
                    timeout=2.0,
                    check=False,
                )
                if res.returncode == 0:
                    paths = _parse_uri_list(res.stdout)
                    if paths:
                        return ClipboardPayload(content_type="file", file_paths=paths)

            if "image/png" in mime_types:
                res = subprocess.run(
                    [self._wl_paste, "--type", "image/png"],
                    capture_output=True,
                    timeout=3.0,
                    check=False,
                )
                if res.returncode == 0 and res.stdout:
                    w, h = _png_dimensions(res.stdout)
                    return ClipboardPayload(
                        content_type="image",
                        image_bytes=res.stdout,
                        image_width=w,
                        image_height=h,
                    )

            for text_mime in ("text/plain;charset=utf-8", "text/plain", "utf8_string"):
                if text_mime in mime_types:
                    res = subprocess.run(
                        [self._wl_paste, "--no-newline", "--type", text_mime],
                        capture_output=True,
                        timeout=2.0,
                        check=False,
                    )
                    if res.returncode == 0:
                        text = res.stdout.decode("utf-8", errors="replace")
                        if text.strip():
                            return ClipboardPayload(content_type="text", text=text)
        except Exception:
            return None
        return None

    def _on_qt_data_changed(self) -> None:
        if self._paused:
            return
        payload = extract_qt_clipboard_payload(self._clipboard)
        if payload is not None:
            self._emit_if_new(payload)

    def _emit_if_new(self, payload: ClipboardPayload) -> None:
        h = hashlib.sha256()
        h.update(payload.content_type.encode("utf-8"))
        if payload.content_type == "text":
            h.update(payload.text.encode("utf-8"))
        elif payload.content_type == "image":
            h.update(payload.image_bytes)
        elif payload.content_type == "file":
            h.update("\n".join(payload.file_paths or []).encode("utf-8"))
        fp = h.hexdigest()
        if fp != self._last_fp:
            self._last_fp = fp
            self.payload_captured.emit(payload)

    def sync_now(self) -> Optional[ClipboardPayload]:
        payload = extract_qt_clipboard_payload(self._clipboard)
        if payload is None and self._wl_paste:
            payload = self._read_via_wl_paste()
        if payload is not None:
            self._emit_if_new(payload)
        return payload

    def on_window_activated(self) -> None:
        """Under Wayland degraded mode, sync immediately whenever window receives focus."""
        if not self._paused and not self._capabilities.supports_background_clipboard:
            self.sync_now()


class LinuxWaylandHotkeyManager(BaseHotkeyManager):
    """
    Wayland global shortcut manager:
    - Recommends binding `--toggle` in desktop System Settings -> Shortcuts.
    - Reserves probe for org.freedesktop.portal.GlobalShortcuts D-Bus portal.
    """

    def supports_native_hotkey(self) -> bool:
        return False

    @staticmethod
    def probe_portal_global_shortcuts() -> bool:
        """Check if xdg-desktop-portal GlobalShortcuts D-Bus interface is present."""
        gdbus = shutil.which("gdbus")
        if not gdbus:
            return False
        try:
            res = subprocess.run(
                [
                    gdbus,
                    "introspect",
                    "--session",
                    "--dest",
                    "org.freedesktop.portal.Desktop",
                    "--object-path",
                    "/org/freedesktop/portal/desktop",
                ],
                capture_output=True,
                text=True,
                timeout=1.5,
                check=False,
            )
            return "org.freedesktop.portal.GlobalShortcuts" in res.stdout
        except Exception:
            return False

    def register(self, hotkey: str) -> Tuple[bool, str]:
        return (
            False,
            "Wayland 会话下请复制下方 --toggle 命令并在系统「设置 → 快捷键」中绑定呼出热键",
        )


class LinuxWaylandWindowHelper(BaseWindowHelper):
    """Wayland window helper: disables edge docking & auto-paste gracefully."""

    def can_edge_dock(self) -> bool:
        return False

    def can_auto_paste(self) -> bool:
        return False

    def simulate_paste(self) -> bool:
        # Wayland strictly prohibits cross-window key injection.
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


class LinuxWaylandScreenCapture(BaseScreenCapture):
    """
    Wayland screen capture (V2.0):
    Strictly forbids QScreen.grabWindow(0) (which produces black images on Wayland).
    Uses org.freedesktop.portal.Screenshot D-Bus or `grim` fallback.
    """

    def supports_capture(self) -> bool:
        return bool(shutil.which("gdbus") or shutil.which("grim"))

    def capture_fullscreen(self) -> Optional[bytes]:
        # Fallback 1: grim (wlroots compositors)
        grim = shutil.which("grim")
        if grim:
            try:
                res = subprocess.run(
                    [grim, "-"],
                    capture_output=True,
                    timeout=5.0,
                    check=False,
                )
                if res.returncode == 0 and res.stdout:
                    return res.stdout
            except Exception:
                pass
        # Portal screenshot requires async D-Bus response signal handling (wired in V2.0 OCR)
        return None

    def get_capture_method_note(self) -> str:
        return "Wayland 严禁 grabWindow(0)，V2.0 截图将通过 org.freedesktop.portal.Screenshot 或 grim 完成"


def create_linux_wayland_adapter(app: QApplication) -> PlatformAdapter:
    has_wl_paste = _find_wl_paste() is not None
    caps = PlatformCapabilities(
        platform_name="linux-wayland",
        display_label="Linux (Wayland)",
        session_type="wayland",
        supports_background_clipboard=has_wl_paste,
        clipboard_mode_note=(
            "优先通过 wl-paste --watch（wlr-data-control）实现后台监听"
            if has_wl_paste
            else LinuxWaylandClipboardWatcher.NO_WL_PASTE_MESSAGE
        ),
        supports_global_hotkey=False,
        hotkey_mode_note=(
            "Wayland 限制应用直接抢占全局热键，请复制 --toggle 命令绑定到系统快捷键"
            "（已预留 org.freedesktop.portal.GlobalShortcuts 接口）"
        ),
        supports_edge_docking=False,
        edge_docking_note=(
            "Wayland 禁止应用读取全局窗口坐标与主动贴边移动，已自动切换为「系统托盘 + 快捷键呼出」模式"
        ),
        supports_auto_paste=False,
        auto_paste_note=(
            "Wayland 禁止跨窗口注入按键，点击条目将写入剪贴板并隐藏主窗，请手动 Ctrl+V 粘贴"
        ),
        supports_screen_capture=bool(shutil.which("gdbus") or shutil.which("grim")),
        screen_capture_note="使用 org.freedesktop.portal.Screenshot / grim 安全截图（绝不黑屏）",
    )
    watcher = LinuxWaylandClipboardWatcher(app, caps)
    return PlatformAdapter(
        capabilities=caps,
        clipboard_watcher=watcher,
        hotkey_manager=LinuxWaylandHotkeyManager(app),
        window_helper=LinuxWaylandWindowHelper(),
        screen_capture=LinuxWaylandScreenCapture(),
    )

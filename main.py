"""
信创便签 (xinchuang-note) — Entrypoint
Single-instance QLocalServer IPC, --toggle / --software CLI args, QApplication bootstrap.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import signal
import sys
from pathlib import Path
from typing import List, Optional


def parse_args(argv: Optional[List[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="xinchuang-note",
        description="跨平台信创桌面便签与剪贴板效率工具（纯离线零联网）",
    )
    parser.add_argument(
        "--toggle",
        action="store_true",
        help="单实例唤醒或隐藏主窗口（适用于系统快捷键与 Wayland 环境）",
    )
    parser.add_argument(
        "--software",
        action="store_true",
        help="强制启用纯 CPU 软件渲染兜底（适配国产显卡与老旧驱动）",
    )
    parser.add_argument(
        "--minimized",
        action="store_true",
        help="启动后直接最小化驻留系统托盘",
    )
    parser.add_argument(
        "--data-dir",
        type=str,
        default=None,
        help="指定自定义本地数据存储目录（覆盖默认路径）",
    )
    parser.add_argument(
        "--version",
        action="store_true",
        help="显示程序版本信息并退出",
    )
    return parser.parse_args(argv)


def _configure_software_rendering() -> None:
    """Force CPU software rendering before QApplication creation."""
    os.environ["QT_OPENGL"] = "software"
    os.environ["LIBGL_ALWAYS_SOFTWARE"] = "1"
    os.environ["QT_XCB_GL_INTEGRATION"] = "none"
    os.environ["QT_QUICK_BACKEND"] = "software"
    os.environ["QSG_RHI_BACKEND"] = "software"


def build_ipc_server_name(data_dir: Path) -> str:
    """Compute a deterministic single-instance IPC socket name scoped to user + data_dir."""
    user = os.environ.get("USERNAME") or os.environ.get("USER") or "default"
    digest = hashlib.sha256(f"{user}:{data_dir.resolve()}".encode("utf-8")).hexdigest()[:12]
    return f"xinchuang-note-ipc-{digest}"


def send_ipc_command(server_name: str, command: str, timeout_ms: int = 400) -> bool:
    """Attempt to forward command to an already-running instance via QLocalSocket."""
    from PySide6.QtNetwork import QLocalSocket

    sock = QLocalSocket()
    sock.connectToServer(server_name)
    if not sock.waitForConnected(timeout_ms):
        return False
    sock.write((command + "\n").encode("utf-8"))
    sock.flush()
    sock.waitForBytesWritten(timeout_ms)
    # Wait briefly for server ACK so Windows named pipes never tear down before read
    sock.waitForReadyRead(timeout_ms)
    sock.disconnectFromServer()
    return True


def main(argv: Optional[List[str]] = None) -> int:
    args = parse_args(argv)

    from core.app_info import APP_DISPLAY_NAME, APP_NAME, APP_ORG, APP_VERSION, resolve_data_dir

    if args.version:
        print(f"{APP_DISPLAY_NAME} ({APP_NAME}) v{APP_VERSION}")
        return 0

    if args.software:
        _configure_software_rendering()

    from PySide6.QtCore import QCoreApplication, Qt, QTimer
    from PySide6.QtNetwork import QLocalServer
    from PySide6.QtWidgets import QApplication, QMessageBox

    if args.software:
        QCoreApplication.setAttribute(Qt.ApplicationAttribute.AA_UseSoftwareOpenGL, True)

    data_dir = resolve_data_dir(args.data_dir)
    server_name = build_ipc_server_name(data_dir)

    # IMPORTANT: Must use QApplication (never QGuiApplication) so Linux system tray menus work
    app = QApplication(sys.argv)
    app.setApplicationName(APP_NAME)
    app.setApplicationDisplayName(APP_DISPLAY_NAME)
    app.setOrganizationName(APP_ORG)
    app.setApplicationVersion(APP_VERSION)
    app.setQuitOnLastWindowClosed(False)

    # Single-instance check: forward --toggle or SHOW to existing process
    ipc_cmd = "TOGGLE" if args.toggle else "SHOW"
    if send_ipc_command(server_name, ipc_cmd):
        return 0

    # Start IPC local server for future --toggle calls
    QLocalServer.removeServer(server_name)
    ipc_server = QLocalServer(app)
    ipc_server.listen(server_name)

    from core.clipboard_manager import ClipboardManager
    from core.database import Database
    from platform_adapter.detector import create_platform_adapter
    from ui.main_window import MainWindow
    from ui.theme_manager import apply_theme
    from ui.tray_manager import TrayManager

    db = Database(data_dir)
    apply_theme(app, db.get_setting("theme", "warm_yellow"))

    clipboard_manager = ClipboardManager(db)
    adapter = create_platform_adapter(app)
    window = MainWindow(app, db, clipboard_manager, adapter)
    tray = TrayManager(app)
    window.set_tray_icon(tray.tray)

    # Wire tray <-> window <-> platform adapter
    window.on_pause_state_changed = tray.set_paused_state  # type: ignore[attr-defined]
    tray.toggle_window_requested.connect(window.toggle_visibility)
    tray.toggle_pause_requested.connect(window.set_clipboard_paused)
    tray.sync_clipboard_requested.connect(window.sync_clipboard_now)
    tray.open_settings_requested.connect(window.open_settings_dialog)

    def _quit_app() -> None:
        window.prepare_for_quit()
        adapter.cleanup()
        tray.hide()
        ipc_server.close()
        db.close()
        app.quit()

    _confirming_quit = False

    def _request_user_quit() -> None:
        nonlocal _confirming_quit
        if _confirming_quit:
            return
        _confirming_quit = True
        try:
            count = window.notes_tab.floating_note_count()
            parent = (
                window
                if window.isVisible() and not window._is_edge_hidden
                else None
            )
            box = QMessageBox(parent)
            box.setWindowTitle("确认退出")
            box.setIcon(QMessageBox.Icon.Question)
            box.setWindowFlags(box.windowFlags() | Qt.WindowType.WindowStaysOnTopHint)
            if count > 0:
                msg = (
                    f"当前桌面有 {count} 张便签。\n"
                    "程序关闭后，桌面便签将会消失（下次启动会自动恢复到原位置），是否退出程序？"
                )
            else:
                msg = "程序关闭后，桌面便签将会消失（下次启动会自动恢复到原位置），是否退出程序？"
            box.setText(msg)
            btn_quit = box.addButton("退出程序", QMessageBox.ButtonRole.AcceptRole)
            btn_cancel = box.addButton("取消", QMessageBox.ButtonRole.RejectRole)
            box.setDefaultButton(btn_cancel)
            box.setEscapeButton(btn_cancel)
            box.exec()
            if box.clickedButton() is btn_quit:
                _quit_app()
        finally:
            _confirming_quit = False

    tray.quit_requested.connect(_request_user_quit)
    app.aboutToQuit.connect(adapter.cleanup)

    # Handle incoming single-instance IPC commands
    def _on_new_ipc_connection() -> None:
        while ipc_server.hasPendingConnections():
            client = ipc_server.nextPendingConnection()
            if client is None:
                continue

            def _handle_client(sock=client) -> None:
                raw = bytes(sock.readAll()).decode("utf-8", errors="ignore").strip().upper()
                if not raw:
                    return
                sock.write(b"OK\n")
                sock.flush()
                sock.waitForBytesWritten(150)
                sock.disconnectFromServer()
                sock.deleteLater()
                if raw == "TOGGLE":
                    window.toggle_visibility()
                elif raw == "SHOW":
                    window.show_and_activate()
                elif raw == "QUIT":
                    _quit_app()

            if client.bytesAvailable() > 0:
                _handle_client()
            else:
                client.readyRead.connect(_handle_client)
                client.disconnected.connect(client.deleteLater)

    ipc_server.newConnection.connect(_on_new_ipc_connection)

    # Wire clipboard watcher -> ClipboardManager
    adapter.clipboard_watcher.payload_captured.connect(clipboard_manager.ingest_payload)
    adapter.clipboard_watcher.start()

    # Wire global hotkey -> toggle window
    adapter.hotkey_manager.hotkey_triggered.connect(lambda _hk: window.toggle_visibility())
    if adapter.hotkey_manager.supports_native_hotkey():
        saved_hk = db.get_setting("hotkey", "Ctrl+Shift+V")
        if saved_hk:
            adapter.hotkey_manager.register(saved_hk)

    tray.show()
    if not args.minimized:
        window.show()
    QTimer.singleShot(0, window.restore_floating_notes)

    # Allow clean Ctrl+C shutdown from terminal
    signal.signal(signal.SIGINT, lambda *_: _quit_app())
    sig_timer = QTimer(app)
    sig_timer.start(250)
    sig_timer.timeout.connect(lambda: None)

    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())

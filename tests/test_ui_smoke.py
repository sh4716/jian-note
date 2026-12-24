"""Headless UI smoke tests for MainWindow, all 4 tabs, themes, Wayland UI degradation, and IPC."""

from __future__ import annotations

from pathlib import Path

import pytest
from PySide6.QtNetwork import QLocalServer
from PySide6.QtWidgets import QApplication

from core.clipboard_manager import ClipboardManager, ClipboardPayload
from core.database import Database
from main import build_ipc_server_name, send_ipc_command
from platform_adapter.detector import create_platform_adapter
from ui.main_window import MainWindow
from ui.tabs.settings_dialog import SettingsDialog
from ui.theme_manager import THEMES, apply_theme
from ui.tray_manager import TrayManager


@pytest.fixture(scope="module")
def qapp():
    app = QApplication.instance() or QApplication([])
    return app


def test_main_window_tabs_themes_and_floating_note(qapp, tmp_path: Path) -> None:
    db = Database(tmp_path / "ui_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    tray = TrayManager(qapp)
    try:
        # Apply all 4 themes
        for key, _label in THEMES:
            assert apply_theme(qapp, key) == key

        # Ingest clipboard item and refresh
        mgr.ingest_payload(ClipboardPayload("text", text="第一行公文\n第二行公文。"))
        qapp.processEvents()
        assert len(win.clipboard_tab._items_by_id) == 1

        # Switch across all 4 tabs
        for idx in range(4):
            win.switch_tab(idx)
            assert win.stack.currentIndex() == idx

        # Notes tab: pop out floating note & sync
        win.notes_tab._create_note("todo")
        win.notes_tab._popout_current_note()
        assert len(win.notes_tab._floating_windows) == 1
        win.notes_tab.close_all_floating()
        assert len(win.notes_tab._floating_windows) == 0

        # Toolbox tab: wash + RMB + desensitize + stats
        win.toolbox_tab.load_text_for_wash("测试公文\n断行合并。")
        assert "测试公文断行合并。" in win.toolbox_tab.wash_output.toPlainText()
        win.toolbox_tab.rmb_input.setText("12580.5")
        assert win.toolbox_tab.rmb_result_label.text() == "壹万贰仟伍佰捌拾元伍角整"

        # Pause toggle updates both badge and tray
        win.on_pause_state_changed = tray.set_paused_state
        win.set_clipboard_paused(True)
        assert win.status_badge.text() == "已暂停"
        assert tray.act_pause.isChecked() is True
    finally:
        win.prepare_for_quit()
        win.close()
        adapter.cleanup()
        db.close()


def test_wayland_ui_degradation_controls(qapp, tmp_path: Path) -> None:
    db = Database(tmp_path / "wl_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={"XDG_SESSION_TYPE": "wayland"}, sys_platform="linux")
    win = MainWindow(qapp, db, mgr, adapter)
    dlg = SettingsDialog(db, adapter, win)
    try:
        # Edge docking MUST be disabled & unchecked on Wayland
        assert dlg.chk_edge_dock.isEnabled() is False
        assert dlg.chk_edge_dock.isChecked() is False

        # Auto-paste toggle MUST be hidden on Wayland (PRD 3.2 #5)
        assert dlg.chk_auto_paste.isHidden() is True

        # Native hotkey edit absent, --toggle command copy input present
        assert dlg.hotkey_edit is None
        assert "--toggle" in dlg.toggle_cmd_edit.text()

        # Simulate degraded clipboard banner on Wayland
        win._on_watcher_status_changed(False, "Wayland 合成器不支持后台监听")
        assert not win.clipboard_tab.warning_banner.isHidden()
        assert win.status_badge.text() == "激活同步"
    finally:
        dlg.close()
        win.prepare_for_quit()
        win.close()
        adapter.cleanup()
        db.close()


def test_single_instance_ipc_toggle(qapp, tmp_path: Path) -> None:
    import subprocess
    import sys
    from PySide6.QtCore import QEventLoop, QTimer

    server_name = build_ipc_server_name(tmp_path / "ipc_test")
    QLocalServer.removeServer(server_name)
    server = QLocalServer(qapp)
    assert server.listen(server_name)

    received = []
    loop = QEventLoop()

    def _on_conn():
        client = server.nextPendingConnection()
        if client is None:
            return

        def _read(sock=client):
            msg = bytes(sock.readAll()).decode("utf-8").strip()
            if msg:
                received.append(msg)
                sock.write(b"OK\n")
                sock.flush()
                sock.waitForBytesWritten(200)
                sock.disconnectFromServer()
                sock.deleteLater()
                loop.quit()

        if client.bytesAvailable() > 0:
            _read()
        else:
            client.readyRead.connect(_read)

    server.newConnection.connect(_on_conn)
    QTimer.singleShot(3000, loop.quit)

    # Spawn a real second Python process calling send_ipc_command (mirrors `main.py --toggle`)
    proc = subprocess.Popen(
        [
            sys.executable,
            "-c",
            f"from main import send_ipc_command; assert send_ipc_command({server_name!r}, 'TOGGLE')",
        ]
    )
    try:
        loop.exec()
        proc.wait(timeout=3.0)
        assert proc.returncode == 0
        assert received == ["TOGGLE"]
    finally:
        server.close()

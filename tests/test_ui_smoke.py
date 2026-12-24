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


def test_floating_notes_session_persist_and_restore(qapp, tmp_path: Path) -> None:
    db = Database(tmp_path / "floating_session_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    win2 = None
    try:
        # Create and pop out 2 distinct floating sticky notes
        win.notes_tab._create_note("text")
        n1_id = win.notes_tab._current_note_id
        assert n1_id is not None
        win.notes_tab._popout_current_note()
        fw1 = win.notes_tab._floating_windows[(n1_id, None)]
        fw1.resize(260, 280)
        fw1.move(60, 50)
        fw1._cycle_opacity()

        win.notes_tab._create_note("todo")
        n2_id = win.notes_tab._current_note_id
        assert n2_id is not None and n2_id != n1_id
        win.notes_tab._popout_current_note()
        fw2 = win.notes_tab._floating_windows[(n2_id, None)]
        fw2.resize(300, 240)
        fw2.move(220, 120)
        fw2.btn_pin.setChecked(False)
        qapp.processEvents()

        assert win.notes_tab.floating_note_count() == 2
        expected = {
            n1_id: fw1.export_session_state(),
            n2_id: fw2.export_session_state(),
        }

        # Quit preserves all open floating notes' session before closing
        win.prepare_for_quit()
        win.close()
        assert win.notes_tab.floating_note_count() == 0

        # Rebuild MainWindow with the same DB and restore session
        win2 = MainWindow(qapp, db, mgr, adapter)
        restored_count = win2.restore_floating_notes()
        qapp.processEvents()

        assert restored_count == 2
        assert win2.notes_tab.floating_note_count() == 2

        for nid, exp in expected.items():
            restored_fw = win2.notes_tab._floating_windows[(nid, None)]
            assert restored_fw.x() == exp["x"]
            assert restored_fw.y() == exp["y"]
            assert restored_fw.width() == exp["w"]
            assert restored_fw.height() == exp["h"]
            assert restored_fw.btn_pin.isChecked() == exp["always_on_top"]
            assert restored_fw._opacity_idx == exp["opacity_idx"]
    finally:
        if win2 is not None:
            win2.prepare_for_quit()
            win2.close()
        adapter.cleanup()
        db.close()


def test_main_window_translucent_and_always_on_top(qapp, tmp_path: Path) -> None:
    from PySide6.QtCore import Qt

    db = Database(tmp_path / "translucent_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    try:
        assert win.testAttribute(Qt.WidgetAttribute.WA_TranslucentBackground) is True
        assert win.autoFillBackground() is False
        win.move(100, 90)
        win.show()
        qapp.processEvents()
        orig_pos = win.pos()

        adapter.window_helper.set_always_on_top(win, True)
        qapp.processEvents()
        assert win.testAttribute(Qt.WidgetAttribute.WA_TranslucentBackground) is True
        assert bool(win.windowFlags() & Qt.WindowType.WindowStaysOnTopHint)
        assert win.pos() == orig_pos

        adapter.window_helper.set_always_on_top(win, False)
        qapp.processEvents()
        assert win.testAttribute(Qt.WidgetAttribute.WA_TranslucentBackground) is True
        assert not bool(win.windowFlags() & Qt.WindowType.WindowStaysOnTopHint)
        assert win.pos() == orig_pos
    finally:
        win.prepare_for_quit()
        win.close()
        adapter.cleanup()
        db.close()


def test_reminder_due_flash_snooze_and_clear(qapp, tmp_path: Path) -> None:
    from unittest.mock import patch

    from core.database import now_ms

    db = Database(tmp_path / "reminder_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    try:
        past_ts = now_ms() - 60_000
        note = db.create_note(
            title="提交季度报表",
            content="- [ ] 核对数据\n- [x] 整理附件",
            note_type="todo",
            remind_at=past_ts,
        )
        win.notes_tab.refresh(select_first=False)

        # Verify DB due query
        due = db.list_due_reminders()
        assert [n.id for n in due] == [note.id]

        # Open floating window for this note
        fw = win.notes_tab.open_or_focus_floating_note(note.id)
        assert fw is not None
        assert "提醒" in fw.status_label.text()

        # 1. Trigger due reminder -> notifies, flashes floating window, shows alert dialog
        with patch.object(adapter.window_helper, "send_notification") as mock_notify:
            triggered = win.check_due_reminders()
            qapp.processEvents()
            assert triggered == 1
            mock_notify.assert_called_once()
            assert fw._flashing is True
            assert fw.status_label.text() == "提醒时间到"
            assert "3px solid #EF4444" in fw.frame.styleSheet()
            assert note.id in win._active_alert_dialogs

            # 2. Polling again with unchanged remind_at must NOT re-trigger
            assert win.check_due_reminders() == 0
            assert mock_notify.call_count == 1

            # 3. Click "稍后 10 分钟" -> stops flash & pushes remind_at ~10min into future
            dlg = win._active_alert_dialogs[note.id]
            before_snooze = now_ms()
            dlg.btn_snooze.click()
            qapp.processEvents()
            assert fw._flashing is False
            snoozed_note = db.get_note(note.id)
            assert snoozed_note is not None and snoozed_note.remind_at is not None
            assert snoozed_note.remind_at >= before_snooze + 9 * 60 * 1000
            assert db.list_due_reminders() == []

            # 4. Simulate 10 minutes passing -> triggers again & flashes again
            triggered2 = win.check_due_reminders(now_ts_ms=snoozed_note.remind_at + 1000)
            qapp.processEvents()
            assert triggered2 == 1
            assert mock_notify.call_count == 2
            assert fw._flashing is True

            # 5. Click "知道了" -> clears remind_at in DB & stops flash
            dlg2 = win._active_alert_dialogs[note.id]
            dlg2.btn_ack.click()
            qapp.processEvents()
            assert fw._flashing is False
            cleared_note = db.get_note(note.id)
            assert cleared_note is not None and cleared_note.remind_at is None
            assert db.list_due_reminders() == []
    finally:
        win.prepare_for_quit()
        win.close()
        adapter.cleanup()
        db.close()


def test_vector_icons_no_emoji_and_floating_8way_resize(qapp, tmp_path: Path) -> None:
    import re
    from PySide6.QtCore import QPoint, Qt

    from ui.icons import create_ui_icon

    # 1. All 13 vector UI icons render non-null and use cache
    expected_icons = (
        "pin",
        "pin_filled",
        "alarm",
        "alarm_active",
        "opacity",
        "palette",
        "pause",
        "play",
        "settings",
        "minimize",
        "close",
        "note",
        "todo",
        "popout",
    )
    for name in expected_icons:
        ic1 = create_ui_icon(name, "#334155", 16)
        ic2 = create_ui_icon(name, "#334155", 16)
        assert not ic1.isNull()
        assert ic1 is ic2

    # 2. Verify zero emoji characters remain in ui/**/*.py
    emoji_pat = re.compile(r"[\U00010000-\U0010ffff\u2300-\u27bf\u2b00-\u2bff\u2139]")
    ui_root = Path(__file__).resolve().parent.parent / "ui"
    for py_file in sorted(ui_root.rglob("*.py")):
        hits = emoji_pat.findall(py_file.read_text(encoding="utf-8"))
        assert not hits, f"Found unexpected emoji/symbol {hits} in {py_file}"

    # 3. Verify MainWindow icons & FloatingNoteWindow 8-way resizing
    db = Database(tmp_path / "resize_icon_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    try:
        for btn in (win.btn_pause, win.btn_pin, win.btn_settings, win.btn_min, win.btn_close):
            assert btn.text() == ""
            assert not btn.icon().isNull()

        win._apply_theme_key("dark")
        assert win._icon_color() == "#CBD5E1"
        win._apply_theme_key("warm_yellow")
        assert win._icon_color() == "#334155"

        note = db.create_note(title="缩放测试", content="body", is_pinned=True)
        fw = win.notes_tab.open_or_focus_floating_note(note.id)
        assert fw is not None
        fw.resize(300, 320)
        fw.move(120, 120)
        qapp.processEvents()

        # Check all 8 edge/corner hit zones + center
        w, h = fw.width(), fw.height()
        assert fw._hit_test_edges(QPoint(2, 2)) == "TL"
        assert fw._hit_test_edges(QPoint(w - 2, 2)) == "TR"
        assert fw._hit_test_edges(QPoint(2, h - 2)) == "BL"
        assert fw._hit_test_edges(QPoint(w - 2, h - 2)) == "BR"
        assert fw._hit_test_edges(QPoint(2, h // 2)) == "L"
        assert fw._hit_test_edges(QPoint(w - 2, h // 2)) == "R"
        assert fw._hit_test_edges(QPoint(w // 2, 2)) == "T"
        assert fw._hit_test_edges(QPoint(w // 2, h - 2)) == "B"
        assert fw._hit_test_edges(QPoint(w // 2, h // 2)) == ""

        # Verify resize updates geometry, clamps to min size, and emits geometry_changed
        resizes = []
        fw.geometry_changed.connect(lambda: resizes.append(1))
        start_pos = QPoint(420, 440)
        assert fw._begin_resize("BR", start_pos) is True
        fw._apply_resize(QPoint(470, 500))
        assert fw.width() == 350 and fw.height() == 380

        # Shrinking past minimum is clamped cleanly
        fw._apply_resize(QPoint(100, 100))
        assert fw.width() == fw.minimumWidth()
        assert fw.height() == fw.minimumHeight()

        fw._end_resize()
        assert len(resizes) == 1
        assert fw._resize_edges == ""
    finally:
        win.prepare_for_quit()
        win.close()
        adapter.cleanup()
        db.close()


def test_theme_spinbox_arrows_and_split_todo_floating_cards(qapp, tmp_path: Path) -> None:
    import re

    from ui.floating_note import parse_todo_markdown
    from ui.theme_manager import load_theme_qss

    # 1. Verify all 4 themes inject QSpinBox::up-arrow & generated PNG files exist on disk
    url_pat = re.compile(r"url\(([^)]+\.png)\)")
    for theme_key, _label in THEMES:
        qss = load_theme_qss(theme_key)
        assert "QSpinBox::up-arrow" in qss
        assert "QSpinBox::down-arrow" in qss
        assert "QComboBox::down-arrow" in qss
        urls = set(url_pat.findall(qss))
        assert len(urls) >= 2
        for u in urls:
            png_file = Path(u)
            assert png_file.is_file() and png_file.stat().st_size > 0

    # 2. Verify splitting todo into individual floating sticky cards, checking item 0,
    #    persisting without affecting item 1, and restoring positions on restart.
    db = Database(tmp_path / "split_todo_data")
    mgr = ClipboardManager(db)
    adapter = create_platform_adapter(qapp, env={}, sys_platform="win32")
    win = MainWindow(qapp, db, mgr, adapter)
    win2 = None
    try:
        todo_note = db.create_note(
            title="周报待办",
            content="- [ ] 汇总科室数据\n- [ ] 发送领导审阅",
            note_type="todo",
            theme_color="#E8F5E9",
        )
        win.notes_tab._current_note_id = todo_note.id
        win.notes_tab.refresh(select_first=False)

        assert win.notes_tab.btn_popout.text() == "拆出清单"
        assert not win.notes_tab.btn_popout_split.isHidden()

        count = win.notes_tab._split_current_todos()
        qapp.processEvents()
        assert count == 2
        assert win.notes_tab.floating_note_count() == 2

        fw0 = win.notes_tab._floating_windows[(todo_note.id, 0)]
        fw1 = win.notes_tab._floating_windows[(todo_note.id, 1)]
        assert fw0.todo_item_index == 0
        assert fw1.todo_item_index == 1
        assert fw0.single_todo_text.toPlainText() == "汇总科室数据"
        assert fw1.single_todo_text.toPlainText() == "发送领导审阅"

        # Move to explicit coords inside offscreen viewport
        fw0.move(70, 60)
        fw0.resize(240, 140)
        fw1.move(280, 120)
        fw1.resize(250, 150)

        # Check item 0 in its independent floating card and persist
        fw0.single_todo_check.setChecked(True)
        fw0.flush_pending_save()
        qapp.processEvents()

        fresh = db.get_note(todo_note.id)
        assert fresh is not None
        parsed = parse_todo_markdown(fresh.content)
        assert parsed == [(True, "汇总科室数据"), (False, "发送领导审阅")]
        assert fresh.content.splitlines()[0] == "- [x] 汇总科室数据"
        assert fresh.content.splitlines()[1] == "- [ ] 发送领导审阅"

        exp0 = fw0.export_session_state()
        exp1 = fw1.export_session_state()
        assert exp0["todo_item_index"] == 0
        assert exp1["todo_item_index"] == 1

        # Quit & rebuild MainWindow -> restore both single-todo sticky cards at original positions
        win.prepare_for_quit()
        win.close()
        assert win.notes_tab.floating_note_count() == 0

        win2 = MainWindow(qapp, db, mgr, adapter)
        restored = win2.restore_floating_notes()
        qapp.processEvents()
        assert restored == 2
        assert win2.notes_tab.floating_note_count() == 2

        r0 = win2.notes_tab._floating_windows[(todo_note.id, 0)]
        r1 = win2.notes_tab._floating_windows[(todo_note.id, 1)]
        assert r0.x() == exp0["x"] and r0.y() == exp0["y"]
        assert r0.width() == exp0["w"] and r0.height() == exp0["h"]
        assert r0.single_todo_check.isChecked() is True
        assert r1.x() == exp1["x"] and r1.y() == exp1["y"]
        assert r1.width() == exp1["w"] and r1.height() == exp1["h"]
        assert r1.single_todo_check.isChecked() is False
    finally:
        if win2 is not None:
            win2.prepare_for_quit()
            win2.close()
        adapter.cleanup()
        db.close()

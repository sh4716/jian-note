"""Desktop notes & checkbox todo tab with debounced auto-save and floating pop-out."""

from __future__ import annotations

import json
from typing import Dict, List, Optional, Tuple

from PySide6.QtCore import QSize, Qt, QTimer, Signal
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import (
    QDialog,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSplitter,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from core.app_info import NOTE_COLORS
from core.database import Database, NoteItem
from ui.floating_note import FloatingNoteWindow, TodoEditorWidget, parse_todo_markdown
from ui.icons import create_ui_icon
from ui.reminder_dialogs import ReminderPickerDialog, format_remind_full, format_remind_short


class NotesTab(QWidget):
    """Multi-note & checkbox todo manager with independent floating sticky-note support."""

    toast_requested = Signal(str)

    def __init__(self, db: Database, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.db = db
        self._notes_by_id: Dict[int, NoteItem] = {}
        self._current_note_id: Optional[int] = None
        self._loading = False
        self._icon_color = "#334155"
        self._floating_windows: Dict[Tuple[int, Optional[int]], FloatingNoteWindow] = {}
        self._preserving_session = False

        self._save_timer = QTimer(self)
        self._save_timer.setSingleShot(True)
        self._save_timer.setInterval(300)
        self._save_timer.timeout.connect(self._persist_current_note)

        self._session_save_timer = QTimer(self)
        self._session_save_timer.setSingleShot(True)
        self._session_save_timer.setInterval(400)
        self._session_save_timer.timeout.connect(self.save_floating_session)

        self._build_ui()
        self.refresh(select_first=True)

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(10, 8, 10, 8)
        layout.setSpacing(7)

        # Top action & search bar
        top = QHBoxLayout()
        top.setSpacing(6)
        btn_new_note = QPushButton("+ 便签", self)
        btn_new_note.setProperty("primary", True)
        btn_new_note.clicked.connect(lambda: self._create_note("text"))
        top.addWidget(btn_new_note)

        btn_new_todo = QPushButton("+ 待办", self)
        btn_new_todo.clicked.connect(lambda: self._create_note("todo"))
        top.addWidget(btn_new_todo)

        self.search_input = QLineEdit(self)
        self.search_input.setPlaceholderText("筛选便签/待办...")
        self.search_input.setClearButtonEnabled(True)
        self.search_input.textChanged.connect(lambda _: self.refresh(select_first=False))
        top.addWidget(self.search_input, 1)
        layout.addLayout(top)

        # Vertical splitter: compact list on top, active editor below
        splitter = QSplitter(Qt.Orientation.Vertical, self)

        self.note_list = QListWidget(splitter)
        self.note_list.setIconSize(QSize(15, 15))
        self.note_list.currentItemChanged.connect(self._on_list_selection_changed)
        splitter.addWidget(self.note_list)

        # Editor pane
        editor_pane = QWidget(splitter)
        ed_layout = QVBoxLayout(editor_pane)
        ed_layout.setContentsMargins(0, 4, 0, 0)
        ed_layout.setSpacing(6)

        title_row = QHBoxLayout()
        title_row.setSpacing(5)
        self.title_edit = QLineEdit(editor_pane)
        self.title_edit.setPlaceholderText("输入便签标题...")
        self.title_edit.textChanged.connect(self._schedule_save)
        title_row.addWidget(self.title_edit, 1)

        self.btn_mode = QPushButton("切为待办", editor_pane)
        self.btn_mode.setProperty("cardAction", True)
        self.btn_mode.setToolTip("在纯文本便签与待办清单间切换")
        self.btn_mode.clicked.connect(self._toggle_note_mode)
        title_row.addWidget(self.btn_mode)
        ed_layout.addLayout(title_row)

        # Color swatches & mode strip
        color_row = QHBoxLayout()
        color_row.setSpacing(5)

        self._color_buttons: Dict[str, QPushButton] = {}
        for name, hex_color in NOTE_COLORS:
            cb = QPushButton("", editor_pane)
            cb.setFixedSize(16, 16)
            cb.setToolTip(f"便签颜色：{name}")
            cb.setStyleSheet(
                f"QPushButton {{ background-color: {hex_color}; border: 1px solid #94A3B8; border-radius: 8px; }}"
                f"QPushButton:hover {{ border: 2px solid #0F172A; }}"
            )
            cb.clicked.connect(lambda checked=False, c=hex_color: self._set_note_color(c))
            self._color_buttons[hex_color] = cb
            color_row.addWidget(cb)

        color_row.addStretch(1)

        self.btn_pin = QPushButton("置顶", editor_pane)
        self.btn_pin.setProperty("cardAction", True)
        self.btn_pin.setIconSize(QSize(14, 14))
        self.btn_pin.setIcon(create_ui_icon("pin", self._icon_color, 16))
        self.btn_pin.clicked.connect(self._toggle_pin)
        color_row.addWidget(self.btn_pin)

        self.btn_remind = QPushButton("提醒", editor_pane)
        self.btn_remind.setProperty("cardAction", True)
        self.btn_remind.setIconSize(QSize(14, 14))
        self.btn_remind.setIcon(create_ui_icon("alarm", self._icon_color, 16))
        self.btn_remind.setToolTip("设置或清除定时提醒")
        self.btn_remind.clicked.connect(self._on_edit_reminder)
        color_row.addWidget(self.btn_remind)

        self.btn_delete = QPushButton("删除", editor_pane)
        self.btn_delete.setProperty("cardAction", True)
        self.btn_delete.setProperty("danger", True)
        self.btn_delete.clicked.connect(self._delete_current_note)
        color_row.addWidget(self.btn_delete)
        ed_layout.addLayout(color_row)

        # Popout actions strip (spacious for both "拆出清单" and "逐条拆出")
        popout_row = QHBoxLayout()
        popout_row.setSpacing(6)

        self.btn_popout = QPushButton("拆出悬浮窗", editor_pane)
        self.btn_popout.setProperty("cardAction", True)
        self.btn_popout.setToolTip("将当前便签拆出为独立的桌面小便签悬浮窗")
        self.btn_popout.clicked.connect(self._popout_current_note)
        popout_row.addWidget(self.btn_popout)

        self.btn_popout_split = QPushButton("逐条拆出", editor_pane)
        self.btn_popout_split.setProperty("cardAction", True)
        self.btn_popout_split.setToolTip("将未完成的每条待办拆成独立桌面小便签")
        self.btn_popout_split.clicked.connect(self._split_current_todos)
        self.btn_popout_split.hide()
        popout_row.addWidget(self.btn_popout_split)

        popout_row.addStretch(1)
        ed_layout.addLayout(popout_row)

        # Stacked editor: plain text vs todo checklist
        self.editor_stack = QStackedWidget(editor_pane)
        self.text_edit = QPlainTextEdit(self.editor_stack)
        self.text_edit.setPlaceholderText("在此记录便签内容，输入即自动保存（无需 Ctrl+S）...")
        self.text_edit.textChanged.connect(self._schedule_save)
        self.editor_stack.addWidget(self.text_edit)

        self.todo_editor = TodoEditorWidget(self.editor_stack)
        self.todo_editor.content_changed.connect(self._schedule_save)
        self.todo_editor.item_popout_requested.connect(self._on_editor_todo_item_popout)
        self.editor_stack.addWidget(self.todo_editor)
        ed_layout.addWidget(self.editor_stack, 1)

        self.save_status_label = QLabel("已自动保存", editor_pane)
        self.save_status_label.setProperty("muted", True)
        ed_layout.addWidget(self.save_status_label)

        splitter.addWidget(editor_pane)
        splitter.setSizes([145, 310])
        layout.addWidget(splitter, 1)

    def set_icon_color(self, color: str) -> None:
        self._icon_color = color
        self.todo_editor.set_icon_color(color)
        for idx in range(self.note_list.count()):
            item = self.note_list.item(idx)
            nid = int(item.data(Qt.ItemDataRole.UserRole))
            note = self._notes_by_id.get(nid)
            if note is not None:
                item.setIcon(
                    create_ui_icon("todo" if note.note_type == "todo" else "note", self._icon_color, 16)
                )
        cur_note = self._notes_by_id.get(self._current_note_id) if self._current_note_id is not None else None
        if cur_note is not None:
            self._update_pin_button(cur_note)
            self._update_remind_controls(cur_note)
        else:
            self.btn_pin.setIcon(create_ui_icon("pin", self._icon_color, 16))
            self.btn_remind.setIcon(create_ui_icon("alarm", self._icon_color, 16))

    @staticmethod
    def _format_list_label(note: NoteItem) -> str:
        pin_prefix = "[顶] " if note.is_pinned else ""
        remind_prefix = "[提醒] " if note.remind_at is not None else ""
        title = note.title.strip() or (
            note.content.splitlines()[0][:20] if note.content.strip() else "未命名便签"
        )
        return f"{pin_prefix}{remind_prefix}{title}"

    def refresh(self, *, select_first: bool = False) -> None:
        notes = self.db.list_notes(search=self.search_input.text())
        self._notes_by_id = {n.id: n for n in notes}

        self.note_list.blockSignals(True)
        self.note_list.clear()
        selected_row = -1
        for idx, note in enumerate(notes):
            lw_item = QListWidgetItem(
                create_ui_icon("todo" if note.note_type == "todo" else "note", self._icon_color, 16),
                self._format_list_label(note),
            )
            lw_item.setData(Qt.ItemDataRole.UserRole, note.id)
            self.note_list.addItem(lw_item)
            if note.id == self._current_note_id:
                selected_row = idx
        self.note_list.blockSignals(False)

        if selected_row >= 0:
            self.note_list.setCurrentRow(selected_row)
            self._load_note_into_editor(self._notes_by_id[self._current_note_id])  # type: ignore[index]
        elif notes and (select_first or self._current_note_id not in self._notes_by_id):
            self.note_list.setCurrentRow(0)
            self._load_note_into_editor(notes[0])
        elif not notes:
            self._current_note_id = None
            self._set_editor_enabled(False)

    def _set_editor_enabled(self, enabled: bool) -> None:
        for w in (
            self.title_edit,
            self.text_edit,
            self.todo_editor,
            self.btn_mode,
            self.btn_pin,
            self.btn_remind,
            self.btn_popout,
            self.btn_popout_split,
            self.btn_delete,
        ):
            w.setEnabled(enabled)
        if not enabled:
            self.btn_popout.setText("拆出悬浮窗")
            self.btn_popout_split.hide()
            self._loading = True
            self.title_edit.clear()
            self.text_edit.clear()
            self.todo_editor.set_markdown("")
            self.save_status_label.setText("点击上方「+ 便签」或「+ 待办」开始记录")
            self._loading = False

    def _update_pin_button(self, note: NoteItem) -> None:
        self.btn_pin.setText("已置顶" if note.is_pinned else "置顶")
        self.btn_pin.setIcon(
            create_ui_icon("pin_filled" if note.is_pinned else "pin", self._icon_color, 16)
        )

    def _load_note_into_editor(self, note: NoteItem) -> None:
        self._loading = True
        try:
            self._set_editor_enabled(True)
            self._current_note_id = note.id
            self.title_edit.setText(note.title)
            self._update_pin_button(note)
            self._update_remind_controls(note)
            if note.note_type == "todo":
                self.editor_stack.setCurrentIndex(1)
                self.todo_editor.set_markdown(note.content)
                self.btn_mode.setText("切为文本")
                self.btn_popout.setText("拆出清单")
                self.btn_popout.setToolTip("将当前待办清单整体拆出为桌面悬浮窗")
                self.btn_popout_split.setVisible(True)
            else:
                self.editor_stack.setCurrentIndex(0)
                self.text_edit.setPlainText(note.content)
                self.btn_mode.setText("切为待办")
                self.btn_popout.setText("拆出悬浮窗")
                self.btn_popout.setToolTip("将当前便签拆出为独立的桌面小便签悬浮窗")
                self.btn_popout_split.setVisible(False)
            if note.remind_at is not None:
                self.save_status_label.setText(
                    f"已自动保存 · 提醒 {format_remind_short(note.remind_at)}"
                )
            else:
                self.save_status_label.setText("已自动保存")
        finally:
            self._loading = False

    def _on_list_selection_changed(
        self,
        current: Optional[QListWidgetItem],
        previous: Optional[QListWidgetItem],
    ) -> None:
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist_current_note()
        if current is None:
            return
        note_id = int(current.data(Qt.ItemDataRole.UserRole))
        note = self._notes_by_id.get(note_id)
        if note is not None:
            self._load_note_into_editor(note)

    def _create_note(self, note_type: str) -> None:
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist_current_note()
        title = "新待办清单" if note_type == "todo" else "新便签"
        color = "#E8F5E9" if note_type == "todo" else "#FFF9C4"
        note = self.db.create_note(title=title, content="", note_type=note_type, theme_color=color)
        self._current_note_id = note.id
        self.refresh(select_first=False)
        self.title_edit.setFocus()
        self.title_edit.selectAll()
        self.toast_requested.emit(f"已创建{title}")

    def create_note_from_text(self, title: str, content: str) -> None:
        note = self.db.create_note(title=title, content=content, note_type="text", theme_color="#FFF9C4")
        self._current_note_id = note.id
        self.refresh(select_first=False)
        self.toast_requested.emit("已转为桌面便签")

    def _schedule_save(self) -> None:
        if self._loading or self._current_note_id is None:
            return
        self.save_status_label.setText("输入中，即将自动保存...")
        self._save_timer.start()

    def _persist_current_note(self) -> None:
        if self._current_note_id is None:
            return
        note = self._notes_by_id.get(self._current_note_id)
        if note is None:
            return
        content = (
            self.todo_editor.to_markdown()
            if note.note_type == "todo"
            else self.text_edit.toPlainText()
        )
        updated = self.db.update_note(
            self._current_note_id,
            title=self.title_edit.text().strip(),
            content=content,
        )
        if updated:
            self._notes_by_id[updated.id] = updated
            if updated.remind_at is not None:
                self.save_status_label.setText(
                    f"已自动保存 · 提醒 {format_remind_short(updated.remind_at)}"
                )
            else:
                self.save_status_label.setText("已自动保存")
            self._update_list_item_label(updated)
            # Sync all open floating windows for this note (full & single-todo)
            for fw in self._floating_windows_for_note(updated.id):
                fw.refresh_from_db()

    def _update_remind_controls(self, note: NoteItem) -> None:
        self.btn_remind.setText("提醒")
        if note.remind_at is not None:
            self.btn_remind.setIcon(create_ui_icon("alarm_active", self._icon_color, 16))
            self.btn_remind.setToolTip(
                f"提醒时间：{format_remind_full(note.remind_at)}（点击修改或清除）"
            )
        else:
            self.btn_remind.setIcon(create_ui_icon("alarm", self._icon_color, 16))
            self.btn_remind.setToolTip("设置或清除定时提醒")

    def _on_edit_reminder(self) -> None:
        if self._current_note_id is None:
            return
        self.flush_pending_save()
        note = self.db.get_note(self._current_note_id)
        if note is None:
            return
        dlg = ReminderPickerDialog(note.remind_at, note.title, self)
        if dlg.exec() != QDialog.DialogCode.Accepted:
            return
        updated: Optional[NoteItem] = None
        if dlg.result_action == "set" and dlg.selected_timestamp_ms is not None:
            updated = self.db.update_note(note.id, remind_at=dlg.selected_timestamp_ms)
            if updated is not None:
                self.toast_requested.emit(
                    f"已设置提醒：{format_remind_short(dlg.selected_timestamp_ms)}"
                )
        elif dlg.result_action == "clear":
            updated = self.db.update_note(note.id, clear_remind=True)
            if updated is not None:
                self.toast_requested.emit("已清除便签提醒")
        if updated is not None:
            self.refresh_note_by_id(updated.id, stop_flash=True)

    def refresh_note_by_id(self, note_id: int, *, stop_flash: bool = False) -> None:
        fresh = self.db.get_note(note_id)
        if fresh is None:
            return
        self._notes_by_id[note_id] = fresh
        self._update_list_item_label(fresh)
        if self._current_note_id == note_id:
            self._update_pin_button(fresh)
            self._update_remind_controls(fresh)
            if fresh.remind_at is not None:
                self.save_status_label.setText(
                    f"已自动保存 · 提醒 {format_remind_short(fresh.remind_at)}"
                )
            else:
                self.save_status_label.setText("已自动保存")
        for fw in self._floating_windows_for_note(note_id):
            if stop_flash:
                fw.stop_alert_flash()
            fw.refresh_from_db()

    def _floating_windows_for_note(self, note_id: int) -> List[FloatingNoteWindow]:
        return [fw for (nid, _idx), fw in list(self._floating_windows.items()) if nid == note_id]

    def flash_floating_note(self, note_id: int) -> bool:
        windows = self._floating_windows_for_note(note_id)
        if not windows:
            return False
        for fw in windows:
            fw.start_alert_flash()
        return True

    def stop_flash_floating_note(self, note_id: int) -> None:
        for fw in self._floating_windows_for_note(note_id):
            fw.stop_alert_flash()

    def open_or_focus_floating_note(self, note_id: int) -> Optional[FloatingNoteWindow]:
        note = self.db.get_note(note_id)
        if note is None:
            return None
        full_key = (note.id, None)
        if full_key in self._floating_windows:
            return self._open_floating_window(note, todo_item_index=None)
        existing = self._floating_windows_for_note(note.id)
        if existing:
            for fw in existing:
                fw.refresh_from_db()
                fw.show()
                fw.raise_()
            existing[0].activateWindow()
            return existing[0]
        fw = self._open_floating_window(note, todo_item_index=None)
        self.save_floating_session()
        return fw

    def _update_list_item_label(self, note: NoteItem) -> None:
        icon = create_ui_icon("todo" if note.note_type == "todo" else "note", self._icon_color, 16)
        label = self._format_list_label(note)
        for idx in range(self.note_list.count()):
            item = self.note_list.item(idx)
            if int(item.data(Qt.ItemDataRole.UserRole)) == note.id:
                item.setIcon(icon)
                item.setText(label)
                break

    def _toggle_note_mode(self) -> None:
        if self._current_note_id is None:
            return
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist_current_note()
        note = self.db.get_note(self._current_note_id)
        if note is None:
            return
        new_type = "text" if note.note_type == "todo" else "todo"
        updated = self.db.update_note(note.id, note_type=new_type)
        if updated:
            self._notes_by_id[updated.id] = updated
            self._load_note_into_editor(updated)
            self._update_list_item_label(updated)
            for fw in self._floating_windows_for_note(updated.id):
                fw.refresh_from_db()

    def _set_note_color(self, hex_color: str) -> None:
        if self._current_note_id is None:
            return
        updated = self.db.update_note(self._current_note_id, theme_color=hex_color)
        if updated:
            self._notes_by_id[updated.id] = updated
            for fw in self._floating_windows_for_note(updated.id):
                fw.refresh_from_db()
            self.toast_requested.emit("已更新便签背景色")

    def _toggle_pin(self) -> None:
        if self._current_note_id is None:
            return
        note = self._notes_by_id.get(self._current_note_id)
        if note is None:
            return
        updated = self.db.update_note(note.id, is_pinned=not note.is_pinned)
        if updated:
            self.refresh(select_first=False)
            self.toast_requested.emit("已置顶便签" if updated.is_pinned else "已取消置顶")

    def floating_note_count(self) -> int:
        return len(self._floating_windows)

    def save_floating_session(self) -> None:
        states = [fw.export_session_state() for fw in self._floating_windows.values()]
        self.db.set_setting("floating_notes_session", json.dumps(states, ensure_ascii=False))

    def _schedule_session_save(self) -> None:
        if not self._preserving_session:
            self._session_save_timer.start()

    @staticmethod
    def _compute_staggered_pos(fw: FloatingNoteWindow, step: int) -> Tuple[int, int]:
        screen = QGuiApplication.primaryScreen()
        if screen is not None:
            avail = screen.availableGeometry()
        else:
            from PySide6.QtCore import QRect

            avail = QRect(0, 0, 1280, 720)
        base_x = avail.left() + 80
        base_y = avail.top() + 80
        span_x = max(1, avail.width() - fw.width() - 100)
        span_y = max(1, avail.height() - fw.height() - 100)
        x = base_x + ((step * 28) % span_x)
        y = base_y + ((step * 32) % span_y)
        max_x = max(avail.left(), avail.right() - fw.width() + 1)
        max_y = max(avail.top(), avail.bottom() - fw.height() + 1)
        return max(avail.left(), min(x, max_x)), max(avail.top(), min(y, max_y))

    def _open_floating_window(
        self,
        note: NoteItem,
        state: Optional[dict] = None,
        *,
        todo_item_index: Optional[int] = None,
        cascade_step: Optional[int] = None,
    ) -> FloatingNoteWindow:
        key: Tuple[int, Optional[int]] = (note.id, todo_item_index)
        existing = self._floating_windows.get(key)
        if existing is not None:
            existing.refresh_from_db()
            if state is not None:
                target_pos = existing.apply_session_state(state)
                existing.show()
                if not QGuiApplication.platformName().lower().startswith("wayland"):
                    existing.move(*target_pos)
            else:
                existing.show()
            existing.raise_()
            existing.activateWindow()
            return existing

        fw = FloatingNoteWindow(self.db, note, todo_item_index=todo_item_index)
        fw.note_updated.connect(self._on_floating_note_updated)
        fw.window_closed.connect(self._on_floating_window_closed)
        fw.geometry_changed.connect(self._schedule_session_save)
        fw.todo_item_popout_requested.connect(self._open_single_todo_floating)
        fw.split_all_todos_requested.connect(self._split_note_todos_by_id)

        target_pos: Optional[tuple[int, int]] = None
        if state is not None:
            target_pos = fw.apply_session_state(state)
        elif cascade_step is not None and not QGuiApplication.platformName().lower().startswith("wayland"):
            target_pos = self._compute_staggered_pos(fw, cascade_step)
            fw.move(*target_pos)

        self._floating_windows[key] = fw
        fw.show()
        if target_pos is not None and not QGuiApplication.platformName().lower().startswith("wayland"):
            fw.move(*target_pos)
        return fw

    def _popout_current_note(self) -> None:
        if self._current_note_id is None:
            return
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist_current_note()
        note = self.db.get_note(self._current_note_id)
        if note is None:
            return

        key = (note.id, None)
        already_open = key in self._floating_windows
        self._open_floating_window(note, todo_item_index=None)
        if not already_open:
            self.save_floating_session()
            self.toast_requested.emit("已拆出独立桌面悬浮便签")

    def _on_editor_todo_item_popout(self, item_index: int) -> None:
        if self._current_note_id is None:
            return
        self.flush_pending_save()
        self._open_single_todo_floating(self._current_note_id, item_index)

    def _open_single_todo_floating(self, note_id: int, item_index: int) -> Optional[FloatingNoteWindow]:
        note = self.db.get_note(note_id)
        if note is None or note.note_type != "todo":
            return None
        items = parse_todo_markdown(note.content)
        if not (0 <= item_index < len(items)):
            return None
        key = (note.id, item_index)
        already_open = key in self._floating_windows
        step = len(self._floating_windows) if not already_open else None
        fw = self._open_floating_window(note, todo_item_index=item_index, cascade_step=step)
        if not already_open:
            self.save_floating_session()
            self.toast_requested.emit("已将单条待办拆出为桌面便签")
        return fw

    def _split_current_todos(self) -> int:
        if self._current_note_id is None:
            return 0
        self.flush_pending_save()
        return self._split_note_todos_by_id(self._current_note_id)

    def _split_note_todos_by_id(self, note_id: int) -> int:
        note = self.db.get_note(note_id)
        if note is None or note.note_type != "todo":
            return 0
        items = parse_todo_markdown(note.content)
        pending_indices = [idx for idx, (checked, _text) in enumerate(items) if not checked]
        if not pending_indices:
            self.toast_requested.emit("当前待办均已完成，无未完成事项可拆出")
            return 0

        newly_opened = 0
        base_step = len(self._floating_windows)
        for offset, idx in enumerate(pending_indices):
            key = (note.id, idx)
            already_open = key in self._floating_windows
            self._open_floating_window(
                note,
                todo_item_index=idx,
                cascade_step=(base_step + offset) if not already_open else None,
            )
            if not already_open:
                newly_opened += 1

        if newly_opened > 0:
            self.save_floating_session()
            self.toast_requested.emit(f"已拆出 {newly_opened} 张独立待办便签")
        else:
            self.toast_requested.emit("未完成待办均已在桌面展开")
        return len(pending_indices)

    def restore_floating_session(self) -> int:
        raw = self.db.get_setting("floating_notes_session", "")
        if not raw:
            return 0
        try:
            items = json.loads(raw)
        except (TypeError, ValueError):
            return 0
        if not isinstance(items, list):
            return 0

        restored = 0
        for state in items:
            if not isinstance(state, dict):
                continue
            try:
                note_id = int(state.get("note_id"))
            except (TypeError, ValueError):
                continue
            note = self.db.get_note(note_id)
            if note is None:
                continue

            raw_idx = state.get("todo_item_index", None)
            todo_idx: Optional[int] = None
            if raw_idx is not None:
                try:
                    todo_idx = int(raw_idx)
                except (TypeError, ValueError):
                    continue
                todo_items = parse_todo_markdown(note.content)
                if note.note_type != "todo" or not (0 <= todo_idx < len(todo_items)):
                    continue

            self._open_floating_window(note, state=state, todo_item_index=todo_idx)
            restored += 1
        return restored

    def _on_floating_note_updated(self, note_id: int) -> None:
        fresh = self.db.get_note(note_id)
        if fresh is None:
            return
        self._notes_by_id[note_id] = fresh
        self._update_list_item_label(fresh)
        if self._current_note_id == note_id:
            self._load_note_into_editor(fresh)
        sender_fw = self.sender()
        for fw in self._floating_windows_for_note(note_id):
            if fw is sender_fw:
                continue
            fw.refresh_from_db()

    def _on_floating_window_closed(
        self,
        note_id: int,
        todo_item_index: Optional[int] = None,
    ) -> None:
        self._floating_windows.pop((note_id, todo_item_index), None)
        if not self._preserving_session:
            self.save_floating_session()

    def _delete_current_note(self) -> None:
        if self._current_note_id is None:
            return
        reply = QMessageBox.question(
            self,
            "删除便签",
            "确定要永久删除当前便签吗？",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply != QMessageBox.StandardButton.Yes:
            return
        nid = self._current_note_id
        keys_to_close = [k for k in list(self._floating_windows.keys()) if k[0] == nid]
        for key in keys_to_close:
            fw = self._floating_windows.pop(key, None)
            if fw is not None:
                fw.close()
        if keys_to_close:
            self.save_floating_session()
        self.db.delete_note(nid)
        self._current_note_id = None
        self.refresh(select_first=True)
        self.toast_requested.emit("已删除便签")

    def flush_pending_save(self) -> None:
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist_current_note()

    def close_all_floating(self, *, preserve_session: bool = False) -> None:
        if preserve_session:
            self._session_save_timer.stop()
            self.save_floating_session()
            self._preserving_session = True
        try:
            for fw in list(self._floating_windows.values()):
                try:
                    fw.close()
                except Exception:
                    pass
            self._floating_windows.clear()
        finally:
            if preserve_session:
                self._preserving_session = False

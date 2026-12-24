"""Shared todo checklist editor and detached floating sticky-note window."""

from __future__ import annotations

from typing import List, Optional, Tuple

from PySide6.QtCore import QEvent, QPoint, QRect, QSize, Qt, QTimer, Signal
from PySide6.QtGui import (
    QColor,
    QGuiApplication,
    QKeyEvent,
    QMouseEvent,
    QResizeEvent,
    QShowEvent,
)
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QDialog,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QSizeGrip,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from core.app_info import NOTE_COLORS
from core.database import Database, NoteItem
from ui.icons import create_ui_icon
from ui.reminder_dialogs import ReminderPickerDialog, format_remind_full, format_remind_short


def parse_todo_markdown(text: str) -> List[Tuple[bool, str]]:
    """Parse Markdown checklist lines into (checked, text) pairs."""
    items: List[Tuple[bool, str]] = []
    for raw in text.splitlines():
        s = raw.strip()
        if not s:
            continue
        if s.startswith(("- [x] ", "- [X] ", "* [x] ", "* [X] ")):
            items.append((True, s[6:]))
        elif s.startswith(("- [ ] ", "* [ ] ")):
            items.append((False, s[6:]))
        elif s in ("- [x]", "- [X]"):
            items.append((True, ""))
        elif s == "- [ ]":
            items.append((False, ""))
        else:
            items.append((False, s))
    return items


def serialize_todo_markdown(items: List[Tuple[bool, str]]) -> str:
    lines = []
    for checked, text in items:
        clean = text.replace("\n", " ").strip()
        if not clean:
            continue
        mark = "x" if checked else " "
        lines.append(f"- [{mark}] {clean}")
    return "\n".join(lines)


class _TodoRow(QWidget):
    changed = Signal()
    delete_requested = Signal(object)
    popout_requested = Signal(object)

    def __init__(
        self,
        checked: bool,
        text: str,
        parent: Optional[QWidget] = None,
        *,
        icon_color: str = "#475569",
    ) -> None:
        super().__init__(parent)
        self._icon_color = icon_color
        layout = QHBoxLayout(self)
        layout.setContentsMargins(2, 2, 2, 2)
        layout.setSpacing(4)

        self.checkbox = QCheckBox(self)
        self.checkbox.setChecked(checked)
        self.checkbox.stateChanged.connect(self._on_check_changed)
        layout.addWidget(self.checkbox)

        self.line_edit = QLineEdit(text, self)
        self.line_edit.setFrame(False)
        self.line_edit.textChanged.connect(lambda _: self.changed.emit())
        layout.addWidget(self.line_edit, 1)

        self.btn_popout = QPushButton("", self)
        self.btn_popout.setFixedSize(20, 20)
        self.btn_popout.setIconSize(QSize(13, 13))
        self.btn_popout.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_popout.setStyleSheet(
            "QPushButton { background: transparent; border: none; padding: 0px; border-radius: 4px; }"
            "QPushButton:hover { background: rgba(128, 128, 128, 0.20); }"
        )
        self.btn_popout.setToolTip("将此待办单独拆出为桌面便签")
        self.btn_popout.clicked.connect(lambda: self.popout_requested.emit(self))
        layout.addWidget(self.btn_popout)

        self.btn_del = QPushButton("", self)
        self.btn_del.setFixedSize(20, 20)
        self.btn_del.setIconSize(QSize(12, 12))
        self.btn_del.setProperty("cardAction", True)
        self.btn_del.setProperty("danger", True)
        self.btn_del.setToolTip("删除此待办项")
        self.btn_del.clicked.connect(lambda: self.delete_requested.emit(self))
        layout.addWidget(self.btn_del)

        self.set_icon_color(icon_color)
        self._apply_strike()

    def set_icon_color(self, color: str) -> None:
        self._icon_color = color
        self.btn_popout.setIcon(create_ui_icon("popout", color, 14))
        self.btn_del.setIcon(create_ui_icon("close", color, 12))

    def _on_check_changed(self) -> None:
        self._apply_strike()
        self.changed.emit()

    def _apply_strike(self) -> None:
        font = self.line_edit.font()
        font.setStrikeOut(self.checkbox.isChecked())
        self.line_edit.setFont(font)

    def value(self) -> Tuple[bool, str]:
        return self.checkbox.isChecked(), self.line_edit.text()


class TodoEditorWidget(QWidget):
    """Interactive checkbox todo list widget with Markdown serialization."""

    content_changed = Signal()
    item_popout_requested = Signal(int)

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self._rows: List[_TodoRow] = []
        self._suppress = False
        self._icon_color = "#475569"

        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(5)

        self.progress_label = QLabel("已完成 0/0", self)
        self.progress_label.setProperty("muted", True)
        layout.addWidget(self.progress_label)

        self.scroll = QScrollArea(self)
        self.scroll.setWidgetResizable(True)
        self._host = QWidget(self.scroll)
        self._rows_layout = QVBoxLayout(self._host)
        self._rows_layout.setContentsMargins(2, 2, 2, 2)
        self._rows_layout.setSpacing(4)
        self._rows_layout.addStretch(1)
        self.scroll.setWidget(self._host)
        layout.addWidget(self.scroll, 1)

        add_row = QHBoxLayout()
        add_row.setSpacing(5)
        self.new_item_edit = QLineEdit(self)
        self.new_item_edit.setPlaceholderText("输入新待办事项，按回车添加...")
        self.new_item_edit.returnPressed.connect(self._add_from_input)
        add_row.addWidget(self.new_item_edit, 1)

        btn_add = QPushButton("添加", self)
        btn_add.clicked.connect(self._add_from_input)
        add_row.addWidget(btn_add)
        layout.addLayout(add_row)

    def set_icon_color(self, color: str) -> None:
        self._icon_color = color
        for row in self._rows:
            row.set_icon_color(color)

    def set_markdown(self, text: str) -> None:
        self._suppress = True
        try:
            self._clear_rows()
            for checked, content in parse_todo_markdown(text):
                self._append_row(checked, content)
            self._update_progress()
        finally:
            self._suppress = False

    def to_markdown(self) -> str:
        return serialize_todo_markdown([r.value() for r in self._rows])

    def _clear_rows(self) -> None:
        self._rows.clear()
        while self._rows_layout.count() > 0:
            item = self._rows_layout.takeAt(0)
            w = item.widget()
            if w is not None:
                w.hide()
                w.setParent(None)
                w.deleteLater()
        self._rows_layout.addStretch(1)

    def _append_row(self, checked: bool, text: str) -> None:
        row = _TodoRow(checked, text, self._host, icon_color=self._icon_color)
        row.changed.connect(self._on_row_changed)
        row.delete_requested.connect(self._remove_row)
        row.popout_requested.connect(self._on_row_popout)
        self._rows.append(row)
        # Insert before the trailing stretch
        insert_idx = max(0, self._rows_layout.count() - 1)
        self._rows_layout.insertWidget(insert_idx, row)

    def _on_row_popout(self, row: _TodoRow) -> None:
        if row in self._rows:
            self.item_popout_requested.emit(self._rows.index(row))

    def _add_from_input(self) -> None:
        text = self.new_item_edit.text().strip()
        if not text:
            return
        self._append_row(False, text)
        self.new_item_edit.clear()
        self._update_progress()
        self.content_changed.emit()

    def _remove_row(self, row: _TodoRow) -> None:
        if row in self._rows:
            self._rows.remove(row)
        self._rows_layout.removeWidget(row)
        row.deleteLater()
        self._update_progress()
        self.content_changed.emit()

    def _on_row_changed(self) -> None:
        self._update_progress()
        if not self._suppress:
            self.content_changed.emit()

    def _update_progress(self) -> None:
        total = len(self._rows)
        done = sum(1 for r in self._rows if r.checkbox.isChecked())
        self.progress_label.setText(f"已完成 {done}/{total}")


def _is_dark_color(hex_color: str) -> bool:
    c = QColor(hex_color)
    if not c.isValid():
        return False
    luminance = 0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue()
    return luminance < 130


class FloatingNoteWindow(QWidget):
    """Independent detached desktop sticky-note window synced with SQLite."""

    RESIZE_MARGIN = 8

    note_updated = Signal(int)
    window_closed = Signal(int, object)
    geometry_changed = Signal()
    todo_item_popout_requested = Signal(int, int)
    split_all_todos_requested = Signal(int)

    def __init__(
        self,
        db: Database,
        note: NoteItem,
        parent: Optional[QWidget] = None,
        *,
        todo_item_index: Optional[int] = None,
    ) -> None:
        super().__init__(parent)
        self.db = db
        self.note_id = note.id
        self.todo_item_index: Optional[int] = todo_item_index
        self._note = note
        self._drag_offset: Optional[QPoint] = None
        self._resize_edges: str = ""
        self._resize_start_geom: Optional[QRect] = None
        self._resize_start_pos: Optional[QPoint] = None
        self._title_press_global: Optional[QPoint] = None
        self._title_press_local: Optional[QPoint] = None
        self._title_dragging = False
        self._opacities = [1.0, 0.88, 0.72]
        self._opacity_idx = 0
        self._loading = False
        self._applying_state = False
        self._flashing = False
        self._flash_phase = False
        self._app_click_filter_installed = False
        self._current_fg = "#26221B"

        self.setObjectName("FloatingNoteWindow")
        self.setMouseTracking(True)
        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.Tool
            | Qt.WindowType.WindowStaysOnTopHint
        )
        # Enable per-pixel alpha so rounded corners never expose an opaque white box
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAutoFillBackground(False)
        self.setStyleSheet("QWidget#FloatingNoteWindow { background: transparent; }")

        self.setWindowTitle(note.title or "桌面便签")
        if self.todo_item_index is not None:
            self.resize(240, 140)
            self.setMinimumSize(180, 110)
        else:
            self.resize(300, 340)
            self.setMinimumSize(220, 200)

        self._save_timer = QTimer(self)
        self._save_timer.setSingleShot(True)
        self._save_timer.setInterval(300)
        self._save_timer.timeout.connect(self._persist)

        self._resize_notify_timer = QTimer(self)
        self._resize_notify_timer.setSingleShot(True)
        self._resize_notify_timer.setInterval(250)
        self._resize_notify_timer.timeout.connect(self.geometry_changed.emit)

        self._flash_timer = QTimer(self)
        self._flash_timer.setInterval(450)
        self._flash_timer.timeout.connect(self._toggle_flash_phase)

        self._build_ui()
        self._load_note(note)

    def _build_ui(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)

        self.frame = QFrame(self)
        self.frame.setObjectName("FloatingNoteFrame")
        self.frame.setMouseTracking(True)
        outer.addWidget(self.frame)

        layout = QVBoxLayout(self.frame)
        layout.setContentsMargins(8, 8, 8, 8)
        layout.setSpacing(6)

        # Compact draggable header
        self.header = QFrame(self.frame)
        self.header.setObjectName("FloatingNoteHeader")
        self.header.setMouseTracking(True)
        self.header.setCursor(Qt.CursorShape.OpenHandCursor)
        header_l = QHBoxLayout(self.header)
        header_l.setContentsMargins(2, 0, 2, 2)
        header_l.setSpacing(4)

        self.title_edit = QLineEdit(self.header)
        self.title_edit.setPlaceholderText("无标题便签")
        self.title_edit.setFrame(False)
        self.title_edit.setFocusPolicy(Qt.FocusPolicy.ClickFocus)
        self.title_edit.setMouseTracking(True)
        self.title_edit.setCursor(Qt.CursorShape.OpenHandCursor)
        self.title_edit.textChanged.connect(self._schedule_save)
        header_l.addWidget(self.title_edit, 1)

        # Subtitle header shown in single-todo sticky card mode
        self.parent_title_label = QLabel("", self.header)
        self.parent_title_label.setObjectName("FloatingParentTitle")
        self.parent_title_label.setMouseTracking(True)
        self.parent_title_label.setCursor(Qt.CursorShape.OpenHandCursor)
        header_l.addWidget(self.parent_title_label, 1)

        if self.todo_item_index is not None:
            self.title_edit.hide()
        else:
            self.parent_title_label.hide()

        self.btn_split_all = QPushButton("", self.header)
        self.btn_split_all.setFixedSize(26, 26)
        self.btn_split_all.setIconSize(QSize(15, 15))
        self.btn_split_all.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_split_all.setToolTip("将未完成待办逐条拆出为独立桌面小便签")
        self.btn_split_all.clicked.connect(
            lambda: self.split_all_todos_requested.emit(self.note_id)
        )
        header_l.addWidget(self.btn_split_all)

        self.btn_pin = QPushButton("", self.header)
        self.btn_pin.setCheckable(True)
        self.btn_pin.setChecked(True)
        self.btn_pin.setFixedSize(26, 26)
        self.btn_pin.setIconSize(QSize(15, 15))
        self.btn_pin.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_pin.setToolTip("窗口置顶")
        self.btn_pin.toggled.connect(self._on_pin_toggled)
        header_l.addWidget(self.btn_pin)

        self.btn_remind = QPushButton("", self.header)
        self.btn_remind.setFixedSize(26, 26)
        self.btn_remind.setIconSize(QSize(15, 15))
        self.btn_remind.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_remind.setToolTip("设置定时提醒")
        self.btn_remind.clicked.connect(self._on_edit_reminder)
        header_l.addWidget(self.btn_remind)

        self.btn_alpha = QPushButton("", self.header)
        self.btn_alpha.setFixedSize(26, 26)
        self.btn_alpha.setIconSize(QSize(15, 15))
        self.btn_alpha.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_alpha.setToolTip("切换透明度")
        self.btn_alpha.clicked.connect(self._cycle_opacity)
        header_l.addWidget(self.btn_alpha)

        self.btn_color = QPushButton("", self.header)
        self.btn_color.setFixedSize(26, 26)
        self.btn_color.setIconSize(QSize(15, 15))
        self.btn_color.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_color.setToolTip("切换便签颜色")
        self.btn_color.clicked.connect(self._cycle_color)
        header_l.addWidget(self.btn_color)

        self.btn_close = QPushButton("", self.header)
        self.btn_close.setObjectName("FloatingCloseBtn")
        self.btn_close.setFixedSize(26, 26)
        self.btn_close.setIconSize(QSize(15, 15))
        self.btn_close.setCursor(Qt.CursorShape.PointingHandCursor)
        self.btn_close.setToolTip("关闭悬浮窗（数据已自动保存）")
        self.btn_close.clicked.connect(self.close)
        header_l.addWidget(self.btn_close)

        layout.addWidget(self.header)

        # Editor stack (text / todo)
        self.stack = QStackedWidget(self.frame)
        self.text_edit = QPlainTextEdit(self.stack)
        self.text_edit.setPlaceholderText("在此输入便签内容，自动保存...")
        self.text_edit.textChanged.connect(self._schedule_save)
        self.stack.addWidget(self.text_edit)

        self.todo_edit = TodoEditorWidget(self.stack)
        self.todo_edit.content_changed.connect(self._schedule_save)
        self.todo_edit.item_popout_requested.connect(
            lambda idx: self.todo_item_popout_requested.emit(self.note_id, idx)
        )
        self.stack.addWidget(self.todo_edit)

        # Page 2: compact single-todo sticky card mode
        self.single_todo_page = QWidget(self.stack)
        single_l = QHBoxLayout(self.single_todo_page)
        single_l.setContentsMargins(2, 2, 2, 2)
        single_l.setSpacing(8)

        self.single_todo_check = QCheckBox(self.single_todo_page)
        self.single_todo_check.setObjectName("SingleTodoCheck")
        self.single_todo_check.setCursor(Qt.CursorShape.PointingHandCursor)
        self.single_todo_check.stateChanged.connect(self._on_single_todo_checked_changed)
        single_l.addWidget(self.single_todo_check, 0, Qt.AlignmentFlag.AlignTop)

        self.single_todo_text = QPlainTextEdit(self.single_todo_page)
        self.single_todo_text.setObjectName("SingleTodoTextEdit")
        self.single_todo_text.setPlaceholderText("输入待办内容，自动保存...")
        self.single_todo_text.setProperty("todoChecked", False)
        self.single_todo_text.textChanged.connect(self._schedule_save)
        single_l.addWidget(self.single_todo_text, 1)
        self.stack.addWidget(self.single_todo_page)

        layout.addWidget(self.stack, 1)

        # Bottom bar with status + resize grip (also draggable)
        self.bottom_bar = QWidget(self.frame)
        self.bottom_bar.setObjectName("FloatingBottomBar")
        self.bottom_bar.setMouseTracking(True)
        self.bottom_bar.setCursor(Qt.CursorShape.OpenHandCursor)
        bottom = QHBoxLayout(self.bottom_bar)
        bottom.setContentsMargins(2, 0, 0, 0)
        bottom.setSpacing(4)

        self.status_label = QLabel("已自动保存", self.bottom_bar)
        self.status_label.setObjectName("FloatingStatusLabel")
        self.status_label.setMouseTracking(True)
        self.status_label.setCursor(Qt.CursorShape.OpenHandCursor)
        bottom.addWidget(self.status_label)
        bottom.addStretch(1)

        grip = QSizeGrip(self.bottom_bar)
        grip.setFixedSize(18, 18)
        bottom.addWidget(grip)
        layout.addWidget(self.bottom_bar)

        # Install event filters for smooth dragging across header, title, frame & bottom bar
        self.frame.installEventFilter(self)
        self.header.installEventFilter(self)
        self.title_edit.installEventFilter(self)
        self.parent_title_label.installEventFilter(self)
        self.bottom_bar.installEventFilter(self)
        self.status_label.installEventFilter(self)

    def _refresh_header_icons(self, fg: Optional[str] = None) -> None:
        color = fg if fg is not None else self._current_fg
        self.btn_split_all.setIcon(create_ui_icon("popout", color, 16))
        self.btn_pin.setIcon(
            create_ui_icon("pin_filled" if self.btn_pin.isChecked() else "pin", color, 16)
        )
        self.btn_remind.setIcon(
            create_ui_icon(
                "alarm_active" if self._note.remind_at is not None else "alarm",
                color,
                16,
            )
        )
        self.btn_alpha.setIcon(create_ui_icon("opacity", color, 16))
        self.btn_color.setIcon(create_ui_icon("palette", color, 16))
        self.btn_close.setIcon(create_ui_icon("close", color, 16))
        self.todo_edit.set_icon_color(color)

    def _apply_note_color(self, hex_color: str, *, alert_border: bool = False) -> None:
        dark = _is_dark_color(hex_color)
        fg = "#F1F5F9" if dark else "#26221B"
        self._current_fg = fg
        muted_fg = "#94A3B8" if dark else "rgba(38,34,27,0.68)"
        border = "#475569" if dark else "rgba(0,0,0,0.16)"
        frame_border = "3px solid #EF4444" if alert_border else f"1px solid {border}"
        status_color = ("#FCA5A5" if dark else "#DC2626") if self._flashing else muted_fg
        status_weight = "700" if self._flashing else "400"
        input_bg = "rgba(255,255,255,0.06)" if dark else "rgba(255,255,255,0.52)"
        sel_bg = "#2563EB" if dark else "#FDE68A"
        sel_fg = "#FFFFFF" if dark else "#26221B"
        self.frame.setStyleSheet(
            f"""
            QFrame#FloatingNoteFrame {{
                background-color: {hex_color};
                border: {frame_border};
                border-radius: 8px;
            }}
            QFrame#FloatingNoteFrame QFrame#FloatingNoteHeader,
            QFrame#FloatingNoteFrame QWidget#FloatingBottomBar,
            QFrame#FloatingNoteFrame QStackedWidget,
            QFrame#FloatingNoteFrame QSizeGrip {{
                background: transparent;
                border: none;
            }}
            QFrame#FloatingNoteFrame QLabel {{
                color: {fg};
                background: transparent;
            }}
            QFrame#FloatingNoteFrame QLabel#FloatingStatusLabel {{
                color: {status_color};
                font-weight: {status_weight};
                font-size: 11px;
            }}
            QFrame#FloatingNoteFrame QLabel#FloatingParentTitle {{
                color: {muted_fg};
                font-size: 12px;
                font-weight: 600;
                padding: 2px 4px;
            }}
            QFrame#FloatingNoteFrame QLineEdit {{
                background: transparent;
                color: {fg};
                font-weight: 600;
                border: none;
                padding: 2px 4px;
                selection-background-color: {sel_bg};
                selection-color: {sel_fg};
            }}
            QFrame#FloatingNoteFrame QPlainTextEdit {{
                background-color: {input_bg};
                color: {fg};
                border: 1px solid {border};
                border-radius: 5px;
                padding: 4px;
                selection-background-color: {sel_bg};
                selection-color: {sel_fg};
            }}
            QFrame#FloatingNoteFrame QPlainTextEdit#SingleTodoTextEdit {{
                background: transparent;
                border: none;
                padding: 0px 2px;
                font-size: 14px;
                color: {fg};
            }}
            QFrame#FloatingNoteFrame QPlainTextEdit#SingleTodoTextEdit[todoChecked="true"] {{
                color: {muted_fg};
            }}
            QFrame#FloatingNoteFrame QCheckBox#SingleTodoCheck {{
                margin-top: 3px;
            }}
            QFrame#FloatingNoteFrame QCheckBox#SingleTodoCheck::indicator {{
                width: 18px;
                height: 18px;
            }}
            QFrame#FloatingNoteFrame QPushButton {{
                background: rgba(128,128,128,0.16);
                color: {fg};
                border: 1px solid {border};
                border-radius: 4px;
                padding: 3px 8px;
            }}
            QFrame#FloatingNoteFrame QPushButton:hover {{
                background: rgba(128,128,128,0.28);
            }}
            QFrame#FloatingNoteFrame QFrame#FloatingNoteHeader QPushButton {{
                background: transparent;
                color: {fg};
                border: none;
                border-radius: 4px;
                padding: 0px;
                margin: 0px;
                min-width: 0px;
                min-height: 0px;
                font-size: 13px;
            }}
            QFrame#FloatingNoteFrame QFrame#FloatingNoteHeader QPushButton:hover {{
                background: rgba(128,128,128,0.22);
            }}
            QFrame#FloatingNoteFrame QFrame#FloatingNoteHeader QPushButton:checked {{
                background: rgba(128,128,128,0.32);
            }}
            QFrame#FloatingNoteFrame QFrame#FloatingNoteHeader QPushButton#FloatingCloseBtn:hover {{
                background: #DC2626;
                color: #FFFFFF;
            }}
            QFrame#FloatingNoteFrame QPushButton[cardAction="true"] {{
                padding: 0px;
                min-width: 0px;
                min-height: 0px;
            }}
            """
        )
        self._refresh_header_icons(fg)

    def _update_remind_button(self) -> None:
        if self._note.remind_at is not None:
            self.btn_remind.setToolTip(
                f"提醒时间：{format_remind_full(self._note.remind_at)}（点击修改或清除）"
            )
        else:
            self.btn_remind.setToolTip("设置定时提醒")
        self._refresh_header_icons()

    def _refresh_status_label(self, default_text: str = "已自动保存") -> None:
        if self._flashing:
            self.status_label.setText("提醒时间到")
        elif self._note.remind_at is not None:
            self.status_label.setText(f"提醒 {format_remind_short(self._note.remind_at)}")
        else:
            self.status_label.setText(default_text)

    def _on_edit_reminder(self) -> None:
        dlg = ReminderPickerDialog(self._note.remind_at, self._note.title, self)
        if dlg.exec() != QDialog.DialogCode.Accepted:
            return
        updated: Optional[NoteItem] = None
        if dlg.result_action == "set" and dlg.selected_timestamp_ms is not None:
            updated = self.db.update_note(self.note_id, remind_at=dlg.selected_timestamp_ms)
        elif dlg.result_action == "clear":
            updated = self.db.update_note(self.note_id, clear_remind=True)
        if updated is not None:
            self._note = updated
            self.stop_alert_flash()
            self._update_remind_button()
            self._refresh_status_label()
            self.note_updated.emit(self.note_id)

    def start_alert_flash(self) -> None:
        """Flash red highlight border every 450ms and raise window until acknowledged/clicked."""
        self._flashing = True
        self._flash_phase = True
        self._apply_note_color(self._note.theme_color, alert_border=True)
        self._refresh_status_label()
        app = QApplication.instance()
        if app is not None and not self._app_click_filter_installed:
            app.installEventFilter(self)
            self._app_click_filter_installed = True
        self._flash_timer.start(450)
        if not self.isVisible():
            self.show()
        self.raise_()

    def stop_alert_flash(self) -> None:
        """Stop reminder alert flashing and restore normal frame style."""
        self._flash_timer.stop()
        if self._app_click_filter_installed:
            app = QApplication.instance()
            if app is not None:
                try:
                    app.removeEventFilter(self)
                except Exception:
                    pass
            self._app_click_filter_installed = False
        if self._flashing:
            self._flashing = False
            self._flash_phase = False
            self._apply_note_color(self._note.theme_color, alert_border=False)
            self._refresh_status_label()

    def _toggle_flash_phase(self) -> None:
        if not self._flashing:
            self._flash_timer.stop()
            return
        self._flash_phase = not self._flash_phase
        self._apply_note_color(self._note.theme_color, alert_border=self._flash_phase)

    def _on_single_todo_checked_changed(self) -> None:
        self._apply_single_todo_strike()
        self._schedule_save()

    def _apply_single_todo_strike(self) -> None:
        checked = self.single_todo_check.isChecked()
        font = self.single_todo_text.font()
        font.setStrikeOut(checked)
        self.single_todo_text.setFont(font)
        self.single_todo_text.setProperty("todoChecked", checked)
        self.single_todo_text.style().unpolish(self.single_todo_text)
        self.single_todo_text.style().polish(self.single_todo_text)

    def _load_note(self, note: NoteItem) -> None:
        self._loading = True
        try:
            self._note = note
            self.setWindowTitle(note.title or "桌面便签")
            self.title_edit.setText(note.title)
            self.title_edit.deselect()
            self.parent_title_label.setText(note.title.strip() or "待办清单")
            self.btn_split_all.setVisible(
                self.todo_item_index is None and note.note_type == "todo"
            )
            self._apply_note_color(note.theme_color, alert_border=self._flashing and self._flash_phase)
            self._update_remind_button()
            self._refresh_status_label()

            if self.todo_item_index is not None:
                items = parse_todo_markdown(note.content)
                if note.note_type != "todo" or not (0 <= self.todo_item_index < len(items)):
                    QTimer.singleShot(0, self.close)
                    return
                checked, text = items[self.todo_item_index]
                self.stack.setCurrentIndex(2)
                self.single_todo_check.setChecked(checked)
                if self.single_todo_text.toPlainText() != text:
                    self.single_todo_text.setPlainText(text)
                self._apply_single_todo_strike()
            elif note.note_type == "todo":
                self.stack.setCurrentIndex(1)
                self.todo_edit.set_markdown(note.content)
            else:
                self.stack.setCurrentIndex(0)
                if self.text_edit.toPlainText() != note.content:
                    self.text_edit.setPlainText(note.content)
        finally:
            self._loading = False

    def refresh_from_db(self) -> None:
        if self._save_timer.isActive():
            return
        fresh = self.db.get_note(self.note_id)
        if fresh is None:
            self.close()
            return
        if self.todo_item_index is not None:
            items = parse_todo_markdown(fresh.content)
            if fresh.note_type != "todo" or not (0 <= self.todo_item_index < len(items)):
                self.close()
                return
        self._load_note(fresh)

    def _schedule_save(self) -> None:
        if self._loading:
            return
        self.status_label.setText("保存中...")
        self._save_timer.start()

    def flush_pending_save(self) -> None:
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist()

    def _persist(self) -> None:
        if self.todo_item_index is not None:
            latest = self.db.get_note(self.note_id)
            if latest is None:
                return
            items = parse_todo_markdown(latest.content)
            if not (0 <= self.todo_item_index < len(items)):
                return
            checked = self.single_todo_check.isChecked()
            edited_text = self.single_todo_text.toPlainText().replace("\n", " ").strip()
            final_text = edited_text if edited_text else items[self.todo_item_index][1]
            items[self.todo_item_index] = (checked, final_text)
            updated = self.db.update_note(
                self.note_id,
                content=serialize_todo_markdown(items),
                theme_color=self._note.theme_color,
            )
        else:
            content = (
                self.todo_edit.to_markdown()
                if self._note.note_type == "todo"
                else self.text_edit.toPlainText()
            )
            updated = self.db.update_note(
                self.note_id,
                title=self.title_edit.text().strip(),
                content=content,
                theme_color=self._note.theme_color,
            )
        if updated:
            self._note = updated
            self._refresh_status_label("已自动保存")
            self.note_updated.emit(self.note_id)

    def export_session_state(self) -> dict:
        return {
            "note_id": self.note_id,
            "todo_item_index": self.todo_item_index,
            "x": self.x(),
            "y": self.y(),
            "w": self.width(),
            "h": self.height(),
            "always_on_top": self.btn_pin.isChecked(),
            "opacity_idx": self._opacity_idx,
        }

    def apply_session_state(self, state: dict) -> tuple[int, int]:
        """Restore geometry, opacity, and always-on-top state without prematurely calling show()."""
        self._applying_state = True
        try:
            try:
                w = int(state.get("w", self.width()))
            except (TypeError, ValueError):
                w = self.width()
            try:
                h = int(state.get("h", self.height()))
            except (TypeError, ValueError):
                h = self.height()
            w = max(self.minimumWidth(), w)
            h = max(self.minimumHeight(), h)
            self.resize(w, h)

            try:
                opacity_idx = int(state.get("opacity_idx", self._opacity_idx))
            except (TypeError, ValueError):
                opacity_idx = 0
            opacity_idx = max(0, min(len(self._opacities) - 1, opacity_idx))
            self._opacity_idx = opacity_idx
            self.setWindowOpacity(self._opacities[self._opacity_idx])

            always_on_top = bool(state.get("always_on_top", True))
            self.btn_pin.blockSignals(True)
            self.btn_pin.setChecked(always_on_top)
            self.btn_pin.blockSignals(False)
            self._refresh_header_icons()

            flags = self.windowFlags()
            if always_on_top:
                flags |= Qt.WindowType.WindowStaysOnTopHint
            else:
                flags &= ~Qt.WindowType.WindowStaysOnTopHint
            if flags != self.windowFlags():
                self.setWindowFlags(flags)
                self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)

            try:
                x = int(state.get("x", self.x()))
            except (TypeError, ValueError):
                x = self.x()
            try:
                y = int(state.get("y", self.y()))
            except (TypeError, ValueError):
                y = self.y()

            target_rect = QRect(x, y, w, h)
            screens = QGuiApplication.screens()
            visible_on_any = False
            for scr in screens:
                inter = target_rect.intersected(scr.availableGeometry())
                if not inter.isEmpty() and inter.width() >= 60 and inter.height() >= 60:
                    visible_on_any = True
                    break

            if not visible_on_any:
                primary = QGuiApplication.primaryScreen() or (screens[0] if screens else None)
                avail = primary.availableGeometry() if primary is not None else QRect(0, 0, 1280, 720)
                max_x = max(avail.left(), avail.right() - w + 1)
                max_y = max(avail.top(), avail.bottom() - h + 1)
                x = max(avail.left(), min(x, max_x))
                y = max(avail.top(), min(y, max_y))

            self.move(x, y)
            return (x, y)
        finally:
            self._applying_state = False

    def _on_pin_toggled(self, checked: bool) -> None:
        pos = self.pos()
        flags = self.windowFlags()
        if checked:
            flags |= Qt.WindowType.WindowStaysOnTopHint
        else:
            flags &= ~Qt.WindowType.WindowStaysOnTopHint
        self.setWindowFlags(flags)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.move(pos)
        self.show()
        self._refresh_header_icons()
        self.geometry_changed.emit()

    def _cycle_opacity(self) -> None:
        self._opacity_idx = (self._opacity_idx + 1) % len(self._opacities)
        self.setWindowOpacity(self._opacities[self._opacity_idx])
        self.geometry_changed.emit()

    def _cycle_color(self) -> None:
        colors = [c for _, c in NOTE_COLORS]
        try:
            idx = colors.index(self._note.theme_color)
            next_color = colors[(idx + 1) % len(colors)]
        except ValueError:
            next_color = colors[0]
        self._note.theme_color = next_color
        self._apply_note_color(next_color)
        self._persist()

    # ------------------------------------------------------------------
    # 8-way edge/corner resizing & smooth window dragging
    # ------------------------------------------------------------------
    def _hit_test_edges(self, local_pos: QPoint) -> str:
        x, y = local_pos.x(), local_pos.y()
        w, h = self.width(), self.height()
        edges = ""
        if y <= self.RESIZE_MARGIN:
            edges += "T"
        elif y >= h - self.RESIZE_MARGIN:
            edges += "B"
        if x <= self.RESIZE_MARGIN:
            edges += "L"
        elif x >= w - self.RESIZE_MARGIN:
            edges += "R"
        return edges

    @staticmethod
    def _cursor_for_edges(edges: str) -> Optional[Qt.CursorShape]:
        if edges in ("TL", "BR"):
            return Qt.CursorShape.SizeFDiagCursor
        if edges in ("TR", "BL"):
            return Qt.CursorShape.SizeBDiagCursor
        if edges in ("L", "R"):
            return Qt.CursorShape.SizeHorCursor
        if edges in ("T", "B"):
            return Qt.CursorShape.SizeVerCursor
        return None

    @staticmethod
    def _to_qt_edges(edges: str) -> Qt.Edge:
        qt_edges = Qt.Edge(0)
        if "T" in edges:
            qt_edges |= Qt.Edge.TopEdge
        if "B" in edges:
            qt_edges |= Qt.Edge.BottomEdge
        if "L" in edges:
            qt_edges |= Qt.Edge.LeftEdge
        if "R" in edges:
            qt_edges |= Qt.Edge.RightEdge
        return qt_edges

    def _restore_widget_cursor(self, obj: QWidget) -> None:
        if obj is self.title_edit:
            self.title_edit.setCursor(
                Qt.CursorShape.IBeamCursor
                if self.title_edit.hasFocus()
                else Qt.CursorShape.OpenHandCursor
            )
        elif obj in (self.header, self.parent_title_label, self.bottom_bar, self.status_label):
            obj.setCursor(Qt.CursorShape.OpenHandCursor)
        elif obj is self.frame:
            self.frame.unsetCursor()
        if self._drag_offset is None and not self._resize_edges:
            self.unsetCursor()

    def _update_hover_cursor(self, obj: QWidget, global_pos: QPoint) -> None:
        edges = self._hit_test_edges(self.mapFromGlobal(global_pos))
        cursor = self._cursor_for_edges(edges)
        if cursor is not None:
            obj.setCursor(cursor)
            self.setCursor(cursor)
        else:
            self._restore_widget_cursor(obj)

    def _begin_resize(self, edges: str, global_pos: QPoint) -> bool:
        handle = self.windowHandle()
        if handle is not None and QGuiApplication.platformName().lower().startswith("wayland"):
            qt_edges = self._to_qt_edges(edges)
            if qt_edges and handle.startSystemResize(qt_edges):
                return True
        self._resize_edges = edges
        self._resize_start_geom = self.geometry()
        self._resize_start_pos = global_pos
        cursor = self._cursor_for_edges(edges)
        if cursor is not None:
            self.setCursor(cursor)
        return True

    def _apply_resize(self, global_pos: QPoint) -> None:
        assert self._resize_start_geom is not None and self._resize_start_pos is not None
        diff = global_pos - self._resize_start_pos
        g = QRect(self._resize_start_geom)
        min_w, min_h = self.minimumWidth(), self.minimumHeight()

        if "R" in self._resize_edges:
            g.setRight(max(g.left() + min_w - 1, g.right() + diff.x()))
        if "B" in self._resize_edges:
            g.setBottom(max(g.top() + min_h - 1, g.bottom() + diff.y()))
        if "L" in self._resize_edges:
            g.setLeft(min(g.right() - min_w + 1, g.left() + diff.x()))
        if "T" in self._resize_edges:
            g.setTop(min(g.bottom() - min_h + 1, g.top() + diff.y()))

        self.setGeometry(g)

    def _end_resize(self) -> None:
        had_resize = bool(self._resize_edges)
        self._resize_edges = ""
        self._resize_start_geom = None
        self._resize_start_pos = None
        self.unsetCursor()
        self.frame.unsetCursor()
        if had_resize:
            self._resize_notify_timer.stop()
            self.geometry_changed.emit()

    def _begin_drag(self, global_pos: QPoint) -> bool:
        handle = self.windowHandle()
        if handle is not None and QGuiApplication.platformName().lower().startswith("wayland"):
            if handle.startSystemMove():
                return True
        self._drag_offset = global_pos - self.frameGeometry().topLeft()
        self.setCursor(Qt.CursorShape.ClosedHandCursor)
        return True

    def _move_drag(self, global_pos: QPoint) -> bool:
        if self._drag_offset is not None:
            self.move(global_pos - self._drag_offset)
            return True
        return False

    def _end_drag(self) -> None:
        had_drag = self._drag_offset is not None
        self._drag_offset = None
        self.unsetCursor()
        if had_drag:
            self.geometry_changed.emit()

    def eventFilter(self, obj, event: QEvent) -> bool:  # noqa: N802
        etype = event.type()
        if self._flashing and etype == QEvent.Type.MouseButtonPress:
            if isinstance(obj, QWidget) and (obj is self or self.isAncestorOf(obj)):
                self.stop_alert_flash()

        watched = (
            self.frame,
            self.header,
            self.title_edit,
            self.parent_title_label,
            self.bottom_bar,
            self.status_label,
        )
        if obj in watched:
            # Priority 1: 8-way edge/corner resize detection & cursor hover updates
            if etype == QEvent.Type.MouseButtonPress and isinstance(event, QMouseEvent):
                if event.button() == Qt.MouseButton.LeftButton:
                    gpos = event.globalPosition().toPoint()
                    edges = self._hit_test_edges(self.mapFromGlobal(gpos))
                    if edges:
                        self._begin_resize(edges, gpos)
                        return True
            elif etype == QEvent.Type.MouseMove and isinstance(event, QMouseEvent):
                gpos = event.globalPosition().toPoint()
                if self._resize_edges and self._resize_start_geom and self._resize_start_pos:
                    self._apply_resize(gpos)
                    return True
                if (
                    self._drag_offset is None
                    and not self._title_dragging
                    and not (event.buttons() & Qt.MouseButton.LeftButton)
                ):
                    self._update_hover_cursor(obj, gpos)
            elif etype == QEvent.Type.MouseButtonRelease and isinstance(event, QMouseEvent):
                if event.button() == Qt.MouseButton.LeftButton and self._resize_edges:
                    self._end_resize()
                    return True
            elif etype == QEvent.Type.Leave:
                if not self._resize_edges and self._drag_offset is None:
                    self._restore_widget_cursor(obj)

        # Priority 2: title edit focus / drag & normal window dragging
        if obj is self.title_edit:
            if etype == QEvent.Type.FocusIn:
                self.title_edit.setCursor(Qt.CursorShape.IBeamCursor)
            elif etype == QEvent.Type.FocusOut:
                self.title_edit.deselect()
                self.title_edit.setCursor(Qt.CursorShape.OpenHandCursor)
            elif etype == QEvent.Type.KeyPress and isinstance(event, QKeyEvent):
                if event.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter, Qt.Key.Key_Escape):
                    self.title_edit.clearFocus()
                    return True
            elif not self.title_edit.hasFocus():
                if etype == QEvent.Type.MouseButtonPress and isinstance(event, QMouseEvent):
                    if event.button() == Qt.MouseButton.LeftButton:
                        self._title_press_global = event.globalPosition().toPoint()
                        self._title_press_local = event.position().toPoint()
                        self._title_dragging = False
                        return True
                elif etype == QEvent.Type.MouseButtonDblClick and isinstance(event, QMouseEvent):
                    if event.button() == Qt.MouseButton.LeftButton:
                        self._title_press_global = None
                        self._title_press_local = None
                        self._title_dragging = False
                        self.title_edit.setFocus(Qt.FocusReason.MouseFocusReason)
                        self.title_edit.selectAll()
                        return True
                elif etype == QEvent.Type.MouseMove and isinstance(event, QMouseEvent):
                    if self._title_press_global is not None and (event.buttons() & Qt.MouseButton.LeftButton):
                        gpos = event.globalPosition().toPoint()
                        if not self._title_dragging:
                            if (gpos - self._title_press_global).manhattanLength() >= 4:
                                self._title_dragging = True
                                self._begin_drag(self._title_press_global)
                                self._move_drag(gpos)
                        else:
                            self._move_drag(gpos)
                        return True
                elif etype == QEvent.Type.MouseButtonRelease and isinstance(event, QMouseEvent):
                    if event.button() == Qt.MouseButton.LeftButton:
                        if self._title_dragging:
                            self._title_dragging = False
                            self._title_press_global = None
                            self._title_press_local = None
                            self._end_drag()
                            return True
                        if self._title_press_global is not None:
                            click_local = self._title_press_local or event.position().toPoint()
                            self._title_press_global = None
                            self._title_press_local = None
                            self.title_edit.setFocus(Qt.FocusReason.MouseFocusReason)
                            self.title_edit.setCursorPosition(
                                self.title_edit.cursorPositionAt(click_local)
                            )
                            return True

        elif obj in (self.frame, self.header, self.parent_title_label, self.bottom_bar, self.status_label):
            if etype == QEvent.Type.MouseButtonPress and isinstance(event, QMouseEvent):
                if event.button() == Qt.MouseButton.LeftButton:
                    self._begin_drag(event.globalPosition().toPoint())
                    return True
            elif etype == QEvent.Type.MouseMove and isinstance(event, QMouseEvent):
                if self._drag_offset is not None and (event.buttons() & Qt.MouseButton.LeftButton):
                    self._move_drag(event.globalPosition().toPoint())
                    return True
            elif etype == QEvent.Type.MouseButtonRelease and isinstance(event, QMouseEvent):
                if self._drag_offset is not None:
                    self._end_drag()
                    return True

        return super().eventFilter(obj, event)

    def mousePressEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if self._flashing:
            self.stop_alert_flash()
        if event.button() == Qt.MouseButton.LeftButton:
            gpos = event.globalPosition().toPoint()
            edges = self._hit_test_edges(self.mapFromGlobal(gpos))
            if edges:
                self._begin_resize(edges, gpos)
                event.accept()
                return
            self._begin_drag(gpos)
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        gpos = event.globalPosition().toPoint()
        if self._resize_edges and self._resize_start_geom and self._resize_start_pos:
            self._apply_resize(gpos)
            event.accept()
            return
        if self._drag_offset is not None and event.buttons() & Qt.MouseButton.LeftButton:
            self._move_drag(gpos)
            event.accept()
            return
        if not (event.buttons() & Qt.MouseButton.LeftButton):
            edges = self._hit_test_edges(self.mapFromGlobal(gpos))
            cursor = self._cursor_for_edges(edges)
            if cursor is not None:
                self.setCursor(cursor)
            else:
                self.unsetCursor()
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton and self._resize_edges:
            self._end_resize()
            event.accept()
            return
        if self._drag_offset is not None:
            self._end_drag()
        super().mouseReleaseEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        if not self._resize_edges and self._drag_offset is None:
            self.unsetCursor()
        super().leaveEvent(event)

    def resizeEvent(self, event: QResizeEvent) -> None:  # noqa: N802
        super().resizeEvent(event)
        if self.isVisible() and not self._applying_state:
            self._resize_notify_timer.start()

    def showEvent(self, event: QShowEvent) -> None:  # noqa: N802
        super().showEvent(event)
        if QGuiApplication.platformName().lower() == "xcb":
            QTimer.singleShot(0, self, self._apply_x11_skip_taskbar)

    def _apply_x11_skip_taskbar(self) -> None:
        """Send EWMH _NET_WM_STATE (SKIP_TASKBAR + SKIP_PAGER) to root window on Linux X11."""
        if not self.isVisible():
            return
        disp = None
        try:
            wid = int(self.winId())
            if not wid:
                return
            from Xlib import X, display, protocol

            disp = display.Display()
            root = disp.screen().root
            net_wm_state = disp.intern_atom("_NET_WM_STATE")
            skip_taskbar = disp.intern_atom("_NET_WM_STATE_SKIP_TASKBAR")
            skip_pager = disp.intern_atom("_NET_WM_STATE_SKIP_PAGER")
            win = disp.create_resource_object("window", wid)
            ev = protocol.event.ClientMessage(
                window=win,
                client_type=net_wm_state,
                data=(32, [1, skip_taskbar, skip_pager, 1, 0]),
            )
            root.send_event(
                ev,
                event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask,
            )
            disp.flush()
        except Exception:
            pass
        finally:
            if disp is not None:
                try:
                    disp.close()
                except Exception:
                    pass

    def closeEvent(self, event) -> None:  # noqa: N802
        self.stop_alert_flash()
        self._resize_notify_timer.stop()
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist()
        self.window_closed.emit(self.note_id, self.todo_item_index)
        super().closeEvent(event)
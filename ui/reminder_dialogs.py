"""Reminder picker and non-blocking top-most alert dialogs for notes and todos."""

from __future__ import annotations

from datetime import datetime
from typing import Optional

from PySide6.QtCore import QDateTime, QTime, Qt, Signal
from PySide6.QtGui import QGuiApplication
from PySide6.QtWidgets import (
    QDateTimeEdit,
    QDialog,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QVBoxLayout,
    QWidget,
)

from core.database import NoteItem
from ui.icons import create_ui_icon


def format_remind_short(ts_ms: int) -> str:
    """Format millisecond timestamp as 'MM-DD HH:mm'."""
    return datetime.fromtimestamp(ts_ms / 1000.0).strftime("%m-%d %H:%M")


def format_remind_full(ts_ms: int) -> str:
    """Format millisecond timestamp as 'YYYY-MM-DD HH:mm'."""
    return datetime.fromtimestamp(ts_ms / 1000.0).strftime("%Y-%m-%d %H:%M")


def summarize_note_for_alert(note: NoteItem) -> str:
    """Build a concise preview of note text or unchecked todo items for reminder popups."""
    if note.note_type == "todo":
        unchecked = []
        total = 0
        for raw in note.content.splitlines():
            s = raw.strip()
            if not s:
                continue
            total += 1
            if s.startswith(("- [x] ", "- [X] ", "* [x] ", "* [X] ", "- [x]", "- [X]")):
                continue
            if s.startswith(("- [ ] ", "* [ ] ")):
                text = s[6:].strip()
            elif s == "- [ ]":
                text = ""
            else:
                text = s
            if text:
                unchecked.append(f"[ ] {text}")
        if unchecked:
            shown = unchecked[:5]
            if len(unchecked) > 5:
                shown.append(f"... 等共 {len(unchecked)} 项未完成待办")
            return "\n".join(shown)
        return "待办事项已全部完成" if total > 0 else "（空待办清单）"

    lines = [ln.strip() for ln in note.content.splitlines() if ln.strip()]
    if not lines:
        return "（无正文内容）"
    summary = "\n".join(lines[:4])
    if len(summary) > 180:
        summary = summary[:180] + "…"
    elif len(lines) > 4:
        summary += "\n…"
    return summary


class ReminderPickerDialog(QDialog):
    """Lightweight dialog to set, update, or clear a note's reminder timestamp."""

    def __init__(
        self,
        current_remind_at: Optional[int] = None,
        note_title: str = "",
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.result_action: str = "cancel"  # 'set' | 'clear' | 'cancel'
        self.selected_timestamp_ms: Optional[int] = None
        self._current_remind_at = current_remind_at

        self.setWindowTitle("设置定时提醒")
        self.setMinimumWidth(340)
        self._build_ui(note_title)

    def _build_ui(self, note_title: str) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 12, 14, 12)
        layout.setSpacing(10)

        title_text = note_title.strip() or "未命名便签"
        header_row = QHBoxLayout()
        header_row.setSpacing(6)
        icon_lbl = QLabel(self)
        icon_lbl.setPixmap(create_ui_icon("alarm_active", "#D97706", 16).pixmap(16, 16))
        icon_lbl.setFixedSize(16, 16)
        header_row.addWidget(icon_lbl)
        header = QLabel(f"为「{title_text}」设置提醒", self)
        header.setStyleSheet("font-weight: 700; font-size: 13px;")
        header.setWordWrap(True)
        header_row.addWidget(header, 1)
        layout.addLayout(header_row)

        if self._current_remind_at is not None:
            status_str = f"当前提醒：{format_remind_full(self._current_remind_at)}"
        else:
            status_str = "当前未设置提醒"
        status_lbl = QLabel(status_str, self)
        status_lbl.setProperty("muted", True)
        layout.addWidget(status_lbl)

        # Quick presets
        preset_lbl = QLabel("快捷选择：", self)
        preset_lbl.setProperty("muted", True)
        layout.addWidget(preset_lbl)

        grid = QGridLayout()
        grid.setSpacing(6)
        presets = [
            ("10分钟后", self._preset_offset_minutes(10)),
            ("30分钟后", self._preset_offset_minutes(30)),
            ("1小时后", self._preset_offset_minutes(60)),
            ("今天 17:30", self._preset_today_1730),
            ("明天 09:00", self._preset_tomorrow_0900),
        ]
        for idx, (label, handler) in enumerate(presets):
            btn = QPushButton(label, self)
            btn.setProperty("cardAction", True)
            btn.clicked.connect(handler)
            grid.addWidget(btn, idx // 3, idx % 3)
        layout.addLayout(grid)

        # Custom QDateTimeEdit
        dt_row = QHBoxLayout()
        dt_row.setSpacing(8)
        dt_row.addWidget(QLabel("提醒时间：", self))
        self.dt_edit = QDateTimeEdit(self)
        self.dt_edit.setDisplayFormat("yyyy-MM-dd HH:mm")
        self.dt_edit.setCalendarPopup(True)
        if self._current_remind_at is not None:
            initial_dt = QDateTime.fromMSecsSinceEpoch(self._current_remind_at)
        else:
            now = QDateTime.currentDateTime().addSecs(10 * 60)
            initial_dt = QDateTime(now.date(), QTime(now.time().hour(), now.time().minute(), 0))
        self.dt_edit.setDateTime(initial_dt)
        dt_row.addWidget(self.dt_edit, 1)
        layout.addLayout(dt_row)

        # Action buttons
        btn_row = QHBoxLayout()
        btn_row.setSpacing(6)

        self.btn_clear = QPushButton("清除提醒", self)
        self.btn_clear.setProperty("danger", True)
        self.btn_clear.setEnabled(self._current_remind_at is not None)
        self.btn_clear.clicked.connect(self._on_clear)
        btn_row.addWidget(self.btn_clear)

        btn_row.addStretch(1)

        btn_cancel = QPushButton("取消", self)
        btn_cancel.clicked.connect(self.reject)
        btn_row.addWidget(btn_cancel)

        btn_ok = QPushButton("确定", self)
        btn_ok.setProperty("primary", True)
        btn_ok.setDefault(True)
        btn_ok.clicked.connect(self._on_confirm)
        btn_row.addWidget(btn_ok)

        layout.addLayout(btn_row)

    def _preset_offset_minutes(self, minutes: int):
        def _apply() -> None:
            dt = QDateTime.currentDateTime().addSecs(minutes * 60)
            self.dt_edit.setDateTime(QDateTime(dt.date(), QTime(dt.time().hour(), dt.time().minute(), 0)))

        return _apply

    def _preset_today_1730(self) -> None:
        now = QDateTime.currentDateTime()
        self.dt_edit.setDateTime(QDateTime(now.date(), QTime(17, 30, 0)))

    def _preset_tomorrow_0900(self) -> None:
        tomorrow = QDateTime.currentDateTime().date().addDays(1)
        self.dt_edit.setDateTime(QDateTime(tomorrow, QTime(9, 0, 0)))

    def _on_clear(self) -> None:
        self.result_action = "clear"
        self.selected_timestamp_ms = None
        self.accept()

    def _on_confirm(self) -> None:
        dt = self.dt_edit.dateTime()
        clean_dt = QDateTime(dt.date(), QTime(dt.time().hour(), dt.time().minute(), 0))
        self.result_action = "set"
        self.selected_timestamp_ms = int(clean_dt.toMSecsSinceEpoch())
        self.accept()


class ReminderAlertDialog(QDialog):
    """Non-blocking top-most reminder popup with acknowledge, snooze, and open actions."""

    acknowledge_requested = Signal(int)
    snooze_requested = Signal(int, int)
    open_note_requested = Signal(int)

    def __init__(
        self,
        note: NoteItem,
        parent: Optional[QWidget] = None,
        *,
        cascade_index: int = 0,
    ) -> None:
        super().__init__(parent)
        self.note_id = note.id
        self._note = note

        self.setWindowTitle("便签提醒")
        self.setWindowFlags(self.windowFlags() | Qt.WindowType.WindowStaysOnTopHint)
        self.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose, True)
        self.setModal(False)
        self.setMinimumWidth(340)
        self.setMaximumWidth(420)

        self._build_ui(note)
        self.adjustSize()
        self._position_bottom_right(cascade_index)

    def _build_ui(self, note: NoteItem) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 12, 14, 12)
        layout.setSpacing(9)

        title = note.title.strip() or "未命名便签"
        title_row = QHBoxLayout()
        title_row.setSpacing(6)
        icon_lbl = QLabel(self)
        icon_lbl.setPixmap(create_ui_icon("alarm_active", "#D97706", 18).pixmap(18, 18))
        icon_lbl.setFixedSize(18, 18)
        title_row.addWidget(icon_lbl)
        title_lbl = QLabel(title, self)
        title_lbl.setStyleSheet("font-size: 14px; font-weight: 700;")
        title_lbl.setWordWrap(True)
        title_row.addWidget(title_lbl, 1)
        layout.addLayout(title_row)

        due_str = format_remind_full(note.remind_at) if note.remind_at is not None else "刚刚"
        due_lbl = QLabel(f"到期时间：{due_str}", self)
        due_lbl.setProperty("muted", True)
        layout.addWidget(due_lbl)

        card = QFrame(self)
        card.setProperty("card", True)
        card_l = QVBoxLayout(card)
        card_l.setContentsMargins(10, 8, 10, 8)
        body_lbl = QLabel(summarize_note_for_alert(note), card)
        body_lbl.setWordWrap(True)
        body_lbl.setTextFormat(Qt.TextFormat.PlainText)
        card_l.addWidget(body_lbl)
        layout.addWidget(card)

        btn_row = QHBoxLayout()
        btn_row.setSpacing(6)

        self.btn_open = QPushButton("拆出/查看便签", self)
        self.btn_open.clicked.connect(self._on_open_note)
        btn_row.addWidget(self.btn_open)

        self.btn_snooze = QPushButton("稍后 10 分钟", self)
        self.btn_snooze.clicked.connect(self._on_snooze)
        btn_row.addWidget(self.btn_snooze)

        self.btn_ack = QPushButton("知道了", self)
        self.btn_ack.setProperty("primary", True)
        self.btn_ack.setDefault(True)
        self.btn_ack.clicked.connect(self._on_acknowledge)
        btn_row.addWidget(self.btn_ack)

        layout.addLayout(btn_row)

    def _position_bottom_right(self, cascade_index: int) -> None:
        if QGuiApplication.platformName().lower().startswith("wayland"):
            return
        screen = QGuiApplication.primaryScreen()
        if screen is None:
            return
        avail = screen.availableGeometry()
        offset = (cascade_index % 5) * 24
        x = max(avail.left() + 12, avail.right() - self.width() - 20 - offset)
        y = max(avail.top() + 12, avail.bottom() - self.height() - 20 - offset)
        self.move(x, y)

    def _on_acknowledge(self) -> None:
        self.acknowledge_requested.emit(self.note_id)
        self.close()

    def _on_snooze(self) -> None:
        self.snooze_requested.emit(self.note_id, 10)
        self.close()

    def _on_open_note(self) -> None:
        self.open_note_requested.emit(self.note_id)
        self.close()

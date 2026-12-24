"""Shared todo checklist editor and detached floating sticky-note window."""

from __future__ import annotations

from typing import List, Optional, Tuple

from PySide6.QtCore import QPoint, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QMouseEvent
from PySide6.QtWidgets import (
    QCheckBox,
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

    def __init__(self, checked: bool, text: str, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        layout = QHBoxLayout(self)
        layout.setContentsMargins(2, 2, 2, 2)
        layout.setSpacing(6)

        self.checkbox = QCheckBox(self)
        self.checkbox.setChecked(checked)
        self.checkbox.stateChanged.connect(self._on_check_changed)
        layout.addWidget(self.checkbox)

        self.line_edit = QLineEdit(text, self)
        self.line_edit.setFrame(False)
        self.line_edit.textChanged.connect(lambda _: self.changed.emit())
        layout.addWidget(self.line_edit, 1)

        btn_del = QPushButton("×", self)
        btn_del.setFixedSize(20, 20)
        btn_del.setProperty("cardAction", True)
        btn_del.setProperty("danger", True)
        btn_del.clicked.connect(lambda: self.delete_requested.emit(self))
        layout.addWidget(btn_del)

        self._apply_strike()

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

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self._rows: List[_TodoRow] = []
        self._suppress = False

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
                w.deleteLater()
        self._rows_layout.addStretch(1)

    def _append_row(self, checked: bool, text: str) -> None:
        row = _TodoRow(checked, text, self._host)
        row.changed.connect(self._on_row_changed)
        row.delete_requested.connect(self._remove_row)
        self._rows.append(row)
        # Insert before the trailing stretch
        insert_idx = max(0, self._rows_layout.count() - 1)
        self._rows_layout.insertWidget(insert_idx, row)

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

    note_updated = Signal(int)
    window_closed = Signal(int)

    def __init__(self, db: Database, note: NoteItem, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.db = db
        self.note_id = note.id
        self._note = note
        self._drag_offset: Optional[QPoint] = None
        self._opacities = [1.0, 0.88, 0.72]
        self._opacity_idx = 0
        self._loading = False

        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.Window
            | Qt.WindowType.WindowStaysOnTopHint
        )
        self.setWindowTitle(note.title or "桌面便签")
        self.resize(300, 340)
        self.setMinimumSize(220, 200)

        self._save_timer = QTimer(self)
        self._save_timer.setSingleShot(True)
        self._save_timer.setInterval(300)
        self._save_timer.timeout.connect(self._persist)

        self._build_ui()
        self._load_note(note)

    def _build_ui(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)

        self.frame = QFrame(self)
        self.frame.setObjectName("FloatingNoteFrame")
        outer.addWidget(self.frame)

        layout = QVBoxLayout(self.frame)
        layout.setContentsMargins(8, 6, 8, 6)
        layout.setSpacing(6)

        # Compact draggable header
        self.header = QFrame(self.frame)
        header_l = QHBoxLayout(self.header)
        header_l.setContentsMargins(2, 0, 2, 2)
        header_l.setSpacing(4)

        self.title_edit = QLineEdit(self.header)
        self.title_edit.setPlaceholderText("无标题便签")
        self.title_edit.setFrame(False)
        self.title_edit.textChanged.connect(self._schedule_save)
        header_l.addWidget(self.title_edit, 1)

        self.btn_pin = QPushButton("📌", self.header)
        self.btn_pin.setCheckable(True)
        self.btn_pin.setChecked(True)
        self.btn_pin.setFixedSize(24, 24)
        self.btn_pin.setToolTip("窗口置顶")
        self.btn_pin.toggled.connect(self._on_pin_toggled)
        header_l.addWidget(self.btn_pin)

        self.btn_alpha = QPushButton("◐", self.header)
        self.btn_alpha.setFixedSize(24, 24)
        self.btn_alpha.setToolTip("切换透明度")
        self.btn_alpha.clicked.connect(self._cycle_opacity)
        header_l.addWidget(self.btn_alpha)

        self.btn_color = QPushButton("🎨", self.header)
        self.btn_color.setFixedSize(24, 24)
        self.btn_color.setToolTip("切换便签颜色")
        self.btn_color.clicked.connect(self._cycle_color)
        header_l.addWidget(self.btn_color)

        btn_close = QPushButton("×", self.header)
        btn_close.setFixedSize(24, 24)
        btn_close.setToolTip("关闭悬浮窗（数据已自动保存）")
        btn_close.clicked.connect(self.close)
        header_l.addWidget(btn_close)

        layout.addWidget(self.header)

        # Editor stack (text / todo)
        self.stack = QStackedWidget(self.frame)
        self.text_edit = QPlainTextEdit(self.stack)
        self.text_edit.setPlaceholderText("在此输入便签内容，自动保存...")
        self.text_edit.textChanged.connect(self._schedule_save)
        self.stack.addWidget(self.text_edit)

        self.todo_edit = TodoEditorWidget(self.stack)
        self.todo_edit.content_changed.connect(self._schedule_save)
        self.stack.addWidget(self.todo_edit)
        layout.addWidget(self.stack, 1)

        # Bottom bar with status + resize grip
        bottom = QHBoxLayout()
        bottom.setContentsMargins(2, 0, 0, 0)
        self.status_label = QLabel("已自动保存", self.frame)
        self.status_label.setStyleSheet("font-size: 11px; opacity: 0.7;")
        bottom.addWidget(self.status_label)
        bottom.addStretch(1)
        grip = QSizeGrip(self.frame)
        grip.setFixedSize(14, 14)
        bottom.addWidget(grip)
        layout.addLayout(bottom)

    def _apply_note_color(self, hex_color: str) -> None:
        dark = _is_dark_color(hex_color)
        fg = "#F1F5F9" if dark else "#26221B"
        border = "#475569" if dark else "rgba(0,0,0,0.16)"
        input_bg = "rgba(255,255,255,0.06)" if dark else "rgba(255,255,255,0.52)"
        self.frame.setStyleSheet(
            f"""
            QFrame#FloatingNoteFrame {{
                background-color: {hex_color};
                border: 1px solid {border};
                border-radius: 8px;
            }}
            QFrame#FloatingNoteFrame QLabel {{
                color: {fg};
            }}
            QFrame#FloatingNoteFrame QLineEdit {{
                background: transparent;
                color: {fg};
                font-weight: 600;
                border: none;
            }}
            QFrame#FloatingNoteFrame QPlainTextEdit {{
                background-color: {input_bg};
                color: {fg};
                border: 1px solid {border};
                border-radius: 5px;
                padding: 4px;
            }}
            QFrame#FloatingNoteFrame QPushButton {{
                background: transparent;
                color: {fg};
                border: none;
                border-radius: 4px;
            }}
            QFrame#FloatingNoteFrame QPushButton:hover {{
                background: rgba(128,128,128,0.22);
            }}
            """
        )

    def _load_note(self, note: NoteItem) -> None:
        self._loading = True
        try:
            self._note = note
            self.setWindowTitle(note.title or "桌面便签")
            self.title_edit.setText(note.title)
            self._apply_note_color(note.theme_color)
            if note.note_type == "todo":
                self.stack.setCurrentIndex(1)
                self.todo_edit.set_markdown(note.content)
            else:
                self.stack.setCurrentIndex(0)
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
        self._load_note(fresh)

    def _schedule_save(self) -> None:
        if self._loading:
            return
        self.status_label.setText("保存中...")
        self._save_timer.start()

    def _persist(self) -> None:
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
            self.status_label.setText("已自动保存")
            self.note_updated.emit(self.note_id)

    def _on_pin_toggled(self, checked: bool) -> None:
        flags = self.windowFlags()
        if checked:
            flags |= Qt.WindowType.WindowStaysOnTopHint
        else:
            flags &= ~Qt.WindowType.WindowStaysOnTopHint
        self.setWindowFlags(flags)
        self.show()

    def _cycle_opacity(self) -> None:
        self._opacity_idx = (self._opacity_idx + 1) % len(self._opacities)
        self.setWindowOpacity(self._opacities[self._opacity_idx])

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

    def mousePressEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton and event.position().y() <= 40:
            self._drag_offset = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if self._drag_offset is not None and event.buttons() & Qt.MouseButton.LeftButton:
            self.move(event.globalPosition().toPoint() - self._drag_offset)
            event.accept()
            return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        self._drag_offset = None
        super().mouseReleaseEvent(event)

    def closeEvent(self, event) -> None:  # noqa: N802
        if self._save_timer.isActive():
            self._save_timer.stop()
            self._persist()
        self.window_closed.emit(self.note_id)
        super().closeEvent(event)

"""Frequent snippets & official phrase library tab (grouped CRUD, fuzzy search, 1-click copy)."""

from __future__ import annotations

from typing import Dict, List, Optional

from PySide6.QtCore import Qt, Signal
from PySide6.QtGui import QMouseEvent
from PySide6.QtWidgets import (
    QApplication,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QVBoxLayout,
    QWidget,
)

from core.clipboard_manager import ClipboardManager, compute_text_hash
from core.database import Database, SnippetItem


class SnippetEditorDialog(QDialog):
    """Modal dialog to create or edit a frequent snippet."""

    def __init__(
        self,
        groups: List[str],
        snippet: Optional[SnippetItem] = None,
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.setWindowTitle("编辑常用短语" if snippet else "新增常用短语")
        self.resize(380, 300)

        layout = QVBoxLayout(self)
        form = QFormLayout()
        form.setSpacing(8)

        self.group_combo = QComboBox(self)
        self.group_combo.setEditable(True)
        default_groups = list(dict.fromkeys(["默认分组", "单位信息", "审批意见", "公文落款"] + groups))
        self.group_combo.addItems(default_groups)
        if snippet:
            self.group_combo.setCurrentText(snippet.group_name)
        form.addRow("分组标签：", self.group_combo)

        self.title_edit = QLineEdit(snippet.title if snippet else "", self)
        self.title_edit.setPlaceholderText("例如：单位统一社会信用代码")
        form.addRow("短语标题：", self.title_edit)

        self.content_edit = QPlainTextEdit(snippet.content if snippet else "", self)
        self.content_edit.setPlaceholderText("输入点击后自动复制的固定文本内容...")
        form.addRow("短语内容：", self.content_edit)

        layout.addLayout(form, 1)

        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel,
            self,
        )
        buttons.button(QDialogButtonBox.StandardButton.Ok).setText("保存")
        buttons.button(QDialogButtonBox.StandardButton.Cancel).setText("取消")
        buttons.accepted.connect(self._validate_and_accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def _validate_and_accept(self) -> None:
        if not self.title_edit.text().strip():
            QMessageBox.warning(self, "提示", "请填写短语标题")
            return
        if not self.content_edit.toPlainText().strip():
            QMessageBox.warning(self, "提示", "请填写短语内容")
            return
        self.accept()

    def values(self) -> tuple[str, str, str]:
        return (
            self.group_combo.currentText().strip() or "默认分组",
            self.title_edit.text().strip(),
            self.content_edit.toPlainText(),
        )


class SnippetCardWidget(QFrame):
    """Clickable snippet card: single click copies content immediately."""

    copy_clicked = Signal(int)
    edit_clicked = Signal(int)
    delete_clicked = Signal(int)

    def __init__(self, snippet: SnippetItem, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.snippet = snippet
        self.setProperty("card", True)
        self.setCursor(Qt.CursorShape.PointingHandCursor)

        layout = QVBoxLayout(self)
        layout.setContentsMargins(10, 8, 10, 8)
        layout.setSpacing(5)

        header = QHBoxLayout()
        header.setSpacing(6)

        group_lbl = QLabel(snippet.group_name, self)
        group_lbl.setProperty("typeBadge", True)
        header.addWidget(group_lbl)

        title_lbl = QLabel(snippet.title, self)
        title_lbl.setStyleSheet("font-weight: 600;")
        header.addWidget(title_lbl, 1)

        btn_edit = QPushButton("编辑", self)
        btn_edit.setProperty("cardAction", True)
        btn_edit.clicked.connect(lambda: self.edit_clicked.emit(self.snippet.id))
        header.addWidget(btn_edit)

        btn_del = QPushButton("×", self)
        btn_del.setProperty("cardAction", True)
        btn_del.setProperty("danger", True)
        btn_del.clicked.connect(lambda: self.delete_clicked.emit(self.snippet.id))
        header.addWidget(btn_del)

        layout.addLayout(header)

        lines = snippet.content.splitlines()
        preview = "\n".join(lines[:3]) + ("\n…" if len(lines) > 3 else "")
        body = QLabel(preview, self)
        body.setWordWrap(True)
        body.setTextFormat(Qt.TextFormat.PlainText)
        body.setProperty("muted", True)
        layout.addWidget(body)

    def mousePressEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            self.copy_clicked.emit(self.snippet.id)
            event.accept()
            return
        super().mousePressEvent(event)


class SnippetsTab(QWidget):
    """Frequent phrase & organizational info library tab."""

    toast_requested = Signal(str)
    copy_completed_for_paste = Signal()

    def __init__(
        self,
        db: Database,
        clipboard_manager: ClipboardManager,
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.db = db
        self.clipboard_manager = clipboard_manager
        self._current_group = "全部"
        self._snippets_by_id: Dict[int, SnippetItem] = {}

        self._build_ui()
        self.refresh()

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(10, 8, 10, 8)
        layout.setSpacing(7)

        top = QHBoxLayout()
        top.setSpacing(6)
        self.search_input = QLineEdit(self)
        self.search_input.setPlaceholderText("模糊搜索短语标题、分组或正文...")
        self.search_input.setClearButtonEnabled(True)
        self.search_input.textChanged.connect(lambda _: self._refresh_cards())
        top.addWidget(self.search_input, 1)

        btn_add = QPushButton("+ 新增短语", self)
        btn_add.setProperty("primary", True)
        btn_add.clicked.connect(self._on_add_snippet)
        top.addWidget(btn_add)
        layout.addLayout(top)

        # Scrollable horizontal group chips bar
        self.group_scroll = QScrollArea(self)
        self.group_scroll.setWidgetResizable(True)
        self.group_scroll.setFixedHeight(32)
        self.group_scroll.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self.group_scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAsNeeded)
        self._group_host = QWidget(self.group_scroll)
        self._group_layout = QHBoxLayout(self._group_host)
        self._group_layout.setContentsMargins(0, 0, 0, 0)
        self._group_layout.setSpacing(5)
        self.group_scroll.setWidget(self._group_host)
        layout.addWidget(self.group_scroll)

        # Snippets list scroll area
        self.scroll = QScrollArea(self)
        self.scroll.setWidgetResizable(True)
        self.scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        self._list_host = QWidget(self.scroll)
        self._list_layout = QVBoxLayout(self._list_host)
        self._list_layout.setContentsMargins(0, 0, 2, 0)
        self._list_layout.setSpacing(7)
        self._list_layout.addStretch(1)
        self.scroll.setWidget(self._list_host)
        layout.addWidget(self.scroll, 1)

        hint = QLabel("提示：单击任意短语卡片即可一键复制到剪贴板", self)
        hint.setProperty("muted", True)
        layout.addWidget(hint)

    def refresh(self) -> None:
        self._rebuild_groups()
        self._refresh_cards()

    def _rebuild_groups(self) -> None:
        groups = ["全部"] + self.db.list_snippet_groups()
        if self._current_group not in groups:
            self._current_group = "全部"

        while self._group_layout.count() > 0:
            item = self._group_layout.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()

        for grp in groups:
            btn = QPushButton(grp, self._group_host)
            btn.setCheckable(True)
            btn.setChecked(grp == self._current_group)
            btn.setProperty("filterPill", True)
            btn.clicked.connect(lambda checked=False, g=grp: self._select_group(g))
            self._group_layout.addWidget(btn)
        self._group_layout.addStretch(1)

    def _select_group(self, group: str) -> None:
        self._current_group = group
        self.refresh()

    def _refresh_cards(self) -> None:
        items = self.db.list_snippets(
            group_name=self._current_group,
            search=self.search_input.text(),
        )
        self._snippets_by_id = {it.id: it for it in items}

        while self._list_layout.count() > 0:
            child = self._list_layout.takeAt(0)
            w = child.widget()
            if w is not None:
                w.deleteLater()

        if not items:
            empty = QLabel("暂无匹配的常用短语\n点击右上角「+ 新增短语」添加固定办公模板", self._list_host)
            empty.setAlignment(Qt.AlignmentFlag.AlignCenter)
            empty.setProperty("muted", True)
            empty.setContentsMargins(12, 48, 12, 48)
            self._list_layout.addWidget(empty)
        else:
            for item in items:
                card = SnippetCardWidget(item, self._list_host)
                card.copy_clicked.connect(self._on_copy_snippet)
                card.edit_clicked.connect(self._on_edit_snippet)
                card.delete_clicked.connect(self._on_delete_snippet)
                self._list_layout.addWidget(card)
        self._list_layout.addStretch(1)

    def _on_copy_snippet(self, snippet_id: int) -> None:
        snippet = self._snippets_by_id.get(snippet_id)
        if snippet is None:
            return
        self.clipboard_manager.suppress_next_hash(compute_text_hash(snippet.content))
        QApplication.clipboard().setText(snippet.content)
        self.toast_requested.emit(f"✓ 已复制「{snippet.title}」")
        self.copy_completed_for_paste.emit()

    def _on_add_snippet(self) -> None:
        dlg = SnippetEditorDialog(self.db.list_snippet_groups(), parent=self)
        if dlg.exec() == QDialog.DialogCode.Accepted:
            grp, title, content = dlg.values()
            self.db.create_snippet(title=title, content=content, group_name=grp)
            self.refresh()
            self.toast_requested.emit(f"✓ 已新增短语「{title}」")

    def _on_edit_snippet(self, snippet_id: int) -> None:
        snippet = self.db.get_snippet(snippet_id)
        if snippet is None:
            return
        dlg = SnippetEditorDialog(self.db.list_snippet_groups(), snippet=snippet, parent=self)
        if dlg.exec() == QDialog.DialogCode.Accepted:
            grp, title, content = dlg.values()
            self.db.update_snippet(snippet_id, group_name=grp, title=title, content=content)
            self.refresh()
            self.toast_requested.emit(f"✓ 已更新短语「{title}」")

    def _on_delete_snippet(self, snippet_id: int) -> None:
        snippet = self._snippets_by_id.get(snippet_id)
        if snippet is None:
            return
        reply = QMessageBox.question(
            self,
            "删除短语",
            f"确定要删除常用短语「{snippet.title}」吗？",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply == QMessageBox.StandardButton.Yes:
            self.db.delete_snippet(snippet_id)
            self.refresh()
            self.toast_requested.emit("已删除常用短语")

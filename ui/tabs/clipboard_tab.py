"""Clipboard history tab: search, type filters, Wayland banner, cards, and PDF wash."""

from __future__ import annotations

import json
import time
from datetime import datetime
from pathlib import Path
from typing import Dict, Optional

from PySide6.QtCore import QPoint, QSize, Qt, QTimer, Signal
from PySide6.QtGui import QAction, QMouseEvent, QPixmap
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QDialog,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMenu,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QVBoxLayout,
    QWidget,
)

from core.clipboard_manager import ClipboardManager, compute_text_hash
from core.database import ClipboardItem
from core.text_tools import clean_official_document_text
from platform_adapter.base import PlatformAdapter, write_item_to_qt_clipboard
from ui.icons import create_ui_icon


def format_relative_time(ts_ms: int) -> str:
    delta = max(0, int(time.time()) - int(ts_ms // 1000))
    if delta < 60:
        return "刚刚"
    if delta < 3600:
        return f"{delta // 60}分钟前"
    if delta < 86400:
        return f"{delta // 3600}小时前"
    dt = datetime.fromtimestamp(ts_ms / 1000.0)
    if delta < 86400 * 365:
        return dt.strftime("%m-%d %H:%M")
    return dt.strftime("%Y-%m-%d")


def _preview_text(item: ClipboardItem) -> str:
    if item.content_type == "file":
        try:
            paths = json.loads(item.text_content)
            if isinstance(paths, list) and paths:
                names = [Path(p).name or p for p in paths[:4]]
                suffix = f"\n...等共 {len(paths)} 个文件" if len(paths) > 4 else ""
                return "\n".join(names) + suffix
        except ValueError:
            pass
        return item.text_content[:200]

    lines = item.text_content.splitlines()
    preview_lines = []
    for ln in lines[:4]:
        trimmed = ln.strip()
        if len(trimmed) > 95:
            trimmed = trimmed[:95] + "…"
        preview_lines.append(trimmed)
    text = "\n".join(preview_lines)
    if len(lines) > 4:
        text += "\n…"
    return text or item.text_content[:140]


def _meta_badge(item: ClipboardItem) -> str:
    if item.content_type == "text":
        return f"{len(item.text_content)} 字"
    if item.content_type == "file":
        try:
            paths = json.loads(item.text_content)
            if isinstance(paths, list):
                return f"{len(paths)} 个路径"
        except ValueError:
            pass
        return "文件"
    return item.text_content or "图片"


class ImagePreviewDialog(QDialog):
    """Simple offline viewer for full-size clipboard images."""

    def __init__(self, image_path: Path, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setWindowTitle(f"图片预览 - {image_path.name}")
        self.resize(640, 480)
        layout = QVBoxLayout(self)
        scroll = QScrollArea(self)
        scroll.setWidgetResizable(True)
        lbl = QLabel(self)
        lbl.setAlignment(Qt.AlignmentFlag.AlignCenter)
        pix = QPixmap(str(image_path))
        if not pix.isNull():
            lbl.setPixmap(pix)
        else:
            lbl.setText("无法加载图片文件")
        scroll.setWidget(lbl)
        layout.addWidget(scroll)


class ClipboardCardWidget(QFrame):
    """Interactive card representing one clipboard history item."""

    copy_clicked = Signal(int)
    wash_clicked = Signal(int)
    pin_clicked = Signal(int)
    delete_clicked = Signal(int)
    preview_image_clicked = Signal(int)
    open_in_toolbox_clicked = Signal(int)
    to_note_clicked = Signal(int)

    def __init__(
        self,
        item: ClipboardItem,
        image_abs_path: Optional[Path] = None,
        parent: Optional[QWidget] = None,
        *,
        icon_color: str = "#334155",
    ) -> None:
        super().__init__(parent)
        self.item = item
        self.image_abs_path = image_abs_path
        self.setProperty("card", True)
        self.setProperty("pinned", item.is_pinned)
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setContextMenuPolicy(Qt.ContextMenuPolicy.CustomContextMenu)
        self.customContextMenuRequested.connect(self._show_context_menu)

        root = QVBoxLayout(self)
        root.setContentsMargins(10, 8, 10, 8)
        root.setSpacing(6)

        # Header row
        header = QHBoxLayout()
        header.setSpacing(5)

        type_labels = {"text": "文本", "image": "图片", "file": "文件"}
        badge = QLabel(type_labels.get(item.content_type, item.content_type), self)
        badge.setProperty("typeBadge", True)
        header.addWidget(badge)

        meta = QLabel(f"{_meta_badge(item)} · {format_relative_time(item.updated_at)}", self)
        meta.setProperty("muted", True)
        header.addWidget(meta)
        header.addStretch(1)

        if item.content_type == "text":
            btn_wash = QPushButton("洗稿", self)
            btn_wash.setProperty("cardAction", True)
            btn_wash.setToolTip("PDF/OFD 公文一键洗稿并复制到剪贴板")
            btn_wash.clicked.connect(lambda: self.wash_clicked.emit(self.item.id))
            header.addWidget(btn_wash)

        btn_pin = QPushButton("", self)
        btn_pin.setProperty("cardAction", True)
        btn_pin.setIconSize(QSize(13, 13))
        btn_pin.setIcon(
            create_ui_icon("pin_filled" if item.is_pinned else "pin", icon_color, 14)
        )
        btn_pin.setToolTip("取消收藏置顶" if item.is_pinned else "收藏置顶（不会被自动清理）")
        btn_pin.clicked.connect(lambda: self.pin_clicked.emit(self.item.id))
        header.addWidget(btn_pin)

        btn_del = QPushButton("", self)
        btn_del.setProperty("cardAction", True)
        btn_del.setProperty("danger", True)
        btn_del.setIconSize(QSize(13, 13))
        btn_del.setIcon(create_ui_icon("close", icon_color, 14))
        btn_del.setToolTip("删除记录")
        btn_del.clicked.connect(lambda: self.delete_clicked.emit(self.item.id))
        header.addWidget(btn_del)

        root.addLayout(header)

        # Body content
        if item.content_type == "image" and image_abs_path and image_abs_path.is_file():
            img_label = QLabel(self)
            pix = QPixmap(str(image_abs_path))
            if not pix.isNull():
                scaled = pix.scaled(
                    300,
                    120,
                    Qt.AspectRatioMode.KeepAspectRatio,
                    Qt.TransformationMode.SmoothTransformation,
                )
                img_label.setPixmap(scaled)
            else:
                img_label.setText("[图片文件不可读]")
            root.addWidget(img_label)
        else:
            body = QLabel(_preview_text(item), self)
            body.setWordWrap(True)
            body.setTextFormat(Qt.TextFormat.PlainText)
            body.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Preferred)
            root.addWidget(body)

    def mousePressEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if event.button() == Qt.MouseButton.LeftButton:
            self.copy_clicked.emit(self.item.id)
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseDoubleClickEvent(self, event: QMouseEvent) -> None:  # noqa: N802
        if self.item.content_type == "image" and event.button() == Qt.MouseButton.LeftButton:
            self.preview_image_clicked.emit(self.item.id)
            event.accept()
            return
        super().mouseDoubleClickEvent(event)

    def _show_context_menu(self, pos: QPoint) -> None:
        menu = QMenu(self)
        act_copy = QAction("复制到剪贴板", menu)
        act_copy.triggered.connect(lambda: self.copy_clicked.emit(self.item.id))
        menu.addAction(act_copy)

        if self.item.content_type == "text":
            act_wash = QAction("PDF/OFD 一键洗稿并复制", menu)
            act_wash.triggered.connect(lambda: self.wash_clicked.emit(self.item.id))
            menu.addAction(act_wash)

            act_toolbox = QAction("发送到「工具箱」对比洗稿", menu)
            act_toolbox.triggered.connect(lambda: self.open_in_toolbox_clicked.emit(self.item.id))
            menu.addAction(act_toolbox)

            act_note = QAction("转为桌面便签", menu)
            act_note.triggered.connect(lambda: self.to_note_clicked.emit(self.item.id))
            menu.addAction(act_note)

        if self.item.content_type == "image":
            act_preview = QAction("查看大图", menu)
            act_preview.triggered.connect(lambda: self.preview_image_clicked.emit(self.item.id))
            menu.addAction(act_preview)

        menu.addSeparator()
        act_pin = QAction("取消收藏置顶" if self.item.is_pinned else "收藏置顶", menu)
        act_pin.triggered.connect(lambda: self.pin_clicked.emit(self.item.id))
        menu.addAction(act_pin)

        act_del = QAction("删除此条", menu)
        act_del.triggered.connect(lambda: self.delete_clicked.emit(self.item.id))
        menu.addAction(act_del)

        menu.exec(self.mapToGlobal(pos))


class ClipboardTab(QWidget):
    """Main clipboard history tab widget."""

    toast_requested = Signal(str)
    open_in_toolbox_requested = Signal(str)
    convert_to_note_requested = Signal(str, str)
    copy_completed_for_paste = Signal()
    manual_sync_requested = Signal()

    def __init__(
        self,
        manager: ClipboardManager,
        adapter: PlatformAdapter,
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.manager = manager
        self.adapter = adapter
        self._current_filter = "all"
        self._icon_color = "#334155"
        self._items_by_id: Dict[int, ClipboardItem] = {}

        self._search_timer = QTimer(self)
        self._search_timer.setSingleShot(True)
        self._search_timer.setInterval(150)
        self._search_timer.timeout.connect(self.refresh)

        self._build_ui()
        self.set_wayland_status(
            adapter.capabilities.supports_background_clipboard,
            adapter.capabilities.clipboard_mode_note,
        )
        self.refresh()

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(10, 8, 10, 8)
        layout.setSpacing(7)

        # Wayland / degraded warning banner (hidden when background listening works)
        self.warning_banner = QFrame(self)
        self.warning_banner.setObjectName("WarningBanner")
        wb_layout = QHBoxLayout(self.warning_banner)
        wb_layout.setContentsMargins(8, 6, 8, 6)
        wb_layout.setSpacing(6)

        self.warning_label = QLabel("", self.warning_banner)
        self.warning_label.setWordWrap(True)
        self.warning_label.setStyleSheet("font-size: 11px;")
        wb_layout.addWidget(self.warning_label, 1)

        btn_sync = QPushButton("立即同步", self.warning_banner)
        btn_sync.setProperty("cardAction", True)
        btn_sync.clicked.connect(self.manual_sync_requested.emit)
        wb_layout.addWidget(btn_sync)
        self.warning_banner.hide()
        layout.addWidget(self.warning_banner)

        # Search input
        search_row = QHBoxLayout()
        search_row.setSpacing(6)
        self.search_input = QLineEdit(self)
        self.search_input.setPlaceholderText("搜索剪贴板历史关键词...")
        self.search_input.setClearButtonEnabled(True)
        self.search_input.textChanged.connect(lambda _: self._search_timer.start())
        search_row.addWidget(self.search_input, 1)
        layout.addLayout(search_row)

        # Filter pills
        filter_row = QHBoxLayout()
        filter_row.setSpacing(5)
        self._filter_group = QButtonGroup(self)
        self._filter_group.setExclusive(True)

        filters = [
            ("all", "全部"),
            ("text", "文本"),
            ("image", "图片"),
            ("file", "文件"),
            ("pinned", "收藏"),
        ]
        for idx, (fkey, label) in enumerate(filters):
            btn = QPushButton(label, self)
            btn.setCheckable(True)
            btn.setProperty("filterPill", True)
            if fkey == "all":
                btn.setChecked(True)
            btn.clicked.connect(lambda checked, k=fkey: self._on_filter_changed(k))
            self._filter_group.addButton(btn, idx)
            filter_row.addWidget(btn)
        filter_row.addStretch(1)
        layout.addLayout(filter_row)

        # Scroll area for cards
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

        # Footer bar
        footer = QHBoxLayout()
        footer.setSpacing(6)
        self.count_label = QLabel("共 0 条记录", self)
        self.count_label.setProperty("muted", True)
        footer.addWidget(self.count_label)
        footer.addStretch(1)

        self.btn_clear = QPushButton("清空未收藏", self)
        self.btn_clear.setProperty("cardAction", True)
        self.btn_clear.clicked.connect(self._on_clear_unpinned)
        footer.addWidget(self.btn_clear)
        layout.addLayout(footer)

    def set_icon_color(self, color: str) -> None:
        if self._icon_color != color:
            self._icon_color = color
            self.refresh()

    def set_wayland_status(self, is_bg_active: bool, message: str) -> None:
        if not is_bg_active:
            self.warning_label.setText(f"提示：{message}")
            self.warning_banner.show()
        else:
            self.warning_banner.hide()

    def _on_filter_changed(self, filter_key: str) -> None:
        self._current_filter = filter_key
        self.refresh()

    def refresh(self) -> None:
        items = self.manager.list_items(
            search=self.search_input.text(),
            filter_type=self._current_filter,
        )
        self._items_by_id = {it.id: it for it in items}

        # Clear existing card widgets
        while self._list_layout.count() > 0:
            child = self._list_layout.takeAt(0)
            w = child.widget()
            if w is not None:
                w.deleteLater()

        if not items:
            empty = QLabel(
                "暂无匹配的剪贴板记录\n复制文本、截图或文件将自动记录在此处",
                self._list_host,
            )
            empty.setAlignment(Qt.AlignmentFlag.AlignCenter)
            empty.setProperty("muted", True)
            empty.setContentsMargins(12, 48, 12, 48)
            self._list_layout.addWidget(empty)
        else:
            for item in items:
                img_path = (
                    self.manager.get_image_abs_path(item)
                    if item.content_type == "image"
                    else None
                )
                card = ClipboardCardWidget(
                    item,
                    img_path,
                    self._list_host,
                    icon_color=self._icon_color,
                )
                card.copy_clicked.connect(self._on_copy_item)
                card.wash_clicked.connect(self._on_wash_item)
                card.pin_clicked.connect(self._on_pin_item)
                card.delete_clicked.connect(self._on_delete_item)
                card.preview_image_clicked.connect(self._on_preview_image)
                card.open_in_toolbox_clicked.connect(self._on_open_toolbox)
                card.to_note_clicked.connect(self._on_to_note)
                self._list_layout.addWidget(card)

        self._list_layout.addStretch(1)
        total = self.manager.db.count_clipboard_items()
        if len(items) == total:
            self.count_label.setText(f"共 {total} 条记录")
        else:
            self.count_label.setText(f"显示 {len(items)} / 共 {total} 条")

    def _on_copy_item(self, item_id: int) -> None:
        item = self._items_by_id.get(item_id)
        if item is None:
            return
        clipboard = QApplication.clipboard()
        self.manager.suppress_next_hash(item.content_hash)
        img_path = self.manager.get_image_abs_path(item) if item.content_type == "image" else None
        ok = write_item_to_qt_clipboard(clipboard, item, img_path)
        if ok:
            if not self.adapter.capabilities.supports_auto_paste:
                self.toast_requested.emit("已写入剪贴板，请手动 Ctrl+V 粘贴")
            else:
                self.toast_requested.emit("已复制到剪贴板")
            self.copy_completed_for_paste.emit()
        else:
            self.toast_requested.emit("复制失败：关联文件或图片不可用")

    def _on_wash_item(self, item_id: int) -> None:
        item = self._items_by_id.get(item_id)
        if item is None or item.content_type != "text":
            return
        res = clean_official_document_text(item.text_content)
        cleaned = res.cleaned_text
        if not cleaned:
            self.toast_requested.emit("洗稿后内容为空")
            return
        clipboard = QApplication.clipboard()
        self.manager.suppress_next_hash(compute_text_hash(cleaned))
        clipboard.setText(cleaned)
        self.toast_requested.emit(
            f"公文洗稿完成并已复制（合并 {res.merged_breaks} 处断行）"
        )

    def _on_pin_item(self, item_id: int) -> None:
        new_state = self.manager.toggle_pin(item_id)
        if new_state is not None:
            self.toast_requested.emit("已收藏置顶" if new_state else "已取消收藏置顶")

    def _on_delete_item(self, item_id: int) -> None:
        self.manager.delete_item(item_id)
        self.toast_requested.emit("已删除记录")

    def _on_preview_image(self, item_id: int) -> None:
        item = self._items_by_id.get(item_id)
        if item is None:
            return
        img_path = self.manager.get_image_abs_path(item)
        if img_path and img_path.is_file():
            dlg = ImagePreviewDialog(img_path, self)
            dlg.exec()
        else:
            self.toast_requested.emit("图片文件不存在")

    def _on_open_toolbox(self, item_id: int) -> None:
        item = self._items_by_id.get(item_id)
        if item is not None and item.content_type == "text":
            self.open_in_toolbox_requested.emit(item.text_content)

    def _on_to_note(self, item_id: int) -> None:
        item = self._items_by_id.get(item_id)
        if item is None:
            return
        first_line = (item.text_content.splitlines()[0] if item.text_content else "剪贴板摘录").strip()
        title = first_line[:24] or "剪贴板摘录"
        self.convert_to_note_requested.emit(title, item.text_content)

    def _on_clear_unpinned(self) -> None:
        reply = QMessageBox.question(
            self,
            "清空确认",
            "确定要清空所有未收藏的剪贴板记录吗？（已收藏置顶的内容将被保留）",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply == QMessageBox.StandardButton.Yes:
            self.manager.clear_unpinned()
            self.toast_requested.emit("已清空未收藏的剪贴板记录")

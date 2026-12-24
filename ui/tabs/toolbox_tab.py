"""Offline office micro-toolbox tab: PDF/OFD wash bench, RMB uppercase, desensitization, stats."""

from __future__ import annotations

from typing import Optional

from PySide6.QtCore import Signal
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QCheckBox,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPlainTextEdit,
    QPushButton,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from core.clipboard_manager import ClipboardManager, compute_text_hash
from core.text_tools import (
    analyze_text_stats,
    clean_official_document_text,
    desensitize_text,
    number_to_rmb_upper,
)


class ToolboxTab(QWidget):
    """Pure-offline office micro-tools workbench."""

    toast_requested = Signal(str)

    def __init__(
        self,
        clipboard_manager: ClipboardManager,
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.clipboard_manager = clipboard_manager
        self._build_ui()

    def _build_ui(self) -> None:
        layout = QVBoxLayout(self)
        layout.setContentsMargins(10, 8, 10, 8)
        layout.setSpacing(8)

        # Tool selector pills
        nav = QHBoxLayout()
        nav.setSpacing(5)
        self._tool_group = QButtonGroup(self)
        self._tool_group.setExclusive(True)

        tools = [
            (0, "公文洗稿"),
            (1, "金额大写"),
            (2, "隐私脱敏"),
            (3, "字数统计"),
        ]
        for idx, title in tools:
            btn = QPushButton(title, self)
            btn.setCheckable(True)
            btn.setProperty("filterPill", True)
            if idx == 0:
                btn.setChecked(True)
            btn.clicked.connect(lambda checked=False, i=idx: self.stack.setCurrentIndex(i))
            self._tool_group.addButton(btn, idx)
            nav.addWidget(btn)
        nav.addStretch(1)
        layout.addLayout(nav)

        self.stack = QStackedWidget(self)
        self.stack.addWidget(self._build_pdf_wash_page())
        self.stack.addWidget(self._build_rmb_page())
        self.stack.addWidget(self._build_desensitize_page())
        self.stack.addWidget(self._build_stats_page())
        layout.addWidget(self.stack, 1)

    # ------------------------------------------------------------------
    # Page 0: PDF / OFD 公文洗稿台
    # ------------------------------------------------------------------
    def _build_pdf_wash_page(self) -> QWidget:
        page = QWidget(self)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(6)

        bar = QHBoxLayout()
        btn_paste = QPushButton("从剪贴板导入", page)
        btn_paste.clicked.connect(self._paste_to_wash)
        bar.addWidget(btn_paste)

        btn_run = QPushButton("一键公文洗稿", page)
        btn_run.setProperty("primary", True)
        btn_run.clicked.connect(self._run_wash)
        bar.addWidget(btn_run)

        btn_clear = QPushButton("清空", page)
        btn_clear.clicked.connect(self._clear_wash)
        bar.addWidget(btn_clear)
        layout.addLayout(bar)

        opt_row = QHBoxLayout()
        self.chk_cjk_spaces = QCheckBox("压缩汉字间多余空格", page)
        self.chk_para_gap = QCheckBox("段落间留空行", page)
        opt_row.addWidget(self.chk_cjk_spaces)
        opt_row.addWidget(self.chk_para_gap)
        opt_row.addStretch(1)
        layout.addLayout(opt_row)

        self.wash_input = QPlainTextEdit(page)
        self.wash_input.setPlaceholderText("粘贴从 PDF / OFD 复制的带多余断行公文文本...")
        layout.addWidget(self.wash_input, 1)

        self.wash_stats_label = QLabel("纯离线处理：智能合并软换行，保留公文编号与段落层级", page)
        self.wash_stats_label.setProperty("muted", True)
        layout.addWidget(self.wash_stats_label)

        self.wash_output = QPlainTextEdit(page)
        self.wash_output.setPlaceholderText("洗稿后的整洁文本将显示在此处...")
        layout.addWidget(self.wash_output, 1)

        btn_copy = QPushButton("复制洗稿结果", page)
        btn_copy.setProperty("primary", True)
        btn_copy.clicked.connect(lambda: self._copy_text(self.wash_output.toPlainText(), "洗稿结果"))
        layout.addWidget(btn_copy)
        return page

    def load_text_for_wash(self, text: str) -> None:
        self._tool_group.button(0).setChecked(True)
        self.stack.setCurrentIndex(0)
        self.wash_input.setPlainText(text)
        self._run_wash()

    def _paste_to_wash(self) -> None:
        txt = QApplication.clipboard().text()
        if txt:
            self.wash_input.setPlainText(txt)
            self._run_wash()
        else:
            self.toast_requested.emit("当前剪贴板无文本内容")

    def _run_wash(self) -> None:
        raw = self.wash_input.toPlainText()
        if not raw.strip():
            self.wash_output.clear()
            return
        res = clean_official_document_text(
            raw,
            compact_cjk_spaces=self.chk_cjk_spaces.isChecked(),
            preserve_blank_line_between_paragraphs=self.chk_para_gap.isChecked(),
        )
        self.wash_output.setPlainText(res.cleaned_text)
        self.wash_stats_label.setText(
            f"原 {res.original_lines} 行 → 现 {res.cleaned_lines} 行，"
            f"智能合并 {res.merged_breaks} 处断行，清理 {res.removed_spaces} 处空白"
        )

    def _clear_wash(self) -> None:
        self.wash_input.clear()
        self.wash_output.clear()
        self.wash_stats_label.setText("已清空")

    # ------------------------------------------------------------------
    # Page 1: 人民币金额大写转换
    # ------------------------------------------------------------------
    def _build_rmb_page(self) -> QWidget:
        page = QWidget(self)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 4, 0, 0)
        layout.setSpacing(8)

        lbl = QLabel("输入数字金额（支持小数与千分位逗号）：", page)
        layout.addWidget(lbl)

        input_row = QHBoxLayout()
        self.rmb_input = QLineEdit(page)
        self.rmb_input.setPlaceholderText("例如：12580.50")
        self.rmb_input.textChanged.connect(self._update_rmb)
        input_row.addWidget(self.rmb_input, 1)

        btn_from_clip = QPushButton("读取剪贴板", page)
        btn_from_clip.clicked.connect(
            lambda: self.rmb_input.setText(QApplication.clipboard().text().strip()[:40])
        )
        input_row.addWidget(btn_from_clip)
        layout.addLayout(input_row)

        card = QFrame(page)
        card.setProperty("card", True)
        cl = QVBoxLayout(card)
        cl.setContentsMargins(12, 14, 12, 14)
        self.rmb_result_label = QLabel("等待输入金额...", card)
        self.rmb_result_label.setWordWrap(True)
        self.rmb_result_label.setStyleSheet("font-size: 16px; font-weight: 700;")
        cl.addWidget(self.rmb_result_label)
        layout.addWidget(card)

        btn_copy_rmb = QPushButton("复制规范大写金额", page)
        btn_copy_rmb.setProperty("primary", True)
        btn_copy_rmb.clicked.connect(self._copy_rmb)
        layout.addWidget(btn_copy_rmb)

        hint = QLabel("示例：12580.5 → 壹万贰仟伍佰捌拾元伍角整（使用十进制精度，无浮点误差）", page)
        hint.setWordWrap(True)
        hint.setProperty("muted", True)
        layout.addWidget(hint)
        layout.addStretch(1)
        self._last_rmb_valid = ""
        return page

    def _update_rmb(self, text: str) -> None:
        if not text.strip():
            self._last_rmb_valid = ""
            self.rmb_result_label.setText("等待输入金额...")
            return
        try:
            upper = number_to_rmb_upper(text)
            self._last_rmb_valid = upper
            self.rmb_result_label.setText(upper)
        except ValueError as exc:
            self._last_rmb_valid = ""
            self.rmb_result_label.setText(str(exc))

    def _copy_rmb(self) -> None:
        if not self._last_rmb_valid:
            self.toast_requested.emit("请先输入有效金额")
            return
        self._copy_text(self._last_rmb_valid, "大写金额")

    # ------------------------------------------------------------------
    # Page 2: 敏感信息一键脱敏
    # ------------------------------------------------------------------
    def _build_desensitize_page(self) -> QWidget:
        page = QWidget(self)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(6)

        bar = QHBoxLayout()
        btn_paste = QPushButton("从剪贴板导入", page)
        btn_paste.clicked.connect(self._paste_to_desensitize)
        bar.addWidget(btn_paste)

        btn_mask = QPushButton("一键本地脱敏", page)
        btn_mask.setProperty("primary", True)
        btn_mask.clicked.connect(self._run_desensitize)
        bar.addWidget(btn_mask)
        layout.addLayout(bar)

        self.mask_input = QPlainTextEdit(page)
        self.mask_input.setPlaceholderText("粘贴包含身份证号、手机号或银行卡号的文本...")
        layout.addWidget(self.mask_input, 1)

        self.mask_info = QLabel("纯本地正则识别身份证号、手机号、银行卡号并打码", page)
        self.mask_info.setProperty("muted", True)
        layout.addWidget(self.mask_info)

        self.mask_output = QPlainTextEdit(page)
        self.mask_output.setPlaceholderText("脱敏后结果...")
        layout.addWidget(self.mask_output, 1)

        btn_copy = QPushButton("复制脱敏结果", page)
        btn_copy.setProperty("primary", True)
        btn_copy.clicked.connect(lambda: self._copy_text(self.mask_output.toPlainText(), "脱敏文本"))
        layout.addWidget(btn_copy)
        return page

    def _paste_to_desensitize(self) -> None:
        txt = QApplication.clipboard().text()
        if txt:
            self.mask_input.setPlainText(txt)
            self._run_desensitize()
        else:
            self.toast_requested.emit("当前剪贴板无文本内容")

    def _run_desensitize(self) -> None:
        raw = self.mask_input.toPlainText()
        masked, counts = desensitize_text(raw)
        self.mask_output.setPlainText(masked)
        self.mask_info.setText(
            f"已脱敏：身份证 {counts['id_card']} 处 · 手机号 {counts['mobile']} 处 · 银行卡 {counts['bank_card']} 处"
        )

    # ------------------------------------------------------------------
    # Page 3: 文本字数统计
    # ------------------------------------------------------------------
    def _build_stats_page(self) -> QWidget:
        page = QWidget(self)
        layout = QVBoxLayout(page)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(6)

        btn_paste = QPushButton("统计当前剪贴板文本", page)
        btn_paste.clicked.connect(
            lambda: self.stats_input.setPlainText(QApplication.clipboard().text())
        )
        layout.addWidget(btn_paste)

        self.stats_input = QPlainTextEdit(page)
        self.stats_input.setPlaceholderText("输入或粘贴公文段落实时统计字数...")
        self.stats_input.textChanged.connect(self._update_stats)
        layout.addWidget(self.stats_input, 1)

        card = QFrame(page)
        card.setProperty("card", True)
        cl = QVBoxLayout(card)
        self.stats_result = QLabel(
            "总字符：0  |  非空白：0  |  中文汉字：0\n英文/数字词：0  |  总行数：0  |  段落数：0",
            card,
        )
        self.stats_result.setWordWrap(True)
        cl.addWidget(self.stats_result)
        layout.addWidget(card)
        return page

    def _update_stats(self) -> None:
        st = analyze_text_stats(self.stats_input.toPlainText())
        self.stats_result.setText(
            f"总字符：{st['total_chars']}  |  非空白：{st['non_space_chars']}  |  中文汉字：{st['cjk_chars']}\n"
            f"英文/数字词：{st['english_words']}  |  总行数：{st['lines']}  |  段落数：{st['paragraphs']}"
        )

    # ------------------------------------------------------------------
    # Shared helper
    # ------------------------------------------------------------------
    def _copy_text(self, text: str, label: str) -> None:
        if not text:
            self.toast_requested.emit(f"{label}为空")
            return
        self.clipboard_manager.suppress_next_hash(compute_text_hash(text))
        QApplication.clipboard().setText(text)
        self.toast_requested.emit(f"✓ 已复制{label}到剪贴板")

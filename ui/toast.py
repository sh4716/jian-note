"""Lightweight non-blocking toast pill overlay inside a parent window."""

from __future__ import annotations

from PySide6.QtCore import QTimer, Qt
from PySide6.QtWidgets import QLabel, QWidget


class ToastOverlay(QLabel):
    """Subtle floating toast message centered near the bottom of its parent."""

    def __init__(self, parent: QWidget) -> None:
        super().__init__(parent)
        self.setObjectName("ToastOverlay")
        self.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)
        self.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.setWordWrap(True)
        self.setStyleSheet(
            """
            QLabel#ToastOverlay {
                background-color: rgba(24, 24, 27, 0.88);
                color: #FAFAFA;
                border-radius: 14px;
                padding: 6px 14px;
                font-size: 12px;
                font-weight: 500;
            }
            """
        )
        self._timer = QTimer(self)
        self._timer.setSingleShot(True)
        self._timer.timeout.connect(self.hide)
        self.hide()

    def show_message(self, text: str, duration_ms: int = 1800) -> None:
        parent = self.parentWidget()
        if parent is None:
            return
        self.setText(text)
        max_w = max(180, parent.width() - 40)
        self.setMaximumWidth(max_w)
        self.adjustSize()
        x = (parent.width() - self.width()) // 2
        y = max(20, parent.height() - self.height() - 18)
        self.move(x, y)
        self.raise_()
        self.show()
        self._timer.start(duration_ms)

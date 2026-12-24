"""Programmatic crisp vector icons via QPainter (zero external asset failures)."""

from __future__ import annotations

from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import QColor, QIcon, QPainter, QPainterPath, QPen, QPixmap


def create_app_icon(*, paused: bool = False, size: int = 64) -> QIcon:
    """Render a crisp rounded sticky-note icon with optional pause status dot."""
    pixmap = QPixmap(size, size)
    pixmap.fill(Qt.GlobalColor.transparent)

    p = QPainter(pixmap)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)

    margin = size * 0.08
    w = size - margin * 2
    h = size - margin * 2
    fold = size * 0.24
    radius = size * 0.14

    # Note body path with folded bottom-right corner
    body = QPainterPath()
    body.moveTo(margin + radius, margin)
    body.lineTo(margin + w - radius, margin)
    body.quadTo(margin + w, margin, margin + w, margin + radius)
    body.lineTo(margin + w, margin + h - fold)
    body.lineTo(margin + w - fold, margin + h)
    body.lineTo(margin + radius, margin + h)
    body.quadTo(margin, margin + h, margin, margin + h - radius)
    body.lineTo(margin, margin + radius)
    body.quadTo(margin, margin, margin + radius, margin)
    body.closeSubpath()

    # Fill sticky note body
    bg_color = QColor("#E2E8F0") if paused else QColor("#FDE68A")
    border_color = QColor("#64748B") if paused else QColor("#D97706")
    p.fillPath(body, bg_color)
    p.setPen(QPen(border_color, max(1.5, size * 0.045)))
    p.drawPath(body)

    # Folded corner triangle
    fold_path = QPainterPath()
    fold_path.moveTo(margin + w - fold, margin + h)
    fold_path.lineTo(margin + w - fold, margin + h - fold + size * 0.03)
    fold_path.quadTo(
        margin + w - fold,
        margin + h - fold,
        margin + w - fold + size * 0.03,
        margin + h - fold,
    )
    fold_path.lineTo(margin + w, margin + h - fold)
    fold_path.closeSubpath()
    p.fillPath(fold_path, QColor("#CBD5E1") if paused else QColor("#F59E0B"))

    # Top header bar accent
    p.setPen(Qt.PenStyle.NoPen)
    p.setBrush(QColor("#94A3B8") if paused else QColor("#F59E0B"))
    p.drawRoundedRect(
        QRectF(margin + size * 0.14, margin + size * 0.17, w * 0.58, size * 0.08),
        size * 0.04,
        size * 0.04,
    )

    # Subtle text lines
    p.setBrush(QColor("#64748B") if paused else QColor("#92400E"))
    for idx, ratio in enumerate((0.68, 0.52)):
        y = margin + size * (0.36 + idx * 0.16)
        p.drawRoundedRect(
            QRectF(margin + size * 0.14, y, w * ratio, size * 0.07),
            size * 0.035,
            size * 0.035,
        )

    # Status indicator badge in top-right corner
    dot_r = size * 0.15
    dot_center = QPointF(size - dot_r - margin * 0.3, dot_r + margin * 0.3)
    p.setBrush(QColor("#FFFFFF"))
    p.drawEllipse(dot_center, dot_r * 1.15, dot_r * 1.15)
    p.setBrush(QColor("#EF4444") if paused else QColor("#16A34A"))
    p.drawEllipse(dot_center, dot_r * 0.82, dot_r * 0.82)

    p.end()
    return QIcon(pixmap)

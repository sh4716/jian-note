"""Programmatic crisp vector icons via QPainter (zero external assets, zero emoji font deps)."""

from __future__ import annotations

import math
from typing import Dict, Tuple

from PySide6.QtCore import QPointF, QRectF, Qt
from PySide6.QtGui import QColor, QIcon, QPainter, QPainterPath, QPen, QPixmap, QPolygonF

_UI_ICON_CACHE: Dict[Tuple[str, str, int], QIcon] = {}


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


def _make_pen(color: QColor, width: float) -> QPen:
    pen = QPen(color, width, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
    return pen


def create_ui_icon(name: str, color: str = "#334155", size: int = 16) -> QIcon:
    """
    Create a crisp cached vector UI icon via QPainter (2x supersampled HiDPI pixmap).

    Supported names:
      pin, pin_filled, alarm, alarm_active, opacity, palette,
      pause, play, settings, minimize, close, note, todo, popout
    """
    key = (name, color, int(size))
    cached = _UI_ICON_CACHE.get(key)
    if cached is not None:
        return cached

    dpr = 2
    s = float(size)
    pixmap = QPixmap(int(size * dpr), int(size * dpr))
    pixmap.setDevicePixelRatio(float(dpr))
    pixmap.fill(Qt.GlobalColor.transparent)

    fg = QColor(color)
    if not fg.isValid():
        fg = QColor("#334155")

    stroke = max(1.25, s * 0.095)
    p = QPainter(pixmap)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(_make_pen(fg, stroke))
    p.setBrush(Qt.BrushStyle.NoBrush)

    if name in ("pin", "pin_filled"):
        filled = name == "pin_filled"
        # Clean diagonal pushpin tilted 45 deg (pointing bottom-left)
        p.save()
        p.translate(s * 0.5, s * 0.5)
        p.rotate(45.0)
        # Pin head & collar silhouette in local vertical coordinates
        head_poly = QPolygonF(
            [
                QPointF(-s * 0.16, -s * 0.34),
                QPointF(s * 0.16, -s * 0.34),
                QPointF(s * 0.13, -s * 0.05),
                QPointF(s * 0.25, s * 0.07),
                QPointF(-s * 0.25, s * 0.07),
                QPointF(-s * 0.13, -s * 0.05),
            ]
        )
        if filled:
            p.setBrush(fg)
        p.drawPolygon(head_poly)
        # Needle
        p.drawLine(QPointF(0.0, s * 0.07), QPointF(0.0, s * 0.38))
        p.restore()

    elif name in ("alarm", "alarm_active"):
        active = name == "alarm_active"
        cx, cy = s * 0.5, s * 0.55
        r = s * 0.31
        # Clock body
        p.drawEllipse(QPointF(cx, cy), r, r)
        # Top bell ears
        p.drawLine(QPointF(s * 0.18, s * 0.26), QPointF(s * 0.30, s * 0.15))
        p.drawLine(QPointF(s * 0.82, s * 0.26), QPointF(s * 0.70, s * 0.15))
        # Bottom feet
        p.drawLine(QPointF(s * 0.30, s * 0.82), QPointF(s * 0.23, s * 0.90))
        p.drawLine(QPointF(s * 0.70, s * 0.82), QPointF(s * 0.77, s * 0.90))
        # Clock hands
        p.drawLine(QPointF(cx, cy), QPointF(cx, cy - r * 0.55))
        p.drawLine(QPointF(cx, cy), QPointF(cx + r * 0.45, cy + r * 0.20))
        if active:
            # High-contrast red alert dot at top-right
            dot_r = s * 0.15
            dot_c = QPointF(s * 0.79, s * 0.23)
            p.setPen(Qt.PenStyle.NoPen)
            p.setBrush(QColor("#EF4444"))
            p.drawEllipse(dot_c, dot_r, dot_r)

    elif name == "opacity":
        cx, cy = s * 0.5, s * 0.5
        r = s * 0.35
        rect = QRectF(cx - r, cy - r, r * 2, r * 2)
        p.drawEllipse(rect)
        # Fill left semicircle
        semi = QPainterPath()
        semi.moveTo(cx, cy - r)
        semi.arcTo(rect, 90.0, 180.0)
        semi.closeSubpath()
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(fg)
        p.drawPath(semi)

    elif name == "palette":
        # Classic painter's palette with thumb notch and 3 paint dots
        path = QPainterPath()
        path.moveTo(s * 0.50, s * 0.14)
        path.cubicTo(s * 0.76, s * 0.14, s * 0.88, s * 0.31, s * 0.86, s * 0.50)
        path.cubicTo(s * 0.85, s * 0.61, s * 0.76, s * 0.64, s * 0.68, s * 0.64)
        path.cubicTo(s * 0.61, s * 0.64, s * 0.58, s * 0.68, s * 0.60, s * 0.74)
        path.cubicTo(s * 0.63, s * 0.81, s * 0.57, s * 0.86, s * 0.48, s * 0.86)
        path.cubicTo(s * 0.24, s * 0.86, s * 0.14, s * 0.69, s * 0.14, s * 0.50)
        path.cubicTo(s * 0.14, s * 0.29, s * 0.29, s * 0.14, s * 0.50, s * 0.14)
        p.drawPath(path)

        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(fg)
        dot_r = s * 0.068
        for dx, dy in ((0.35, 0.36), (0.53, 0.31), (0.68, 0.42), (0.33, 0.58)):
            p.drawEllipse(QPointF(s * dx, s * dy), dot_r, dot_r)

    elif name == "pause":
        bar_w = s * 0.16
        bar_h = s * 0.58
        top_y = (s - bar_h) * 0.5
        radius = bar_w * 0.4
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(fg)
        p.drawRoundedRect(QRectF(s * 0.27, top_y, bar_w, bar_h), radius, radius)
        p.drawRoundedRect(QRectF(s * 0.57, top_y, bar_w, bar_h), radius, radius)

    elif name == "play":
        tri = QPolygonF(
            [
                QPointF(s * 0.30, s * 0.21),
                QPointF(s * 0.78, s * 0.50),
                QPointF(s * 0.30, s * 0.79),
            ]
        )
        p.setBrush(fg)
        p.drawPolygon(tri)

    elif name == "settings":
        cx, cy = s * 0.5, s * 0.5
        r_outer = s * 0.37
        r_inner = s * 0.26
        teeth = 8
        gear = QPainterPath()
        for i in range(teeth * 2):
            angle_deg = i * (360.0 / (teeth * 2)) - 90.0
            rad = math.radians(angle_deg)
            rad_prev = math.radians(angle_deg - 7.5)
            rad_next = math.radians(angle_deg + 7.5)
            r = r_outer if (i % 2 == 0) else r_inner
            pt1 = QPointF(cx + r * math.cos(rad_prev), cy + r * math.sin(rad_prev))
            pt2 = QPointF(cx + r * math.cos(rad_next), cy + r * math.sin(rad_next))
            if i == 0:
                gear.moveTo(pt1)
            else:
                gear.lineTo(pt1)
            gear.lineTo(pt2)
        gear.closeSubpath()
        p.setPen(_make_pen(fg, max(1.1, s * 0.08)))
        p.drawPath(gear)
        p.drawEllipse(QPointF(cx, cy), s * 0.125, s * 0.125)

    elif name == "minimize":
        p.setPen(_make_pen(fg, max(1.5, s * 0.105)))
        p.drawLine(QPointF(s * 0.22, s * 0.52), QPointF(s * 0.78, s * 0.52))

    elif name == "close":
        p.setPen(_make_pen(fg, max(1.5, s * 0.105)))
        m = s * 0.25
        p.drawLine(QPointF(m, m), QPointF(s - m, s - m))
        p.drawLine(QPointF(s - m, m), QPointF(m, s - m))

    elif name == "note":
        # Document with folded bottom-right corner and two text lines
        l, t, r_x, b = s * 0.18, s * 0.14, s * 0.82, s * 0.86
        fold = s * 0.20
        doc = QPainterPath()
        doc.moveTo(l, t)
        doc.lineTo(r_x, t)
        doc.lineTo(r_x, b - fold)
        doc.lineTo(r_x - fold, b)
        doc.lineTo(l, b)
        doc.closeSubpath()
        p.drawPath(doc)
        # Fold crease
        p.drawLine(QPointF(r_x - fold, b), QPointF(r_x - fold, b - fold))
        p.drawLine(QPointF(r_x - fold, b - fold), QPointF(r_x, b - fold))
        # Text lines
        p.drawLine(QPointF(s * 0.31, s * 0.36), QPointF(s * 0.69, s * 0.36))
        p.drawLine(QPointF(s * 0.31, s * 0.54), QPointF(s * 0.60, s * 0.54))

    elif name == "todo":
        # Rounded checkbox with crisp checkmark inside
        m = s * 0.16
        p.drawRoundedRect(QRectF(m, m, s - m * 2, s - m * 2), s * 0.14, s * 0.14)
        check = QPainterPath()
        check.moveTo(s * 0.30, s * 0.51)
        check.lineTo(s * 0.44, s * 0.66)
        check.lineTo(s * 0.72, s * 0.35)
        p.drawPath(check)

    elif name == "popout":
        # Open frame box + diagonal arrow pointing top-right (detach / pop out)
        box = QPainterPath()
        box.moveTo(s * 0.48, s * 0.22)
        box.lineTo(s * 0.22, s * 0.22)
        box.lineTo(s * 0.22, s * 0.80)
        box.lineTo(s * 0.78, s * 0.80)
        box.lineTo(s * 0.78, s * 0.54)
        p.drawPath(box)
        # Arrow shaft from center toward top-right corner
        p.drawLine(QPointF(s * 0.46, s * 0.54), QPointF(s * 0.82, s * 0.18))
        # Arrow head
        p.drawLine(QPointF(s * 0.58, s * 0.18), QPointF(s * 0.82, s * 0.18))
        p.drawLine(QPointF(s * 0.82, s * 0.18), QPointF(s * 0.82, s * 0.42))

    else:
        # Safe fallback dot if unknown name requested
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(fg)
        p.drawEllipse(QPointF(s * 0.5, s * 0.5), s * 0.22, s * 0.22)

    p.end()
    icon = QIcon(pixmap)
    _UI_ICON_CACHE[key] = icon
    return icon

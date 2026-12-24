"""QSS theme loading and management for the 4 built-in themes."""

from __future__ import annotations

import tempfile
from pathlib import Path
from typing import Dict, List, Tuple

from PySide6.QtCore import QPointF, Qt
from PySide6.QtGui import QColor, QGuiApplication, QImage, QPainter, QPixmap, QPolygonF
from PySide6.QtWidgets import QApplication

STYLES_DIR = Path(__file__).resolve().parent / "styles"

THEMES: List[Tuple[str, str]] = [
    ("warm_yellow", "米黄便签"),
    ("light_gray", "浅灰简约"),
    ("dark", "暗黑护眼"),
    ("eye_green", "护眼青绿"),
]

THEME_MAP: Dict[str, str] = dict(THEMES)

_THEME_CONTROL_COLORS: Dict[str, Tuple[str, str, str, str, str]] = {
    # theme_key: (arrow_color, border_color, hover_bg, input_bg, input_fg)
    "warm_yellow": ("#475569", "#E5D5AE", "rgba(217, 119, 6, 0.14)", "#FFFFFF", "#2B2418"),
    "light_gray": ("#475569", "#CBD5E1", "rgba(37, 99, 235, 0.10)", "#FFFFFF", "#1E293B"),
    "dark": ("#CBD5E1", "#3A4252", "rgba(96, 165, 250, 0.18)", "#252A34", "#F1F5F9"),
    "eye_green": ("#475569", "#BEDBC3", "rgba(46, 125, 50, 0.12)", "#F9FDF9", "#1E3022"),
}


def _render_arrow_png(dest: Path, color_hex: str, direction: str) -> None:
    """Render a crisp 16x16 antialiased transparent arrow triangle PNG."""
    use_pixmap = QGuiApplication.instance() is not None
    surface = (
        QPixmap(16, 16)
        if use_pixmap
        else QImage(16, 16, QImage.Format.Format_ARGB32)
    )
    surface.fill(Qt.GlobalColor.transparent)

    p = QPainter(surface)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    p.setPen(Qt.PenStyle.NoPen)
    col = QColor(color_hex)
    if not col.isValid():
        col = QColor("#475569")
    p.setBrush(col)

    if direction == "up":
        tri = QPolygonF([QPointF(8.0, 4.0), QPointF(13.5, 11.5), QPointF(2.5, 11.5)])
    else:
        tri = QPolygonF([QPointF(2.5, 4.5), QPointF(13.5, 4.5), QPointF(8.0, 12.0)])
    p.drawPolygon(tri)
    p.end()

    surface.save(str(dest), "PNG")


def _ensure_arrow_pngs(color_hex: str) -> Dict[str, str]:
    """Generate and cache up/down arrow PNGs in temp dir (safe for read-only /opt installs)."""
    cache_dir = Path(tempfile.gettempdir()) / "xinchuang_note_arrows"
    cache_dir.mkdir(parents=True, exist_ok=True)
    tag = color_hex.strip().lstrip("#").lower() or "475569"

    up_path = cache_dir / f"up_{tag}.png"
    down_path = cache_dir / f"down_{tag}.png"

    if not up_path.is_file() or up_path.stat().st_size == 0:
        _render_arrow_png(up_path, color_hex, "up")
    if not down_path.is_file() or down_path.stat().st_size == 0:
        _render_arrow_png(down_path, color_hex, "down")

    return {
        "up": up_path.resolve().as_posix(),
        "down": down_path.resolve().as_posix(),
    }


def _build_spin_combo_qss(theme_key: str) -> str:
    arrow_color, border_color, hover_bg, input_bg, input_fg = _THEME_CONTROL_COLORS.get(
        theme_key, _THEME_CONTROL_COLORS["warm_yellow"]
    )
    arrows = _ensure_arrow_pngs(arrow_color)
    up_url = arrows["up"]
    down_url = arrows["down"]

    return f"""
/* Unified crisp arrow controls for SpinBox / DateTimeEdit / ComboBox */
QSpinBox, QDoubleSpinBox, QDateTimeEdit {{
    background-color: {input_bg};
    color: {input_fg};
    border: 1px solid {border_color};
    border-radius: 6px;
    padding: 4px 24px 4px 8px;
    min-height: 24px;
}}

QSpinBox::up-button, QDoubleSpinBox::up-button, QDateTimeEdit::up-button {{
    subcontrol-origin: border;
    subcontrol-position: top right;
    width: 20px;
    background: transparent;
    border-left: 1px solid {border_color};
    border-bottom: 1px solid {border_color};
    border-top-right-radius: 5px;
}}

QSpinBox::down-button, QDoubleSpinBox::down-button, QDateTimeEdit::down-button {{
    subcontrol-origin: border;
    subcontrol-position: bottom right;
    width: 20px;
    background: transparent;
    border-left: 1px solid {border_color};
    border-bottom-right-radius: 5px;
}}

QSpinBox::up-button:hover, QDoubleSpinBox::up-button:hover, QDateTimeEdit::up-button:hover,
QSpinBox::down-button:hover, QDoubleSpinBox::down-button:hover, QDateTimeEdit::down-button:hover {{
    background-color: {hover_bg};
}}

QSpinBox::up-arrow, QDoubleSpinBox::up-arrow, QDateTimeEdit::up-arrow {{
    image: url({up_url});
    width: 10px;
    height: 10px;
}}

QSpinBox::down-arrow, QDoubleSpinBox::down-arrow, QDateTimeEdit::down-arrow {{
    image: url({down_url});
    width: 10px;
    height: 10px;
}}

QComboBox {{
    padding: 4px 26px 4px 8px;
    min-height: 24px;
}}

QComboBox::drop-down, QDateTimeEdit::drop-down {{
    subcontrol-origin: border;
    subcontrol-position: top right;
    width: 22px;
    background: transparent;
    border-left: 1px solid {border_color};
    border-top-right-radius: 5px;
    border-bottom-right-radius: 5px;
}}

QComboBox::drop-down:hover, QDateTimeEdit::drop-down:hover {{
    background-color: {hover_bg};
}}

QComboBox::down-arrow {{
    image: url({down_url});
    width: 10px;
    height: 10px;
}}
"""


def load_theme_qss(theme_key: str) -> str:
    key = theme_key if theme_key in THEME_MAP else "warm_yellow"
    qss_path = STYLES_DIR / f"{key}.qss"
    if not qss_path.is_file():
        return ""
    base_qss = qss_path.read_text(encoding="utf-8")
    return base_qss + "\n" + _build_spin_combo_qss(key)


def apply_theme(app: QApplication, theme_key: str) -> str:
    key = theme_key if theme_key in THEME_MAP else "warm_yellow"
    app.setStyleSheet(load_theme_qss(key))
    return key

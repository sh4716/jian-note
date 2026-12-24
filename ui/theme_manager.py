"""QSS theme loading and management for the 4 built-in themes."""

from __future__ import annotations

from pathlib import Path
from typing import Dict, List, Tuple

from PySide6.QtWidgets import QApplication

STYLES_DIR = Path(__file__).resolve().parent / "styles"

THEMES: List[Tuple[str, str]] = [
    ("warm_yellow", "米黄便签"),
    ("light_gray", "浅灰简约"),
    ("dark", "暗黑护眼"),
    ("eye_green", "护眼青绿"),
]

THEME_MAP: Dict[str, str] = dict(THEMES)


def load_theme_qss(theme_key: str) -> str:
    key = theme_key if theme_key in THEME_MAP else "warm_yellow"
    qss_path = STYLES_DIR / f"{key}.qss"
    if not qss_path.is_file():
        return ""
    return qss_path.read_text(encoding="utf-8")


def apply_theme(app: QApplication, theme_key: str) -> str:
    key = theme_key if theme_key in THEME_MAP else "warm_yellow"
    app.setStyleSheet(load_theme_qss(key))
    return key

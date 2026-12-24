"""Application metadata, constants, default settings, and bootstrap path helpers."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path
from typing import Dict

APP_NAME = "xinchuang-note"
APP_DISPLAY_NAME = "信创便签"
APP_VERSION = "1.0.0"
APP_ORG = "XinchuangOffice"

DB_FILENAME = "xinchuang_note.db"
IMAGES_DIRNAME = "images"
BOOTSTRAP_FILENAME = "bootstrap.json"

DEFAULT_SETTINGS: Dict[str, str] = {
    "theme": "warm_yellow",
    "opacity": "96",
    "max_history_items": "500",
    "expire_days": "0",
    "hotkey": "Ctrl+Shift+V",
    "edge_dock_enabled": "1",
    "edge_hide_delay_ms": "500",
    "auto_paste": "0",
    "always_on_top": "0",
    "window_geometry": "",
    "seeded_defaults": "0",
}

NOTE_COLORS = [
    ("米黄", "#FFF9C4"),
    ("护眼绿", "#E8F5E9"),
    ("晴空蓝", "#E3F2FD"),
    ("淡樱粉", "#FCE4EC"),
    ("雅灰白", "#F3F4F6"),
    ("暮夜灰", "#2D3139"),
]


def get_app_root() -> Path:
    """Return the root directory containing main.py."""
    if getattr(sys, "frozen", False):
        return Path(sys.executable).resolve().parent
    return Path(__file__).resolve().parent.parent


def get_config_dir() -> Path:
    """Return OS-appropriate user config directory (used for bootstrap.json)."""
    if sys.platform == "win32":
        base = os.environ.get("APPDATA") or str(Path.home() / "AppData" / "Roaming")
        return Path(base) / APP_NAME
    xdg_config = os.environ.get("XDG_CONFIG_HOME")
    if xdg_config:
        return Path(xdg_config) / APP_NAME
    return Path.home() / ".config" / APP_NAME


def get_default_data_dir() -> Path:
    """Return OS-appropriate default data directory."""
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / APP_NAME / "data"
    xdg_data = os.environ.get("XDG_DATA_HOME")
    if xdg_data:
        return Path(xdg_data) / APP_NAME
    return Path.home() / ".local" / "share" / APP_NAME


def get_bootstrap_config_path() -> Path:
    return get_config_dir() / BOOTSTRAP_FILENAME


def resolve_data_dir(cli_override: str | None = None) -> Path:
    """Resolve active data directory: CLI override > bootstrap.json > default."""
    if cli_override:
        return Path(cli_override).expanduser().resolve()
    env_override = os.environ.get("XINCHUANG_NOTE_DATA_DIR")
    if env_override:
        return Path(env_override).expanduser().resolve()
    bootstrap = get_bootstrap_config_path()
    if bootstrap.exists():
        try:
            payload = json.loads(bootstrap.read_text(encoding="utf-8"))
            configured = payload.get("data_dir")
            if configured:
                return Path(configured).expanduser().resolve()
        except (OSError, ValueError):
            pass
    return get_default_data_dir().resolve()


def save_configured_data_dir(data_dir: Path) -> None:
    """Persist custom data directory location in bootstrap.json."""
    bootstrap = get_bootstrap_config_path()
    bootstrap.parent.mkdir(parents=True, exist_ok=True)
    payload = {"data_dir": str(data_dir.resolve())}
    bootstrap.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")

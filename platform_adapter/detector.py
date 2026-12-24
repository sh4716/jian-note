"""Runtime OS & display-protocol detector (Windows / Linux X11 / Linux Wayland)."""

from __future__ import annotations

import os
import sys
from typing import Mapping, Optional

from PySide6.QtWidgets import QApplication

from platform_adapter.base import PlatformAdapter
from platform_adapter.linux_wayland_impl import create_linux_wayland_adapter
from platform_adapter.linux_x11_impl import create_linux_x11_adapter
from platform_adapter.windows_impl import create_windows_adapter


def detect_platform_key(
    env: Optional[Mapping[str, str]] = None,
    sys_platform: Optional[str] = None,
) -> str:
    """
    Detect active desktop session platform:
      - 'windows'
      - 'linux-wayland'
      - 'linux-x11'
    Supports `XINCHUANG_FORCE_PLATFORM` env override for QA testing.
    """
    e = env if env is not None else os.environ
    plat = sys_platform if sys_platform is not None else sys.platform

    forced = str(e.get("XINCHUANG_FORCE_PLATFORM", "")).strip().lower()
    if forced in ("windows", "win", "win32"):
        return "windows"
    if forced in ("wayland", "linux-wayland"):
        return "linux-wayland"
    if forced in ("x11", "linux-x11"):
        return "linux-x11"

    if plat == "win32":
        return "windows"

    session_type = str(e.get("XDG_SESSION_TYPE", "")).strip().lower()
    wayland_display = str(e.get("WAYLAND_DISPLAY", "")).strip()

    if session_type == "wayland":
        return "linux-wayland"
    if session_type == "x11":
        return "linux-x11"
    if wayland_display:
        return "linux-wayland"
    return "linux-x11"


def create_platform_adapter(
    app: QApplication,
    env: Optional[Mapping[str, str]] = None,
    sys_platform: Optional[str] = None,
) -> PlatformAdapter:
    """Instantiate the appropriate platform adapter for the current desktop session."""
    key = detect_platform_key(env=env, sys_platform=sys_platform)
    if key == "windows":
        return create_windows_adapter(app)
    if key == "linux-wayland":
        return create_linux_wayland_adapter(app)
    return create_linux_x11_adapter(app)

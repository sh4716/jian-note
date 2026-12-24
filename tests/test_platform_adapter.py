"""Tests for platform detection and Windows / Linux X11 / Linux Wayland adapter contracts."""

from __future__ import annotations

import pytest
from PySide6.QtWidgets import QApplication

from platform_adapter.base import build_toggle_command, parse_hotkey_string
from platform_adapter.detector import create_platform_adapter, detect_platform_key


@pytest.fixture(scope="module")
def qapp():
    app = QApplication.instance() or QApplication([])
    return app


def test_detect_platform_key_matrix() -> None:
    assert detect_platform_key(env={}, sys_platform="win32") == "windows"
    assert detect_platform_key(env={"XDG_SESSION_TYPE": "wayland"}, sys_platform="linux") == "linux-wayland"
    assert detect_platform_key(env={"WAYLAND_DISPLAY": "wayland-0"}, sys_platform="linux") == "linux-wayland"
    assert detect_platform_key(env={"XDG_SESSION_TYPE": "x11", "WAYLAND_DISPLAY": "wayland-0"}, sys_platform="linux") == "linux-x11"
    assert detect_platform_key(env={"DISPLAY": ":0"}, sys_platform="linux") == "linux-x11"
    assert detect_platform_key(env={"XINCHUANG_FORCE_PLATFORM": "wayland"}, sys_platform="win32") == "linux-wayland"


def test_parse_hotkey_and_toggle_cmd() -> None:
    mods, key = parse_hotkey_string("Ctrl + Shift + v")
    assert mods == {"ctrl", "shift"}
    assert key == "V"
    cmd = build_toggle_command()
    assert "--toggle" in cmd


def test_wayland_adapter_graceful_degradation_contract(qapp) -> None:
    adapter = create_platform_adapter(qapp, env={"XDG_SESSION_TYPE": "wayland"}, sys_platform="linux")
    try:
        assert adapter.capabilities.platform_name == "linux-wayland"
        assert adapter.capabilities.session_type == "wayland"
        assert adapter.capabilities.supports_edge_docking is False
        assert adapter.capabilities.supports_auto_paste is False
        assert adapter.capabilities.supports_global_hotkey is False
        assert adapter.window_helper.can_edge_dock() is False
        assert adapter.window_helper.can_auto_paste() is False
        assert adapter.window_helper.simulate_paste() is False
        assert adapter.hotkey_manager.supports_native_hotkey() is False
        assert "--toggle" in adapter.hotkey_manager.get_toggle_command()
        assert "grabWindow(0)" in adapter.screen_capture.get_capture_method_note()
    finally:
        adapter.cleanup()


def test_x11_and_windows_adapter_capabilities(qapp) -> None:
    x11 = create_platform_adapter(qapp, env={"XDG_SESSION_TYPE": "x11"}, sys_platform="linux")
    win = create_platform_adapter(qapp, env={}, sys_platform="win32")
    try:
        assert x11.capabilities.platform_name == "linux-x11"
        assert x11.window_helper.can_edge_dock() is True
        assert x11.window_helper.can_auto_paste() is True

        assert win.capabilities.platform_name == "windows"
        assert win.window_helper.can_edge_dock() is True
        assert win.window_helper.can_auto_paste() is True
        assert win.hotkey_manager.supports_native_hotkey() is True
    finally:
        x11.cleanup()
        win.cleanup()

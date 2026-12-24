"""System tray icon and context menu (compatible with Windows, UKUI, DDE, StatusNotifierItem)."""

from __future__ import annotations

from typing import Optional

from PySide6.QtCore import QObject, Signal
from PySide6.QtGui import QAction
from PySide6.QtWidgets import QApplication, QMenu, QSystemTrayIcon

from core.app_info import APP_DISPLAY_NAME
from ui.icons import create_app_icon


class TrayManager(QObject):
    """Manages QSystemTrayIcon and user quick actions."""

    toggle_window_requested = Signal()
    toggle_pause_requested = Signal(bool)
    sync_clipboard_requested = Signal()
    open_settings_requested = Signal()
    quit_requested = Signal()

    def __init__(self, app: QApplication, parent: Optional[QObject] = None) -> None:
        super().__init__(parent)
        self._paused = False
        self.tray = QSystemTrayIcon(create_app_icon(paused=False), app)
        self.tray.setToolTip(f"{APP_DISPLAY_NAME} — 剪贴板监听中")

        self.menu = QMenu()
        self.act_toggle = QAction("显示 / 隐藏主窗口", self.menu)
        self.act_toggle.triggered.connect(self.toggle_window_requested.emit)
        self.menu.addAction(self.act_toggle)

        self.act_pause = QAction("暂停剪贴板监听", self.menu)
        self.act_pause.setCheckable(True)
        self.act_pause.toggled.connect(self._on_pause_toggled)
        self.menu.addAction(self.act_pause)

        self.act_sync = QAction("立即同步当前剪贴板", self.menu)
        self.act_sync.triggered.connect(self.sync_clipboard_requested.emit)
        self.menu.addAction(self.act_sync)

        self.menu.addSeparator()

        self.act_settings = QAction("偏好设置...", self.menu)
        self.act_settings.triggered.connect(self.open_settings_requested.emit)
        self.menu.addAction(self.act_settings)

        self.menu.addSeparator()

        self.act_quit = QAction("退出", self.menu)
        self.act_quit.triggered.connect(self.quit_requested.emit)
        self.menu.addAction(self.act_quit)

        self.tray.setContextMenu(self.menu)
        self.tray.activated.connect(self._on_activated)

    def show(self) -> None:
        if QSystemTrayIcon.isSystemTrayAvailable():
            self.tray.show()

    def hide(self) -> None:
        self.tray.hide()

    def set_paused_state(self, paused: bool) -> None:
        self._paused = paused
        self.act_pause.blockSignals(True)
        self.act_pause.setChecked(paused)
        self.act_pause.setText("恢复剪贴板监听" if paused else "暂停剪贴板监听")
        self.act_pause.blockSignals(False)
        self.tray.setIcon(create_app_icon(paused=paused))
        status_txt = "已暂停监听" if paused else "剪贴板监听中"
        self.tray.setToolTip(f"{APP_DISPLAY_NAME} — {status_txt}")

    def _on_pause_toggled(self, checked: bool) -> None:
        self.toggle_pause_requested.emit(checked)

    def _on_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason in (
            QSystemTrayIcon.ActivationReason.Trigger,
            QSystemTrayIcon.ActivationReason.DoubleClick,
        ):
            self.toggle_window_requested.emit()

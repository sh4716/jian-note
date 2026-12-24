"""Main frameless sticky-note window with 4 tabs, 8-way resize, and edge auto-hide docking."""

from __future__ import annotations

import json
from typing import Dict, Optional

from PySide6.QtCore import QEasingCurve, QEvent, QPoint, QPropertyAnimation, QRect, QSize, Qt, QTimer
from PySide6.QtGui import QCursor, QGuiApplication, QMouseEvent
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QFrame,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QStackedWidget,
    QVBoxLayout,
    QWidget,
)

from core.app_info import APP_DISPLAY_NAME
from core.clipboard_manager import ClipboardManager
from core.database import Database, now_ms
from platform_adapter.base import PlatformAdapter
from ui.icons import create_app_icon, create_ui_icon
from ui.reminder_dialogs import ReminderAlertDialog, summarize_note_for_alert
from ui.tabs.clipboard_tab import ClipboardTab
from ui.tabs.notes_tab import NotesTab
from ui.tabs.settings_dialog import SettingsDialog
from ui.tabs.snippets_tab import SnippetsTab
from ui.tabs.toolbox_tab import ToolboxTab
from ui.theme_manager import apply_theme
from ui.toast import ToastOverlay

RESIZE_MARGIN = 6
SNAP_THRESHOLD = 18
EDGE_STRIP_PX = 6


class MainWindow(QWidget):
    """Frameless desktop sticky-note main window."""

    def __init__(
        self,
        app: QApplication,
        db: Database,
        clipboard_manager: ClipboardManager,
        adapter: PlatformAdapter,
    ) -> None:
        super().__init__()
        self.app = app
        self.db = db
        self.clipboard_manager = clipboard_manager
        self.adapter = adapter
        self._force_quit = False
        self.tray_icon = None
        self._current_theme = db.get_setting("theme", "warm_yellow")
        self._notified_reminders: Dict[int, int] = {}
        self._active_alert_dialogs: Dict[int, ReminderAlertDialog] = {}

        # Drag / resize state
        self._drag_offset: Optional[QPoint] = None
        self._resize_edges: str = ""
        self._resize_start_geom: Optional[QRect] = None
        self._resize_start_pos: Optional[QPoint] = None

        # Edge docking state (Windows / X11 only)
        self._edge_dock_enabled = (
            adapter.window_helper.can_edge_dock()
            and db.get_bool_setting("edge_dock_enabled", True)
        )
        self._edge_hide_delay_ms = db.get_int_setting("edge_hide_delay_ms", 500)
        self._docked_edge: Optional[str] = None  # 'left' | 'right' | 'top' | None
        self._is_edge_hidden = False
        self._visible_dock_pos: Optional[QPoint] = None
        self._user_opacity = max(50, min(100, db.get_int_setting("opacity", 96))) / 100.0
        self._auto_paste = (
            adapter.window_helper.can_auto_paste()
            and db.get_bool_setting("auto_paste", False)
        )

        self._edge_hide_timer = QTimer(self)
        self._edge_hide_timer.setSingleShot(True)
        self._edge_hide_timer.timeout.connect(self._perform_edge_hide)

        self._geom_save_timer = QTimer(self)
        self._geom_save_timer.setSingleShot(True)
        self._geom_save_timer.setInterval(400)
        self._geom_save_timer.timeout.connect(self._save_window_geometry)

        self._slide_anim = QPropertyAnimation(self, b"pos", self)
        self._slide_anim.setDuration(180)
        self._slide_anim.setEasingCurve(QEasingCurve.Type.OutCubic)

        self.setObjectName("MainWindow")
        self.setWindowTitle(APP_DISPLAY_NAME)
        self.setWindowIcon(create_app_icon(paused=False))
        self.setMouseTracking(True)
        self.setMinimumSize(330, 440)
        self.resize(396, 590)

        flags = Qt.WindowType.FramelessWindowHint | Qt.WindowType.Window
        if db.get_bool_setting("always_on_top", False):
            flags |= Qt.WindowType.WindowStaysOnTopHint
        self.setWindowFlags(flags)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAutoFillBackground(False)

        self._build_ui()
        self.toast = ToastOverlay(self)
        self.setWindowOpacity(self._user_opacity)
        self._restore_window_geometry()
        self._connect_signals()

        # Periodic offline reminder checker (5s interval + startup catch-up after 1.5s)
        self._reminder_timer = QTimer(self)
        self._reminder_timer.setInterval(5000)
        self._reminder_timer.timeout.connect(self.check_due_reminders)
        self._reminder_timer.start()
        QTimer.singleShot(1500, self, self.check_due_reminders)

    def _build_ui(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)

        self.root_container = QFrame(self)
        self.root_container.setObjectName("RootContainer")
        self.root_container.setProperty("edgeHidden", False)
        self.root_container.setMouseTracking(True)
        outer.addWidget(self.root_container)

        root_layout = QVBoxLayout(self.root_container)
        root_layout.setContentsMargins(1, 1, 1, 1)
        root_layout.setSpacing(0)

        # ---- Custom Title Bar ----
        self.title_bar = QFrame(self.root_container)
        self.title_bar.setObjectName("TitleBar")
        self.title_bar.setFixedHeight(38)
        self.title_bar.setMouseTracking(True)
        self.root_container.installEventFilter(self)
        self.title_bar.installEventFilter(self)

        tb = QHBoxLayout(self.title_bar)
        tb.setContentsMargins(10, 0, 6, 0)
        tb.setSpacing(6)

        icon_lbl = QLabel(self.title_bar)
        icon_lbl.setPixmap(create_app_icon(paused=False, size=20).pixmap(18, 18))
        tb.addWidget(icon_lbl)

        title_lbl = QLabel(APP_DISPLAY_NAME, self.title_bar)
        title_lbl.setObjectName("AppTitleLabel")
        tb.addWidget(title_lbl)

        self.status_badge = QLabel("监听中", self.title_bar)
        self.status_badge.setObjectName("StatusBadge")
        self.status_badge.setFixedHeight(20)
        self.status_badge.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.status_badge.setToolTip(self.adapter.capabilities.clipboard_mode_note)
        tb.addWidget(self.status_badge)

        tb.addStretch(1)

        self.btn_pause = QPushButton("", self.title_bar)
        self.btn_pause.setCheckable(True)
        self.btn_pause.setProperty("titleBtn", True)
        self.btn_pause.setIconSize(QSize(15, 15))
        self.btn_pause.setToolTip("暂停 / 恢复剪贴板监听（隐私保护）")
        self.btn_pause.toggled.connect(self.set_clipboard_paused)
        tb.addWidget(self.btn_pause)

        self.btn_pin = QPushButton("", self.title_bar)
        self.btn_pin.setCheckable(True)
        self.btn_pin.setChecked(self.db.get_bool_setting("always_on_top", False))
        self.btn_pin.setProperty("titleBtn", True)
        self.btn_pin.setIconSize(QSize(15, 15))
        self.btn_pin.setToolTip("窗口置顶开关")
        self.btn_pin.toggled.connect(self._on_pin_toggled)
        tb.addWidget(self.btn_pin)

        self.btn_settings = QPushButton("", self.title_bar)
        self.btn_settings.setProperty("titleBtn", True)
        self.btn_settings.setIconSize(QSize(15, 15))
        self.btn_settings.setToolTip("偏好设置与备份恢复")
        self.btn_settings.clicked.connect(self.open_settings_dialog)
        tb.addWidget(self.btn_settings)

        self.btn_min = QPushButton("", self.title_bar)
        self.btn_min.setProperty("titleBtn", True)
        self.btn_min.setIconSize(QSize(15, 15))
        self.btn_min.setToolTip("最小化到系统托盘")
        self.btn_min.clicked.connect(self.hide_to_tray)
        tb.addWidget(self.btn_min)

        self.btn_close = QPushButton("", self.title_bar)
        self.btn_close.setObjectName("CloseBtn")
        self.btn_close.setProperty("titleBtn", True)
        self.btn_close.setIconSize(QSize(15, 15))
        self.btn_close.setToolTip("隐藏到系统托盘（后台继续运行）")
        self.btn_close.clicked.connect(self.hide_to_tray)
        tb.addWidget(self.btn_close)

        root_layout.addWidget(self.title_bar)

        # ---- Top Minimal 4-Tab Bar ----
        self.tab_nav = QFrame(self.root_container)
        self.tab_nav.setObjectName("TabNavBar")
        nav_layout = QHBoxLayout(self.tab_nav)
        nav_layout.setContentsMargins(4, 0, 4, 0)
        nav_layout.setSpacing(2)

        self._tab_group = QButtonGroup(self)
        self._tab_group.setExclusive(True)
        tab_specs = [
            (0, "剪贴板"),
            (1, "便签/待办"),
            (2, "常用短语"),
            (3, "工具箱"),
        ]
        for idx, label in tab_specs:
            btn = QPushButton(label, self.tab_nav)
            btn.setCheckable(True)
            btn.setProperty("tabBtn", True)
            if idx == 0:
                btn.setChecked(True)
            btn.clicked.connect(lambda checked=False, i=idx: self.switch_tab(i))
            self._tab_group.addButton(btn, idx)
            nav_layout.addWidget(btn, 1)

        root_layout.addWidget(self.tab_nav)

        # ---- Tab Pages ----
        self.stack = QStackedWidget(self.root_container)
        self.clipboard_tab = ClipboardTab(self.clipboard_manager, self.adapter, self.stack)
        self.notes_tab = NotesTab(self.db, self.stack)
        self.snippets_tab = SnippetsTab(self.db, self.clipboard_manager, self.stack)
        self.toolbox_tab = ToolboxTab(self.clipboard_manager, self.stack)

        self.stack.addWidget(self.clipboard_tab)
        self.stack.addWidget(self.notes_tab)
        self.stack.addWidget(self.snippets_tab)
        self.stack.addWidget(self.toolbox_tab)
        root_layout.addWidget(self.stack, 1)

    def _connect_signals(self) -> None:
        self.clipboard_manager.add_change_listener(self.clipboard_tab.refresh)

        self.clipboard_tab.toast_requested.connect(self.show_toast)
        self.clipboard_tab.open_in_toolbox_requested.connect(self._open_text_in_toolbox)
        self.clipboard_tab.convert_to_note_requested.connect(self._convert_clip_to_note)
        self.clipboard_tab.copy_completed_for_paste.connect(self._handle_post_copy_action)
        self.clipboard_tab.manual_sync_requested.connect(self.sync_clipboard_now)

        self.notes_tab.toast_requested.connect(self.show_toast)
        self.snippets_tab.toast_requested.connect(self.show_toast)
        self.snippets_tab.copy_completed_for_paste.connect(self._handle_post_copy_action)
        self.toolbox_tab.toast_requested.connect(self.show_toast)

        self.adapter.clipboard_watcher.status_changed.connect(self._on_watcher_status_changed)
        self._update_status_badge()
        self._refresh_theme_icons()

    def _icon_color(self) -> str:
        return "#CBD5E1" if self._current_theme == "dark" else "#334155"

    def _refresh_title_icons(self) -> None:
        color = self._icon_color()
        pause_name = "play" if self.clipboard_manager.is_paused else "pause"
        pause_color = "#FFFFFF" if self.btn_pause.isChecked() else color
        pin_name = "pin_filled" if self.btn_pin.isChecked() else "pin"
        pin_color = "#FFFFFF" if self.btn_pin.isChecked() else color

        self.btn_pause.setIcon(create_ui_icon(pause_name, pause_color, 16))
        self.btn_pin.setIcon(create_ui_icon(pin_name, pin_color, 16))
        self.btn_settings.setIcon(create_ui_icon("settings", color, 16))
        self.btn_min.setIcon(create_ui_icon("minimize", color, 16))
        self.btn_close.setIcon(create_ui_icon("close", color, 16))

    def _refresh_theme_icons(self) -> None:
        color = self._icon_color()
        self._refresh_title_icons()
        self.notes_tab.set_icon_color(color)
        self.clipboard_tab.set_icon_color(color)

    def _apply_theme_key(self, theme_key: str) -> None:
        self._current_theme = apply_theme(self.app, theme_key)
        self._refresh_theme_icons()

    def switch_tab(self, index: int) -> None:
        self.stack.setCurrentIndex(index)
        btn = self._tab_group.button(index)
        if btn is not None and not btn.isChecked():
            btn.setChecked(True)

    def show_toast(self, message: str) -> None:
        self.toast.show_message(message)

    # ------------------------------------------------------------------
    # Clipboard status & actions
    # ------------------------------------------------------------------
    def set_clipboard_paused(self, paused: bool) -> None:
        self.clipboard_manager.set_paused(paused)
        self.adapter.clipboard_watcher.set_paused(paused)
        self.btn_pause.blockSignals(True)
        self.btn_pause.setChecked(paused)
        self.btn_pause.blockSignals(False)
        self._refresh_title_icons()
        self._update_status_badge()
        self.setWindowIcon(create_app_icon(paused=paused))
        if hasattr(self, "on_pause_state_changed") and callable(self.on_pause_state_changed):
            self.on_pause_state_changed(paused)

    def _on_watcher_status_changed(self, is_bg_active: bool, message: str) -> None:
        self.clipboard_tab.set_wayland_status(is_bg_active, message)
        self._update_status_badge()

    def _update_status_badge(self) -> None:
        if self.clipboard_manager.is_paused:
            self.status_badge.setText("已暂停")
            self.status_badge.setProperty("state", "paused")
            self.status_badge.setToolTip("已暂停剪贴板监听（点击暂停按钮可恢复）")
        elif not self.adapter.capabilities.supports_background_clipboard:
            self.status_badge.setText("激活同步")
            self.status_badge.setProperty("state", "degraded")
            self.status_badge.setToolTip(self.adapter.capabilities.clipboard_mode_note)
        else:
            self.status_badge.setText("监听中")
            self.status_badge.setProperty("state", "active")
            self.status_badge.setToolTip(self.adapter.capabilities.clipboard_mode_note)
        self.status_badge.style().unpolish(self.status_badge)
        self.status_badge.style().polish(self.status_badge)

    def sync_clipboard_now(self) -> None:
        payload = self.adapter.clipboard_watcher.sync_now()
        if payload is not None:
            self.show_toast("已同步当前系统剪贴板")
        else:
            self.show_toast("当前剪贴板无新增内容")

    def _open_text_in_toolbox(self, text: str) -> None:
        self.toolbox_tab.load_text_for_wash(text)
        self.switch_tab(3)

    def _convert_clip_to_note(self, title: str, content: str) -> None:
        self.notes_tab.create_note_from_text(title, content)
        self.switch_tab(1)

    def _handle_post_copy_action(self) -> None:
        if self._auto_paste and self.adapter.window_helper.can_auto_paste():
            self.hide()
            QTimer.singleShot(50, self.adapter.window_helper.simulate_paste)

    # ------------------------------------------------------------------
    # Settings & Window presentation
    # ------------------------------------------------------------------
    def _on_pin_toggled(self, checked: bool) -> None:
        self.db.set_setting("always_on_top", checked)
        self.adapter.window_helper.set_always_on_top(self, checked)
        self._refresh_title_icons()
        self.show_toast("已开启窗口置顶" if checked else "已取消窗口置顶")

    def open_settings_dialog(self) -> None:
        self._edge_hide_timer.stop()
        if self._is_edge_hidden:
            self._perform_edge_show()

        dlg = SettingsDialog(self.db, self.adapter, self)
        dlg.theme_changed.connect(self._apply_theme_key)
        dlg.opacity_changed.connect(self._apply_opacity)
        dlg.hotkey_apply_requested.connect(lambda hk: self._apply_hotkey(hk, dlg))
        dlg.edge_dock_changed.connect(self._on_edge_dock_setting_changed)
        dlg.auto_paste_changed.connect(self._on_auto_paste_setting_changed)
        dlg.retention_changed.connect(self._on_retention_setting_changed)
        dlg.data_reloaded.connect(self.reload_all_data)
        dlg.exec()

    def _apply_opacity(self, percent: int) -> None:
        self._user_opacity = max(50, min(100, percent)) / 100.0
        if not self._is_edge_hidden:
            self.setWindowOpacity(self._user_opacity)

    def _apply_hotkey(self, hotkey: str, dlg: Optional[SettingsDialog] = None) -> None:
        ok, msg = self.adapter.hotkey_manager.register(hotkey)
        if dlg is not None:
            dlg.set_hotkey_feedback(ok, msg)
        self.show_toast(msg)

    def _on_edge_dock_setting_changed(self, enabled: bool, delay_ms: int) -> None:
        self._edge_dock_enabled = enabled and self.adapter.window_helper.can_edge_dock()
        self._edge_hide_delay_ms = delay_ms
        if not self._edge_dock_enabled:
            self._edge_hide_timer.stop()
            if self._is_edge_hidden:
                self._perform_edge_show()
            self._docked_edge = None

    def _on_auto_paste_setting_changed(self, enabled: bool) -> None:
        self._auto_paste = enabled and self.adapter.window_helper.can_auto_paste()

    def _on_retention_setting_changed(self) -> None:
        self.clipboard_manager.apply_retention_policy()
        self.clipboard_tab.refresh()

    def reload_all_data(self) -> None:
        self._apply_theme_key(self.db.get_setting("theme", "warm_yellow"))
        self._apply_opacity(self.db.get_int_setting("opacity", 96))
        self.clipboard_tab.refresh()
        self.notes_tab.refresh(select_first=True)
        self.snippets_tab.refresh()
        self.show_toast("已重新加载全部本地数据")

    # ------------------------------------------------------------------
    # Visibility / Tray / Single-Instance Toggle
    # ------------------------------------------------------------------
    def hide_to_tray(self) -> None:
        self._edge_hide_timer.stop()
        if self._is_edge_hidden:
            self._set_edge_hidden_style(False)
            self._is_edge_hidden = False
            if self._visible_dock_pos is not None:
                self.move(self._visible_dock_pos)
        self.hide()

    def show_and_activate(self) -> None:
        self.adapter.window_helper.remember_previous_foreground()
        if self._is_edge_hidden:
            self._perform_edge_show()
        self.adapter.window_helper.activate_window(self)

    def toggle_visibility(self) -> None:
        if not self.isVisible() or self.isMinimized():
            self.show_and_activate()
        elif self._is_edge_hidden:
            self._perform_edge_show()
            self.adapter.window_helper.activate_window(self)
        else:
            self.hide_to_tray()

    def set_tray_icon(self, tray_icon) -> None:
        self.tray_icon = tray_icon

    # ------------------------------------------------------------------
    # Offline scheduled reminder polling & alert dispatch
    # ------------------------------------------------------------------
    def check_due_reminders(self, now_ts_ms: Optional[int] = None) -> int:
        """Check SQLite for due note reminders, notify once per (note_id, remind_at)."""
        due_notes = self.db.list_due_reminders(now_ts_ms=now_ts_ms)
        triggered = 0
        for note in due_notes:
            if note.remind_at is None:
                continue
            if self._notified_reminders.get(note.id) == note.remind_at:
                continue

            self._notified_reminders[note.id] = note.remind_at
            triggered += 1

            title = note.title.strip() or "未命名便签"
            self.adapter.window_helper.send_notification(
                f"便签提醒：{title}",
                summarize_note_for_alert(note),
                tray_icon=self.tray_icon,
            )

            # Flash open desktop sticky note immediately if popped out
            self.notes_tab.flash_floating_note(note.id)

            # Show non-blocking top-most reminder dialog
            old_dlg = self._active_alert_dialogs.pop(note.id, None)
            if old_dlg is not None:
                try:
                    old_dlg.close()
                except Exception:
                    pass

            dlg = ReminderAlertDialog(
                note,
                parent=None,
                cascade_index=len(self._active_alert_dialogs),
            )
            dlg.acknowledge_requested.connect(self._on_reminder_acknowledge)
            dlg.snooze_requested.connect(self._on_reminder_snooze)
            dlg.open_note_requested.connect(self._on_reminder_open_note)
            dlg.destroyed.connect(
                lambda _obj=None, nid=note.id, ref=dlg: self._cleanup_alert_dialog(nid, ref)
            )
            self._active_alert_dialogs[note.id] = dlg
            dlg.show()
            dlg.raise_()

        return triggered

    def _cleanup_alert_dialog(self, note_id: int, ref: ReminderAlertDialog) -> None:
        if self._active_alert_dialogs.get(note_id) is ref:
            self._active_alert_dialogs.pop(note_id, None)

    def _on_reminder_acknowledge(self, note_id: int) -> None:
        self.db.update_note(note_id, clear_remind=True)
        self._notified_reminders.pop(note_id, None)
        self.notes_tab.stop_flash_floating_note(note_id)
        self.notes_tab.refresh_note_by_id(note_id)

    def _on_reminder_snooze(self, note_id: int, minutes: int) -> None:
        new_ts = now_ms() + minutes * 60 * 1000
        self.db.update_note(note_id, remind_at=new_ts)
        self._notified_reminders.pop(note_id, None)
        self.notes_tab.stop_flash_floating_note(note_id)
        self.notes_tab.refresh_note_by_id(note_id)
        self.show_toast(f"已顺延 {minutes} 分钟后提醒")

    def _on_reminder_open_note(self, note_id: int) -> None:
        self.notes_tab.stop_flash_floating_note(note_id)
        self.notes_tab.open_or_focus_floating_note(note_id)

    def restore_floating_notes(self) -> int:
        return self.notes_tab.restore_floating_session()

    def prepare_for_quit(self) -> None:
        self._force_quit = True
        self._edge_hide_timer.stop()
        self._reminder_timer.stop()
        for dlg in list(self._active_alert_dialogs.values()):
            try:
                dlg.close()
            except Exception:
                pass
        self._active_alert_dialogs.clear()
        self.notes_tab.flush_pending_save()
        self.notes_tab.close_all_floating(preserve_session=True)
        self._save_window_geometry()

    def closeEvent(self, event) -> None:  # noqa: N802
        if self._force_quit:
            event.accept()
            return
        event.ignore()
        self.hide_to_tray()

    def changeEvent(self, event: QEvent) -> None:  # noqa: N802
        if event.type() == QEvent.Type.ActivationChange and self.isActiveWindow():
            self.adapter.clipboard_watcher.on_window_activated()
        super().changeEvent(event)

    # ------------------------------------------------------------------
    # Geometry memory & Edge Auto-Hide Docking (Windows / X11)
    # ------------------------------------------------------------------
    def _current_screen_rect(self) -> QRect:
        screen = self.screen() or QGuiApplication.primaryScreen()
        if screen is not None:
            return screen.availableGeometry()
        return QRect(0, 0, 1280, 720)

    def _restore_window_geometry(self) -> None:
        if not self.adapter.window_helper.can_edge_dock():
            return
        raw = self.db.get_setting("window_geometry", "")
        if not raw:
            avail = self._current_screen_rect()
            self.move(avail.right() - self.width() - 24, avail.top() + 80)
            return
        try:
            g = json.loads(raw)
            x, y, w, h = int(g["x"]), int(g["y"]), int(g["w"]), int(g["h"])
            w = max(self.minimumWidth(), min(w, 1200))
            h = max(self.minimumHeight(), min(h, 1200))
            self.resize(w, h)
            # Clamp inside virtual desktop so window never becomes unreachable
            avail = self._current_screen_rect()
            x = max(avail.left(), min(x, avail.right() - 80))
            y = max(avail.top(), min(y, avail.bottom() - 80))
            self.move(x, y)
            self._detect_and_snap_edge()
        except Exception:
            pass

    def _save_window_geometry(self) -> None:
        if not self.adapter.window_helper.can_edge_dock():
            return
        pos = self._visible_dock_pos if self._is_edge_hidden and self._visible_dock_pos else self.pos()
        payload = json.dumps({"x": pos.x(), "y": pos.y(), "w": self.width(), "h": self.height()})
        self.db.set_setting("window_geometry", payload)

    def _detect_and_snap_edge(self) -> None:
        if not self._edge_dock_enabled:
            self._docked_edge = None
            return
        avail = self._current_screen_rect()
        x, y, w = self.x(), self.y(), self.width()

        if x <= avail.left() + SNAP_THRESHOLD:
            self.move(avail.left(), y)
            self._docked_edge = "left"
            self._visible_dock_pos = QPoint(avail.left(), y)
        elif x + w >= avail.right() - SNAP_THRESHOLD:
            snapped_x = avail.right() - w + 1
            self.move(snapped_x, y)
            self._docked_edge = "right"
            self._visible_dock_pos = QPoint(snapped_x, y)
        elif y <= avail.top() + SNAP_THRESHOLD:
            self.move(x, avail.top())
            self._docked_edge = "top"
            self._visible_dock_pos = QPoint(x, avail.top())
        else:
            self._docked_edge = None
            self._visible_dock_pos = None

    def _set_edge_hidden_style(self, hidden: bool) -> None:
        self.root_container.setProperty("edgeHidden", hidden)
        self.root_container.style().unpolish(self.root_container)
        self.root_container.style().polish(self.root_container)
        self.setWindowOpacity(0.74 if hidden else self._user_opacity)

    def _perform_edge_hide(self) -> None:
        if not self._edge_dock_enabled or not self._docked_edge or self._is_edge_hidden:
            return
        if not self.isVisible() or self._drag_offset is not None or self._resize_edges:
            return
        if QApplication.activeModalWidget() is not None or QApplication.activePopupWidget() is not None:
            return
        if self.frameGeometry().contains(QCursor.pos()):
            return

        avail = self._current_screen_rect()
        self._visible_dock_pos = self.pos()
        if self._docked_edge == "left":
            target = QPoint(avail.left() - self.width() + EDGE_STRIP_PX, self.y())
        elif self._docked_edge == "right":
            target = QPoint(avail.right() - EDGE_STRIP_PX + 1, self.y())
        else:
            target = QPoint(self.x(), avail.top() - self.height() + EDGE_STRIP_PX)

        self._is_edge_hidden = True
        self._set_edge_hidden_style(True)
        self._slide_anim.stop()
        self._slide_anim.setStartValue(self.pos())
        self._slide_anim.setEndValue(target)
        self._slide_anim.start()

    def _perform_edge_show(self) -> None:
        if not self._is_edge_hidden:
            return
        self._is_edge_hidden = False
        self._set_edge_hidden_style(False)
        target = self._visible_dock_pos or self.pos()
        self._slide_anim.stop()
        self._slide_anim.setStartValue(self.pos())
        self._slide_anim.setEndValue(target)
        self._slide_anim.start()

    def enterEvent(self, event) -> None:  # noqa: N802
        self._edge_hide_timer.stop()
        if self._is_edge_hidden:
            self._perform_edge_show()
        super().enterEvent(event)

    def leaveEvent(self, event) -> None:  # noqa: N802
        if (
            self._edge_dock_enabled
            and self._docked_edge
            and not self._is_edge_hidden
            and self._drag_offset is None
            and not self._resize_edges
        ):
            self._edge_hide_timer.start(self._edge_hide_delay_ms)
        super().leaveEvent(event)

    # ------------------------------------------------------------------
    # Frameless 8-way resize & Title-bar drag via event filter
    # ------------------------------------------------------------------
    def _hit_test_edges(self, local_pos: QPoint) -> str:
        x, y = local_pos.x(), local_pos.y()
        w, h = self.width(), self.height()
        edges = ""
        if y <= RESIZE_MARGIN:
            edges += "T"
        elif y >= h - RESIZE_MARGIN:
            edges += "B"
        if x <= RESIZE_MARGIN:
            edges += "L"
        elif x >= w - RESIZE_MARGIN:
            edges += "R"
        return edges

    @staticmethod
    def _cursor_for_edges(edges: str) -> Qt.CursorShape:
        if edges in ("TL", "BR"):
            return Qt.CursorShape.SizeFDiagCursor
        if edges in ("TR", "BL"):
            return Qt.CursorShape.SizeBDiagCursor
        if edges in ("L", "R"):
            return Qt.CursorShape.SizeHorCursor
        if edges in ("T", "B"):
            return Qt.CursorShape.SizeVerCursor
        return Qt.CursorShape.ArrowCursor

    def eventFilter(self, obj, event: QEvent) -> bool:  # noqa: N802
        root_c = getattr(self, "root_container", None)
        title_b = getattr(self, "title_bar", None)
        if obj is not None and (obj is root_c or obj is title_b):
            if event.type() == QEvent.Type.MouseButtonPress and isinstance(event, QMouseEvent):
                if event.button() == Qt.MouseButton.LeftButton:
                    win_pos = self.mapFromGlobal(event.globalPosition().toPoint())
                    edges = self._hit_test_edges(win_pos)
                    if edges:
                        self._resize_edges = edges
                        self._resize_start_geom = self.geometry()
                        self._resize_start_pos = event.globalPosition().toPoint()
                        return True
                    if obj is self.title_bar:
                        self._drag_offset = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
                        return True

            elif event.type() == QEvent.Type.MouseMove and isinstance(event, QMouseEvent):
                if self._resize_edges and self._resize_start_geom and self._resize_start_pos:
                    self._apply_resize(event.globalPosition().toPoint())
                    return True
                if self._drag_offset is not None and (event.buttons() & Qt.MouseButton.LeftButton):
                    self.move(event.globalPosition().toPoint() - self._drag_offset)
                    return True
                win_pos = self.mapFromGlobal(event.globalPosition().toPoint())
                edges = self._hit_test_edges(win_pos)
                self.setCursor(self._cursor_for_edges(edges))

            elif event.type() == QEvent.Type.MouseButtonRelease and isinstance(event, QMouseEvent):
                if self._resize_edges:
                    self._resize_edges = ""
                    self._resize_start_geom = None
                    self._resize_start_pos = None
                    self._geom_save_timer.start()
                    return True
                if self._drag_offset is not None:
                    self._drag_offset = None
                    self._detect_and_snap_edge()
                    self._geom_save_timer.start()
                    return True
        return super().eventFilter(obj, event)

    def _apply_resize(self, global_pos: QPoint) -> None:
        assert self._resize_start_geom is not None and self._resize_start_pos is not None
        diff = global_pos - self._resize_start_pos
        g = QRect(self._resize_start_geom)
        min_w, min_h = self.minimumWidth(), self.minimumHeight()

        if "R" in self._resize_edges:
            g.setRight(max(g.left() + min_w, g.right() + diff.x()))
        if "B" in self._resize_edges:
            g.setBottom(max(g.top() + min_h, g.bottom() + diff.y()))
        if "L" in self._resize_edges:
            new_left = min(g.right() - min_w, g.left() + diff.x())
            g.setLeft(new_left)
        if "T" in self._resize_edges:
            new_top = min(g.bottom() - min_h, g.top() + diff.y())
            g.setTop(new_top)

        self.setGeometry(g)

"""Settings dialog: themes, opacity, X11/Wayland diagnostics & degradation notices, storage, backup."""

from __future__ import annotations

from datetime import datetime
from pathlib import Path
from typing import Optional

from PySide6.QtCore import Qt, Signal
from PySide6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QDialog,
    QFileDialog,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMessageBox,
    QPushButton,
    QScrollArea,
    QSlider,
    QSpinBox,
    QVBoxLayout,
    QWidget,
)

from core.app_info import APP_DISPLAY_NAME, APP_NAME, APP_VERSION
from core.backup_manager import export_backup, import_backup
from core.database import Database
from platform_adapter.base import PlatformAdapter
from ui.theme_manager import THEMES


class SettingsDialog(QDialog):
    """Preferences, platform compatibility guide, storage relocation, and backup/restore."""

    theme_changed = Signal(str)
    opacity_changed = Signal(int)
    hotkey_apply_requested = Signal(str)
    edge_dock_changed = Signal(bool, int)
    auto_paste_changed = Signal(bool)
    retention_changed = Signal()
    data_reloaded = Signal()

    def __init__(
        self,
        db: Database,
        adapter: PlatformAdapter,
        parent: Optional[QWidget] = None,
    ) -> None:
        super().__init__(parent)
        self.db = db
        self.adapter = adapter
        self.setWindowTitle(f"{APP_DISPLAY_NAME} — 偏好设置 (v{APP_VERSION})")
        self.resize(480, 580)
        self._build_ui()
        self._load_values()

    def _build_ui(self) -> None:
        outer = QVBoxLayout(self)
        outer.setContentsMargins(12, 12, 12, 12)
        outer.setSpacing(10)

        scroll = QScrollArea(self)
        scroll.setWidgetResizable(True)
        host = QWidget(scroll)
        layout = QVBoxLayout(host)
        layout.setContentsMargins(2, 2, 6, 2)
        layout.setSpacing(12)

        # 1. 外观设置
        grp_appearance = QGroupBox("外观与便签风格", host)
        app_form = QFormLayout(grp_appearance)
        app_form.setSpacing(8)

        self.theme_combo = QComboBox(grp_appearance)
        for key, label in THEMES:
            self.theme_combo.addItem(label, key)
        self.theme_combo.currentIndexChanged.connect(self._on_theme_selected)
        app_form.addRow("主题配色：", self.theme_combo)

        opacity_row = QHBoxLayout()
        self.opacity_slider = QSlider(Qt.Orientation.Horizontal, grp_appearance)
        self.opacity_slider.setRange(50, 100)
        self.opacity_slider.valueChanged.connect(self._on_opacity_changed)
        self.opacity_val_label = QLabel("96%", grp_appearance)
        self.opacity_val_label.setFixedWidth(40)
        opacity_row.addWidget(self.opacity_slider, 1)
        opacity_row.addWidget(self.opacity_val_label)
        app_form.addRow("窗口透明度：", opacity_row)
        layout.addWidget(grp_appearance)

        # 2. 运行环境与 X11/Wayland 兼容策略
        caps = self.adapter.capabilities
        grp_platform = QGroupBox(f"运行环境与快捷键（{caps.display_label}）", host)
        plat_layout = QVBoxLayout(grp_platform)
        plat_layout.setSpacing(8)

        env_info = QLabel(
            f"显示协议：{caps.session_type.upper()}  |  剪贴板状态：{caps.clipboard_mode_note}",
            grp_platform,
        )
        env_info.setWordWrap(True)
        env_info.setProperty("muted", True)
        plat_layout.addWidget(env_info)

        # Hotkey configuration
        if self.adapter.hotkey_manager.supports_native_hotkey():
            hk_row = QHBoxLayout()
            hk_row.addWidget(QLabel("全局呼出热键：", grp_platform))
            self.hotkey_edit = QLineEdit(grp_platform)
            self.hotkey_edit.setPlaceholderText("例如：Ctrl+Shift+V")
            hk_row.addWidget(self.hotkey_edit, 1)
            btn_apply_hk = QPushButton("应用", grp_platform)
            btn_apply_hk.clicked.connect(self._on_apply_hotkey)
            hk_row.addWidget(btn_apply_hk)
            plat_layout.addLayout(hk_row)

            self.hotkey_status_label = QLabel(caps.hotkey_mode_note, grp_platform)
            self.hotkey_status_label.setWordWrap(True)
            self.hotkey_status_label.setProperty("muted", True)
            plat_layout.addWidget(self.hotkey_status_label)
        else:
            self.hotkey_edit = None
            self.hotkey_status_label = None
            wl_note = QLabel(
                "Wayland / 无原生热键模式：请复制下方命令，并在系统「设置 → 快捷键」中绑定呼出热键：",
                grp_platform,
            )
            wl_note.setWordWrap(True)
            plat_layout.addWidget(wl_note)

        # Always show --toggle command copy box (primary on Wayland, universal fallback on X11/Win)
        cmd_row = QHBoxLayout()
        self.toggle_cmd_edit = QLineEdit(self.adapter.hotkey_manager.get_toggle_command(), grp_platform)
        self.toggle_cmd_edit.setReadOnly(True)
        cmd_row.addWidget(self.toggle_cmd_edit, 1)
        btn_copy_cmd = QPushButton("一键复制命令", grp_platform)
        btn_copy_cmd.setProperty("primary", not self.adapter.hotkey_manager.supports_native_hotkey())
        btn_copy_cmd.clicked.connect(self._copy_toggle_command)
        cmd_row.addWidget(btn_copy_cmd)
        plat_layout.addLayout(cmd_row)

        # Edge docking toggle (disabled with explanation on Wayland)
        self.chk_edge_dock = QCheckBox("启用屏幕边缘贴边自动隐藏（拖至左/右/顶部边缘自动缩回）", grp_platform)
        self.chk_edge_dock.toggled.connect(self._on_edge_dock_changed)
        plat_layout.addWidget(self.chk_edge_dock)

        delay_row = QHBoxLayout()
        delay_row.addWidget(QLabel("鼠标移出延迟缩回(毫秒)：", grp_platform))
        self.spin_hide_delay = QSpinBox(grp_platform)
        self.spin_hide_delay.setRange(150, 3000)
        self.spin_hide_delay.setSingleStep(100)
        self.spin_hide_delay.valueChanged.connect(lambda _: self._on_edge_dock_changed())
        delay_row.addWidget(self.spin_hide_delay)
        delay_row.addStretch(1)
        plat_layout.addLayout(delay_row)

        if not caps.supports_edge_docking:
            self.chk_edge_dock.setChecked(False)
            self.chk_edge_dock.setEnabled(False)
            self.spin_hide_delay.setEnabled(False)
            edge_note = QLabel(f"说明：{caps.edge_docking_note}", grp_platform)
            edge_note.setWordWrap(True)
            edge_note.setProperty("muted", True)
            plat_layout.addWidget(edge_note)

        # Auto-paste toggle (hidden on Wayland per PRD 3.2 #5)
        self.chk_auto_paste = QCheckBox("点击剪贴板条目后自动粘贴 (向目标窗口发送 Ctrl+V)", grp_platform)
        self.chk_auto_paste.toggled.connect(self._on_auto_paste_changed)
        plat_layout.addWidget(self.chk_auto_paste)
        if not caps.supports_auto_paste:
            self.chk_auto_paste.setVisible(False)
            paste_note = QLabel(f"说明：{caps.auto_paste_note}", grp_platform)
            paste_note.setWordWrap(True)
            paste_note.setProperty("muted", True)
            plat_layout.addWidget(paste_note)

        layout.addWidget(grp_platform)

        # 3. 剪贴板容量与清理
        grp_clip = QGroupBox("剪贴板保留策略", host)
        clip_form = QFormLayout(grp_clip)
        clip_form.setSpacing(8)

        self.spin_max_items = QSpinBox(grp_clip)
        self.spin_max_items.setRange(50, 5000)
        self.spin_max_items.setSingleStep(50)
        self.spin_max_items.valueChanged.connect(self._on_retention_changed)
        clip_form.addRow("最大保留条数（不含收藏）：", self.spin_max_items)

        self.spin_expire_days = QSpinBox(grp_clip)
        self.spin_expire_days.setRange(0, 3650)
        self.spin_expire_days.setSpecialValueText("永不过期")
        self.spin_expire_days.setSuffix(" 天")
        self.spin_expire_days.valueChanged.connect(self._on_retention_changed)
        clip_form.addRow("自动过期清理天数：", self.spin_expire_days)
        layout.addWidget(grp_clip)

        # 4. 本地存储与离线备份
        grp_storage = QGroupBox("数据存储与离线备份（零联网）", host)
        st_layout = QVBoxLayout(grp_storage)
        st_layout.setSpacing(8)

        dir_row = QHBoxLayout()
        self.data_dir_edit = QLineEdit(str(self.db.data_dir), grp_storage)
        self.data_dir_edit.setReadOnly(True)
        dir_row.addWidget(self.data_dir_edit, 1)
        btn_change_dir = QPushButton("更改目录...", grp_storage)
        btn_change_dir.clicked.connect(self._on_change_data_dir)
        dir_row.addWidget(btn_change_dir)
        st_layout.addLayout(dir_row)

        bk_row = QHBoxLayout()
        btn_export = QPushButton("一键导出备份 (.zip)", grp_storage)
        btn_export.setProperty("primary", True)
        btn_export.clicked.connect(self._on_export_backup)
        bk_row.addWidget(btn_export)

        btn_import = QPushButton("一键导入恢复 (.zip)", grp_storage)
        btn_import.clicked.connect(self._on_import_backup)
        bk_row.addWidget(btn_import)
        st_layout.addLayout(bk_row)

        bk_hint = QLabel("备份包包含完整 SQLite 数据库（剪贴板/便签/短语/设置）与本地图片目录。", grp_storage)
        bk_hint.setWordWrap(True)
        bk_hint.setProperty("muted", True)
        st_layout.addWidget(bk_hint)
        layout.addWidget(grp_storage)

        layout.addStretch(1)
        scroll.setWidget(host)
        outer.addWidget(scroll, 1)

        footer = QHBoxLayout()
        footer.addStretch(1)
        btn_close = QPushButton("完成", self)
        btn_close.setProperty("primary", True)
        btn_close.clicked.connect(self.accept)
        footer.addWidget(btn_close)
        outer.addLayout(footer)

    def _load_values(self) -> None:
        theme = self.db.get_setting("theme", "warm_yellow")
        for idx in range(self.theme_combo.count()):
            if self.theme_combo.itemData(idx) == theme:
                self.theme_combo.blockSignals(True)
                self.theme_combo.setCurrentIndex(idx)
                self.theme_combo.blockSignals(False)
                break

        opacity = max(50, min(100, self.db.get_int_setting("opacity", 96)))
        self.opacity_slider.blockSignals(True)
        self.opacity_slider.setValue(opacity)
        self.opacity_slider.blockSignals(False)
        self.opacity_val_label.setText(f"{opacity}%")

        if self.hotkey_edit is not None:
            self.hotkey_edit.setText(self.db.get_setting("hotkey", "Ctrl+Shift+V"))

        if self.adapter.capabilities.supports_edge_docking:
            self.chk_edge_dock.blockSignals(True)
            self.chk_edge_dock.setChecked(self.db.get_bool_setting("edge_dock_enabled", True))
            self.chk_edge_dock.blockSignals(False)

        self.spin_hide_delay.blockSignals(True)
        self.spin_hide_delay.setValue(self.db.get_int_setting("edge_hide_delay_ms", 500))
        self.spin_hide_delay.blockSignals(False)

        if self.adapter.capabilities.supports_auto_paste:
            self.chk_auto_paste.blockSignals(True)
            self.chk_auto_paste.setChecked(self.db.get_bool_setting("auto_paste", False))
            self.chk_auto_paste.blockSignals(False)

        self.spin_max_items.blockSignals(True)
        self.spin_max_items.setValue(self.db.get_int_setting("max_history_items", 500))
        self.spin_max_items.blockSignals(False)

        self.spin_expire_days.blockSignals(True)
        self.spin_expire_days.setValue(self.db.get_int_setting("expire_days", 0))
        self.spin_expire_days.blockSignals(False)

    def _on_theme_selected(self, idx: int) -> None:
        key = str(self.theme_combo.itemData(idx))
        self.db.set_setting("theme", key)
        self.theme_changed.emit(key)

    def _on_opacity_changed(self, value: int) -> None:
        self.opacity_val_label.setText(f"{value}%")
        self.db.set_setting("opacity", value)
        self.opacity_changed.emit(value)

    def _on_apply_hotkey(self) -> None:
        if self.hotkey_edit is None:
            return
        hk = self.hotkey_edit.text().strip()
        if not hk:
            return
        self.db.set_setting("hotkey", hk)
        self.hotkey_apply_requested.emit(hk)

    def set_hotkey_feedback(self, ok: bool, msg: str) -> None:
        if self.hotkey_status_label is not None:
            prefix = "成功：" if ok else "提示："
            self.hotkey_status_label.setText(prefix + msg)

    def _copy_toggle_command(self) -> None:
        QApplication.clipboard().setText(self.toggle_cmd_edit.text())
        QMessageBox.information(
            self,
            "已复制命令",
            "已复制唤醒命令到剪贴板：\n"
            f"{self.toggle_cmd_edit.text()}\n\n"
            "可粘贴到系统「设置 → 快捷键」作为自定义呼出快捷键。",
        )

    def _on_edge_dock_changed(self) -> None:
        if not self.adapter.capabilities.supports_edge_docking:
            return
        enabled = self.chk_edge_dock.isChecked()
        delay = self.spin_hide_delay.value()
        self.db.set_setting("edge_dock_enabled", enabled)
        self.db.set_setting("edge_hide_delay_ms", delay)
        self.edge_dock_changed.emit(enabled, delay)

    def _on_auto_paste_changed(self, checked: bool) -> None:
        self.db.set_setting("auto_paste", checked)
        self.auto_paste_changed.emit(checked)

    def _on_retention_changed(self) -> None:
        self.db.set_setting("max_history_items", self.spin_max_items.value())
        self.db.set_setting("expire_days", self.spin_expire_days.value())
        self.retention_changed.emit()

    def _on_change_data_dir(self) -> None:
        chosen = QFileDialog.getExistingDirectory(
            self,
            "选择新的本地数据存储目录（可放至非系统盘）",
            str(self.db.data_dir),
        )
        if not chosen:
            return
        target = Path(chosen).resolve()
        if target == self.db.data_dir:
            return
        try:
            new_dir = self.db.relocate(target, persist_bootstrap=True)
            self.data_dir_edit.setText(str(new_dir))
            self.data_reloaded.emit()
            QMessageBox.information(
                self,
                "目录迁移完成",
                f"数据目录已切换并迁移至：\n{new_dir}",
            )
        except Exception as exc:
            QMessageBox.critical(self, "迁移失败", f"无法迁移数据目录：\n{exc}")

    def _on_export_backup(self) -> None:
        default_name = f"{APP_NAME}-backup-{datetime.now().strftime('%Y%m%d-%H%M%S')}.zip"
        target, _ = QFileDialog.getSaveFileName(
            self,
            "导出数据备份",
            str(Path.home() / default_name),
            "ZIP 备份文件 (*.zip)",
        )
        if not target:
            return
        try:
            summary = export_backup(self.db, target)
            QMessageBox.information(
                self,
                "导出备份成功",
                f"备份已保存至：\n{summary.zip_path}\n\n"
                f"包含：{summary.clipboard_count} 条剪贴板记录、"
                f"{summary.notes_count} 条便签/待办、"
                f"{summary.snippets_count} 条常用短语、"
                f"{summary.image_files} 张图片。",
            )
        except Exception as exc:
            QMessageBox.critical(self, "导出失败", f"备份导出失败：\n{exc}")

    def _on_import_backup(self) -> None:
        src, _ = QFileDialog.getOpenFileName(
            self,
            "选择要恢复的备份包",
            str(Path.home()),
            "ZIP 备份文件 (*.zip)",
        )
        if not src:
            return
        reply = QMessageBox.warning(
            self,
            "确认恢复备份",
            "导入备份将替换当前的剪贴板历史、便签、短语和本地图片（操作失败会自动回滚）。\n确定继续吗？",
            QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No,
            QMessageBox.StandardButton.No,
        )
        if reply != QMessageBox.StandardButton.Yes:
            return
        try:
            summary = import_backup(self.db, src)
            self._load_values()
            self.data_reloaded.emit()
            QMessageBox.information(
                self,
                "恢复成功",
                f"已成功恢复备份数据！\n\n"
                f"共恢复：{summary.clipboard_count} 条剪贴板记录、"
                f"{summary.notes_count} 条便签/待办、"
                f"{summary.snippets_count} 条常用短语、"
                f"{summary.image_files} 张图片。",
            )
        except Exception as exc:
            QMessageBox.critical(self, "恢复失败", f"备份恢复失败（原数据保持不变）：\n{exc}")

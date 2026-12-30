//! Secondary dialog windows:
//! - SettingsDialog (appearance, X11/Wayland diagnostics, hotkeys, edge-dock, retention, storage & backup)
//! - AboutDialog (offline info, copyable homepage/env, local WeChat QR)
//! - ReminderPickerDialog (5 quick presets + custom date/time + clear)
//! - ReminderAlertDialog (top-most alert with open/snooze/acknowledge)
//! - SnippetEditorDialog (group presets + title + content CRUD)
//! - ImagePreviewDialog (full-size offline scrollable viewer)
//! - ConfirmDialog (quit confirm with floating count, clear clipboard, delete note/snippet, restore backup)

use crate::core::app_info::{
    APP_AUTHOR, APP_DISPLAY_NAME, APP_HOMEPAGE, APP_LICENSE, APP_VERSION, APP_WECHAT_OA,
};
use crate::core::database::{NoteItem, REMIND_REPEATS, remind_repeat_label};
use crate::core::text_tools::summarize_note_for_alert;
use crate::platform::PlatformCapabilities;
use crate::ui::icons::{app_svg_icon, ui_svg_icon};
use crate::ui::messages::{
    ConfirmKind, Message, ReminderPickerState, SnippetEditorState, TextPreviewState,
};
use crate::ui::notes_tab::format_remind_full;
use crate::ui::theme::{
    AppThemeKey, ScrollableEditorColors, THEMES, ThemePalette, card_action_btn_style, card_style,
    checkbox_style, group_box_style, input_style, pill_btn_style, primary_btn_style,
    scrollable_text_editor, secondary_btn_style, slider_style,
};
use iced::border::Radius;
use iced::widget::{
    Column, Row, button, checkbox, column, container, image, row, scrollable, slider, space, text,
    text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Shadow, Theme, window};
use std::path::PathBuf;

// =========================================================================
// 1. Settings Dialog
// =========================================================================
#[allow(clippy::too_many_arguments)]
pub fn view_settings<'a>(
    p: ThemePalette,
    win_id: window::Id,
    caps: &'a PlatformCapabilities,
    supports_transparent: bool,
    current_theme: AppThemeKey,
    opacity_pct: u32,
    autostart_enabled: bool,
    reminder_sound: bool,
    hotkey_draft: &'a str,
    hotkey_feedback: &'a str,
    toggle_cmd: &'a str,
    edge_dock_enabled: bool,
    edge_hide_delay_ms: i64,
    auto_paste: bool,
    auto_hide_on_paste: bool,
    max_history_items: i64,
    expire_days: i64,
    data_dir_str: &'a str,
    storage_status: &'a str,
) -> Element<'a, Message> {
    let mut body = Column::new().spacing(12).padding(iced::Padding {
        top: 4.0,
        right: 8.0,
        bottom: 4.0,
        left: 4.0,
    });

    // Group 1: Appearance
    let mut theme_row = Row::new().spacing(6).align_y(Alignment::Center);
    for &(key, label) in THEMES {
        theme_row = theme_row.push(
            button(text(label).size(12))
                .padding([4, 9])
                .style(pill_btn_style(p, current_theme.as_key() == key))
                .on_press(Message::SettingsThemeSelected(key.to_string())),
        );
    }

    let opacity_row: Element<'a, Message> = if supports_transparent {
        row![
            text("窗口透明度：").size(12),
            slider(50.0..=100.0, opacity_pct as f32, Message::SettingsOpacityChanged)
                .step(1.0_f32)
                .style(slider_style(p))
                .width(Length::Fill),
            text(format!("{opacity_pct}%"))
                .size(12)
                .width(Length::Fixed(40.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        text("窗口透明度：当前显示后端使用不透明齐边软渲染（防黑角），已自动锁定 100%")
            .size(11.5)
            .color(p.muted)
            .into()
    };

    let grp_appearance = container(
        column![
            text("外观、启动与提醒").size(13),
            row![text("主题配色：").size(12), theme_row]
                .spacing(8)
                .align_y(Alignment::Center),
            opacity_row,
            checkbox(autostart_enabled)
                .label("开机自动启动（静默最小化到系统托盘，保障剪贴板与定时提醒持续在线）")
                .on_toggle(Message::SettingsAutostartToggled)
                .size(15)
                .text_size(12)
                .style(checkbox_style(p)),
            checkbox(reminder_sound)
                .label("便签提醒到期时播放系统提示音")
                .on_toggle(Message::SettingsReminderSoundToggled)
                .size(15)
                .text_size(12)
                .style(checkbox_style(p)),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fill)
    .style(group_box_style(p));
    body = body.push(grp_appearance);

    // Group 2: Platform & X11/Wayland Compatibility
    let mut plat_col = Column::new().spacing(8);
    plat_col = plat_col.push(text(format!("运行环境与快捷键（{}）", caps.display_label)).size(13));
    plat_col = plat_col.push(
        text(format!(
            "显示协议：{}  |  剪贴板状态：{}",
            caps.session_type.to_uppercase(),
            caps.clipboard_mode_note
        ))
        .size(11.5)
        .color(p.muted),
    );

    if caps.supports_global_hotkey {
        plat_col = plat_col.push(
            row![
                text("全局呼出热键：").size(12),
                text_input("例如：Ctrl+Shift+V", hotkey_draft)
                    .on_input(Message::SettingsHotkeyInputChanged)
                    .padding([4, 8])
                    .size(12.5)
                    .style(input_style(p))
                    .width(Length::Fill),
                button(text("应用").size(12))
                    .padding([4, 10])
                    .style(secondary_btn_style(p))
                    .on_press(Message::SettingsApplyHotkey),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        let fb = if hotkey_feedback.is_empty() {
            caps.hotkey_mode_note.as_str()
        } else {
            hotkey_feedback
        };
        plat_col = plat_col.push(text(fb).size(11).color(p.muted));
    } else {
        plat_col = plat_col.push(
            text("Wayland / 无原生热键模式：请复制下方命令，并在系统「设置 → 快捷键」中绑定呼出热键：")
                .size(12),
        );
    }

    plat_col = plat_col.push(
        row![
            text_input("", toggle_cmd)
                .padding([4, 8])
                .size(12)
                .style(input_style(p))
                .width(Length::Fill),
            button(text("一键复制命令").size(12))
                .padding([4, 10])
                .style(if caps.supports_global_hotkey {
                    // Use secondary when native hotkey exists
                    primary_btn_style(p)
                } else {
                    primary_btn_style(p)
                })
                .on_press(Message::SettingsCopyToggleCmd),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );

    if caps.supports_edge_docking {
        plat_col = plat_col.push(
            checkbox(edge_dock_enabled)
                .label("启用屏幕贴边自动缩进（主窗口与悬浮便签拖至左/右/顶部边缘缩回窄条，悬停滑出、失焦缩回）")
                .on_toggle(Message::SettingsEdgeDockToggled)
                .size(15)
                .text_size(12)
                .style(checkbox_style(p)),
        );
        plat_col = plat_col.push(
            row![
                text("失焦/移出延迟缩回：").size(12),
                button(text("-100").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsHideDelayStep(-100)),
                text(format!("{edge_hide_delay_ms} ms")).size(12),
                button(text("+100").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsHideDelayStep(100)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    } else {
        plat_col = plat_col.push(
            text(format!("贴边自动隐藏已禁用：{}", caps.edge_docking_note))
                .size(11.5)
                .color(p.muted),
        );
    }

    if caps.supports_auto_paste {
        plat_col = plat_col.push(
            checkbox(auto_paste)
                .label("点击剪贴板/短语条目后自动粘贴（交还焦点并向目标窗口发送 Ctrl+V）")
                .on_toggle(Message::SettingsAutoPasteToggled)
                .size(15)
                .text_size(12)
                .style(checkbox_style(p)),
        );
        if auto_paste {
            plat_col = plat_col.push(
                container(
                    column![
                        checkbox(auto_hide_on_paste)
                            .label("自动粘贴后将主窗口隐藏到系统托盘（关闭时保持主窗口不动，方便连续粘贴）")
                            .on_toggle(Message::SettingsAutoHideOnPasteToggled)
                            .size(14)
                            .text_size(11.5)
                            .style(checkbox_style(p)),
                        text("智能策略：主窗口开启「置顶」时不隐藏；处于「贴边停靠」时粘贴后自动缩回窄条。")
                            .size(11)
                            .color(p.muted),
                    ]
                    .spacing(4),
                )
                .padding(iced::Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 20.0,
                }),
            );
        }
    } else {
        plat_col = plat_col.push(
            text(format!("自动粘贴说明：{}", caps.auto_paste_note))
                .size(11.5)
                .color(p.muted),
        );
    }

    body = body.push(
        container(plat_col)
            .padding(12)
            .width(Length::Fill)
            .style(group_box_style(p)),
    );

    // Group 3: Retention policy
    let expire_label = if expire_days <= 0 {
        "永不过期".to_string()
    } else {
        format!("{expire_days} 天")
    };
    let grp_retention = container(
        column![
            text("剪贴板保留策略").size(13),
            row![
                text("最大保留条数（不含收藏）：").size(12),
                space::horizontal(),
                button(text("-50").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsMaxItemsStep(-50)),
                text(format!("{max_history_items} 条")).size(12),
                button(text("+50").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsMaxItemsStep(50)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                text("自动过期清理天数：").size(12),
                space::horizontal(),
                button(text("-7天").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsExpireDaysStep(-7)),
                text(expire_label).size(12),
                button(text("+7天").size(11))
                    .padding([3, 7])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::SettingsExpireDaysStep(7)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fill)
    .style(group_box_style(p));
    body = body.push(grp_retention);

    // Group 4: Storage & Offline Backup
    let mut storage_col = Column::new().spacing(8);
    storage_col = storage_col.push(text("数据存储与离线备份（零联网）").size(13));
    storage_col = storage_col.push(
        row![
            text_input("", data_dir_str)
                .padding([4, 8])
                .size(12)
                .style(input_style(p))
                .width(Length::Fill),
            button(text("更改目录...").size(12))
                .padding([4, 10])
                .style(secondary_btn_style(p))
                .on_press(Message::SettingsChangeDataDir),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    storage_col = storage_col.push(
        row![
            button(text("一键导出备份 (.zip)").size(12))
                .padding([6, 12])
                .width(Length::Fill)
                .style(primary_btn_style(p))
                .on_press(Message::SettingsExportBackup),
            button(text("一键导入恢复 (.zip)").size(12))
                .padding([6, 12])
                .width(Length::Fill)
                .style(secondary_btn_style(p))
                .on_press(Message::SettingsImportBackup),
        ]
        .spacing(8),
    );
    storage_col = storage_col.push(
        row![
            text("备份包包含完整 SQLite 数据库与本地图片；诊断日志已脱敏，不记录剪贴板正文。")
                .size(11)
                .color(p.muted)
                .width(Length::Fill),
            button(text("打开日志目录").size(11))
                .padding([3, 9])
                .style(card_action_btn_style(p, false))
                .on_press(Message::SettingsOpenLogDir),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    if !storage_status.is_empty() {
        storage_col = storage_col.push(text(storage_status).size(11.5).color(p.accent));
    }
    body = body.push(
        container(storage_col)
            .padding(12)
            .width(Length::Fill)
            .style(group_box_style(p)),
    );

    let footer = row![
        button(text("关于本软件").size(12))
            .padding([5, 12])
            .style(secondary_btn_style(p))
            .on_press(Message::OpenAbout),
        space::horizontal(),
        button(text("完成").size(12))
            .padding([5, 16])
            .style(primary_btn_style(p))
            .on_press(Message::CloseWindow(win_id)),
    ]
    .align_y(Alignment::Center);

    container(
        column![scrollable(body).height(Length::Fill), footer]
            .spacing(10)
            .padding(12)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_: &Theme| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.bg)),
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    })
    .into()
}

// =========================================================================
// 2. About Dialog (pure offline + local WeChat QR)
// =========================================================================
#[allow(clippy::too_many_arguments)]
pub fn view_about<'a>(
    p: ThemePalette,
    win_id: window::Id,
    env_info: &'a str,
    url_copied: bool,
    env_copied: bool,
    qr_handle: Option<&'a image::Handle>,
) -> Element<'a, Message> {
    let top_row = row![
        app_svg_icon(false, 52.0),
        column![
            text(format!("{APP_DISPLAY_NAME}  v{APP_VERSION}")).size(16),
            text("纯离线 · 零联网 · 桌面剪贴板与悬浮便签效率工具")
                .size(12)
                .color(p.muted),
        ]
        .spacing(4),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let info_card = container(
        column![
            row![text("作者：").size(12).width(Length::Fixed(80.0)), text(APP_AUTHOR).size(12)],
            row![
                text("微信公众号：").size(12).width(Length::Fixed(80.0)),
                text(APP_WECHAT_OA).size(12),
            ],
            row![
                text("开源协议：").size(12).width(Length::Fixed(80.0)),
                text(format!("{APP_LICENSE} License")).size(12),
            ],
            row![
                text("项目主页：").size(12).width(Length::Fixed(80.0)),
                text_input("", APP_HOMEPAGE)
                    .padding([3, 6])
                    .size(11.5)
                    .style(input_style(p))
                    .width(Length::Fill),
                button(text(if url_copied { "已复制" } else { "复制地址" }).size(11))
                    .padding([4, 8])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::AboutCopyUrl),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                text("运行环境：").size(12).width(Length::Fixed(80.0)),
                text(env_info).size(11.5).width(Length::Fill),
                button(text(if env_copied { "已复制" } else { "复制环境信息" }).size(11))
                    .padding([4, 8])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::AboutCopyEnv),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fill)
    .style(card_style(p, false));

    let qr_card: Element<'a, Message> = if let Some(handle) = qr_handle {
        container(
            column![
                container(
                    image::Image::new(handle.clone())
                        .width(Length::Fixed(148.0))
                        .height(Length::Fixed(148.0)),
                )
                .padding(6)
                .style(|_: &Theme| container::Style {
                    background: Some(Background::Color(Color::WHITE)),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(8.0),
                    },
                    ..Default::default()
                }),
                text(format!("微信扫码关注「{APP_WECHAT_OA}」，获取更新与更多离线工具"))
                    .size(11.5)
                    .color(p.muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center)
            .width(Length::Fill),
        )
        .padding(12)
        .width(Length::Fill)
        .style(card_style(p, false))
        .into()
    } else {
        container(
            text(format!("微信搜索关注公众号：{APP_WECHAT_OA}")).size(12.5),
        )
        .padding(16)
        .center_x(Length::Fill)
        .width(Length::Fill)
        .style(card_style(p, false))
        .into()
    };

    let footer = row![
        text("基于 Rust & Iced (纯CPU软渲染) 构建 · 数据仅存本地")
            .size(11)
            .color(p.muted),
        space::horizontal(),
        button(text("关闭").size(12))
            .padding([5, 16])
            .style(primary_btn_style(p))
            .on_press(Message::CloseWindow(win_id)),
    ]
    .align_y(Alignment::Center);

    container(
        column![top_row, info_card, qr_card, space::vertical(), footer]
            .spacing(12)
            .padding(16)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_: &Theme| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.bg)),
        ..Default::default()
    })
    .into()
}

// =========================================================================
// 3. Reminder Picker Dialog
// =========================================================================
pub fn view_reminder_picker<'a>(
    p: ThemePalette,
    win_id: window::Id,
    state: &'a ReminderPickerState,
) -> Element<'a, Message> {
    let title = if state.note_title.trim().is_empty() {
        "未命名便签"
    } else {
        state.note_title.trim()
    };
    let status = match state.current_remind_at {
        Some(ts) => format!("当前提醒：{}", format_remind_full(ts)),
        None => "当前未设置提醒".to_string(),
    };

    let mut col = Column::new().spacing(10).padding(14);
    col = col.push(
        row![
            ui_svg_icon("alarm_active", "#D97706", 16.0),
            text(format!("为「{title}」设置提醒")).size(13.5),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    col = col.push(text(status).size(11.5).color(p.muted));
    col = col.push(text("快捷选择：").size(11.5).color(p.muted));

    col = col.push(
        row![
            button(text("10分钟后").size(11.5))
                .padding([4, 8])
                .width(Length::Fill)
                .style(card_action_btn_style(p, false))
                .on_press(Message::ReminderPresetMinutes(10)),
            button(text("30分钟后").size(11.5))
                .padding([4, 8])
                .width(Length::Fill)
                .style(card_action_btn_style(p, false))
                .on_press(Message::ReminderPresetMinutes(30)),
            button(text("1小时后").size(11.5))
                .padding([4, 8])
                .width(Length::Fill)
                .style(card_action_btn_style(p, false))
                .on_press(Message::ReminderPresetMinutes(60)),
        ]
        .spacing(6),
    );
    col = col.push(
        row![
            button(text("今天 17:30").size(11.5))
                .padding([4, 8])
                .width(Length::Fill)
                .style(card_action_btn_style(p, false))
                .on_press(Message::ReminderPresetToday1730),
            button(text("明天 09:00").size(11.5))
                .padding([4, 8])
                .width(Length::Fill)
                .style(card_action_btn_style(p, false))
                .on_press(Message::ReminderPresetTomorrow0900),
            space::horizontal(),
        ]
        .spacing(6),
    );

    col = col.push(
        row![
            text("日期：").size(12),
            text_input("YYYY-MM-DD", &state.date_str)
                .on_input(Message::ReminderDateChanged)
                .padding([4, 8])
                .size(12.5)
                .style(input_style(p))
                .width(Length::FillPortion(3)),
            text("时间：").size(12),
            text_input("HH:MM", &state.time_str)
                .on_input(Message::ReminderTimeChanged)
                .padding([4, 8])
                .size(12.5)
                .style(input_style(p))
                .width(Length::FillPortion(2)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );

    let mut repeat_row = Row::new().spacing(5).align_y(Alignment::Center);
    repeat_row = repeat_row.push(text("重复频率：").size(12));
    for &(rkey, rlabel) in REMIND_REPEATS {
        repeat_row = repeat_row.push(
            button(text(rlabel).size(11.5))
                .padding([3, 8])
                .style(pill_btn_style(p, state.repeat_rule == rkey))
                .on_press(Message::ReminderRepeatSelected(rkey.to_string())),
        );
    }
    col = col.push(repeat_row);

    if let Some(ref err) = state.error_msg {
        col = col.push(text(err).size(11.5).color(p.danger));
    }

    col = col.push(space::vertical());

    let mut clear_btn = button(text("清除提醒").size(12))
        .padding([5, 10])
        .style(card_action_btn_style(p, true));
    if state.current_remind_at.is_some() {
        clear_btn = clear_btn.on_press(Message::ReminderConfirmClear);
    }

    col = col.push(
        row![
            clear_btn,
            space::horizontal(),
            button(text("取消").size(12))
                .padding([5, 12])
                .style(secondary_btn_style(p))
                .on_press(Message::CloseWindow(win_id)),
            button(text("确定").size(12))
                .padding([5, 14])
                .style(primary_btn_style(p))
                .on_press(Message::ReminderConfirmSet),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );

    container(col.width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            text_color: Some(p.fg),
            background: Some(Background::Color(p.bg)),
            ..Default::default()
        })
        .into()
}

// =========================================================================
// 4. Reminder Alert Dialog (non-blocking top-most)
// =========================================================================
pub fn view_reminder_alert<'a>(
    p: ThemePalette,
    win_id: window::Id,
    note: &'a NoteItem,
) -> Element<'a, Message> {
    let title = if note.title.trim().is_empty() {
        "未命名便签"
    } else {
        note.title.trim()
    };
    let due_str = note
        .remind_at
        .map(format_remind_full)
        .unwrap_or_else(|| "刚刚".to_string());
    let is_repeating = !note.remind_repeat.is_empty() && note.remind_repeat != "none";
    let due_line = if is_repeating {
        format!(
            "到期时间：{due_str}  ·  周期：{}",
            remind_repeat_label(&note.remind_repeat)
        )
    } else {
        format!("到期时间：{due_str}")
    };
    let summary = summarize_note_for_alert(note);

    let mut action_row = Row::new().spacing(6).align_y(Alignment::Center);
    action_row = action_row.push(
        button(text("拆出/查看便签").size(11.5))
            .padding([5, 9])
            .style(secondary_btn_style(p))
            .on_press(Message::ReminderAlertOpenNote(note.id, win_id)),
    );
    action_row = action_row.push(
        button(text("稍后 10 分钟").size(11.5))
            .padding([5, 9])
            .style(secondary_btn_style(p))
            .on_press(Message::ReminderAlertSnooze(note.id, 10, win_id)),
    );
    if is_repeating {
        action_row = action_row.push(
            button(text("停止重复").size(11.5))
                .padding([5, 8])
                .style(card_action_btn_style(p, true))
                .on_press(Message::ReminderAlertStopRepeat(note.id, win_id)),
        );
    }
    action_row = action_row.push(space::horizontal());
    action_row = action_row.push(
        button(text(if is_repeating { "确认(下次继续)" } else { "知道了" }).size(11.5))
            .padding([5, 11])
            .style(primary_btn_style(p))
            .on_press(Message::ReminderAlertAcknowledge(note.id, win_id)),
    );

    let content = column![
        row![
            ui_svg_icon("alarm_active", "#D97706", 18.0),
            text(title).size(14),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        text(due_line).size(11.5).color(p.muted),
        container(scrollable(text(summary).size(12.5)).height(Length::Fill))
            .padding([8, 10])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(card_style(p, false)),
        action_row,
    ]
    .spacing(8)
    .padding(14)
    .width(Length::Fill)
    .height(Length::Fill);

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            text_color: Some(p.fg),
            background: Some(Background::Color(p.bg)),
            ..Default::default()
        })
        .into()
}

// =========================================================================
// 5. Snippet Editor Dialog
// =========================================================================
pub fn view_snippet_editor<'a>(
    p: ThemePalette,
    win_id: window::Id,
    state: &'a SnippetEditorState,
    existing_groups: &'a [String],
) -> Element<'a, Message> {
    let mut presets: Vec<String> = vec![
        "默认分组".into(),
        "单位信息".into(),
        "审批意见".into(),
        "公文落款".into(),
    ];
    for g in existing_groups {
        if !presets.contains(g) {
            presets.push(g.clone());
        }
    }

    let mut chip_row = Row::new().spacing(4);
    for g in presets {
        let sel = state.group_name == g;
        chip_row = chip_row.push(
            button(text(g.clone()).size(11))
                .padding([2, 7])
                .style(pill_btn_style(p, sel))
                .on_press(Message::SnippetEditorGroupChanged(g)),
        );
    }

    let mut col = Column::new().spacing(8).padding(14);
    col = col.push(
        text(if state.snippet_id.is_some() {
            "编辑常用短语"
        } else {
            "新增常用短语"
        })
        .size(14),
    );
    col = col.push(
        row![
            text("分组标签：").size(12).width(Length::Fixed(72.0)),
            text_input("分组名称", &state.group_name)
                .on_input(Message::SnippetEditorGroupChanged)
                .padding([4, 8])
                .size(12.5)
                .style(input_style(p))
                .width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    col = col.push(
        scrollable(chip_row).direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(3).scroller_width(3),
        )),
    );
    col = col.push(
        row![
            text("短语标题：").size(12).width(Length::Fixed(72.0)),
            text_input("例如：单位统一社会信用代码", &state.title)
                .on_input(Message::SnippetEditorTitleChanged)
                .padding([4, 8])
                .size(12.5)
                .style(input_style(p))
                .width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    col = col.push(text("短语内容：").size(12));
    let snippet_ed_id = iced::widget::Id::new("snippet_content_editor");
    col = col.push(scrollable_text_editor(
        &state.content,
        "输入点击后自动复制的固定文本内容...",
        12.5,
        Length::Fill,
        ScrollableEditorColors::from_palette(p),
        Some(snippet_ed_id.clone()),
        Some(iced::widget::Id::new("snippet_content_scroll")),
        Message::SnippetEditorContentAction,
        Some(Message::FocusTextEditor(snippet_ed_id)),
        None,
    ));

    if let Some(ref err) = state.error_msg {
        col = col.push(text(err).size(11.5).color(p.danger));
    }

    col = col.push(
        row![
            space::horizontal(),
            button(text("取消").size(12))
                .padding([5, 12])
                .style(secondary_btn_style(p))
                .on_press(Message::CloseWindow(win_id)),
            button(text("保存").size(12))
                .padding([5, 14])
                .style(primary_btn_style(p))
                .on_press(Message::SnippetEditorSave),
        ]
        .spacing(8),
    );

    container(col.width(Length::Fill).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            text_color: Some(p.fg),
            background: Some(Background::Color(p.bg)),
            ..Default::default()
        })
        .into()
}

// =========================================================================
// 6. Image Preview Dialog
// =========================================================================
pub fn view_image_preview<'a>(
    p: ThemePalette,
    win_id: window::Id,
    path: &'a PathBuf,
) -> Element<'a, Message> {
    let body: Element<'a, Message> = if path.is_file() {
        scrollable(
            container(image::Image::new(image::Handle::from_path(path)))
                .center_x(Length::Fill)
                .padding(8),
        )
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
    } else {
        container(text("无法加载图片文件").size(13).color(p.muted))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    container(
        column![
            body,
            row![
                text(path.to_string_lossy().into_owned()).size(11).color(p.muted),
                space::horizontal(),
                button(text("关闭").size(12))
                    .padding([5, 14])
                    .style(primary_btn_style(p))
                    .on_press(Message::CloseWindow(win_id)),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .padding(10)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_: &Theme| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.bg)),
        ..Default::default()
    })
    .into()
}

// =========================================================================
// 7. Generic Confirm Dialog (Quit / Clear / Delete / Restore Backup)
// =========================================================================
pub fn view_confirm<'a>(
    p: ThemePalette,
    win_id: window::Id,
    kind: &'a ConfirmKind,
    floating_count: usize,
) -> Element<'a, Message> {
    let (title, body_msg, ok_label, is_danger) = match kind {
        ConfirmKind::QuitApp => {
            let msg = if floating_count > 0 {
                format!(
                    "当前桌面有 {floating_count} 张便签。\n程序关闭后，桌面便签将会消失（下次启动会自动恢复到原位置），是否退出程序？"
                )
            } else {
                "程序关闭后，桌面便签将会消失（下次启动会自动恢复到原位置），是否退出程序？"
                    .to_string()
            };
            ("确认退出", msg, "退出程序", true)
        }
        ConfirmKind::ClearUnpinnedClipboard => (
            "清空确认",
            "确定要清空所有未收藏的剪贴板记录吗？（已收藏置顶的内容将被保留）".to_string(),
            "确认清空",
            true,
        ),
        ConfirmKind::DeleteNote(_) => (
            "删除便签",
            "确定要永久删除当前便签吗？".to_string(),
            "确认删除",
            true,
        ),
        ConfirmKind::DeleteSnippet(_, name) => (
            "删除短语",
            format!("确定要删除常用短语「{name}」吗？"),
            "确认删除",
            true,
        ),
        ConfirmKind::ImportBackup(path) => (
            "确认恢复备份",
            format!(
                "导入备份将替换当前的剪贴板历史、便签、短语和本地图片（操作失败会自动回滚）。\n备份文件：{}\n确定继续吗？",
                path.display()
            ),
            "确认恢复",
            true,
        ),
    };

    let ok_btn = if is_danger {
        button(text(ok_label).size(12))
            .padding([5, 14])
            .style(card_action_btn_style(p, true))
            .on_press(Message::ConfirmAccepted(kind.clone(), win_id))
    } else {
        button(text(ok_label).size(12))
            .padding([5, 14])
            .style(primary_btn_style(p))
            .on_press(Message::ConfirmAccepted(kind.clone(), win_id))
    };

    container(
        column![
            text(title).size(14),
            text(body_msg).size(12.5),
            space::vertical(),
            row![
                space::horizontal(),
                button(text("取消").size(12))
                    .padding([5, 14])
                    .style(secondary_btn_style(p))
                    .on_press(Message::CloseWindow(win_id)),
                ok_btn,
            ]
            .spacing(8),
        ]
        .spacing(10)
        .padding(16)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_: &Theme| container::Style {
        text_color: Some(p.fg),
        background: Some(Background::Color(p.bg)),
        ..Default::default()
    })
    .into()
}

// =========================================================================
// 8. Long-Text Clipboard Full Preview & Edit-Before-Copy Dialog
// =========================================================================
pub fn view_text_preview<'a>(
    p: ThemePalette,
    win_id: window::Id,
    state: &'a TextPreviewState,
) -> Element<'a, Message> {
    let char_cnt = state.content.text().chars().count();
    let preview_ed_id = iced::widget::Id::new("text_preview_editor");
    let content = column![
        row![
            text(&state.title).size(13.5),
            space::horizontal(),
            text(format!("共 {char_cnt} 字 · 可直接编辑后复制"))
                .size(11.5)
                .color(p.muted),
        ]
        .align_y(Alignment::Center),
        scrollable_text_editor(
            &state.content,
            "",
            13.0,
            Length::Fill,
            ScrollableEditorColors::from_palette(p),
            Some(preview_ed_id.clone()),
            Some(iced::widget::Id::new("text_preview_scroll")),
            Message::TextPreviewAction,
            Some(Message::FocusTextEditor(preview_ed_id)),
            None,
        ),
        row![
            button(text("公文洗稿并复制").size(12))
                .padding([5, 10])
                .style(secondary_btn_style(p))
                .on_press(Message::TextPreviewWashAndCopy(win_id)),
            button(text("转为便签").size(12))
                .padding([5, 10])
                .style(secondary_btn_style(p))
                .on_press(Message::TextPreviewToNote(win_id)),
            space::horizontal(),
            button(text("关闭").size(12))
                .padding([5, 12])
                .style(secondary_btn_style(p))
                .on_press(Message::CloseWindow(win_id)),
            button(text("复制全文").size(12))
                .padding([5, 14])
                .style(primary_btn_style(p))
                .on_press(Message::TextPreviewCopy(win_id)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(8)
    .padding(14)
    .width(Length::Fill)
    .height(Length::Fill);

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            text_color: Some(p.fg),
            background: Some(Background::Color(p.bg)),
            ..Default::default()
        })
        .into()
}

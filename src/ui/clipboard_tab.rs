//! Tab 0: Clipboard history (search, type filter pills, Wayland warning banner, cards, PDF wash).

use crate::core::database::ClipboardItem;
use crate::ui::icons::ui_svg_icon;
use crate::ui::messages::{ClipboardFilter, Message};
use crate::ui::theme::{
    ThemePalette, badge_style, card_action_btn_style, card_style, input_style, pill_btn_style,
    warning_banner_style,
};
use chrono::{DateTime, Local};
use iced::widget::{
    Column, Row, button, column, container, image, mouse_area, row, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Element, Length};
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn format_relative_time(ts_ms: i64) -> String {
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let item_s = ts_ms / 1000;
    let delta = (now_s - item_s).max(0);
    if delta < 60 {
        return "刚刚".to_string();
    }
    if delta < 3600 {
        return format!("{}分钟前", delta / 60);
    }
    if delta < 86400 {
        return format!("{}小时前", delta / 3600);
    }
    if let Some(dt) = DateTime::from_timestamp_millis(ts_ms) {
        let local = dt.with_timezone(&Local);
        if delta < 86400 * 365 {
            return local.format("%m-%d %H:%M").to_string();
        }
        return local.format("%Y-%m-%d").to_string();
    }
    String::new()
}

fn preview_text(item: &ClipboardItem) -> String {
    if item.content_type == "file" {
        if let Ok(paths) = serde_json::from_str::<Vec<String>>(&item.text_content)
            && !paths.is_empty()
        {
            let names: Vec<String> = paths
                .iter()
                .take(4)
                .map(|p| {
                    Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(p)
                        .to_string()
                })
                .collect();
            let mut joined = names.join("\n");
            if paths.len() > 4 {
                joined.push_str(&format!("\n...等共 {} 个文件", paths.len()));
            }
            return joined;
        }
        return item.text_content.chars().take(200).collect();
    }

    let lines: Vec<&str> = item.text_content.lines().collect();
    let mut preview_lines = Vec::new();
    for ln in lines.iter().take(4) {
        let trimmed = ln.trim();
        if trimmed.chars().count() > 95 {
            let cut: String = trimmed.chars().take(95).collect();
            preview_lines.push(format!("{cut}…"));
        } else {
            preview_lines.push(trimmed.to_string());
        }
    }
    let mut out = preview_lines.join("\n");
    if lines.len() > 4 {
        out.push_str("\n…");
    }
    if out.is_empty() {
        item.text_content.chars().take(140).collect()
    } else {
        out
    }
}

fn meta_badge(item: &ClipboardItem) -> String {
    match item.content_type.as_str() {
        "text" => format!("{} 字", item.text_content.chars().count()),
        "file" => {
            if let Ok(paths) = serde_json::from_str::<Vec<String>>(&item.text_content) {
                format!("{} 个路径", paths.len())
            } else {
                "文件".to_string()
            }
        }
        _ => {
            if item.text_content.is_empty() {
                "图片".to_string()
            } else {
                item.text_content.clone()
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    p: ThemePalette,
    items: &'a [ClipboardItem],
    total_count: usize,
    visible_limit: usize,
    selected_idx: Option<usize>,
    search: &'a str,
    filter: ClipboardFilter,
    is_bg_active: bool,
    status_note: &'a str,
    thumb_cache: &'a HashMap<i64, image::Handle>,
) -> Element<'a, Message> {
    let mut col = Column::new().spacing(7).padding([8, 10]);

    // Wayland / degraded warning banner
    if !is_bg_active {
        let banner = container(
            row![
                text(format!("提示：{status_note}"))
                    .size(11)
                    .width(Length::Fill),
                button(text("立即同步").size(11))
                    .padding([3, 8])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::ClipboardSyncNow),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .style(warning_banner_style(p));
        col = col.push(banner);
    }

    // Search row
    let mut search_row = Row::new().spacing(5).align_y(Alignment::Center);
    search_row = search_row.push(
        text_input("搜索剪贴板历史关键词 (Ctrl+F)...", search)
            .id(iced::widget::Id::new("clip_search"))
            .on_input(Message::ClipboardSearchChanged)
            .padding([5, 8])
            .size(13)
            .style(input_style(p))
            .width(Length::Fill),
    );
    if !search.is_empty() {
        search_row = search_row.push(
            button(ui_svg_icon("close", p.icon_hex, 12.0))
                .padding([5, 7])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardSearchClear),
        );
    }
    col = col.push(search_row);

    // Filter pills
    let filters = [
        (ClipboardFilter::All, "全部"),
        (ClipboardFilter::Text, "文本"),
        (ClipboardFilter::Image, "图片"),
        (ClipboardFilter::File, "文件"),
        (ClipboardFilter::Pinned, "收藏"),
    ];
    let mut filter_row = Row::new().spacing(5).align_y(Alignment::Center);
    for (fk, label) in filters {
        filter_row = filter_row.push(
            button(text(label).size(12))
                .padding([3, 10])
                .style(pill_btn_style(p, filter == fk))
                .on_press(Message::ClipboardFilterChanged(fk)),
        );
    }
    col = col.push(filter_row);

    // Cards list
    let list_body: Element<'a, Message> = if items.is_empty() {
        container(
            text("暂无匹配的剪贴板记录\n复制文本、截图或文件将自动记录在此处")
                .size(12)
                .color(p.muted),
        )
        .center_x(Length::Fill)
        .padding([48, 12])
        .into()
    } else {
        let mut cards = Column::new().spacing(7).padding(iced::Padding {
            top: 0.0,
            right: 4.0,
            bottom: 0.0,
            left: 0.0,
        });
        let shown_slice = &items[..items.len().min(visible_limit)];
        for (idx, item) in shown_slice.iter().enumerate() {
            let is_selected = selected_idx == Some(idx);
            cards = cards.push(view_card(p, item, thumb_cache.get(&item.id), is_selected));
        }
        if items.len() > visible_limit {
            let rem = items.len() - visible_limit;
            cards = cards.push(
                container(
                    button(text(format!("加载更多记录（剩余 {rem} 条）")).size(11.5))
                        .padding([5, 14])
                        .style(card_action_btn_style(p, false))
                        .on_press(Message::ClipboardLoadMore),
                )
                .center_x(Length::Fill)
                .padding([4, 0]),
            );
        }
        scrollable(cards).height(Length::Fill).into()
    };
    col = col.push(container(list_body).height(Length::Fill).width(Length::Fill));

    // Footer bar
    let shown_cnt = items.len().min(visible_limit);
    let count_str = if items.len() == total_count && shown_cnt == items.len() {
        format!("共 {total_count} 条 · ↑↓/回车快捷粘贴")
    } else {
        format!("已展 {shown_cnt} / 匹配 {} / 共 {total_count} 条", items.len())
    };
    let footer = row![
        text(count_str).size(11).color(p.muted),
        space::horizontal(),
        button(text("清空未收藏").size(11))
            .padding([3, 8])
            .style(card_action_btn_style(p, true))
            .on_press(Message::ClipboardRequestClearUnpinned),
    ]
    .align_y(Alignment::Center);
    col = col.push(footer);

    col.width(Length::Fill).height(Length::Fill).into()
}

fn view_card<'a>(
    p: ThemePalette,
    item: &'a ClipboardItem,
    thumb: Option<&'a image::Handle>,
    is_selected: bool,
) -> Element<'a, Message> {
    let type_label = match item.content_type.as_str() {
        "text" => "文本",
        "image" => "图片",
        "file" => "文件",
        other => other,
    };

    let mut header = Row::new().spacing(4).align_y(Alignment::Center);
    let header_clickable = mouse_area(
        row![
            container(text(type_label).size(11))
                .padding([1, 5])
                .style(badge_style(p.type_badge_bg, p.type_badge_fg)),
            text(format!(
                "{} · {}",
                meta_badge(item),
                format_relative_time(item.updated_at)
            ))
            .size(11)
            .color(p.muted),
            space::horizontal(),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .on_press(Message::ClipboardCopyItem(item.id))
    .interaction(iced::mouse::Interaction::Pointer);
    header = header.push(header_clickable);

    if item.content_type == "text" {
        header = header.push(
            button(text("全文").size(11))
                .padding([2, 5])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardOpenTextPreview(item.id)),
        );
        header = header.push(
            button(text("洗稿").size(11))
                .padding([2, 5])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardWashItem(item.id)),
        );
        header = header.push(
            button(text("工具箱").size(11))
                .padding([2, 5])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardOpenInToolbox(item.id)),
        );
        header = header.push(
            button(text("转便签").size(11))
                .padding([2, 5])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardToNote(item.id)),
        );
    } else if item.content_type == "image" {
        header = header.push(
            button(text("大图").size(11))
                .padding([2, 6])
                .style(card_action_btn_style(p, false))
                .on_press(Message::ClipboardPreviewImage(item.id)),
        );
    }

    header = header.push(
        button(ui_svg_icon(
            if item.is_pinned { "pin_filled" } else { "pin" },
            p.icon_hex,
            13.0,
        ))
        .padding([2, 4])
        .style(card_action_btn_style(p, false))
        .on_press(Message::ClipboardPinItem(item.id)),
    );
    header = header.push(
        button(ui_svg_icon("close", p.icon_hex, 13.0))
            .padding([2, 4])
            .style(card_action_btn_style(p, true))
            .on_press(Message::ClipboardDeleteItem(item.id)),
    );

    let body: Element<'a, Message> = if item.content_type == "image" {
        if let Some(handle) = thumb {
            let img_w = image::Image::new(handle.clone())
                .width(Length::Shrink)
                .height(Length::Fixed(108.0));
            mouse_area(container(img_w).padding([2, 0]))
                .on_press(Message::ClipboardCopyItem(item.id))
                .on_double_click(Message::ClipboardPreviewImage(item.id))
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        } else {
            mouse_area(text("[图片文件不可读]").size(12).color(p.muted))
                .on_press(Message::ClipboardCopyItem(item.id))
                .into()
        }
    } else {
        mouse_area(
            container(text(preview_text(item)).size(12.5))
                .width(Length::Fill)
                .padding([2, 0]),
        )
        .on_press(Message::ClipboardCopyItem(item.id))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
    };

    container(column![header, body].spacing(5))
        .padding([8, 10])
        .width(Length::Fill)
        .style(card_style(p, item.is_pinned || is_selected))
        .into()
}

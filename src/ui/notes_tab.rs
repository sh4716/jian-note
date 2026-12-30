//! Tab 1: Desktop notes & interactive checkbox todo manager with debounced auto-save.

use crate::core::app_info::NOTE_COLORS;
use crate::core::database::NoteItem;
use crate::ui::icons::ui_svg_icon;
use crate::ui::messages::Message;
use crate::ui::theme::{
    ScrollableEditorColors, ThemePalette, card_action_btn_style, checkbox_style, input_style,
    list_item_btn_style, parse_hex_color, primary_btn_style, scrollable_text_editor,
    secondary_btn_style, swatch_btn_style, warning_banner_style,
};
use chrono::{DateTime, Local};
use iced::widget::{
    Column, Row, button, checkbox, column, container, row, scrollable, space, text, text_editor,
    text_input,
};
use iced::{Alignment, Element, Length};

pub fn format_remind_short(ts_ms: i64) -> String {
    DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| dt.with_timezone(&Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

pub fn format_remind_full(ts_ms: i64) -> String {
    DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn format_list_label(note: &NoteItem) -> String {
    let pin = if note.is_pinned { "[顶] " } else { "" };
    let rem = if note.remind_at.is_some() {
        "[提醒] "
    } else {
        ""
    };
    let title = if !note.title.trim().is_empty() {
        note.title.trim().to_string()
    } else if let Some(first) = note.content.lines().find(|l| !l.trim().is_empty()) {
        first.trim().chars().take(20).collect()
    } else {
        "未命名便签".to_string()
    };
    format!("{pin}{rem}{title}")
}

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    p: ThemePalette,
    notes: &'a [NoteItem],
    search: &'a str,
    selected_note: Option<&'a NoteItem>,
    title_draft: &'a str,
    text_content: &'a text_editor::Content,
    todo_rows: &'a [(bool, String)],
    new_todo_input: &'a str,
    save_status: &'a str,
    undo_deleted_title: Option<&'a str>,
) -> Element<'a, Message> {
    let mut root = Column::new().spacing(7).padding([8, 10]);

    // Top action & search bar
    let mut top = Row::new().spacing(6).align_y(Alignment::Center);
    top = top.push(
        button(text("+ 便签").size(12))
            .padding([5, 9])
            .style(primary_btn_style(p))
            .on_press(Message::NoteCreate("text".into())),
    );
    top = top.push(
        button(text("+ 待办").size(12))
            .padding([5, 9])
            .style(secondary_btn_style(p))
            .on_press(Message::NoteCreate("todo".into())),
    );
    top = top.push(
        text_input("筛选便签/待办 (Ctrl+F)...", search)
            .id(iced::widget::Id::new("note_search"))
            .on_input(Message::NoteSearchChanged)
            .padding([5, 8])
            .size(12.5)
            .style(input_style(p))
            .width(Length::Fill),
    );
    if !search.is_empty() {
        top = top.push(
            button(ui_svg_icon("close", p.icon_hex, 12.0))
                .padding([5, 6])
                .style(card_action_btn_style(p, false))
                .on_press(Message::NoteSearchClear),
        );
    }
    root = root.push(top);

    // One-click Undo banner after deleting a note
    if let Some(del_title) = undo_deleted_title {
        let label = if del_title.trim().is_empty() {
            "未命名便签"
        } else {
            del_title.trim()
        };
        let undo_bar = container(
            row![
                text(format!("已删除「{label}」")).size(11.5).width(Length::Fill),
                button(text("撤销恢复").size(11))
                    .padding([2, 8])
                    .style(primary_btn_style(p))
                    .on_press(Message::NoteUndoDelete),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .width(Length::Fill)
        .style(warning_banner_style(p));
        root = root.push(undo_bar);
    }

    // Compact scrollable note list
    let list_inner: Element<'a, Message> = if notes.is_empty() {
        container(text("暂无便签").size(12).color(p.muted))
            .center_x(Length::Fill)
            .padding([24, 8])
            .into()
    } else {
        let mut lcol = Column::new().spacing(3).padding([2, 2]);
        let selected_id = selected_note.map(|n| n.id);
        for note in notes {
            let is_sel = selected_id == Some(note.id);
            let ic = if note.note_type == "todo" {
                "todo"
            } else {
                "note"
            };
            let btn = button(
                row![
                    ui_svg_icon(ic, p.icon_hex, 14.0),
                    text(format_list_label(note)).size(12.5),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 8])
            .style(list_item_btn_style(p, is_sel))
            .on_press(Message::NoteSelect(note.id));
            lcol = lcol.push(btn);
        }
        scrollable(lcol).height(Length::Fixed(138.0)).into()
    };
    root = root.push(
        container(list_inner)
            .width(Length::Fill)
            .height(Length::Fixed(140.0)),
    );

    // Active editor pane
    if let Some(note) = selected_note {
        let is_todo = note.note_type == "todo";

        // Title + mode switch row
        let title_row = row![
            text_input("输入便签标题...", title_draft)
                .on_input(Message::NoteTitleChanged)
                .padding([5, 8])
                .size(13)
                .style(input_style(p))
                .width(Length::Fill),
            button(text(if is_todo { "切为文本" } else { "切为待办" }).size(11))
                .padding([5, 8])
                .style(card_action_btn_style(p, false))
                .on_press(Message::NoteToggleMode),
        ]
        .spacing(5)
        .align_y(Alignment::Center);
        root = root.push(title_row);

        // Color swatches + Pin / Remind / Delete
        let mut color_row = Row::new().spacing(5).align_y(Alignment::Center);
        for &(_name, hex_str) in NOTE_COLORS {
            let c = parse_hex_color(hex_str);
            let sel = note.theme_color.eq_ignore_ascii_case(hex_str);
            color_row = color_row.push(
                button(space().width(Length::Fixed(10.0)).height(Length::Fixed(10.0)))
                    .padding(3)
                    .style(swatch_btn_style(c, sel))
                    .on_press(Message::NoteSetColor(hex_str.to_string())),
            );
        }
        color_row = color_row.push(space::horizontal());
        color_row = color_row.push(
            button(
                row![
                    ui_svg_icon(
                        if note.is_pinned { "pin_filled" } else { "pin" },
                        p.icon_hex,
                        13.0,
                    ),
                    text(if note.is_pinned { "已置顶" } else { "置顶" }).size(11),
                ]
                .spacing(3)
                .align_y(Alignment::Center),
            )
            .padding([3, 6])
            .style(card_action_btn_style(p, false))
            .on_press(Message::NoteTogglePin),
        );
        color_row = color_row.push(
            button(
                row![
                    ui_svg_icon(
                        if note.remind_at.is_some() {
                            "alarm_active"
                        } else {
                            "alarm"
                        },
                        p.icon_hex,
                        13.0,
                    ),
                    text("提醒").size(11),
                ]
                .spacing(3)
                .align_y(Alignment::Center),
            )
            .padding([3, 6])
            .style(card_action_btn_style(p, false))
            .on_press(Message::NoteOpenReminderPicker(note.id)),
        );
        color_row = color_row.push(
            button(text("删除").size(11))
                .padding([3, 7])
                .style(card_action_btn_style(p, true))
                .on_press(Message::NoteRequestDelete),
        );
        root = root.push(color_row);

        // Popout bar
        let mut pop_row = Row::new().spacing(6).align_y(Alignment::Center);
        pop_row = pop_row.push(
            button(
                row![
                    ui_svg_icon("popout", p.icon_hex, 13.0),
                    text(if is_todo { "拆出清单" } else { "拆出悬浮窗" }).size(11),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([3, 8])
            .style(card_action_btn_style(p, false))
            .on_press(Message::NotePopoutCurrent),
        );
        if is_todo {
            pop_row = pop_row.push(
                button(text("逐条拆出").size(11))
                    .padding([3, 8])
                    .style(card_action_btn_style(p, false))
                    .on_press(Message::NoteSplitCurrentTodos),
            );
        }
        pop_row = pop_row.push(space::horizontal());
        pop_row = pop_row.push(
            button(text("导出 .md").size(11))
                .padding([3, 8])
                .style(card_action_btn_style(p, false))
                .on_press(Message::NoteExportCurrent),
        );
        root = root.push(pop_row);

        // Editor body (plain text vs interactive todo checklist)
        let body: Element<'a, Message> = if is_todo {
            let done_cnt = todo_rows.iter().filter(|(c, _)| *c).count();
            let total_cnt = todo_rows.len();

            let mut rows_col = Column::new().spacing(4).padding(iced::Padding {
                top: 2.0,
                right: 4.0,
                bottom: 2.0,
                left: 0.0,
            });
            for (idx, (checked, txt)) in todo_rows.iter().enumerate() {
                let row_el = row![
                    checkbox(*checked)
                        .on_toggle(move |v| Message::NoteTodoToggle(idx, v))
                        .size(16)
                        .style(checkbox_style(p)),
                    text_input("待办内容...", txt)
                        .on_input(move |s| Message::NoteTodoTextChanged(idx, s))
                        .padding([3, 6])
                        .size(12.5)
                        .style(input_style(p))
                        .width(Length::Fill),
                    button(ui_svg_icon("popout", p.icon_hex, 12.0))
                        .padding([3, 5])
                        .style(card_action_btn_style(p, false))
                        .on_press(Message::NoteTodoPopout(idx)),
                    button(ui_svg_icon("close", p.icon_hex, 12.0))
                        .padding([3, 5])
                        .style(card_action_btn_style(p, true))
                        .on_press(Message::NoteTodoDelete(idx)),
                ]
                .spacing(4)
                .align_y(Alignment::Center);
                rows_col = rows_col.push(row_el);
            }

            let add_bar = row![
                text_input("输入新待办事项，按回车添加...", new_todo_input)
                    .on_input(Message::NoteTodoNewInputChanged)
                    .on_submit(Message::NoteTodoAddItem)
                    .padding([4, 8])
                    .size(12.5)
                    .style(input_style(p))
                    .width(Length::Fill),
                button(text("添加").size(12))
                    .padding([4, 10])
                    .style(secondary_btn_style(p))
                    .on_press(Message::NoteTodoAddItem),
            ]
            .spacing(5)
            .align_y(Alignment::Center);

            column![
                text(format!("已完成 {done_cnt}/{total_cnt}"))
                    .size(11)
                    .color(p.muted),
                scrollable(rows_col).height(Length::Fill),
                add_bar,
            ]
            .spacing(5)
            .height(Length::Fill)
            .into()
        } else {
            let ed_id = iced::widget::Id::new("main_note_editor");
            let sc_id = iced::widget::Id::new("main_note_scroll");
            scrollable_text_editor(
                text_content,
                "在此记录便签内容，输入即自动保存（无需 Ctrl+S）...",
                13.0,
                Length::Fill,
                ScrollableEditorColors::from_palette(p),
                Some(ed_id.clone()),
                Some(sc_id),
                Message::NoteTextAction,
                Some(Message::FocusTextEditor(ed_id)),
                None,
            )
        };
        root = root.push(container(body).height(Length::Fill).width(Length::Fill));

        root = root.push(text(save_status).size(11).color(p.muted));
    } else {
        root = root.push(
            container(
                text("点击上方「+ 便签」或「+ 待办」开始记录")
                    .size(12)
                    .color(p.muted),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .height(Length::Fill),
        );
    }

    root.width(Length::Fill).height(Length::Fill).into()
}

//! Independent detached floating sticky-note window (full text, todo checklist, and single-todo card).

use crate::core::app_info::NOTE_COLORS;
use crate::ui::icons::ui_svg_icon;
use crate::ui::messages::{FloatingKey, FloatingNoteRuntime, Message};
use crate::ui::theme::{
    ScrollableEditorColors, hex, is_dark_hex, parse_hex_color, scrollable_text_editor,
    transparent_btn_style, with_alpha,
};
use iced::border::Radius;
use iced::widget::{
    Column, Row, button, checkbox, column, container, mouse_area, row, scrollable, space, stack,
    text, text_input, tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Theme, Vector, window};
use std::time::Duration;

pub const FLOATING_OPACITIES: [f32; 3] = [1.0, 0.88, 0.72];

fn floating_tooltip<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: &'a str,
    pos: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(tip).size(11).color(hex(0xFAFAFA)))
            .padding([3, 6])
            .style(|_: &Theme| container::Style {
                text_color: Some(hex(0xFAFAFA)),
                background: Some(Background::Color(Color::from_rgba(0.09, 0.09, 0.11, 0.92))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                    width: 0.5,
                    radius: Radius::from(5.0),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.22),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 4.0,
                },
                snap: true,
            }),
        pos,
    )
    .gap(2.0)
    .padding(3.0)
    .delay(Duration::from_millis(350))
    .into()
}

fn build_more_menu<'a>(
    rt: &'a FloatingNoteRuntime,
    key: FloatingKey,
    dark: bool,
    allow_alpha: bool,
    compact: bool,
) -> Element<'a, Message> {
    let menu_bg = if dark {
        Color::from_rgba(0.14, 0.16, 0.20, 0.98)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.97)
    };
    let menu_fg = if dark { hex(0xF1F5F9) } else { hex(0x1E293B) };
    let menu_fg_hex = if dark { "#F1F5F9" } else { "#1E293B" };
    let menu_muted = if dark { hex(0x94A3B8) } else { hex(0x64748B) };
    let menu_border = if dark {
        hex(0x475569)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.14)
    };
    let menu_hover = if dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.07)
    };
    let menu_active_bg = if dark {
        Color::from_rgba(0.23, 0.51, 0.96, 0.25)
    } else {
        Color::from_rgba(0.85, 0.47, 0.02, 0.14)
    };
    let menu_active_fg = if dark { hex(0x93C5FD) } else { hex(0xB45309) };
    let menu_active_border = if dark {
        Color::from_rgba(0.38, 0.65, 0.98, 0.55)
    } else {
        Color::from_rgba(0.85, 0.47, 0.02, 0.42)
    };
    let menu_divider = if dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.09)
    };
    let swatch_sel_border = if dark { hex(0xF8FAFC) } else { hex(0x0F172A) };
    let swatch_idle_border = if dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.26)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.22)
    };
    let shadow_col = if dark {
        Color::from_rgba(0.0, 0.0, 0.0, 0.44)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.18)
    };

    let item_pad: [u16; 2] = if compact { [3, 6] } else { [5, 6] };
    let mut items = Column::new().spacing(if compact { 2 } else { 3 });

    if rt.todo_item_index.is_none() && rt.note_type == "todo" {
        items = items.push(
            button(
                row![
                    ui_svg_icon("popout", menu_fg_hex, 13.0),
                    text("拆出全部待办").size(12).color(menu_fg),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(item_pad)
            .style(transparent_btn_style(menu_fg, menu_hover, None))
            .on_press(Message::FloatingSplitAll(rt.note_id)),
        );
    }

    let mut remind_row = Row::new()
        .spacing(6)
        .align_y(Alignment::Center)
        .push(ui_svg_icon(
            if rt.remind_at.is_some() {
                "alarm_active"
            } else {
                "alarm"
            },
            menu_fg_hex,
            13.0,
        ))
        .push(text("定时提醒").size(12).color(menu_fg))
        .push(space::horizontal());
    if rt.remind_at.is_some() {
        remind_row = remind_row.push(text("已设").size(10.5).color(hex(0xEF4444)));
    }
    items = items.push(
        button(remind_row)
            .width(Length::Fill)
            .padding(item_pad)
            .style(transparent_btn_style(menu_fg, menu_hover, None))
            .on_press(Message::FloatingOpenReminder(key)),
    );

    if allow_alpha {
        let mut opacity_row = Row::new()
            .spacing(3)
            .align_y(Alignment::Center)
            .push(ui_svg_icon("opacity", menu_fg_hex, 13.0))
            .push(text("透明").size(11).color(menu_muted))
            .push(space::horizontal());

        let mut pills = Row::new().spacing(2).align_y(Alignment::Center);
        for (idx, pct) in FLOATING_OPACITIES.iter().enumerate() {
            let selected = rt.opacity_idx == idx;
            let label = format!("{}%", (pct * 100.0).round() as i32);
            pills = pills.push(
                button(text(label).size(10.5))
                    .padding([2, 4])
                    .style(move |_: &Theme, status| {
                        let bg = if selected {
                            Some(Background::Color(menu_active_bg))
                        } else if matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        ) {
                            Some(Background::Color(menu_hover))
                        } else {
                            None
                        };
                        button::Style {
                            background: bg,
                            text_color: if selected { menu_active_fg } else { menu_fg },
                            border: Border {
                                color: if selected {
                                    menu_active_border
                                } else {
                                    Color::TRANSPARENT
                                },
                                width: if selected { 1.0 } else { 0.0 },
                                radius: Radius::from(4.0),
                            },
                            shadow: Shadow::default(),
                            snap: true,
                        }
                    })
                    .on_press(Message::FloatingSetOpacity(key, idx)),
            );
        }
        opacity_row = opacity_row.push(pills);
        items = items.push(
            container(opacity_row)
                .width(Length::Fill)
                .padding(if compact { [2, 6] } else { [3, 6] }),
        );
    }

    items = items.push(
        container(space().width(Length::Fill).height(Length::Fixed(1.0))).style(
            move |_: &Theme| container::Style {
                background: Some(Background::Color(menu_divider)),
                ..Default::default()
            },
        ),
    );

    let swatch_inner = if compact { 10.0 } else { 12.0 };
    let mut swatches = Row::new().spacing(6).align_y(Alignment::Center);
    for &(name, hex_str) in NOTE_COLORS {
        let swatch_color = parse_hex_color(hex_str);
        let selected = rt.theme_color.eq_ignore_ascii_case(hex_str);
        let swatch_btn = button(
            space()
                .width(Length::Fixed(swatch_inner))
                .height(Length::Fixed(swatch_inner)),
        )
        .padding(3)
        .style(move |_: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(swatch_color)),
                text_color: Color::TRANSPARENT,
                border: Border {
                    color: if selected || hovered {
                        swatch_sel_border
                    } else {
                        swatch_idle_border
                    },
                    width: if selected {
                        2.0
                    } else if hovered {
                        1.5
                    } else {
                        1.0
                    },
                    radius: Radius::from(9.0),
                },
                shadow: Shadow::default(),
                snap: true,
            }
        })
        .on_press(Message::FloatingSetColor(key, hex_str.to_string()));
        swatches = swatches.push(floating_tooltip(swatch_btn, name, tooltip::Position::Top));
    }

    items = items.push(
        container(swatches)
            .width(Length::Fill)
            .center_x(Length::Fill)
            .padding(if compact { [1, 0] } else { [2, 0] }),
    );

    container(items)
        .width(Length::Fixed(168.0))
        .padding(if compact { [4, 6] } else { [6, 6] })
        .style(move |_: &Theme| container::Style {
            text_color: Some(menu_fg),
            background: Some(Background::Color(menu_bg)),
            border: Border {
                color: menu_border,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            shadow: Shadow {
                color: shadow_col,
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            snap: true,
        })
        .into()
}

pub fn view<'a>(
    rt: &'a FloatingNoteRuntime,
    is_wayland: bool,
    allow_alpha: bool,
    rounded: bool,
) -> Element<'a, Message> {
    let key: FloatingKey = (rt.note_id, rt.todo_item_index);
    let win_id = rt.window_id;
    let base_bg = parse_hex_color(&rt.theme_color);
    let dark = is_dark_hex(&rt.theme_color);
    let fg = if dark { hex(0xF1F5F9) } else { hex(0x26221B) };
    let fg_hex = if dark { "#F1F5F9" } else { "#26221B" };
    let muted_fg = if dark {
        hex(0x94A3B8)
    } else {
        Color::from_rgba(0.15, 0.13, 0.11, 0.68)
    };
    let border_col = if dark {
        hex(0x475569)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.18)
    };
    let input_bg = if dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.06)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.55)
    };
    let hover_bg = Color::from_rgba(0.5, 0.5, 0.5, 0.22);
    let sel_bg = if dark { hex(0x2563EB) } else { hex(0xFDE68A) };
    let alpha = if allow_alpha {
        FLOATING_OPACITIES[rt.opacity_idx.min(FLOATING_OPACITIES.len() - 1)]
    } else {
        1.0
    };
    let alert_border = rt.flashing && rt.flash_phase;

    // Retracted slim edge strip (note-colored peek tab at screen edge; hover or click slides out!)
    if rt.dock.is_hidden {
        let strip_bg = if alert_border {
            hex(0xEF4444)
        } else {
            with_alpha(base_bg, 0.94)
        };
        let strip_border = if alert_border {
            hex(0xB91C1C)
        } else if dark {
            hex(0x64748B)
        } else {
            Color::from_rgba(0.18, 0.14, 0.08, 0.45)
        };
        return mouse_area(
            container(space().width(Length::Fill).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_: &Theme| container::Style {
                    text_color: Some(fg),
                    background: Some(Background::Color(strip_bg)),
                    border: Border {
                        color: strip_border,
                        width: 1.5,
                        radius: if rounded {
                            Radius::from(4.0)
                        } else {
                            Radius::from(0.0)
                        },
                    },
                    shadow: Shadow::default(),
                    snap: true,
                }),
        )
        .on_enter(Message::FloatingHoverEnter(key))
        .on_press(Message::FloatingHoverEnter(key))
        .into();
    }

    // Header bar (draggable; streamlined to maximize title width, secondary tools live in "⋯" menu)
    let mut header = Row::new().spacing(2).align_y(Alignment::Center);

    if rt.todo_item_index.is_some() {
        let parent_title = if rt.title.trim().is_empty() {
            "待办清单"
        } else {
            rt.title.trim()
        };
        header = header.push(
            mouse_area(
                container(text(parent_title).size(12).color(muted_fg))
                    .width(Length::Fill)
                    .padding([2, 4]),
            )
            .on_press(Message::DragWindow(win_id))
            .interaction(iced::mouse::Interaction::Grab),
        );
    } else {
        header = header.push(
            mouse_area(
                container(text("⋮⋮").size(12).color(muted_fg)).padding([2, 3]),
            )
            .on_press(Message::DragWindow(win_id))
            .interaction(iced::mouse::Interaction::Grab),
        );
        header = header.push(
            text_input("无标题便签", &rt.title)
                .on_input(move |s| Message::FloatingTitleChanged(key, s))
                .padding([2, 4])
                .size(13)
                .style(move |_: &Theme, _| text_input::Style {
                    background: Background::Color(Color::TRANSPARENT),
                    border: Border::default(),
                    icon: muted_fg,
                    placeholder: muted_fg,
                    value: fg,
                    selection: sel_bg,
                })
                .width(Length::Fill),
        );
    }

    // Wayland silently degrades forced always-on-top; only show toggle on Win/X11
    if !is_wayland {
        let pin_btn = button(ui_svg_icon(
            if rt.always_on_top { "pin_filled" } else { "pin" },
            fg_hex,
            14.0,
        ))
        .padding(4)
        .style(transparent_btn_style(
            fg,
            hover_bg,
            if rt.always_on_top {
                Some(Color::from_rgba(0.5, 0.5, 0.5, 0.28))
            } else {
                None
            },
        ))
        .on_press(Message::FloatingTogglePin(key));
        header = header.push(floating_tooltip(
            pin_btn,
            if rt.always_on_top {
                "取消置顶"
            } else {
                "窗口置顶"
            },
            tooltip::Position::Bottom,
        ));
    }

    let more_btn = button(ui_svg_icon(
        if rt.remind_at.is_some() {
            "more_active"
        } else {
            "more"
        },
        fg_hex,
        14.0,
    ))
    .padding(4)
    .style(transparent_btn_style(
        fg,
        hover_bg,
        if rt.menu_open {
            Some(Color::from_rgba(0.5, 0.5, 0.5, 0.28))
        } else {
            None
        },
    ))
    .on_press(Message::FloatingToggleMenu(key));
    header = header.push(floating_tooltip(
        more_btn,
        if rt.remind_at.is_some() {
            "更多操作（已设提醒）"
        } else {
            "更多操作"
        },
        tooltip::Position::Bottom,
    ));

    let close_btn = button(ui_svg_icon("close", fg_hex, 14.0))
        .padding(4)
        .style(transparent_btn_style(fg, hex(0xDC2626), None))
        .on_press(Message::FloatingClose(key));
    header = header.push(floating_tooltip(
        close_btn,
        "关闭便签",
        tooltip::Position::Bottom,
    ));

    // Body content (3 modes: single-todo card, full todo checklist, plain text)
    let body: Element<'a, Message> = if rt.todo_item_index.is_some() {
        let txt_color = if rt.single_todo_checked { muted_fg } else { fg };
        let ed_id = iced::widget::Id::from(format!("float_single_ed_{}_{:?}", key.0, key.1));
        let sc_key = format!("float_scroll_{}_{:?}", key.0, key.1);
        let sc_id = iced::widget::Id::from(sc_key.clone());
        let single_colors = ScrollableEditorColors::for_floating(
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            0.0,
            0.0,
            txt_color,
            muted_fg,
            sel_bg,
            dark,
        );
        row![
            checkbox(rt.single_todo_checked)
                .on_toggle(move |v| Message::FloatingSingleTodoToggle(key, v))
                .size(18)
                .style(move |_: &Theme, status| {
                    let chk = matches!(
                        status,
                        checkbox::Status::Active { is_checked: true }
                            | checkbox::Status::Hovered { is_checked: true }
                    );
                    checkbox::Style {
                        background: Background::Color(if chk { hex(0xD97706) } else { input_bg }),
                        icon_color: Color::WHITE,
                        border: Border {
                            color: border_col,
                            width: 1.2,
                            radius: Radius::from(4.0),
                        },
                        text_color: Some(fg),
                    }
                }),
            scrollable_text_editor(
                &rt.single_todo_content,
                "输入待办内容，自动保存...",
                14.0,
                Length::Fill,
                single_colors,
                Some(ed_id.clone()),
                Some(sc_id),
                move |a| Message::FloatingSingleTodoAction(key, a),
                Some(Message::FocusTextEditor(ed_id)),
                None,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Start)
        .height(Length::Fill)
        .into()
    } else if rt.note_type == "todo" {
        let done = rt.todo_rows.iter().filter(|(c, _)| *c).count();
        let total = rt.todo_rows.len();
        let mut rcol = Column::new().spacing(4).padding([2, 2]);
        for (idx, (checked, txt)) in rt.todo_rows.iter().enumerate() {
            let row_fg = if *checked { muted_fg } else { fg };
            rcol = rcol.push(
                row![
                    checkbox(*checked)
                        .on_toggle(move |v| Message::FloatingTodoToggle(key, idx, v))
                        .size(15)
                        .style(move |_: &Theme, status| {
                            let chk = matches!(
                                status,
                                checkbox::Status::Active { is_checked: true }
                                    | checkbox::Status::Hovered { is_checked: true }
                            );
                            checkbox::Style {
                                background: Background::Color(if chk {
                                    hex(0xD97706)
                                } else {
                                    input_bg
                                }),
                                icon_color: Color::WHITE,
                                border: Border {
                                    color: border_col,
                                    width: 1.0,
                                    radius: Radius::from(3.0),
                                },
                                text_color: Some(fg),
                            }
                        }),
                    text_input("待办...", txt)
                        .on_input(move |s| Message::FloatingTodoTextChanged(key, idx, s))
                        .padding([2, 5])
                        .size(12.5)
                        .style(move |_: &Theme, _| text_input::Style {
                            background: Background::Color(input_bg),
                            border: Border {
                                color: border_col,
                                width: 0.8,
                                radius: Radius::from(4.0),
                            },
                            icon: muted_fg,
                            placeholder: muted_fg,
                            value: row_fg,
                            selection: sel_bg,
                        })
                        .width(Length::Fill),
                    button(ui_svg_icon("popout", fg_hex, 12.0))
                        .padding(3)
                        .style(transparent_btn_style(fg, hover_bg, None))
                        .on_press(Message::FloatingTodoPopout(key, idx)),
                    button(ui_svg_icon("close", fg_hex, 11.0))
                        .padding(3)
                        .style(transparent_btn_style(fg, hex(0xDC2626), None))
                        .on_press(Message::FloatingTodoDelete(key, idx)),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }

        let add_row = row![
            text_input("添加待办，按回车...", &rt.new_todo_input)
                .on_input(move |s| Message::FloatingTodoNewInputChanged(key, s))
                .on_submit(Message::FloatingTodoAddItem(key))
                .padding([3, 6])
                .size(12)
                .style(move |_: &Theme, _| text_input::Style {
                    background: Background::Color(input_bg),
                    border: Border {
                        color: border_col,
                        width: 1.0,
                        radius: Radius::from(4.0),
                    },
                    icon: muted_fg,
                    placeholder: muted_fg,
                    value: fg,
                    selection: sel_bg,
                })
                .width(Length::Fill),
            button(text("+").size(12))
                .padding([3, 8])
                .style(transparent_btn_style(fg, hover_bg, Some(input_bg)))
                .on_press(Message::FloatingTodoAddItem(key)),
        ]
        .spacing(4);

        column![
            text(format!("已完成 {done}/{total}")).size(11).color(muted_fg),
            scrollable(rcol).height(Length::Fill),
            add_row,
        ]
        .spacing(4)
        .height(Length::Fill)
        .into()
    } else {
        let ed_id = iced::widget::Id::from(format!("float_ed_{}_{:?}", key.0, key.1));
        let sc_key = format!("float_scroll_{}_{:?}", key.0, key.1);
        let sc_id = iced::widget::Id::from(sc_key.clone());
        let note_colors = ScrollableEditorColors::for_floating(
            input_bg,
            border_col,
            1.0,
            5.0,
            fg,
            muted_fg,
            sel_bg,
            dark,
        );
        scrollable_text_editor(
            &rt.text_content,
            "在此输入便签内容，自动保存...",
            13.0,
            Length::Fill,
            note_colors,
            Some(ed_id.clone()),
            Some(sc_id),
            move |a| Message::FloatingTextAction(key, a),
            Some(Message::FocusTextEditor(ed_id)),
            None,
        )
    };

    // Bottom status bar (draggable + bottom-right resize handle)
    let status_color = if rt.flashing {
        if dark { hex(0xFCA5A5) } else { hex(0xDC2626) }
    } else {
        muted_fg
    };
    let bottom = row![
        mouse_area(
            container(text(&rt.status_text).size(11).color(status_color))
                .width(Length::Fill)
                .padding([1, 2]),
        )
        .on_press(Message::DragWindow(win_id))
        .interaction(iced::mouse::Interaction::Grab),
        mouse_area(container(text("◢").size(11).color(muted_fg)).padding([0, 2]))
            .on_press(Message::DragResizeWindow(win_id, window::Direction::SouthEast))
            .interaction(iced::mouse::Interaction::ResizingDiagonallyDown),
    ]
    .align_y(Alignment::Center);

    let inner = column![header, body, bottom]
        .spacing(6)
        .padding([7, 8])
        .width(Length::Fill)
        .height(Length::Fill);

    let content = container(inner)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            text_color: Some(fg),
            background: Some(Background::Color(with_alpha(base_bg, alpha))),
            border: Border {
                color: if alert_border {
                    hex(0xEF4444)
                } else {
                    border_col
                },
                width: if alert_border { 3.0 } else { 1.0 },
                radius: if rounded {
                    Radius::from(8.0)
                } else {
                    Radius::from(0.0)
                },
            },
            shadow: Shadow::default(),
            snap: true,
        });

    let resize_overlay = column![
        row![
            mouse_area(space().width(Length::Fixed(8.0)).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::NorthWest))
                .interaction(iced::mouse::Interaction::ResizingDiagonallyDown),
            mouse_area(space().width(Length::Fill).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::North))
                .interaction(iced::mouse::Interaction::ResizingVertically),
            mouse_area(space().width(Length::Fixed(8.0)).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::NorthEast))
                .interaction(iced::mouse::Interaction::ResizingDiagonallyUp),
        ],
        row![
            mouse_area(space().width(Length::Fixed(4.0)).height(Length::Fill))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::West))
                .interaction(iced::mouse::Interaction::ResizingHorizontally),
            space().width(Length::Fill).height(Length::Fill),
            mouse_area(space().width(Length::Fixed(4.0)).height(Length::Fill))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::East))
                .interaction(iced::mouse::Interaction::ResizingHorizontally),
        ]
        .height(Length::Fill),
        row![
            mouse_area(space().width(Length::Fixed(8.0)).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::SouthWest))
                .interaction(iced::mouse::Interaction::ResizingDiagonallyUp),
            mouse_area(space().width(Length::Fill).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::South))
                .interaction(iced::mouse::Interaction::ResizingVertically),
            mouse_area(space().width(Length::Fixed(10.0)).height(Length::Fixed(4.0)))
                .on_press(Message::DragResizeWindow(win_id, window::Direction::SouthEast))
                .interaction(iced::mouse::Interaction::ResizingDiagonallyDown),
        ],
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let layered: Element<'a, Message> = if rt.menu_open {
        let compact = rt.size.height < 128.0;
        let side_pad = if rt.size.width < 190.0 { 6.0 } else { 8.0 };
        let menu_card = build_more_menu(rt, key, dark, allow_alpha, compact);

        let backdrop = mouse_area(space().width(Length::Fill).height(Length::Fill))
            .on_press(Message::FloatingCloseMenu(key))
            .on_right_press(Message::FloatingCloseMenu(key))
            .interaction(iced::mouse::Interaction::Idle);

        let menu_layer = container(
            mouse_area(menu_card)
                .on_press(Message::FloatingMenuNoop)
                .on_right_press(Message::FloatingMenuNoop)
                .interaction(iced::mouse::Interaction::Idle),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_right(Length::Fill)
        .align_top(Length::Fill)
        .padding(Padding {
            top: if compact { 26.0 } else { 31.0 },
            right: side_pad,
            bottom: 4.0,
            left: side_pad,
        });

        stack![content, resize_overlay, backdrop, menu_layer].into()
    } else {
        stack![content, resize_overlay].into()
    };

    // Track hover enter/exit for edge-dock auto-retract, and stop alert flash on click
    let mut area = mouse_area(layered)
        .on_enter(Message::FloatingHoverEnter(key))
        .on_exit(Message::FloatingHoverExit(key));
    if rt.flashing {
        area = area.on_press(Message::FloatingStopFlash(key));
    }
    area.into()
}

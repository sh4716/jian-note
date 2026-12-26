//! Independent detached floating sticky-note window (full text, todo checklist, and single-todo card).

use crate::ui::icons::ui_svg_icon;
use crate::ui::messages::{FloatingKey, FloatingNoteRuntime, Message};
use crate::ui::theme::{hex, is_dark_hex, parse_hex_color, transparent_btn_style, with_alpha};
use iced::border::Radius;
use iced::widget::{
    Column, Row, button, checkbox, column, container, mouse_area, row, scrollable, space, stack,
    text, text_editor, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Shadow, Theme, window};

pub const FLOATING_OPACITIES: [f32; 3] = [1.0, 0.88, 0.72];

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

    // Header bar (draggable)
    let mut header = Row::new().spacing(3).align_y(Alignment::Center);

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

    if rt.todo_item_index.is_none() && rt.note_type == "todo" {
        header = header.push(
            button(ui_svg_icon("popout", fg_hex, 14.0))
                .padding(4)
                .style(transparent_btn_style(fg, hover_bg, None))
                .on_press(Message::FloatingSplitAll(rt.note_id)),
        );
    }

    // Wayland silently degrades forced always-on-top; only show toggle on Win/X11
    if !is_wayland {
        header = header.push(
            button(ui_svg_icon(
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
            .on_press(Message::FloatingTogglePin(key)),
        );
    }

    header = header.push(
        button(ui_svg_icon(
            if rt.remind_at.is_some() {
                "alarm_active"
            } else {
                "alarm"
            },
            fg_hex,
            14.0,
        ))
        .padding(4)
        .style(transparent_btn_style(fg, hover_bg, None))
        .on_press(Message::NoteOpenReminderPicker(rt.note_id)),
    );

    if allow_alpha {
        header = header.push(
            button(ui_svg_icon("opacity", fg_hex, 14.0))
                .padding(4)
                .style(transparent_btn_style(fg, hover_bg, None))
                .on_press(Message::FloatingCycleOpacity(key)),
        );
    }

    header = header.push(
        button(ui_svg_icon("palette", fg_hex, 14.0))
            .padding(4)
            .style(transparent_btn_style(fg, hover_bg, None))
            .on_press(Message::FloatingCycleColor(key)),
    );

    header = header.push(
        button(ui_svg_icon("close", fg_hex, 14.0))
            .padding(4)
            .style(transparent_btn_style(fg, hex(0xDC2626), None))
            .on_press(Message::FloatingClose(key)),
    );

    // Body content (3 modes: single-todo card, full todo checklist, plain text)
    let body: Element<'a, Message> = if rt.todo_item_index.is_some() {
        let txt_color = if rt.single_todo_checked { muted_fg } else { fg };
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
            text_editor(&rt.single_todo_content)
                .placeholder("输入待办内容，自动保存...")
                .on_action(move |a| Message::FloatingSingleTodoAction(key, a))
                .size(14)
                .height(Length::Fill)
                .style(move |_: &Theme, _| text_editor::Style {
                    background: Background::Color(Color::TRANSPARENT),
                    border: Border::default(),
                    placeholder: muted_fg,
                    value: txt_color,
                    selection: sel_bg,
                }),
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
        text_editor(&rt.text_content)
            .placeholder("在此输入便签内容，自动保存...")
            .on_action(move |a| Message::FloatingTextAction(key, a))
            .size(13)
            .height(Length::Fill)
            .style(move |_: &Theme, _| text_editor::Style {
                background: Background::Color(input_bg),
                border: Border {
                    color: border_col,
                    width: 1.0,
                    radius: Radius::from(5.0),
                },
                placeholder: muted_fg,
                value: fg,
                selection: sel_bg,
            })
            .into()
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

    let layered: Element<'a, Message> = stack![content, resize_overlay].into();

    // Track hover enter/exit for edge-dock auto-retract, and stop alert flash on click
    let mut area = mouse_area(layered)
        .on_enter(Message::FloatingHoverEnter(key))
        .on_exit(Message::FloatingHoverExit(key));
    if rt.flashing {
        area = area.on_press(Message::FloatingStopFlash(key));
    }
    area.into()
}

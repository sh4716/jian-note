//! Tab 2: Frequent snippets & official phrase library (grouped CRUD, fuzzy search, 1-click copy).

use crate::core::database::SnippetItem;
use crate::ui::icons::ui_svg_icon;
use crate::ui::messages::Message;
use crate::ui::theme::{
    ThemePalette, badge_style, card_action_btn_style, card_style, input_style, pill_btn_style,
    primary_btn_style,
};
use iced::widget::{
    Column, Row, button, column, container, mouse_area, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Element, Length};

pub fn view<'a>(
    p: ThemePalette,
    snippets: &'a [SnippetItem],
    groups: &'a [String],
    current_group: &'a str,
    search: &'a str,
) -> Element<'a, Message> {
    let mut root = Column::new().spacing(7).padding([8, 10]);

    // Search + Add button
    let mut top = Row::new().spacing(6).align_y(Alignment::Center);
    top = top.push(
        text_input("模糊搜索短语标题、分组或正文 (Ctrl+F)...", search)
            .id(iced::widget::Id::new("snippet_search"))
            .on_input(Message::SnippetSearchChanged)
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
                .on_press(Message::SnippetSearchClear),
        );
    }
    top = top.push(
        button(text("+ 新增短语").size(12))
            .padding([5, 10])
            .style(primary_btn_style(p))
            .on_press(Message::SnippetOpenAdd),
    );
    root = root.push(top);

    // Horizontal group chips bar
    let mut grp_row = Row::new().spacing(5).align_y(Alignment::Center);
    grp_row = grp_row.push(
        button(text("全部").size(12))
            .padding([3, 10])
            .style(pill_btn_style(p, current_group == "全部"))
            .on_press(Message::SnippetSelectGroup("全部".to_string())),
    );
    for grp in groups {
        grp_row = grp_row.push(
            button(text(grp).size(12))
                .padding([3, 10])
                .style(pill_btn_style(p, current_group == grp))
                .on_press(Message::SnippetSelectGroup(grp.clone())),
        );
    }
    root = root.push(
        scrollable(grp_row)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(4).scroller_width(4),
            ))
            .width(Length::Fill),
    );

    // Snippet cards list
    let list_body: Element<'a, Message> = if snippets.is_empty() {
        container(
            text("暂无匹配的常用短语\n点击右上角「+ 新增短语」添加固定办公模板")
                .size(12)
                .color(p.muted),
        )
        .center_x(Length::Fill)
        .padding([48, 12])
        .into()
    } else {
        let mut col = Column::new().spacing(7).padding(iced::Padding {
            top: 0.0,
            right: 4.0,
            bottom: 0.0,
            left: 0.0,
        });
        for snip in snippets {
            col = col.push(view_card(p, snip));
        }
        scrollable(col).height(Length::Fill).into()
    };
    root = root.push(container(list_body).height(Length::Fill).width(Length::Fill));

    root = root.push(
        text("提示：单击任意短语卡片即可一键复制到剪贴板")
            .size(11)
            .color(p.muted),
    );

    root.width(Length::Fill).height(Length::Fill).into()
}

fn view_card<'a>(p: ThemePalette, snip: &'a SnippetItem) -> Element<'a, Message> {
    let header = row![
        container(text(&snip.group_name).size(11))
            .padding([1, 5])
            .style(badge_style(p.type_badge_bg, p.type_badge_fg)),
        text(&snip.title).size(13),
        space::horizontal(),
        button(text("编辑").size(11))
            .padding([2, 6])
            .style(card_action_btn_style(p, false))
            .on_press(Message::SnippetOpenEdit(snip.id)),
        button(text("×").size(12))
            .padding([2, 6])
            .style(card_action_btn_style(p, true))
            .on_press(Message::SnippetRequestDelete(snip.id)),
    ]
    .spacing(5)
    .align_y(Alignment::Center);

    let lines: Vec<&str> = snip.content.lines().collect();
    let mut preview = lines.iter().take(3).copied().collect::<Vec<_>>().join("\n");
    if lines.len() > 3 {
        preview.push_str("\n…");
    }

    let body = mouse_area(
        container(text(preview).size(12).color(p.muted))
            .width(Length::Fill)
            .padding([2, 0]),
    )
    .on_press(Message::SnippetCopy(snip.id))
    .interaction(iced::mouse::Interaction::Pointer);

    container(column![header, body].spacing(5))
        .padding([8, 10])
        .width(Length::Fill)
        .style(card_style(p, false))
        .into()
}

//! Tab 3: Offline office micro-toolbox (PDF/OFD wash bench, RMB uppercase, desensitize, stats).

use crate::core::text_tools::TextStats;
use crate::ui::messages::{Message, ToolboxSubTab};
use crate::ui::theme::{
    ThemePalette, card_style, checkbox_style, editor_style, input_style, pill_btn_style,
    primary_btn_style, secondary_btn_style,
};
use iced::widget::{
    Column, Row, button, checkbox, column, container, row, space, text, text_editor, text_input,
};
use iced::{Alignment, Element, Length};

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    p: ThemePalette,
    sub_tab: ToolboxSubTab,
    // Wash state
    wash_input: &'a text_editor::Content,
    wash_output: &'a text_editor::Content,
    wash_cjk_spaces: bool,
    wash_para_gap: bool,
    wash_stats: &'a str,
    // RMB state
    rmb_input: &'a str,
    rmb_display: &'a str,
    // Desensitize state
    mask_input: &'a text_editor::Content,
    mask_output: &'a text_editor::Content,
    mask_info: &'a str,
    // Word stats state
    stats_input: &'a text_editor::Content,
    stats_val: TextStats,
) -> Element<'a, Message> {
    let mut root = Column::new().spacing(8).padding([8, 10]);

    let tools = [
        (ToolboxSubTab::PdfWash, "公文洗稿"),
        (ToolboxSubTab::RmbUpper, "金额大写"),
        (ToolboxSubTab::Desensitize, "隐私脱敏"),
        (ToolboxSubTab::WordStats, "字数统计"),
    ];
    let mut nav = Row::new().spacing(5).align_y(Alignment::Center);
    for (tk, label) in tools {
        nav = nav.push(
            button(text(label).size(12))
                .padding([3, 10])
                .style(pill_btn_style(p, sub_tab == tk))
                .on_press(Message::ToolboxSelectSubTab(tk)),
        );
    }
    root = root.push(nav);

    let page: Element<'a, Message> = match sub_tab {
        ToolboxSubTab::PdfWash => column![
            row![
                button(text("从剪贴板导入").size(12))
                    .padding([4, 9])
                    .style(secondary_btn_style(p))
                    .on_press(Message::WashPasteFromClipboard),
                button(text("一键公文洗稿").size(12))
                    .padding([4, 10])
                    .style(primary_btn_style(p))
                    .on_press(Message::WashRun),
                button(text("清空").size(12))
                    .padding([4, 9])
                    .style(secondary_btn_style(p))
                    .on_press(Message::WashClear),
            ]
            .spacing(6),
            row![
                checkbox(wash_cjk_spaces)
                    .label("压缩汉字间多余空格")
                    .on_toggle(Message::WashToggleCjkSpaces)
                    .size(15)
                    .text_size(12)
                    .style(checkbox_style(p)),
                checkbox(wash_para_gap)
                    .label("段落间留空行")
                    .on_toggle(Message::WashToggleParaGap)
                    .size(15)
                    .text_size(12)
                    .style(checkbox_style(p)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            text_editor(wash_input)
                .placeholder("粘贴从 PDF / OFD 复制的带多余断行公文文本...")
                .on_action(Message::WashInputAction)
                .size(12.5)
                .height(Length::FillPortion(1))
                .style(editor_style(p)),
            text(wash_stats).size(11).color(p.muted),
            text_editor(wash_output)
                .placeholder("洗稿后的整洁文本将显示在此处...")
                .on_action(Message::WashOutputAction)
                .size(12.5)
                .height(Length::FillPortion(1))
                .style(editor_style(p)),
            button(text("复制洗稿结果").size(12.5))
                .padding([6, 12])
                .width(Length::Fill)
                .style(primary_btn_style(p))
                .on_press(Message::WashCopyOutput),
        ]
        .spacing(6)
        .height(Length::Fill)
        .into(),

        ToolboxSubTab::RmbUpper => column![
            text("输入数字金额（支持小数与千分位逗号）：").size(12.5),
            row![
                text_input("例如：12580.50", rmb_input)
                    .on_input(Message::RmbInputChanged)
                    .padding([5, 8])
                    .size(13)
                    .style(input_style(p))
                    .width(Length::Fill),
                button(text("读取剪贴板").size(12))
                    .padding([5, 9])
                    .style(secondary_btn_style(p))
                    .on_press(Message::RmbLoadFromClipboard),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            container(text(rmb_display).size(16))
                .padding([14, 12])
                .width(Length::Fill)
                .style(card_style(p, false)),
            button(text("复制规范大写金额").size(12.5))
                .padding([6, 12])
                .width(Length::Fill)
                .style(primary_btn_style(p))
                .on_press(Message::RmbCopyResult),
            text("示例：12580.5 → 壹万贰仟伍佰捌拾元伍角整（使用十进制精度，无浮点误差）")
                .size(11)
                .color(p.muted),
            space::vertical(),
        ]
        .spacing(8)
        .height(Length::Fill)
        .into(),

        ToolboxSubTab::Desensitize => column![
            row![
                button(text("从剪贴板导入").size(12))
                    .padding([4, 9])
                    .style(secondary_btn_style(p))
                    .on_press(Message::MaskPasteFromClipboard),
                button(text("一键本地脱敏").size(12))
                    .padding([4, 10])
                    .style(primary_btn_style(p))
                    .on_press(Message::MaskRun),
            ]
            .spacing(6),
            text_editor(mask_input)
                .placeholder("粘贴包含身份证号、手机号或银行卡号的文本...")
                .on_action(Message::MaskInputAction)
                .size(12.5)
                .height(Length::FillPortion(1))
                .style(editor_style(p)),
            text(mask_info).size(11).color(p.muted),
            text_editor(mask_output)
                .placeholder("脱敏后结果...")
                .on_action(Message::MaskOutputAction)
                .size(12.5)
                .height(Length::FillPortion(1))
                .style(editor_style(p)),
            button(text("复制脱敏结果").size(12.5))
                .padding([6, 12])
                .width(Length::Fill)
                .style(primary_btn_style(p))
                .on_press(Message::MaskCopyOutput),
        ]
        .spacing(6)
        .height(Length::Fill)
        .into(),

        ToolboxSubTab::WordStats => column![
            button(text("统计当前剪贴板文本").size(12))
                .padding([5, 10])
                .width(Length::Fill)
                .style(secondary_btn_style(p))
                .on_press(Message::StatsPasteFromClipboard),
            text_editor(stats_input)
                .placeholder("输入或粘贴公文段落实时统计字数...")
                .on_action(Message::StatsInputAction)
                .size(12.5)
                .height(Length::Fill)
                .style(editor_style(p)),
            container(
                text(format!(
                    "总字符：{}  |  非空白：{}  |  中文汉字：{}\n英文/数字词：{}  |  总行数：{}  |  段落数：{}",
                    stats_val.total_chars,
                    stats_val.non_space_chars,
                    stats_val.cjk_chars,
                    stats_val.english_words,
                    stats_val.lines,
                    stats_val.paragraphs
                ))
                .size(12.5),
            )
            .padding([10, 12])
            .width(Length::Fill)
            .style(card_style(p, false)),
        ]
        .spacing(6)
        .height(Length::Fill)
        .into(),
    };

    root = root.push(page);
    root.width(Length::Fill).height(Length::Fill).into()
}

"""Tests for offline text utilities: PDF/OFD wash, RMB uppercase, desensitization, stats."""

from __future__ import annotations

import pytest

from core.text_tools import (
    analyze_text_stats,
    clean_official_document_text,
    desensitize_text,
    number_to_rmb_upper,
)


def test_clean_official_document_pdf_wash() -> None:
    raw = (
        "关于开展2026年度信创办公软件\n"
        "专项调研的通知\n"
        "\n"
        "\u3000\u3000各有关单位：\n"
        "为深入推进党政机关国产化替代工\n"
        "作，全面掌握基层单位在银河麒麟与\n"
        "统信UOS环境下的实际使用需求。\n"
        "一、调研内容\n"
        "（一）桌面办公效率工具缺失情\n"
        "况及内网离线部署要求。\n"
        "1. 剪贴板历史与公文洗稿需求；\n"
        "2. 桌面便签与本地备份需求。\n"
        "\n"
        "\n"
        "附件：调研统计表.ofd  \n"
    )
    res = clean_official_document_text(raw)
    lines = res.cleaned_text.splitlines()
    assert res.merged_breaks >= 3
    assert "各有关单位：" in lines
    assert any(
        "为深入推进党政机关国产化替代工作，全面掌握基层单位在银河麒麟与统信UOS环境下的实际使用需求。" == ln
        for ln in lines
    )
    assert "一、调研内容" in lines
    assert "（一）桌面办公效率工具缺失情况及内网离线部署要求。" in lines
    assert "1. 剪贴板历史与公文洗稿需求；" in lines
    assert "附件：调研统计表.ofd" in lines


def test_clean_english_hyphen_and_spaces() -> None:
    raw = "Cross-platform desktop applica-\ntion for Linux\nWayland environments.\n"
    res = clean_official_document_text(raw)
    assert res.cleaned_text == "Cross-platform desktop application for Linux Wayland environments."


def test_clean_preserves_short_numbered_heading_before_body() -> None:
    raw = "为推进信创办公软件落\n地，请各科室认真核\n对清单。\n一、工作要求\n按时提交。\n"
    res = clean_official_document_text(raw)
    assert res.cleaned_text.splitlines() == [
        "为推进信创办公软件落地，请各科室认真核对清单。",
        "一、工作要求",
        "按时提交。",
    ]


@pytest.mark.parametrize(
    "amount, expected",
    [
        (0, "零元整"),
        ("0.00", "零元整"),
        ("12580.5", "壹万贰仟伍佰捌拾元伍角整"),
        ("12580.50", "壹万贰仟伍佰捌拾元伍角整"),
        ("10001", "壹万零壹元整"),
        ("100000000", "壹亿元整"),
        ("100500.05", "壹拾万零伍佰元零伍分"),
        ("0.05", "伍分"),
        ("0.58", "伍角捌分"),
        ("-320.4", "负叁佰贰拾元肆角整"),
        ("￥1,234.56元", "壹仟贰佰叁拾肆元伍角陆分"),
    ],
)
def test_number_to_rmb_upper(amount, expected: str) -> None:
    assert number_to_rmb_upper(amount) == expected


def test_number_to_rmb_upper_invalid() -> None:
    with pytest.raises(ValueError):
        number_to_rmb_upper("abc")


def test_desensitize_and_stats() -> None:
    sample = (
        "联系人：张三，手机号 13812345678，身份证 11010119900101123X，"
        "收款银行卡 6222021234567890123。"
    )
    masked, counts = desensitize_text(sample)
    assert "138****5678" in masked
    assert "110101********123X" in masked
    assert "6222 **** **** 0123" in masked
    assert counts == {"id_card": 1, "mobile": 1, "bank_card": 1}

    st = analyze_text_stats("信创办公\nHello 2026")
    assert st["cjk_chars"] == 4
    assert st["english_words"] == 2
    assert st["lines"] == 2

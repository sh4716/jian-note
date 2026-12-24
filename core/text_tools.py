"""Pure-offline text utilities: PDF/OFD official doc wash, RMB uppercase, desensitization, stats."""

from __future__ import annotations

import re
from dataclasses import dataclass
from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
from typing import Dict, List, Tuple


@dataclass
class WashResult:
    cleaned_text: str
    original_lines: int
    cleaned_lines: int
    merged_breaks: int
    removed_spaces: int
    original_chars: int
    cleaned_chars: int


# Characters that indicate a CJK / Chinese character or Chinese punctuation
_CJK_CHAR_RE = re.compile(r"[\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff]")
_CJK_OR_PUNCT_RE = re.compile(
    r"[\u4e00-\u9fff\u3400-\u4dbf\uf900-\ufaff"
    r"\u3000-\u303f\uff00-\uffef“”‘’—…·《》【】（）〔〕「」『』]"
)

# Sentence terminal punctuation (Chinese + English)
_TERMINAL_END_RE = re.compile(
    r"(?:[。！？；：.!?:…]|[。！？；：.!?][”’\"'）)\]】》」』]+)$"
)

# Chinese official document section/list/heading starters
_NEW_PARAGRAPH_START_RE = re.compile(
    r"^(?:"
    r"[一二三四五六七八九十百千]+[、.]"  # 一、 二、
    r"|[（(][一二三四五六七八九十百千]+[）)]"  # （一）
    r"|\d{1,3}[、.．](?!\d)"  # 1. 1、 (avoid matching 2026.05 or 3.14)
    r"|[（(]\d{1,3}[）)]"  # （1） (1)
    r"|[①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳]"
    r"|第[一二三四五六七八九十百千\d]+[条章款项节部分篇]"
    r"|(?:附件|主送|抄送|印发|签发|联系人|联系电话|特此通知|特此报告|特此函告|此致|敬礼|妥否|各有关|各科室|各单位|各部门)"
    r"|[•●▪▫■□◆◇★☆\-–—\*]\s+"
    r")"
)

_ZERO_WIDTH_RE = re.compile(r"[\u200b\u200c\u200d\u2060\ufeff]")
_MULTI_SPACE_RE = re.compile(r"[ \t\u00a0]+")
_CJK_INNER_SPACE_RE = re.compile(
    r"(?<=[\u4e00-\u9fff，。！？；：、（）《》【】“”‘’])"
    r"[ \t]+"
    r"(?=[\u4e00-\u9fff，。！？；：、（）《》【】“”‘’])"
)


def _is_cjk_boundary(left: str, right: str) -> bool:
    if not left or not right:
        return False
    return bool(_CJK_OR_PUNCT_RE.match(left[-1]) or _CJK_OR_PUNCT_RE.match(right[0]))


def _looks_like_standalone_title(line: str, next_raw: str, next_stripped: str) -> bool:
    """Heuristic for short centered/header lines in official documents."""
    if not line or len(line) > 32:
        return False
    if line[-1] in "，,、；;—-":
        return False
    # Standalone short Level-1 official document heading (e.g. "一、工作要求", "第一章 总则")
    if (
        len(line) <= 18
        and not any(ch in line for ch in "，,；;。！？!?")
        and re.match(
            r"^(?:[一二三四五六七八九十百千]+[、.]|第[一二三四五六七八九十百千\d]+[章条节部分篇])",
            line,
        )
    ):
        return True
    if re.search(r"^(?:关于.+的(?:通知|意见|决定|报告|请示|批复|函|方案|办法|公告|通报))$", line):
        return True
    if re.search(r"^(?:\d{4}年\d{1,2}月\d{1,2}日)$", line):
        return True
    if _NEW_PARAGRAPH_START_RE.match(next_stripped):
        return True
    if next_raw.startswith(("\u3000\u3000", "    ", "\t")):
        return True
    return False


def _join_lines(left: str, right: str) -> str:
    """Join two wrapped lines intelligently for mixed Chinese/English text."""
    left_s = left.rstrip()
    right_s = right.lstrip()
    if not left_s:
        return right_s
    if not right_s:
        return left_s
    # Repair English word hyphenation across line breaks (e.g. "informa-\ntion")
    if (
        len(left_s) >= 2
        and left_s[-1] == "-"
        and left_s[-2].isascii()
        and left_s[-2].isalpha()
        and right_s[0].isascii()
        and right_s[0].isalpha()
    ):
        return left_s[:-1] + right_s
    if _is_cjk_boundary(left_s, right_s):
        return left_s + right_s
    return f"{left_s} {right_s}"


def clean_official_document_text(
    text: str,
    *,
    compact_cjk_spaces: bool = False,
    preserve_blank_line_between_paragraphs: bool = False,
) -> WashResult:
    """
    PDF / OFD 公文一键洗稿:
    1. 去除零宽字符与异常空白，统一换行符。
    2. 智能合并 PDF/OFD 复制产生的多余软断行，保留真实段落结构与公文编号层级。
    3. 去除首尾多余空格和连续空行。
    """
    original_chars = len(text)
    if not text:
        return WashResult("", 0, 0, 0, 0, 0, 0)

    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    normalized = _ZERO_WIDTH_RE.sub("", normalized)
    raw_lines = normalized.split("\n")
    original_lines = len(raw_lines)

    paragraphs: List[str] = []
    current_para = ""
    merged_breaks = 0
    saw_blank_line = False

    for idx, raw_line in enumerate(raw_lines):
        # Detect explicit paragraph indentation before stripping
        has_indent = raw_line.startswith(("\u3000\u3000", "    ", "\t", "\u3000 "))
        stripped = raw_line.replace("\u00a0", " ").strip(" \t\u3000")
        stripped = _MULTI_SPACE_RE.sub(" ", stripped)
        if compact_cjk_spaces:
            stripped = _CJK_INNER_SPACE_RE.sub("", stripped)

        if not stripped:
            if current_para:
                paragraphs.append(current_para)
                current_para = ""
            saw_blank_line = True
            continue

        if not current_para:
            current_para = stripped
            saw_blank_line = False
            continue

        # Decide whether `stripped` starts a new paragraph or continues `current_para`
        prev_raw = raw_lines[idx - 1]
        prev_stripped = prev_raw.replace("\u00a0", " ").strip(" \t\u3000")

        starts_new = False
        if saw_blank_line:
            starts_new = True
        elif has_indent:
            starts_new = True
        elif _NEW_PARAGRAPH_START_RE.match(stripped):
            starts_new = True
        elif _TERMINAL_END_RE.search(prev_stripped):
            starts_new = True
        elif _looks_like_standalone_title(prev_stripped, raw_line, stripped):
            starts_new = True

        if starts_new:
            paragraphs.append(current_para)
            current_para = stripped
        else:
            current_para = _join_lines(current_para, stripped)
            merged_breaks += 1
        saw_blank_line = False

    if current_para:
        paragraphs.append(current_para)

    separator = "\n\n" if preserve_blank_line_between_paragraphs else "\n"
    cleaned = separator.join(paragraphs).strip()

    orig_ws = sum(1 for ch in text if ch in " \t\u00a0\u3000")
    clean_ws = sum(1 for ch in cleaned if ch in " \t\u00a0\u3000")
    removed_spaces = max(0, orig_ws - clean_ws)

    return WashResult(
        cleaned_text=cleaned,
        original_lines=original_lines,
        cleaned_lines=len(cleaned.splitlines()) if cleaned else 0,
        merged_breaks=merged_breaks,
        removed_spaces=removed_spaces,
        original_chars=original_chars,
        cleaned_chars=len(cleaned),
    )


# ----------------------------------------------------------------------
# RMB Uppercase Conversion (人民币金额大写转换)
# ----------------------------------------------------------------------
_CN_NUMS = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"]
_CN_INT_UNITS = ["", "拾", "佰", "仟"]
_CN_SECTION_UNITS = ["", "万", "亿", "万亿"]


def _convert_four_digits(num: int) -> str:
    """Convert an integer 0..9999 to Chinese financial uppercase."""
    if num == 0:
        return ""
    result: List[str] = []
    zero_pending = False
    for unit_idx in range(3, -1, -1):
        divisor = 10 ** unit_idx
        digit = (num // divisor) % 10
        if digit == 0:
            if result:
                zero_pending = True
        else:
            if zero_pending:
                result.append("零")
                zero_pending = False
            result.append(_CN_NUMS[digit] + _CN_INT_UNITS[unit_idx])
    return "".join(result)


def number_to_rmb_upper(amount: str | int | float | Decimal) -> str:
    """
    Convert numeric amount to standard Chinese financial RMB uppercase.
    Examples:
        12580.5 -> '壹万贰仟伍佰捌拾元伍角整'
        10001   -> '壹万零壹元整'
        0.05    -> '伍分'
        0       -> '零元整'
    """
    raw = str(amount).strip()
    raw = raw.replace(",", "").replace("，", "").replace("￥", "").replace("¥", "").replace("元", "").strip()
    if not raw:
        raise ValueError("请输入有效的金额数字")
    try:
        dec = Decimal(raw)
    except InvalidOperation as exc:
        raise ValueError(f"无法识别为有效数字：{amount}") from exc

    if dec.is_nan() or dec.is_infinite():
        raise ValueError("金额不能为 NaN 或无穷大")

    negative = dec < 0
    dec = abs(dec).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)

    if dec >= Decimal("10000000000000000"):  # >= 10^16
        raise ValueError("金额超出转换上限（最大支持 9999 万亿）")

    total_cents = int((dec * 100).to_integral_value(rounding=ROUND_HALF_UP))
    if total_cents == 0:
        return "零元整"

    yuan = total_cents // 100
    jiao = (total_cents % 100) // 10
    fen = total_cents % 10

    parts: List[str] = []
    if negative:
        parts.append("负")

    if yuan > 0:
        sections: List[int] = []
        tmp = yuan
        while tmp > 0:
            sections.append(tmp % 10000)
            tmp //= 10000

        int_str_parts: List[str] = []
        need_zero = False
        for idx in range(len(sections) - 1, -1, -1):
            sec = sections[idx]
            if sec == 0:
                if int_str_parts:
                    need_zero = True
                continue
            sec_text = _convert_four_digits(sec)
            if int_str_parts and (need_zero or sec < 1000):
                int_str_parts.append("零")
            int_str_parts.append(sec_text + _CN_SECTION_UNITS[idx])
            need_zero = (sec % 10 == 0)

        parts.append("".join(int_str_parts) + "元")

    if jiao == 0 and fen == 0:
        parts.append("整")
    elif jiao > 0 and fen == 0:
        parts.append(f"{_CN_NUMS[jiao]}角整")
    elif jiao == 0 and fen > 0:
        if yuan > 0:
            parts.append(f"零{_CN_NUMS[fen]}分")
        else:
            parts.append(f"{_CN_NUMS[fen]}分")
    else:
        parts.append(f"{_CN_NUMS[jiao]}角{_CN_NUMS[fen]}分")

    return "".join(parts)


# ----------------------------------------------------------------------
# Sensitive Information Desensitization (敏感信息一键脱敏)
# ----------------------------------------------------------------------
# 18-digit Chinese Resident ID Card
_ID_CARD_RE = re.compile(
    r"(?<!\d)([1-9]\d{5}(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3}[\dXx])(?!\d)"
)
# Mainland China 11-digit mobile phone
_MOBILE_RE = re.compile(r"(?<!\d)(1[3-9]\d{9})(?!\d)")
# Bank card 16-19 digits (plain or space-grouped)
_BANK_CARD_RE = re.compile(r"(?<!\d)((?:[3456]\d{3})[\s\-]?(?:\d{4}[\s\-]?){2,3}\d{1,4})(?!\d)")


def desensitize_text(text: str) -> Tuple[str, Dict[str, int]]:
    """Mask ID cards, mobile numbers, and bank cards locally with ****."""
    counts = {"id_card": 0, "mobile": 0, "bank_card": 0}

    def _mask_id(match: re.Match[str]) -> str:
        val = match.group(1)
        counts["id_card"] += 1
        return f"{val[:6]}********{val[-4:]}"

    def _mask_bank(match: re.Match[str]) -> str:
        raw = match.group(1)
        digits = re.sub(r"[\s\-]", "", raw)
        if not (16 <= len(digits) <= 19):
            return raw
        counts["bank_card"] += 1
        return f"{digits[:4]} **** **** {digits[-4:]}"

    def _mask_mobile(match: re.Match[str]) -> str:
        val = match.group(1)
        counts["mobile"] += 1
        return f"{val[:3]}****{val[-4:]}"

    # Order matters: ID cards (18 digits) first, then bank cards (16-19 digits), then mobiles (11 digits)
    result = _ID_CARD_RE.sub(_mask_id, text)
    result = _BANK_CARD_RE.sub(_mask_bank, result)
    result = _MOBILE_RE.sub(_mask_mobile, result)
    return result, counts


def analyze_text_stats(text: str) -> Dict[str, int]:
    """Return offline character/word/line/paragraph statistics."""
    if not text:
        return {
            "total_chars": 0,
            "non_space_chars": 0,
            "cjk_chars": 0,
            "english_words": 0,
            "lines": 0,
            "paragraphs": 0,
        }
    lines = text.splitlines()
    paragraphs = [ln for ln in lines if ln.strip()]
    return {
        "total_chars": len(text),
        "non_space_chars": sum(1 for c in text if not c.isspace()),
        "cjk_chars": len(_CJK_CHAR_RE.findall(text)),
        "english_words": len(re.findall(r"[A-Za-z0-9_]+", text)),
        "lines": len(lines),
        "paragraphs": len(paragraphs),
    }

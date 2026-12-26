//! Pure-offline text utilities:
//! - PDF / OFD official document wash
//! - RMB financial uppercase conversion (exact decimal precision)
//! - Sensitive information desensitization (ID card, mobile, bank card)
//! - Offline word/character/line/paragraph statistics
//! - Markdown todo checklist parse / serialize & reminder summary

use crate::core::database::NoteItem;
use regex::Regex;
use rust_decimal::prelude::*;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WashResult {
    pub cleaned_text: String,
    pub original_lines: usize,
    pub cleaned_lines: usize,
    pub merged_breaks: usize,
    pub removed_spaces: usize,
    pub original_chars: usize,
    pub cleaned_chars: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesensitizeCounts {
    pub id_card: usize,
    pub mobile: usize,
    pub bank_card: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextStats {
    pub total_chars: usize,
    pub non_space_chars: usize,
    pub cjk_chars: usize,
    pub english_words: usize,
    pub lines: usize,
    pub paragraphs: usize,
}

fn is_cjk_char(ch: char) -> bool {
    matches!(ch, '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{f900}'..='\u{faff}')
}

fn is_cjk_or_punct(ch: char) -> bool {
    is_cjk_char(ch)
        || matches!(ch, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
        || "“”‘’—…·《》【】（）〔〕「」『』".contains(ch)
}

fn is_cjk_space_boundary(ch: char) -> bool {
    matches!(ch, '\u{4e00}'..='\u{9fff}')
        || "，。！？；：、（）《》【】“”‘’".contains(ch)
}

fn terminal_end_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:[。！？；：.!?:…]|[。！？；：.!?][”’\x22'\x29\)\]】》」』]+)$").unwrap()
    })
}

fn new_para_start_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:[一二三四五六七八九十百千]+[、.]|[（(][一二三四五六七八九十百千]+[）)]|[（(]\d{1,3}[）)]|[①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳]|第[一二三四五六七八九十百千\d]+[条章款项节部分篇]|(?:附件|主送|抄送|印发|签发|联系人|联系电话|特此通知|特此报告|特此函告|此致|敬礼|妥否|各有关|各科室|各单位|各部门)|[•●▪▫■□◆◇★☆\-–—\*]\s+)",
        )
        .unwrap()
    })
}

fn numbered_list_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Matches `1. `, `1、` while caller checks next char is NOT a digit (avoiding 2026.05 or 3.14)
    RE.get_or_init(|| Regex::new(r"^\d{1,3}[、.．]").unwrap())
}

fn level1_heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[一二三四五六七八九十百千]+[、.]|第[一二三四五六七八九十百千\d]+[章条节部分篇])")
            .unwrap()
    })
}

fn doc_title_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^关于.+的(?:通知|意见|决定|报告|请示|批复|函|方案|办法|公告|通报)$").unwrap()
    })
}

fn doc_date_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}年\d{1,2}月\d{1,2}日$").unwrap())
}

fn multi_space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[ \t\u{00a0}]+").unwrap())
}

fn english_word_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Za-z0-9_]+").unwrap())
}

fn matches_new_paragraph_start(s: &str) -> bool {
    if new_para_start_re().is_match(s) {
        return true;
    }
    if let Some(m) = numbered_list_prefix_re().find(s) {
        let after = &s[m.end()..];
        if !after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

fn is_cjk_boundary(left: &str, right: &str) -> bool {
    let l = left.chars().last();
    let r = right.chars().next();
    match (l, r) {
        (Some(lc), Some(rc)) => is_cjk_or_punct(lc) || is_cjk_or_punct(rc),
        _ => false,
    }
}

fn looks_like_standalone_title(line: &str, next_raw: &str, next_stripped: &str) -> bool {
    let char_len = line.chars().count();
    if char_len == 0 || char_len > 32 {
        return false;
    }
    if let Some(last) = line.chars().last()
        && "，,、；;—-".contains(last)
    {
        return false;
    }
    if char_len <= 18
        && !line.chars().any(|c| "，,；;。！？!?".contains(c))
        && level1_heading_re().is_match(line)
    {
        return true;
    }
    if doc_title_re().is_match(line) || doc_date_re().is_match(line) {
        return true;
    }
    if matches_new_paragraph_start(next_stripped) {
        return true;
    }
    if next_raw.starts_with("\u{3000}\u{3000}")
        || next_raw.starts_with("    ")
        || next_raw.starts_with('\t')
    {
        return true;
    }
    false
}

fn join_lines(left: &str, right: &str) -> String {
    let left_s = left.trim_end();
    let right_s = right.trim_start();
    if left_s.is_empty() {
        return right_s.to_string();
    }
    if right_s.is_empty() {
        return left_s.to_string();
    }
    // Repair English word hyphenation across line breaks (e.g. "informa-\ntion")
    let mut left_chars = left_s.chars().rev();
    if let (Some('-'), Some(prev_ch), Some(next_ch)) = (
        left_chars.next(),
        left_chars.next(),
        right_s.chars().next(),
    ) && prev_ch.is_ascii_alphabetic()
        && next_ch.is_ascii_alphabetic()
    {
        let prefix = &left_s[..left_s.len() - 1];
        return format!("{prefix}{right_s}");
    }
    if is_cjk_boundary(left_s, right_s) {
        format!("{left_s}{right_s}")
    } else {
        format!("{left_s} {right_s}")
    }
}

fn compact_cjk_inner_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if (chars[i] == ' ' || chars[i] == '\t') && i > 0 {
            let mut j = i;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if j < chars.len()
                && is_cjk_space_boundary(chars[i - 1])
                && is_cjk_space_boundary(chars[j])
            {
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn strip_zero_width(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}'))
        .collect()
}

fn strip_line_edges(s: &str) -> String {
    s.replace('\u{00a0}', " ")
        .trim_matches(|c| matches!(c, ' ' | '\t' | '\u{3000}'))
        .to_string()
}

/// PDF / OFD 公文一键洗稿
pub fn clean_official_document_text(
    text: &str,
    compact_cjk_spaces: bool,
    preserve_blank_line_between_paragraphs: bool,
) -> WashResult {
    let original_chars = text.chars().count();
    if text.is_empty() {
        return WashResult {
            cleaned_text: String::new(),
            original_lines: 0,
            cleaned_lines: 0,
            merged_breaks: 0,
            removed_spaces: 0,
            original_chars: 0,
            cleaned_chars: 0,
        };
    }

    let normalized = strip_zero_width(&text.replace("\r\n", "\n").replace('\r', "\n"));
    let raw_lines: Vec<&str> = normalized.split('\n').collect();
    let original_lines = raw_lines.len();

    let mut paragraphs: Vec<String> = Vec::new();
    let mut current_para = String::new();
    let mut merged_breaks: usize = 0;
    let mut saw_blank_line = false;

    for (idx, raw_line) in raw_lines.iter().enumerate() {
        let has_indent = raw_line.starts_with("\u{3000}\u{3000}")
            || raw_line.starts_with("    ")
            || raw_line.starts_with('\t')
            || raw_line.starts_with("\u{3000} ");

        let mut stripped = strip_line_edges(raw_line);
        stripped = multi_space_re().replace_all(&stripped, " ").into_owned();
        if compact_cjk_spaces {
            stripped = compact_cjk_inner_spaces(&stripped);
        }

        if stripped.is_empty() {
            if !current_para.is_empty() {
                paragraphs.push(std::mem::take(&mut current_para));
            }
            saw_blank_line = true;
            continue;
        }

        if current_para.is_empty() {
            current_para = stripped;
            saw_blank_line = false;
            continue;
        }

        let prev_stripped = strip_line_edges(raw_lines[idx - 1]);
        let starts_new = saw_blank_line
            || has_indent
            || matches_new_paragraph_start(&stripped)
            || terminal_end_re().is_match(&prev_stripped)
            || looks_like_standalone_title(&prev_stripped, raw_line, &stripped);

        if starts_new {
            paragraphs.push(std::mem::take(&mut current_para));
            current_para = stripped;
        } else {
            current_para = join_lines(&current_para, &stripped);
            merged_breaks += 1;
        }
        saw_blank_line = false;
    }

    if !current_para.is_empty() {
        paragraphs.push(current_para);
    }

    let sep = if preserve_blank_line_between_paragraphs {
        "\n\n"
    } else {
        "\n"
    };
    let cleaned = paragraphs.join(sep).trim().to_string();

    let orig_ws = text
        .chars()
        .filter(|c| matches!(c, ' ' | '\t' | '\u{00a0}' | '\u{3000}'))
        .count();
    let clean_ws = cleaned
        .chars()
        .filter(|c| matches!(c, ' ' | '\t' | '\u{00a0}' | '\u{3000}'))
        .count();
    let removed_spaces = orig_ws.saturating_sub(clean_ws);
    let cleaned_lines = if cleaned.is_empty() {
        0
    } else {
        cleaned.lines().count()
    };
    let cleaned_chars = cleaned.chars().count();

    WashResult {
        cleaned_text: cleaned,
        original_lines,
        cleaned_lines,
        merged_breaks,
        removed_spaces,
        original_chars,
        cleaned_chars,
    }
}

// ----------------------------------------------------------------------
// RMB Uppercase Conversion (人民币金额大写转换)
// ----------------------------------------------------------------------
const CN_NUMS: [&str; 10] = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
const CN_INT_UNITS: [&str; 4] = ["", "拾", "佰", "仟"];
const CN_SECTION_UNITS: [&str; 4] = ["", "万", "亿", "万亿"];

fn convert_four_digits(num: u64) -> String {
    if num == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut zero_pending = false;
    for unit_idx in (0..4).rev() {
        let divisor = 10u64.pow(unit_idx as u32);
        let digit = ((num / divisor) % 10) as usize;
        if digit == 0 {
            if !result.is_empty() {
                zero_pending = true;
            }
        } else {
            if zero_pending {
                result.push_str("零");
                zero_pending = false;
            }
            result.push_str(CN_NUMS[digit]);
            result.push_str(CN_INT_UNITS[unit_idx]);
        }
    }
    result
}

pub fn number_to_rmb_upper(amount: &str) -> Result<String, String> {
    let raw = amount
        .trim()
        .replace([',', '，', '￥', '¥'], "")
        .replace('元', "");
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("请输入有效的金额数字".to_string());
    }
    let dec = Decimal::from_str(raw)
        .or_else(|_| Decimal::from_scientific(raw))
        .map_err(|_| format!("无法识别为有效数字：{amount}"))?;

    let negative = dec.is_sign_negative();
    let rounded = dec
        .abs()
        .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);

    let max_limit = Decimal::from(10_000_000_000_000_000i64); // 10^16
    if rounded >= max_limit {
        return Err("金额超出转换上限（最大支持 9999 万亿）".to_string());
    }

    let cents_dec = (rounded * Decimal::from(100))
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    let total_cents = cents_dec
        .to_u128()
        .ok_or_else(|| "金额超出转换范围".to_string())?;

    if total_cents == 0 {
        return Ok("零元整".to_string());
    }

    let yuan = (total_cents / 100) as u64;
    let jiao = ((total_cents % 100) / 10) as usize;
    let fen = (total_cents % 10) as usize;

    let mut out = String::new();
    if negative {
        out.push('负');
    }

    if yuan > 0 {
        let mut sections: Vec<u64> = Vec::new();
        let mut tmp = yuan;
        while tmp > 0 {
            sections.push(tmp % 10000);
            tmp /= 10000;
        }

        let mut int_str = String::new();
        let mut need_zero = false;
        for idx in (0..sections.len()).rev() {
            let sec = sections[idx];
            if sec == 0 {
                if !int_str.is_empty() {
                    need_zero = true;
                }
                continue;
            }
            let sec_text = convert_four_digits(sec);
            if !int_str.is_empty() && (need_zero || sec < 1000) {
                int_str.push('零');
            }
            int_str.push_str(&sec_text);
            int_str.push_str(CN_SECTION_UNITS[idx]);
            need_zero = sec % 10 == 0;
        }
        out.push_str(&int_str);
        out.push('元');
    }

    if jiao == 0 && fen == 0 {
        out.push('整');
    } else if jiao > 0 && fen == 0 {
        out.push_str(CN_NUMS[jiao]);
        out.push_str("角整");
    } else if jiao == 0 && fen > 0 {
        if yuan > 0 {
            out.push('零');
        }
        out.push_str(CN_NUMS[fen]);
        out.push('分');
    } else {
        out.push_str(CN_NUMS[jiao]);
        out.push('角');
        out.push_str(CN_NUMS[fen]);
        out.push('分');
    }

    Ok(out)
}

// ----------------------------------------------------------------------
// Sensitive Information Desensitization (敏感信息一键脱敏)
// ----------------------------------------------------------------------
fn id_card_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"[1-9]\d{5}(?:19|20)\d{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12]\d|3[01])\d{3}[\dXx]")
            .unwrap()
    })
}

fn bank_card_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[3456]\d{3}[\s\-]?(?:\d{4}[\s\-]?){2,3}\d{1,4}").unwrap())
}

fn mobile_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"1[3-9]\d{9}").unwrap())
}

fn has_digit_neighbor(text: &str, start: usize, end: usize) -> bool {
    let prev_is_digit = text[..start]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_digit());
    let next_is_digit = text[end..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit());
    prev_is_digit || next_is_digit
}

fn replace_non_digit_bounded<F>(text: &str, re: &Regex, mut replacer: F) -> String
where
    F: FnMut(&str) -> Option<String>,
{
    let mut out = String::with_capacity(text.len());
    let mut last_end = 0;
    for m in re.find_iter(text) {
        if has_digit_neighbor(text, m.start(), m.end()) {
            continue;
        }
        if let Some(replacement) = replacer(m.as_str()) {
            out.push_str(&text[last_end..m.start()]);
            out.push_str(&replacement);
            last_end = m.end();
        }
    }
    out.push_str(&text[last_end..]);
    out
}

pub fn desensitize_text(text: &str) -> (String, DesensitizeCounts) {
    let mut counts = DesensitizeCounts::default();

    // 1. 18-digit Resident ID card first
    let step1 = replace_non_digit_bounded(text, id_card_re(), |val| {
        if val.len() == 18 {
            counts.id_card += 1;
            Some(format!("{}********{}", &val[..6], &val[14..]))
        } else {
            None
        }
    });

    // 2. 16-19 digit bank card
    let step2 = replace_non_digit_bounded(&step1, bank_card_re(), |raw| {
        let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
        if (16..=19).contains(&digits.len()) {
            counts.bank_card += 1;
            Some(format!(
                "{} **** **** {}",
                &digits[..4],
                &digits[digits.len() - 4..]
            ))
        } else {
            None
        }
    });

    // 3. 11-digit mobile number
    let step3 = replace_non_digit_bounded(&step2, mobile_re(), |val| {
        if val.len() == 11 {
            counts.mobile += 1;
            Some(format!("{}****{}", &val[..3], &val[7..]))
        } else {
            None
        }
    });

    (step3, counts)
}

pub fn analyze_text_stats(text: &str) -> TextStats {
    if text.is_empty() {
        return TextStats::default();
    }
    let lines: Vec<&str> = text.lines().collect();
    let paragraphs = lines.iter().filter(|ln| !ln.trim().is_empty()).count();
    TextStats {
        total_chars: text.chars().count(),
        non_space_chars: text.chars().filter(|c| !c.is_whitespace()).count(),
        cjk_chars: text.chars().filter(|c| is_cjk_char(*c)).count(),
        english_words: english_word_re().find_iter(text).count(),
        lines: lines.len(),
        paragraphs,
    }
}

// ----------------------------------------------------------------------
// Todo Markdown helpers & reminder summary
// ----------------------------------------------------------------------
pub fn parse_todo_markdown(text: &str) -> Vec<(bool, String)> {
    let mut items = Vec::new();
    for raw in text.lines() {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        if let Some(rest) = s
            .strip_prefix("- [x] ")
            .or_else(|| s.strip_prefix("- [X] "))
            .or_else(|| s.strip_prefix("* [x] "))
            .or_else(|| s.strip_prefix("* [X] "))
        {
            items.push((true, rest.to_string()));
        } else if let Some(rest) = s
            .strip_prefix("- [ ] ")
            .or_else(|| s.strip_prefix("* [ ] "))
        {
            items.push((false, rest.to_string()));
        } else if matches!(s, "- [x]" | "- [X]") {
            items.push((true, String::new()));
        } else if s == "- [ ]" {
            items.push((false, String::new()));
        } else {
            items.push((false, s.to_string()));
        }
    }
    items
}

pub fn serialize_todo_markdown(items: &[(bool, String)]) -> String {
    let mut lines = Vec::new();
    for (checked, text) in items {
        let clean = text.replace('\n', " ");
        let clean = clean.trim();
        if clean.is_empty() {
            continue;
        }
        let mark = if *checked { 'x' } else { ' ' };
        lines.push(format!("- [{mark}] {clean}"));
    }
    lines.join("\n")
}

pub fn summarize_note_for_alert(note: &NoteItem) -> String {
    if note.note_type == "todo" {
        let parsed = parse_todo_markdown(&note.content);
        let total = parsed.len();
        let unchecked: Vec<String> = parsed
            .into_iter()
            .filter(|(checked, txt)| !checked && !txt.trim().is_empty())
            .map(|(_, txt)| format!("[ ] {}", txt.trim()))
            .collect();
        if !unchecked.is_empty() {
            let mut shown: Vec<String> = unchecked.iter().take(5).cloned().collect();
            if unchecked.len() > 5 {
                shown.push(format!("... 等共 {} 项未完成待办", unchecked.len()));
            }
            return shown.join("\n");
        }
        return if total > 0 {
            "待办事项已全部完成".to_string()
        } else {
            "（空待办清单）".to_string()
        };
    }

    let lines: Vec<&str> = note
        .content
        .lines()
        .map(str::trim)
        .filter(|ln| !ln.is_empty())
        .collect();
    if lines.is_empty() {
        return "（无正文内容）".to_string();
    }
    let summary = lines.iter().take(4).copied().collect::<Vec<_>>().join("\n");
    if summary.chars().count() > 180 {
        let trunc: String = summary.chars().take(180).collect();
        format!("{trunc}…")
    } else if lines.len() > 4 {
        format!("{summary}\n…")
    } else {
        summary
    }
}

/// Strip basic HTML tags into plain text (for rich text clipboard fallback).
pub fn strip_html_to_plain(html: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = TAG_RE.get_or_init(|| Regex::new(r"(?s)<[^>]+>").unwrap());
    let no_tags = re.replace_all(html, "");
    no_tags
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_official_document_pdf_wash() {
        let raw = concat!(
            "关于开展2026年度信创办公软件\n",
            "专项调研的通知\n",
            "\n",
            "\u{3000}\u{3000}各有关单位：\n",
            "为深入推进党政机关国产化替代工\n",
            "作，全面掌握基层单位在银河麒麟与\n",
            "统信UOS环境下的实际使用需求。\n",
            "一、调研内容\n",
            "（一）桌面办公效率工具缺失情\n",
            "况及内网离线部署要求。\n",
            "1. 剪贴板历史与公文洗稿需求；\n",
            "2. 桌面便签与本地备份需求。\n",
            "\n",
            "\n",
            "附件：调研统计表.ofd  \n",
        );
        let res = clean_official_document_text(raw, false, false);
        let lines: Vec<&str> = res.cleaned_text.lines().collect();
        assert!(res.merged_breaks >= 3);
        assert!(lines.contains(&"各有关单位："));
        assert!(lines.contains(
            &"为深入推进党政机关国产化替代工作，全面掌握基层单位在银河麒麟与统信UOS环境下的实际使用需求。"
        ));
        assert!(lines.contains(&"一、调研内容"));
        assert!(lines.contains(&"（一）桌面办公效率工具缺失情况及内网离线部署要求。"));
        assert!(lines.contains(&"1. 剪贴板历史与公文洗稿需求；"));
        assert!(lines.contains(&"附件：调研统计表.ofd"));
    }

    #[test]
    fn test_clean_english_hyphen_and_spaces() {
        let raw = "Cross-platform desktop applica-\ntion for Linux\nWayland environments.\n";
        let res = clean_official_document_text(raw, false, false);
        assert_eq!(
            res.cleaned_text,
            "Cross-platform desktop application for Linux Wayland environments."
        );
    }

    #[test]
    fn test_clean_preserves_short_numbered_heading_before_body() {
        let raw = "为推进信创办公软件落\n地，请各科室认真核\n对清单。\n一、工作要求\n按时提交。\n";
        let res = clean_official_document_text(raw, false, false);
        let lines: Vec<&str> = res.cleaned_text.lines().collect();
        assert_eq!(
            lines,
            vec![
                "为推进信创办公软件落地，请各科室认真核对清单。",
                "一、工作要求",
                "按时提交。",
            ]
        );
    }

    #[test]
    fn test_number_to_rmb_upper_cases() {
        let cases = [
            ("0", "零元整"),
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
        ];
        for (inp, exp) in cases {
            assert_eq!(number_to_rmb_upper(inp).unwrap(), exp, "input={inp}");
        }
        assert!(number_to_rmb_upper("abc").is_err());
    }

    #[test]
    fn test_desensitize_and_stats() {
        let sample = "联系人：张三，手机号 13812345678，身份证 11010119900101123X，收款银行卡 6222021234567890123。";
        let (masked, counts) = desensitize_text(sample);
        assert!(masked.contains("138****5678"));
        assert!(masked.contains("110101********123X"));
        assert!(masked.contains("6222 **** **** 0123"));
        assert_eq!(
            counts,
            DesensitizeCounts {
                id_card: 1,
                mobile: 1,
                bank_card: 1
            }
        );

        let st = analyze_text_stats("信创办公\nHello 2026");
        assert_eq!(st.cjk_chars, 4);
        assert_eq!(st.english_words, 2);
        assert_eq!(st.lines, 2);
    }
}

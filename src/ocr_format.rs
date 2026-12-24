use crate::ocr::{is_cjk_char, is_cjk_punct};
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartFormatKind {
    Prose,
    Code,
    Json,
    Table,
    List,
    Cjk,
}

impl SmartFormatKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Prose => "Prose",
            Self::Code => "Code",
            Self::Json => "JSON",
            Self::Table => "Key-Value",
            Self::List => "List",
            Self::Cjk => "CJK",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartFormatResult {
    pub text: String,
    pub kind: SmartFormatKind,
}

pub fn detect_kind(raw: &str) -> SmartFormatKind {
    let trimmed = raw.trim();
    if parse_ocr_json(trimmed).is_some() {
        return SmartFormatKind::Json;
    }
    classify_lines(trimmed, &trimmed.lines().collect::<Vec<_>>())
}

fn classify_lines(trimmed: &str, lines: &[&str]) -> SmartFormatKind {
    if looks_like_code(lines) {
        SmartFormatKind::Code
    } else if looks_like_list(lines) {
        SmartFormatKind::List
    } else if looks_like_key_value_table(lines) {
        SmartFormatKind::Table
    } else if has_significant_cjk(trimmed) {
        SmartFormatKind::Cjk
    } else {
        SmartFormatKind::Prose
    }
}

fn normalize_lines(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\r') {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            chars.next_if_eq(&'\n');
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

pub fn smart_format(raw: &str) -> SmartFormatResult {
    let normalized = normalize_lines(raw);
    let trimmed = normalized.trim();
    if let Some(value) = parse_ocr_json(trimmed)
        && let Ok(text) = serde_json::to_string_pretty(&value)
    {
        return SmartFormatResult {
            text,
            kind: SmartFormatKind::Json,
        };
    }

    let lines: Vec<_> = trimmed.lines().collect();
    let kind = classify_lines(trimmed, &lines);
    let text = match kind {
        SmartFormatKind::Code => format_code(&lines),
        SmartFormatKind::List => format_list(&lines),
        SmartFormatKind::Table => format_key_value_table(&lines),
        SmartFormatKind::Prose | SmartFormatKind::Cjk => format_prose(&lines),
        SmartFormatKind::Json => unreachable!(),
    };
    SmartFormatResult { text, kind }
}

pub fn format_preview(raw: &str) -> (String, Option<SmartFormatKind>, Option<&'static str>) {
    if raw.is_empty() {
        return (String::new(), None, None);
    }
    let normalized = normalize_lines(raw);
    let trimmed = normalized.trim();
    if let Some(value) = parse_ocr_json(trimmed)
        && let Ok(text) = serde_json::to_string_pretty(&value)
    {
        return (
            text,
            Some(SmartFormatKind::Json),
            Some(SmartFormatKind::Json.label()),
        );
    }
    let lines: Vec<_> = trimmed.lines().collect();
    let kind = classify_lines(trimmed, &lines);
    if kind == SmartFormatKind::Code {
        (format_code(&lines), Some(kind), Some(kind.label()))
    } else {
        (raw.to_owned(), Some(kind), None)
    }
}

fn normalize_quotes(text: &str) -> Cow<'_, str> {
    if !text.contains(['“', '”', '‘', '’']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|ch| match ch {
                '“' | '”' => '"',
                '‘' | '’' => '\'',
                _ => ch,
            })
            .collect(),
    )
}

fn parse_ocr_json(trimmed: &str) -> Option<serde_json::Value> {
    if !((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
    {
        return None;
    }
    let cleaned = normalize_quotes(trimmed);
    serde_json::from_str(&cleaned).ok().or_else(|| {
        let repaired = strip_trailing_json_commas(&cleaned);
        serde_json::from_str(&repaired).ok()
    })
}

fn strip_trailing_json_commas(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escaped = false;
    for (i, ch) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '"' {
            in_str = !in_str;
        } else if in_str && ch == '\\' {
            escaped = true;
        } else if !in_str && ch == ',' && input[i + 1..].trim_start().starts_with(['}', ']']) {
            continue;
        }
        out.push(ch);
    }
    out
}

pub fn join_single_line(raw: &str) -> String {
    let normalized = normalize_lines(raw);
    let mut out = String::with_capacity(raw.len());
    for line in normalized.lines() {
        let line = line.trim();
        if !line.is_empty() {
            append_joined_line(&mut out, &clean_inline_spacing(line));
        }
    }
    clean_punctuation_spacing(&out)
}

fn has_significant_cjk(text: &str) -> bool {
    let mut cjk = 0usize;
    let mut non_ws = 0usize;
    for ch in text.chars() {
        if !ch.is_whitespace() {
            non_ws += 1;
            if is_cjk_char(ch) {
                cjk += 1;
            }
        }
    }
    non_ws > 0 && (cjk * 4 >= non_ws)
}

fn cjk_neighbor(ch: char) -> bool {
    is_cjk_char(ch) || is_cjk_punct(ch)
}

fn clean_inline_spacing(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut space = false;
    for ch in line.chars() {
        if matches!(ch, ' ' | '\t') {
            space = true;
            continue;
        }
        if space
            && let Some(prev) = out.chars().next_back()
            && !(cjk_neighbor(prev) && cjk_neighbor(ch))
        {
            out.push(' ');
        }
        out.push(ch);
        space = false;
    }
    out
}

fn clean_punctuation_spacing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.ends_with(' ') && matches!(ch, ',' | '.' | '!' | '?' | ';' | ':' | ')' | ']') {
            let dot_token = ch == '.'
                && chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '.');
            if !dot_token {
                out.pop();
            }
        }
        out.push(ch);
    }
    out
}

fn append_joined_line(dst: &mut String, next: &str) {
    if dst.is_empty() {
        dst.push_str(next);
        return;
    }

    if dst.ends_with('-')
        && !dst.ends_with("--")
        && let Some(before_hyphen) = dst.chars().rev().nth(1)
        && before_hyphen.is_ascii_alphabetic()
        && next.chars().next().is_some_and(|c| c.is_ascii_lowercase())
    {
        dst.pop();
        dst.push_str(next);
        return;
    }

    if !(dst.chars().next_back().is_some_and(cjk_neighbor)
        && next.chars().next().is_some_and(cjk_neighbor))
    {
        dst.push(' ');
    }
    dst.push_str(next);
}

fn looks_like_code(lines: &[&str]) -> bool {
    let mut count = 0;
    let mut signals = 0;
    for line in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        count += 1;
        if line.ends_with(['{', '}', ';']) {
            signals += 1;
        }
        if ["=>", "::", "->", "==", "!=", "&&", "||"]
            .iter()
            .any(|op| line.contains(op))
        {
            signals += 1;
        }
        if [
            "fn ", "pub ", "let ", "const ", "use ", "import ", "export ", "def ", "class ",
            "return ", "if ", "for ", "while ", "match ", "//", "#[", "SELECT ", "cargo ", "npm ",
            "git ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        {
            signals += 1;
        }
        if line.starts_with('"') && line.contains("\":") {
            signals += 1;
        }
        if signals >= 2 {
            return true;
        }
    }
    count == 1 && signals == 1
}

fn format_code(lines: &[&str]) -> String {
    let has_original_indent = lines
        .iter()
        .any(|l| l.starts_with([' ', '\t']) && !l.trim().is_empty());
    let has_braces = lines.iter().any(|l| l.contains('{') && !l.contains('}'));
    let auto_indent_braces = !has_original_indent && has_braces;
    let mut out = String::new();
    let mut prev_blank = false;
    let mut brace_depth: usize = 0;

    for raw in lines {
        let line = raw.trim_end();
        if line.is_empty() {
            prev_blank = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if prev_blank { "\n\n" } else { "\n" });
        }
        prev_blank = false;
        let body = line.trim_start();
        let cleaned = clean_code_line_spacing(&clean_inline_spacing(&normalize_quotes(body)));
        if auto_indent_braces {
            let leading_closes = cleaned
                .chars()
                .take_while(|c| matches!(c, '}' | ')' | ']'))
                .count();
            brace_depth = brace_depth.saturating_sub(leading_closes);
            out.extend(std::iter::repeat_n(' ', 4 * brace_depth));
            let (opens, closes) = count_braces(&cleaned);
            brace_depth = brace_depth
                .saturating_add(opens)
                .saturating_sub(closes.saturating_sub(leading_closes));
        } else {
            out.push_str(&line[..line.len() - body.len()]);
        }
        out.push_str(&cleaned);
    }
    out
}

fn clean_code_line_spacing(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if matches!(ch, '"' | '\'' | '`') {
            out.push(ch);
            let mut escaped = false;
            for quoted in chars.by_ref() {
                out.push(quoted);
                if !escaped && quoted == ch {
                    break;
                }
                escaped = !escaped && quoted == '\\';
            }
            continue;
        }
        let rest = chars.as_str();
        if ch == ' '
            && let Some(tail) = rest.strip_prefix("::")
        {
            out.push_str("::");
            chars = tail.strip_prefix(' ').unwrap_or(tail).chars();
            continue;
        }
        if ch == ' ' && rest.starts_with([';', ',', ')', ']']) {
            continue;
        }
        if matches!(ch, '(' | '[') && rest.starts_with(' ') {
            chars.next();
        }
        out.push(ch);
    }
    out
}

fn count_braces(line: &str) -> (usize, usize) {
    let (mut opens, mut closes) = (0, 0);
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            continue;
        }
        match ch {
            '{' => opens += 1,
            '}' => closes += 1,
            _ => (),
        }
    }
    (opens, closes)
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return None;
    }
    let idx = trimmed.find(": ").or_else(|| {
        trimmed
            .find(':')
            .filter(|&p| p > 0 && p + 1 < trimmed.len() && !trimmed[p..].starts_with("://"))
    })?;
    let key = trimmed[..idx].trim();
    let val = trimmed[idx + 1..].trim();
    if key.is_empty()
        || val.is_empty()
        || key.chars().count() > 28
        || key.contains('.')
        || key.split_whitespace().count() > 4
    {
        return None;
    }
    Some((key, val))
}

fn looks_like_key_value_table(lines: &[&str]) -> bool {
    let mut count = 0usize;
    let mut pairs = 0;
    for line in lines.iter().filter(|line| !line.trim().is_empty()) {
        count += 1;
        pairs += usize::from(split_key_value(line).is_some());
    }
    pairs >= 2 && pairs * 2 >= count
}

fn format_key_value_table(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
    {
        if !out.is_empty() {
            out.push('\n');
        }
        let value = if let Some((key, value)) = split_key_value(line) {
            out.push_str(&clean_inline_spacing(key));
            out.push_str(": ");
            value
        } else {
            line
        };
        out.push_str(&clean_punctuation_spacing(&clean_inline_spacing(value)));
    }
    out
}

struct ListItem<'a> {
    number: Option<&'a str>,
    body: &'a str,
}

impl ListItem<'_> {
    fn append_marker(&self, out: &mut String) {
        if let Some(number) = self.number {
            out.push_str(number);
            out.push_str(". ");
        } else {
            out.push_str("- ");
        }
    }
}

fn parse_list_prefix(trimmed: &str) -> Option<ListItem<'_>> {
    for bullet in ["· ", "▸ ", "- ", "* ", "•", "▪", "◦"] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            let rest = rest.trim_start();
            if !rest.is_empty() {
                return Some(ListItem {
                    number: None,
                    body: rest,
                });
            }
        }
    }
    let bytes = trimmed.as_bytes();
    let mut digits = 0;
    while digits < bytes.len() && digits < 3 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0
        && digits + 1 < bytes.len()
        && (bytes[digits] == b'.' || bytes[digits] == b')')
        && bytes[digits + 1] == b' '
    {
        let rest = trimmed[digits + 2..].trim_start();
        if !rest.is_empty() {
            return Some(ListItem {
                number: Some(&trimmed[..digits]),
                body: rest,
            });
        }
    }
    None
}

fn looks_like_list(lines: &[&str]) -> bool {
    lines
        .iter()
        .filter(|l| parse_list_prefix(l.trim()).is_some())
        .nth(1)
        .is_some()
}

fn format_list(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
    {
        if let Some(item) = parse_list_prefix(line) {
            if !out.is_empty() {
                out.push('\n');
            }
            item.append_marker(&mut out);
            out.push_str(&clean_punctuation_spacing(&clean_inline_spacing(item.body)));
        } else {
            append_joined_line(
                &mut out,
                &clean_punctuation_spacing(&clean_inline_spacing(line)),
            );
        }
    }
    out
}

fn flush_paragraph(out: &mut String, current: &mut String) {
    if current.is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&clean_punctuation_spacing(current));
    current.clear();
}

fn format_prose(lines: &[&str]) -> String {
    let mut out = String::new();
    let mut current = String::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            flush_paragraph(&mut out, &mut current);
            continue;
        }
        let cleaned = clean_inline_spacing(trimmed);
        if let Some(item) = parse_list_prefix(&cleaned) {
            flush_paragraph(&mut out, &mut current);
            item.append_marker(&mut current);
            current.push_str(item.body);
            continue;
        }
        if !current.is_empty()
            && current.chars().nth(42).is_none()
            && !current.ends_with(['.', '!', '?', ':', '。', '！', '？', '：'])
            && !current.contains([',', '，'])
            && cleaned.chars().nth(45).is_some()
        {
            flush_paragraph(&mut out, &mut current);
        }
        append_joined_line(&mut current, &cleaned);
    }
    flush_paragraph(&mut out, &mut current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_borrows_lf_and_preserves_mixed_breaks() {
        assert!(matches!(normalize_lines("a\nb"), Cow::Borrowed(_)));
        assert_eq!(normalize_lines("a\r\nb\rc\r\r\n"), "a\nb\nc\n\n");
        assert_eq!(join_single_line("a\rb\r\nc"), "a b c");
        assert_eq!(smart_format("1) one\r2. two").text, "1. one\n2. two");
    }

    #[test]
    fn json_repair_respects_escaped_quotes_and_commas_in_strings() {
        let raw = r#"{"text":"say \",}", "list":[1, 2, ],}"#;
        assert_eq!(detect_kind(raw), SmartFormatKind::Json);
        let result = smart_format(raw);
        assert_eq!(result.kind, SmartFormatKind::Json);
        assert_eq!(parse_ocr_json(&result.text).unwrap()["text"], "say \",}");
        assert_ne!(detect_kind("[x,]"), SmartFormatKind::Json);
    }

    #[test]
    fn spacing_preserves_dot_tokens_and_quoted_operators() {
        assert_eq!(join_single_line("see .env ... !"), "see .env ...!");
        assert_eq!(join_single_line("你 《 书 》 好 — 你"), "你《书》好 — 你");
        assert_eq!(
            clean_code_line_spacing(r#"a :: b( "x :: y" ) ;"#),
            r#"a::b("x :: y");"#
        );
    }

    #[test]
    fn smart_format_unwraps_prose_and_dehyphenates() {
        let raw = "Reticle captures your entire desk-\ntop with zero white flash , and\nlets you edit OCR text cleanly .\n\nSecond paragraph starts here.";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Prose);
        assert_eq!(
            res.text,
            "Reticle captures your entire desktop with zero white flash, and lets you edit OCR text cleanly.\n\nSecond paragraph starts here."
        );
    }

    #[test]
    fn smart_format_removes_windows_ocr_cjk_spaces() {
        let raw = "你 好 世 界 ， 今 天 天 气\n真 不 错 ！";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Cjk);
        assert_eq!(res.text, "你好世界，今天天气真不错！");
    }

    #[test]
    fn smart_format_preserves_code_lines_and_normalizes_smart_quotes() {
        let raw = "fn greet() {\n    let msg = “hello”;\n    println!(“{}”, msg);\n}";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Code);
        assert_eq!(
            res.text,
            "fn greet() {\n    let msg = \"hello\";\n    println!(\"{}\", msg);\n}"
        );
    }

    #[test]
    fn smart_format_normalizes_bullets_and_joins_wrapped_list_items() {
        let raw = "• First item that wraps\nonto the second line\n• Second item\n• Third item";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::List);
        assert_eq!(
            res.text,
            "- First item that wraps onto the second line\n- Second item\n- Third item"
        );
    }

    #[test]
    fn join_single_line_collapses_wrapped_command_or_cjk() {
        let raw = "cargo clippy --all-targets\n  -- -D warnings";
        assert_eq!(
            join_single_line(raw),
            "cargo clippy --all-targets -- -D warnings"
        );
        assert_eq!(join_single_line("你 好\n世 界"), "你好世界");
    }

    #[test]
    fn smart_format_pretty_prints_json_with_curly_quotes_and_trailing_commas() {
        let raw = r#"{“mode”: “byok”, “port”: 8080, “ok”: true,}"#;
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Json);
        assert!(res.text.contains("  \"mode\": \"byok\","));
        assert!(res.text.contains("  \"port\": 8080"));
        assert!(res.text.contains("  \"ok\": true"));
    }

    #[test]
    fn smart_format_auto_indents_flattened_code_and_fixes_operator_spacing() {
        let raw = "fn main() {\nlet x = std :: env :: args( );\nprintln!( “hi” , x ) ;\n}";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Code);
        assert_eq!(
            res.text,
            "fn main() {\n    let x = std::env::args();\n    println!(\"hi\", x);\n}"
        );
    }

    #[test]
    fn smart_format_detects_key_value_metadata_blocks() {
        let raw = "Host : api.openrouter.ai\nStatus : 200 OK\nLatency : 142 ms";
        let res = smart_format(raw);
        assert_eq!(res.kind, SmartFormatKind::Table);
        assert_eq!(
            res.text,
            "Host: api.openrouter.ai\nStatus: 200 OK\nLatency: 142 ms"
        );
    }
}

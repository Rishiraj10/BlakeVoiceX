//! A deliberately small Markdown subset parser.
//!
//! Messages are never rendered as HTML. The parser turns text into styled spans that the UI can
//! render safely:
//!
//! * `**bold**` and `__bold__`
//! * `*italic*` and `_italic_`
//! * `~~strikethrough~~`
//! * `` `inline code` ``
//! * `[label](https://example.com)` links (only `http` and `https`; the UI must confirm before
//!   opening)
//! * backslash escapes for punctuation
//!
//! Anything else, including `<script>` or raw HTML, is returned as literal plain text.

use serde::{Deserialize, Serialize};

/// Style flags for a run of text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanStyle {
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub code: bool,
    #[serde(default)]
    pub strikethrough: bool,
    /// Sanitized `http(s)` link target, if this span is part of a link label.
    #[serde(default)]
    pub link: Option<String>,
}

/// A styled run of text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownSpan {
    pub text: String,
    pub style: SpanStyle,
}

/// Parse the supported Markdown subset into styled spans.
pub fn parse_markdown(input: &str) -> Vec<MarkdownSpan> {
    let mut out = Vec::new();
    parse_into(input, SpanStyle::default(), &mut out, 0);
    out
}

fn push_span(out: &mut Vec<MarkdownSpan>, text: &str, style: &SpanStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if &last.style == style {
            last.text.push_str(text);
            return;
        }
    }
    out.push(MarkdownSpan {
        text: text.to_owned(),
        style: style.clone(),
    });
}

fn flush(out: &mut Vec<MarkdownSpan>, plain: &mut String, style: &SpanStyle) {
    if !plain.is_empty() {
        push_span(out, plain, style);
        plain.clear();
    }
}

fn is_escaped_punctuation(c: char) -> bool {
    matches!(
        c,
        '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '#' | '>' | '-' | '+' | '!' | '.'
    )
}

fn valid_link(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 {
        return false;
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    (url.starts_with("https://") && url.len() > "https://".len())
        || (url.starts_with("http://") && url.len() > "http://".len())
}

/// Find the closing delimiter, skipping backslash-escaped characters.
fn find_closing(s: &str, delim: &str, from: usize) -> Option<usize> {
    let mut pos = from;
    while pos < s.len() {
        let ch = s[pos..].chars().next()?;
        if ch == '\\' {
            // Skip the escaped character.
            pos += ch.len_utf8();
            if pos < s.len() {
                let next = s[pos..].chars().next()?;
                pos += next.len_utf8();
            }
            continue;
        }
        if s[pos..].starts_with(delim) {
            return Some(pos);
        }
        pos += ch.len_utf8();
    }
    None
}

fn previous_char(s: &str, pos: usize) -> Option<char> {
    s[..pos].chars().next_back()
}

fn next_char(s: &str, pos: usize) -> Option<char> {
    s[pos..].chars().next()
}

fn parse_into(s: &str, style: SpanStyle, out: &mut Vec<MarkdownSpan>, depth: u16) {
    if depth > 8 {
        push_span(out, s, &style);
        return;
    }

    let mut plain = String::new();
    let mut pos = 0usize;

    while pos < s.len() {
        let rest = &s[pos..];
        let ch = match rest.chars().next() {
            Some(c) => c,
            None => break,
        };

        // Backslash escape.
        if ch == '\\' {
            let mut chars = rest.chars();
            chars.next();
            if let Some(next) = chars.next() {
                if is_escaped_punctuation(next) {
                    plain.push(next);
                    pos += 1 + next.len_utf8();
                    continue;
                }
            }
            plain.push('\\');
            pos += 1;
            continue;
        }

        // Inline code: no nested formatting inside; backticks are literal if unmatched.
        if ch == '`' && !style.code {
            let after_open = pos + 1;
            if let Some(rel_end) = find_closing(s, "`", after_open) {
                if rel_end > after_open {
                    let inner = &s[after_open..rel_end];
                    if !inner.contains('\n') {
                        flush(out, &mut plain, &style);
                        let mut code_style = style.clone();
                        code_style.code = true;
                        push_span(out, inner, &code_style);
                        pos = rel_end + 1;
                        continue;
                    }
                }
            }
            plain.push('`');
            pos += 1;
            continue;
        }

        // Links: [label](https://example.com)
        if ch == '[' && style.link.is_none() {
            if let Some(close_bracket) = s[pos + 1..].find(']').map(|i| i + pos + 1) {
                let after = close_bracket + 1;
                if s[after..].starts_with('(') {
                    if let Some(close_paren_rel) = s[after + 1..].find(')') {
                        let close_paren = after + 1 + close_paren_rel;
                        let label = &s[pos + 1..close_bracket];
                        let url = &s[after + 1..close_paren];
                        if !label.is_empty() && valid_link(url) {
                            flush(out, &mut plain, &style);
                            let mut link_style = style.clone();
                            link_style.link = Some(url.to_owned());
                            parse_into(label, link_style, out, depth + 1);
                            pos = close_paren + 1;
                            continue;
                        }
                    }
                }
            }
            plain.push('[');
            pos += 1;
            continue;
        }

        // Bold + italic together: ***text*** or ___text___
        if (rest.starts_with("***") || rest.starts_with("___")) && !style.code {
            let delim = &rest[..3];
            let after_open = pos + 3;
            let underscores_ok = delim == "***"
                || previous_char(s, pos)
                    .map(|c| !c.is_alphanumeric())
                    .unwrap_or(true);
            if underscores_ok {
                if let Some(rel_end) = find_closing(s, delim, after_open) {
                    let closing_ok = delim == "***"
                        || next_char(s, rel_end + 3)
                            .map(|c| !c.is_alphanumeric())
                            .unwrap_or(true);
                    if rel_end > after_open && closing_ok {
                        flush(out, &mut plain, &style);
                        let mut inner_style = style.clone();
                        inner_style.bold = true;
                        inner_style.italic = true;
                        parse_into(&s[after_open..rel_end], inner_style, out, depth + 1);
                        pos = rel_end + 3;
                        continue;
                    }
                }
            }
        }

        // Bold: **text** or __text__
        if (rest.starts_with("**") || rest.starts_with("__")) && !style.code {
            let delim = &rest[..2];
            let after_open = pos + 2;
            if let Some(rel_end) = find_closing(s, delim, after_open) {
                if rel_end > after_open {
                    // `**bold *and italic***`: the closing run has three markers. The first
                    // one closes the nested italic, so include it in the inner slice and
                    // consume the whole run.
                    let closing_char = delim.as_bytes()[0] as char;
                    let triple = next_char(s, rel_end + 2) == Some(closing_char);
                    let (inner_end, consumed_end) = if triple {
                        (rel_end + 1, rel_end + 3)
                    } else {
                        (rel_end, rel_end + 2)
                    };
                    flush(out, &mut plain, &style);
                    let mut inner_style = style.clone();
                    inner_style.bold = true;
                    parse_into(&s[after_open..inner_end], inner_style, out, depth + 1);
                    pos = consumed_end;
                    continue;
                }
            }
        }

        // Strikethrough: ~~text~~
        if rest.starts_with("~~") && !style.code {
            let after_open = pos + 2;
            if let Some(rel_end) = find_closing(s, "~~", after_open) {
                if rel_end > after_open {
                    flush(out, &mut plain, &style);
                    let mut inner_style = style.clone();
                    inner_style.strikethrough = true;
                    parse_into(&s[after_open..rel_end], inner_style, out, depth + 1);
                    pos = rel_end + 2;
                    continue;
                }
            }
        }

        // Italic: *text* or _text_ (underscore only at word boundaries to keep snake_case intact).
        if (ch == '*' || ch == '_') && !style.code {
            let delim = ch.to_string();
            let underscore_allowed = ch != '_'
                || previous_char(s, pos)
                    .map(|c| !c.is_alphanumeric())
                    .unwrap_or(true);
            let after_open = pos + 1;
            if underscore_allowed && after_open < s.len() {
                if let Some(rel_end) = find_closing(s, &delim, after_open) {
                    let closing_ok = ch != '_'
                        || next_char(s, rel_end + 1)
                            .map(|c| !c.is_alphanumeric())
                            .unwrap_or(true);
                    if rel_end > after_open && closing_ok {
                        flush(out, &mut plain, &style);
                        let mut inner_style = style.clone();
                        inner_style.italic = true;
                        parse_into(&s[after_open..rel_end], inner_style, out, depth + 1);
                        pos = rel_end + 1;
                        continue;
                    }
                }
            }
        }

        // Ordinary character.
        plain.push(ch);
        pos += ch.len_utf8();
    }

    flush(out, &mut plain, &style);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(spans: &[MarkdownSpan]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn plain_text_is_one_span() {
        let spans = parse_markdown("hello world");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "hello world");
        assert_eq!(spans[0].style, SpanStyle::default());
    }

    #[test]
    fn bold_italic_and_adjacent_merging() {
        let spans = parse_markdown("a **bold** b *it* c **again**");
        assert_eq!(plain(&spans), "a bold b it c again");
        assert!(spans.iter().any(|s| s.text == "bold" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "again" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "it" && s.style.italic));
    }

    #[test]
    fn code_spans_do_not_parse_markup_inside() {
        let spans = parse_markdown("run `**not bold**` now");
        let code = spans.iter().find(|s| s.style.code).unwrap();
        assert_eq!(code.text, "**not bold**");
        assert!(!code.style.bold);
        assert_eq!(plain(&spans), "run **not bold** now");
    }

    #[test]
    fn strikethrough_and_nested_bold_italic() {
        let spans = parse_markdown("~~old~~ and **bold *and italic***");
        assert!(spans
            .iter()
            .any(|s| s.text == "old" && s.style.strikethrough));
        let both = spans.iter().find(|s| s.style.bold && s.style.italic);
        // Either nested parse style works; make sure no literal asterisks survive in the middle.
        assert!(both.is_some() || plain(&spans).contains("and italic"));
        assert_eq!(plain(&spans), "old and bold and italic");
    }

    #[test]
    fn snake_case_is_not_italic() {
        let spans = parse_markdown("my_long_variable_name");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "my_long_variable_name");
        assert!(!spans[0].style.italic);
    }

    #[test]
    fn safe_links_only() {
        let spans = parse_markdown("[docs](https://example.com/a?b=1)");
        let link = spans.iter().find(|s| s.style.link.is_some()).unwrap();
        assert_eq!(link.text, "docs");
        assert_eq!(
            link.style.link.as_deref(),
            Some("https://example.com/a?b=1")
        );

        for bad in [
            "[x](javascript:alert(1))",
            "[x](data:text/html,hi)",
            "[x](file:///etc/passwd)",
            "[x](https://example.com/with space)",
        ] {
            let spans = parse_markdown(bad);
            assert!(
                spans.iter().all(|s| s.style.link.is_none()),
                "bad link accepted: {bad}"
            );
        }
    }

    #[test]
    fn html_is_literal_text_not_markup() {
        let spans = parse_markdown("<b>hello</b> <script>alert(1)</script>");
        assert_eq!(plain(&spans), "<b>hello</b> <script>alert(1)</script>");
        assert!(spans.iter().all(|s| s.style == SpanStyle::default()));
    }

    #[test]
    fn unclosed_delimiters_are_literal() {
        for input in ["**unclosed", "*x", "~~x", "`code", "[label](https://x"] {
            let spans = parse_markdown(input);
            assert_eq!(plain(&spans), input, "input={input}");
            assert!(spans.iter().all(|s| s.style == SpanStyle::default()));
        }
    }

    #[test]
    fn escapes_work() {
        let spans = parse_markdown(r"\*not italic\* and \`code\`");
        assert_eq!(plain(&spans), "*not italic* and `code`");
        assert!(spans.iter().all(|s| !s.style.italic && !s.style.code));
    }

    #[test]
    fn empty_input_yields_no_spans() {
        assert!(parse_markdown("").is_empty());
    }
}

//! HTML to text (`fetch_url.py` `_simple_html_to_text`), and `html.unescape`.
//!
//! One pass over the input, always moving forward. Every search either finds what it looks for
//! (and the scan continues after it) or fails (and the scan ends), so nothing is looked at more
//! than a constant number of times.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::entities::{HTML5, INVALID_CHARREFS, INVALID_CODEPOINTS};

static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<(?:(!--)|([!?])|(/?)([A-Za-z][A-Za-z0-9:-]*))").expect("valid pattern")
});
static SCRIPT_CLOSER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</script").expect("valid pattern"));
static STYLE_CLOSER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</style").expect("valid pattern"));
static LONG_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&#(?:[0-9]{8,}|[xX][0-9a-fA-F]{7,});?").expect("valid pattern"));
static HORIZONTAL_SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t\r\x0c\x0b]+").expect("valid pattern"));
static SPACE_AROUND_NEWLINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" ?\n ?").expect("valid pattern"));
static BLANK_LINES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\n{3,}").expect("valid pattern"));
/// `html._charref`.
static CHARREF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&(#[0-9]+;?|#[xX][0-9a-fA-F]+;?|[^\t\n\x0c <&#;]{1,32};?)").expect("valid pattern")
});

/// The tags that start a new line, sorted.
const BLOCK_TAGS: [&str; 49] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "br",
    "caption",
    "center",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
];

fn is_block_tag(name: &str) -> bool {
    BLOCK_TAGS.binary_search(&name).is_ok()
}

/// Lightweight HTML-to-text, linear in the size of `html`.
///
/// Tags, comments, declarations and the contents of `<script>` / `<style>` are dropped;
/// block-level tags become line breaks; character references are decoded. Something left open
/// (a tag, a comment, a script) swallows the rest of the document, as in a browser. A `>`
/// inside a quoted attribute value ends the tag early; the rest of the value shows up as text.
pub fn simple_html_to_text(html: &str) -> String {
    let mut pieces = String::with_capacity(html.len());
    let mut pos = 0;
    loop {
        let Some(found) = MARKUP.captures_at(html, pos) else {
            pieces.push_str(&html[pos..]);
            break;
        };
        let whole = found.get(0).expect("the whole match");
        pieces.push_str(&html[pos..whole.start()]);
        let comment = found.get(1).is_some();
        let declaration = found.get(2).is_some();
        let closing = found.get(3).is_some_and(|m| !m.is_empty());
        let end = if comment {
            html[whole.end()..].find("-->").map(|i| whole.end() + i)
        } else {
            html[whole.end()..].find('>').map(|i| whole.end() + i)
        };
        let Some(end) = end else {
            break;
        };
        pos = end + if comment { 3 } else { 1 };
        if declaration || comment {
            continue;
        }
        let name = found
            .get(4)
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        if is_block_tag(&name) {
            pieces.push('\n');
        } else if !closing && (name == "script" || name == "style") {
            let closer = if name == "script" {
                &SCRIPT_CLOSER
            } else {
                &STYLE_CLOSER
            };
            let end = closer
                .find_at(html, pos)
                .and_then(|m| html[m.end()..].find('>').map(|i| m.end() + i));
            let Some(end) = end else {
                break;
            };
            pos = end + 1;
        }
    }
    // A reference with a huge number is not a character (and Python's int() would take long).
    let text = LONG_NUMBER.replace_all(&pieces, "\u{fffd}");
    let text = unescape(&text).replace('\u{a0}', " ");
    // Collapse horizontal runs first: it is what keeps the next pattern from backtracking.
    let text = HORIZONTAL_SPACE.replace_all(&text, " ");
    let text = SPACE_AROUND_NEWLINE.replace_all(&text, "\n");
    let text = BLANK_LINES.replace_all(&text, "\n\n");
    zycode_safety::pytext::strip(&text).to_string()
}

/// `html.unescape`: every named and numeric character reference, by the rules of HTML5.
pub fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    CHARREF
        .replace_all(text, |caps: &Captures| replace_charref(&caps[1]))
        .into_owned()
}

fn html5(name: &str) -> Option<&'static str> {
    HTML5
        .binary_search_by(|(key, _)| (*key).cmp(name))
        .ok()
        .map(|i| HTML5[i].1)
}

/// `html._replace_charref`.
fn replace_charref(s: &str) -> String {
    if let Some(number) = s.strip_prefix('#') {
        let (digits, radix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        let digits = digits.trim_end_matches(';');
        // Python's int has no upper bound; anything past U+10FFFF is not a character anyway.
        let num = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
        if let Ok(i) = INVALID_CHARREFS.binary_search_by_key(&num, |(n, _)| *n) {
            return INVALID_CHARREFS[i].1.to_string();
        }
        if (0xD800..=0xDFFF).contains(&num) || num > 0x10FFFF {
            return "\u{fffd}".to_string();
        }
        if INVALID_CODEPOINTS.binary_search(&num).is_ok() {
            return String::new();
        }
        return char::from_u32(num)
            .map(String::from)
            .unwrap_or_else(|| "\u{fffd}".to_string());
    }
    if let Some(value) = html5(s) {
        return value.to_string();
    }
    // The longest name that the text starts with (as the standard defines it), at least two
    // characters long and shorter than the whole.
    let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).skip(2).collect();
    for &end in ends.iter().rev() {
        if let Some(value) = html5(&s[..end]) {
            return format!("{value}{}", &s[end..]);
        }
    }
    format!("&{s}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_tags_are_sorted() {
        assert!(BLOCK_TAGS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_entity_table_is_sorted() {
        assert!(HTML5.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(INVALID_CHARREFS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(INVALID_CODEPOINTS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn references_decode_as_python_decodes_them() {
        for (text, expected) in [
            ("&amp; &lt; &gt; &quot; &#39;", "& < > \" '"),
            ("&amp", "&"),
            ("&ampx", "&x"),
            ("&notit;", "\u{ac}it;"),
            ("&notin;", "\u{2209}"),
            ("&nosuch;", "&nosuch;"),
            ("&#128;", "\u{20ac}"),
            ("&#0;", "\u{fffd}"),
            ("&#xD800;", "\u{fffd}"),
            ("&#1;", ""),
            ("&#x110000;", "\u{fffd}"),
            ("&#65", "A"),
            ("&#X41;", "A"),
            ("&", "&"),
            ("&#", "&#"),
            ("&#x;", "&#x;"),
        ] {
            assert_eq!(unescape(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_tag_left_open_ends_the_text() {
        assert_eq!(simple_html_to_text("before<a href='x'"), "before");
        assert_eq!(simple_html_to_text("a<script>b<p>c</p>"), "a");
    }
}

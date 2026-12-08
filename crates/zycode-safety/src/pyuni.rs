//! The Unicode facts of Python that the rules use, so that a command is read as `pi-python`
//! reads it. The tables come from Python (`scripts/gen_pyuni_tables.py`). Lower case and NFKC
//! come from Rust (`str::to_lowercase`, `unicode-normalization`): they can differ from Python
//! only for characters that a newer Unicode version added.

use unicode_normalization::UnicodeNormalization;

use crate::pyuni_tables::{
    ALPHA, CASEFOLD, DECIMAL, DIGIT_ONLY, FORMAT, IGNORECASE_ASCII, NONPRINTABLE, SPACE,
};

fn in_table(table: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `unicodedata.category(c) == "Cf"`.
pub(crate) fn is_format(c: char) -> bool {
    in_table(FORMAT, c)
}

/// `unicodedata.category(c) == "Cc"`.
pub(crate) fn is_control(c: char) -> bool {
    matches!(c as u32, 0..=0x1F | 0x7F..=0x9F)
}

/// `str.isspace()` of one character; also `\s` of `re`.
pub(crate) fn is_space(c: char) -> bool {
    in_table(SPACE, c)
}

/// `str.isprintable()` of one character: not of the categories `Cc Cf Cs Co Cn Zl Zp Zs`,
/// or the space.
pub(crate) fn is_printable(c: char) -> bool {
    !in_table(NONPRINTABLE, c)
}

/// `str.strip()` with no argument: the characters of `str.isspace()` off both ends.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `str.isdecimal()` of one character; also `\d` of `re`.
pub(crate) fn is_decimal(c: char) -> bool {
    in_table(DECIMAL, c)
}

/// `str.isdigit()` of a string: not empty, and each character a digit.
pub(crate) fn is_digit_str(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| is_decimal(c) || in_table(DIGIT_ONLY, c))
}

/// The value of a decimal digit (each `Nd` run starts at its zero and is ten long, which the
/// generator checks).
pub(crate) fn decimal_value(c: char) -> Option<u32> {
    let cp = c as u32;
    DECIMAL
        .iter()
        .find(|&&(lo, hi)| lo <= cp && cp <= hi)
        .map(|&(lo, _)| (cp - lo) % 10)
}

/// `str.isalpha()` of one character.
pub(crate) fn is_alpha(c: char) -> bool {
    in_table(ALPHA, c)
}

/// `text` as a pattern of ASCII letters with `re.IGNORECASE` reads it: each character that
/// matches an ASCII letter becomes that letter in lower case. Every other character stays, so
/// a pattern in lower case with no flag then matches as Python's does with the flag.
pub(crate) fn ignorecase_ascii(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_ascii_lowercase()
            } else {
                IGNORECASE_ASCII
                    .iter()
                    .find(|(k, _)| *k == c)
                    .map_or(c, |(_, letter)| *letter)
            }
        })
        .collect()
}

/// The ranges of a table as the inside of a class of the `regex` crate (`\x{30}-\x{39}...`).
fn class_body(table: &[(u32, u32)]) -> String {
    table
        .iter()
        .map(|&(lo, hi)| format!("\\x{{{lo:X}}}-\\x{{{hi:X}}}"))
        .collect()
}

/// The inside of a class for `\d` of Python's `re`.
pub(crate) fn re_digit() -> String {
    class_body(DECIMAL)
}

/// Whether `text` has a character of `\s`.
pub(crate) fn has_space(text: &str) -> bool {
    text.chars().any(is_space)
}

/// `str.lower()`.
pub(crate) fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// `str.casefold()`.
pub(crate) fn casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match CASEFOLD.binary_search_by(|(k, _)| k.cmp(&c)) {
            Ok(at) => out.push_str(CASEFOLD[at].1),
            Err(_) => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// `unicodedata.normalize("NFKC", text)`.
pub(crate) fn nfkc(text: &str) -> String {
    text.nfkc().collect()
}

/// A number as `float()` reads the text of `(\d+(?:\.\d*)?|\.\d+)`: any decimal digit counts.
pub(crate) fn decimal_number(text: &str) -> Option<f64> {
    let ascii: String = text
        .chars()
        .map(|c| match c {
            '.' => Some('.'),
            c => decimal_value(c).and_then(|v| char::from_digit(v, 10)),
        })
        .collect::<Option<String>>()?;
    ascii.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_answer_as_python_does() {
        assert!(is_format('\u{200B}') && is_format('\u{FEFF}') && !is_format('a'));
        assert!(
            is_space(' ') && is_space('\u{1C}') && is_space('\u{3000}') && !is_space('\u{200B}')
        );
        assert!(is_digit_str("12") && is_digit_str("²") && is_digit_str("٣") && !is_digit_str(""));
        assert!(!is_digit_str("1a"));
        assert_eq!(decimal_value('٣'), Some(3));
        assert_eq!(decimal_number("٣.5"), Some(3.5));
        assert_eq!(casefold("Straße"), "strasse");
        assert_eq!(casefold("ΣΑΣ"), "σασ");
        assert_eq!(lower("ΣΑΣ"), "σας");
        assert_eq!(nfkc("ＡＢ"), "AB");
        assert!(is_control('\u{1B}') && is_control('\u{85}') && !is_control(' '));
        assert!(is_alpha('a') && is_alpha('é') && !is_alpha('\u{2170}') && !is_alpha('1'));
        assert_eq!(ignorecase_ascii("ID_RSA\u{131}\u{17F}"), "id_rsais");
        let digit = regex::Regex::new(&format!("^[{}]+$", re_digit())).unwrap();
        assert!(digit.is_match("12٣") && !digit.is_match("²"));
    }
}

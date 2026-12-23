//! The name of a device. The device chooses it, and a terminal shows it, so the daemon does not
//! trust it (threat T8 of the design).

/// The most characters of a device name.
pub const MAX_NAME_CHARS: usize = 64;

/// `raw` as the daemon stores and shows it: with no control character and no character that
/// changes how the text around it looks (direction overrides, zero-width characters, line
/// separators), at most [`MAX_NAME_CHARS`] characters, and never empty.
pub fn clean_device_name(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_format(*c))
        .collect();
    let cut: String = kept.trim().chars().take(MAX_NAME_CHARS).collect();
    match cut.trim_end() {
        "" => "unnamed device".to_owned(),
        name => name.to_owned(),
    }
}

/// Unicode's format characters (category Cf) that a name can carry. The tag characters
/// (U+E0000 and up) are among them: they are invisible.
fn is_format(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn examples() {
        for (raw, clean) in [
            ("Pixel 9", "Pixel 9"),
            ("  小米 手机 ", "小米 手机"),
            ("a\u{1b}[31mred\u{7}", "a[31mred"),
            ("two\r\nlines", "two  lines"),
            ("gpj\u{202e}.exe", "gpj.exe"),
            ("", "unnamed device"),
            ("\u{200b}\n\u{0}", "unnamed device"),
        ] {
            assert_eq!(clean_device_name(raw), clean, "{raw:?}");
        }
    }

    #[test]
    fn a_name_of_64_characters_stays_and_the_65th_goes() {
        let full = "字".repeat(64);
        assert_eq!(clean_device_name(&full), full);
        assert_eq!(clean_device_name(&format!("{full}x")), full);
    }

    proptest! {
        #[test]
        fn a_clean_name_is_short_visible_and_stable(raw in any::<String>()) {
            let name = clean_device_name(&raw);
            prop_assert!(!name.is_empty());
            prop_assert!(name.chars().count() <= MAX_NAME_CHARS, "{name:?}");
            prop_assert!(!name.chars().any(char::is_control), "{name:?}");
            prop_assert_eq!(clean_device_name(&name), name.clone(), "cleaning twice changes it");
        }

        /// What the limits do not touch stays as the user wrote it.
        #[test]
        fn a_plain_name_is_not_changed(name in "[a-zA-Z0-9'()_-]([a-zA-Z0-9 '()_-]{0,62}[a-z])?") {
            prop_assert_eq!(clean_device_name(&name), name.clone());
        }
    }
}

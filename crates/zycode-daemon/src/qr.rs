//! The pairing link as a QR code. The daemon makes it, so that `zycode daemon pair` and the desktop
//! app show the same one without a library of their own.

use qrcodegen::{QrCode, QrCodeEcc};

/// The rows of the QR code of `text`: `1` is a dark square. Empty when `text` is too long for one.
pub(crate) fn rows(text: &str) -> Vec<String> {
    // Level M: a camera reads it with 15% of it hidden, by a reflection for example.
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else {
        return Vec::new();
    };
    let square = |x, y| if code.get_module(x, y) { '1' } else { '0' };
    let side = 0..code.size();
    let row = |y| side.clone().map(|x| square(x, y)).collect();
    side.clone().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_too_long_has_no_code_and_no_panic() {
        // Version 40 at level M holds 2,331 bytes (ISO/IEC 18004, table 7).
        assert_eq!(rows(&"a".repeat(2331)).len(), 177);
        assert!(rows(&"a".repeat(2332)).is_empty());
    }
}

use std::borrow::Cow;

/// Default wrap width for soft-wrapping (used by bash, task_output).
pub(crate) const DEFAULT_SOFT_WRAP_WIDTH: usize = 2_000;




/// Soft-wrap a long line by inserting newlines every `wrap_width` characters.
/// **All content is preserved** — nothing is discarded.
///
/// Returns `Cow::Borrowed` if the line is already within `wrap_width` (zero-copy).
///
/// This is the correct strategy for bash and task_output, where the total output
/// is already size-bounded (30KB) and the model benefits from seeing all of it.
/// The problem with long lines isn't size — it's that the model has no structure
/// to anchor on. Wrapping adds that structure without losing content.
pub(crate) fn soft_wrap_line(line: &str, wrap_width: usize) -> Cow<'_, str> {
    // Fast path: same byte-length optimization as truncate_line (see comment there).
    if line.len() <= wrap_width {
        return Cow::Borrowed(line);
    }
    let char_count = line.chars().count();
    if char_count <= wrap_width {
        return Cow::Borrowed(line);
    }
    let num_wraps = char_count.saturating_sub(1) / wrap_width;
    let mut result = String::with_capacity(line.len() + num_wraps);
    let mut chars_on_current_line = 0;
    for ch in line.chars() {
        if chars_on_current_line >= wrap_width {
            result.push('\n');
            chars_on_current_line = 0;
        }
        result.push(ch);
        chars_on_current_line += 1;
    }
    Cow::Owned(result)
}










/// Human-readable size in powers of 1024: integral bytes (`512 B`), one
/// decimal above (`1.5 MB`). Every output fits nine columns.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    const UNITS: &[&str] = &["KB", "MB", "GB", "TB", "PB"];
    let mut val = bytes as f64 / 1024.0;
    for unit in UNITS {
        if val < 1023.95 {
            return format!("{val:.1} {unit}");
        }
        val /= 1024.0;
    }
    format!("{val:.1} EB")
}

/// Apply soft-wrapping to every line in a multi-line string.
/// All content is preserved. Lines already within `wrap_width` are untouched.
pub(crate) fn soft_wrap_lines(text: &str, wrap_width: usize) -> String {
    let mut result = String::with_capacity(text.len() + 256);
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            result.push('\n');
        }
        match soft_wrap_line(line, wrap_width) {
            Cow::Borrowed(s) => result.push_str(s),
            Cow::Owned(s) => result.push_str(&s),
        }
    }
    if text.ends_with('\n') && !text.is_empty() {
        result.push('\n');
    }
    result
}





#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_scales_units() {
        let cases = [
            (0, "0 B"),
            (512, "512 B"),
            (1024, "1.0 KB"),
            (1536, "1.5 KB"),
            (1_048_575, "1.0 MB"),
            (1 << 50, "1.0 PB"),
            (u64::MAX, "16.0 EB"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(format_bytes(bytes), expected, "bytes = {bytes}");
        }
    }

    // ---- estimate_tokens ----





    // ---- truncate_line ----






    // ---- soft_wrap_line ----

    #[test]
    fn wrap_short_line_borrowed() {
        assert!(matches!(soft_wrap_line("hello", 2_000), Cow::Borrowed(_)));
    }

    #[test]
    fn wrap_preserves_all_content() {
        let line = "a".repeat(5_000);
        let r = soft_wrap_line(&line, 2_000);
        assert!(!r.contains("truncated"));
        let unwrapped: String = r.chars().filter(|c| *c != '\n').collect();
        assert_eq!(unwrapped.len(), 5_000);
    }

    #[test]
    fn wrap_inserts_newlines_correctly() {
        let line = "a".repeat(5_000);
        let r = soft_wrap_line(&line, 2_000);
        let lines: Vec<&str> = r.split('\n').collect();
        assert_eq!(lines.len(), 3); // 2000 + 2000 + 1000
        assert_eq!(lines[0].len(), 2_000);
        assert_eq!(lines[1].len(), 2_000);
        assert_eq!(lines[2].len(), 1_000);
    }

    #[test]
    fn wrap_utf8_safe() {
        let line = "😀".repeat(3_000);
        let r = soft_wrap_line(&line, 2_000);
        let lines: Vec<&str> = r.split('\n').collect();
        assert_eq!(lines[0].chars().count(), 2_000);
        assert_eq!(lines[1].chars().count(), 1_000);
    }

    // ---- truncate_str ----






    // ---- truncate_str_with_marker ----




    // ---- truncate_with_preview ----







    // ---- soft_wrap_lines ----

    #[test]
    fn wrap_lines_mixed() {
        let text = format!("short\n{}\nanother", "x".repeat(5_000));
        let result = soft_wrap_lines(&text, 2_000);
        let lines: Vec<&str> = result.split('\n').collect();
        assert_eq!(lines[0], "short");
        assert_eq!(lines[1].len(), 2_000); // first chunk of wrapped line
        assert_eq!(lines[4], "another");
        // Total content preserved
        let unwrapped: String = result.chars().filter(|c| *c != '\n').collect();
        let original: String = text.chars().filter(|c| *c != '\n').collect();
        assert_eq!(unwrapped, original);
    }

    #[test]
    fn wrap_lines_preserves_trailing_newline() {
        assert_eq!(soft_wrap_lines("hello\n", 2_000), "hello\n");
        assert_eq!(soft_wrap_lines("hello", 2_000), "hello");
    }

    // ---- truncate_front_and_back ----




    // ---- truncate_lines_to_char_budget ----




    // ---- floor_char_boundary / ceil_char_boundary ----







    // ---- truncate_middle ----





}

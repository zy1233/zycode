//! A long Markdown text in parts, one for each row of a list. The model writes at the end of the
//! text, so a phone draws only the last part again, whatever the length of the text is.

use std::ops::Range;

/// The longest part, in lines, and one more for the line that ends a code block. Only a table and
/// an indented text can be longer.
pub(super) const MAX_LINES: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    /// Markdown that is right without the other parts.
    pub text: String,
    /// The bytes of the whole text that it shows.
    pub source: Range<usize>,
}

/// A code block that is open.
#[derive(Clone, Copy)]
struct Fence<'a> {
    /// Its first line.
    opening: &'a str,
    /// The marks that close it.
    marks: &'a str,
}

impl<'a> Fence<'a> {
    fn opens(line: &'a str) -> Option<Self> {
        let text = line.trim();
        let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let marks = &text[..text.len() - text.trim_start_matches(mark).len()];
        // "```a```" is code in a line of text.
        let inline = mark == '`' && text[marks.len()..].contains('`');
        let opening = line.trim_end();
        (marks.len() >= 3 && !inline).then_some(Self { opening, marks })
    }

    fn closes(&self, line: &str) -> bool {
        let text = line.trim();
        text.starts_with(self.marks) && text.trim_start_matches(&self.marks[..1]).is_empty()
    }
}

/// `text` in parts: a paragraph, a list item or a code block each, and shorter ones for what is
/// longer than [`MAX_LINES`]. When text comes to the end, only the last part changes.
pub(super) fn parts(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    // The code block that is open before the line, and before the part.
    let (mut fence, mut before) = (None::<Fence<'_>>, None::<Fence<'_>>);
    let (mut start, mut at, mut lines) = (0, 0, 0);
    let mut blank = false;
    for line in text.split_inclusive('\n') {
        let is_blank = line.trim().is_empty();
        let closes = fence.is_some_and(|fence| fence.closes(line));
        let indented = line.starts_with([' ', '\t']);
        let long = lines >= MAX_LINES;
        let ends = match fence {
            // The end of the line can still make it the closing one.
            Some(_) => long && !closes && line.ends_with('\n'),
            // An indented line belongs to the list item before it. The rows of a table need its
            // first two lines.
            None => !is_blank && !indented && (blank || (long && !line.starts_with('|'))),
        };
        if ends && !text[start..at].trim().is_empty() {
            parts.push(part(text, start..at, before, fence));
            (start, lines, before) = (at, 0, fence);
        }
        match fence {
            Some(_) if closes => fence = None,
            Some(_) => {}
            None => fence = Fence::opens(line),
        }
        (blank, lines, at) = (is_blank, lines + 1, at + line.len());
    }
    if !text[start..].trim().is_empty() {
        // The code block that is still open needs no end: Markdown closes it with the text.
        parts.push(part(text, start..text.len(), before, None));
    }
    parts
}

fn part(text: &str, source: Range<usize>, opened: Option<Fence>, open: Option<Fence>) -> Part {
    let mut shown = String::new();
    if let Some(fence) = opened {
        shown.push_str(fence.opening);
        shown.push('\n');
    }
    shown.push_str(text[source.clone()].trim_end_matches(['\n', '\r']));
    if let Some(fence) = open {
        shown.push('\n');
        shown.push_str(fence.marks);
    }
    Part {
        text: shown,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn texts(text: &str) -> Vec<String> {
        parts(text).into_iter().map(|part| part.text).collect()
    }

    #[test]
    fn paragraphs_and_code_blocks_are_parts() {
        let text =
            "One\nstill one\n\n- a\n\n  more of a\n\n- b\n\n```rust\nfn a() {\n\n}\n```\nend\n";
        assert_eq!(
            texts(text),
            [
                "One\nstill one",
                "- a\n\n  more of a",
                "- b",
                "```rust\nfn a() {\n\n}\n```\nend",
            ]
        );
        assert_eq!(texts(""), [""; 0]);
        assert_eq!(texts("\n \n"), [""; 0]);
        assert_eq!(texts("\n\nfirst"), ["\n\nfirst"]);
        assert_eq!(texts("```a``` is\n\ntext"), ["```a``` is", "text"]);
    }

    /// Each part of a long code block is a code block of the same language.
    #[test]
    fn a_long_code_block_is_several() {
        let code: String = (0..150).map(|n| format!("line {n}\n")).collect();
        let shown = texts(&format!("~~~py\n{code}~~~\n"));
        assert_eq!(shown.len(), 3, "{shown:?}");
        assert!(shown[0].starts_with("~~~py\nline 0\n"), "{}", shown[0]);
        assert!(shown[0].ends_with("\nline 58\n~~~"), "{}", shown[0]);
        assert!(shown[1].starts_with("~~~py\nline 59\n"), "{}", shown[1]);
        assert!(shown[2].ends_with("\nline 149\n~~~"), "{}", shown[2]);
    }

    /// No empty code block comes after a code block that is exactly long enough.
    #[test]
    fn the_end_of_a_code_block_stays_with_it() {
        let code = |lines: usize| format!("```\n{}```", "x\n".repeat(lines));
        assert_eq!(texts(&code(MAX_LINES - 1)).len(), 1);
        let shown = texts(&code(MAX_LINES));
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[1], "```\nx\n```");
    }

    #[test]
    fn a_table_stays_whole() {
        let table = format!("| a |\n|---|\n{}", "| 1 |\n".repeat(200));
        assert_eq!(texts(&table), [table.trim_end()]);
    }

    const LINES: [&str; 14] = [
        "",
        "",
        " ",
        "word",
        "two words",
        "- item",
        "1. item",
        "    deep",
        "| a | b |",
        "```",
        "```rs",
        "~~~",
        "````",
        "`x` 中文",
    ];

    /// A text of such lines. Many are in one text, so that it has parts that are too long.
    fn markdown() -> impl Strategy<Value = String> {
        let line = (0..LINES.len(), 1..90usize).prop_map(|(line, times)| (LINES[line], times));
        prop::collection::vec(line, 0..12).prop_map(|runs| {
            let lines = runs.iter().flat_map(|(line, times)| {
                // The blank lines and the marks of code blocks do not come many times.
                let once = line.trim().is_empty() || line.contains("``") || *line == "~~~";
                std::iter::repeat_n(*line, if once { 1 } else { *times })
            });
            lines.collect::<Vec<_>>().join("\n")
        })
    }

    proptest! {
        #[test]
        fn nothing_is_lost(text in markdown()) {
            let parts = parts(&text);
            let mut at = 0;
            for part in &parts {
                prop_assert_eq!(part.source.start, at);
                at = part.source.end;
                let source = text[part.source.clone()].trim_end_matches('\n');
                prop_assert!(part.text.contains(source), "{part:?}");
            }
            prop_assert!(text[at..].trim().is_empty(), "the rest: {:?}", &text[at..]);
        }

        /// A row that the user reads does not change while the model writes.
        #[test]
        fn new_text_changes_the_last_part_only(text in markdown(), cut in any::<prop::sample::Index>()) {
            let mut cut = cut.index(text.len() + 1);
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            let (whole, mut early) = (parts(&text), parts(&text[..cut]));
            early.pop();
            prop_assert_eq!(&whole[..early.len()], &early[..]);
        }

        #[test]
        fn a_part_is_short(text in markdown()) {
            for part in parts(&text) {
                let source = &text[part.source];
                let whole = source.lines().any(|line| line.starts_with(['|', ' ']));
                let lines = source.trim_end().lines().count();
                prop_assert!(whole || lines <= MAX_LINES + 1, "{lines} lines: {source:?}");
            }
        }

        /// Without this, the text of a part shows as code, or its code as text.
        #[test]
        fn a_part_closes_the_code_block_that_it_opens(text in markdown()) {
            let mut parts = parts(&text);
            parts.pop();
            for part in parts {
                let mut open = None::<Fence<'_>>;
                for line in part.text.lines() {
                    open = match open {
                        Some(fence) if fence.closes(line) => None,
                        Some(fence) => Some(fence),
                        None => Fence::opens(line),
                    };
                }
                prop_assert!(open.is_none(), "{:?}", part.text);
            }
        }
    }
}

//! Translation between what a permission prompt showed the user and what
//! becomes a persisted bash grant key. Grant keys are dequoted word joins;
//! `evaluate_bash` matches them per segment by word-boundary prefix, and
//! whole-script exact grants additionally require the join (or the raw text)
//! to cover the entire script.

use crate::permission::bash_command_splitting::{
    BashCommandHighlights, try_parse_shell, try_parse_word_only_commands_sequence, };

/// Whether accepting the always-allow row at scope `n` (the first `n`
/// highlighted words) persists a grant that replays — the predicate the ←/→
/// arrows use to skip scopes that would save nothing. Mirrors
/// [`persist_bash_always_allow`]: an argv-unambiguous prefix at or above the
/// dangerous-command floor, or the full command of a single unwrapped script
/// (persisted as raw text). An ambiguous intermediate scope (a quoted arg
/// with a space) joins to a key that could match a different argv, so it is
/// refused and must be skipped.
pub fn always_allow_scope_persists(h: &BashCommandHighlights, n: usize) -> bool {
    let words = &h.highlighted_words;
    if n == 0 || n > words.len() || n < super::minimum_always_allow_scope(words) {
        return false;
    }
    // The raw-text fallback needs a single unwrapped command spanning the
    // whole script (empty prefix/suffix).
    words_join_unambiguously(&words[..n])
        || (n == words.len() && h.prefix.is_empty() && h.suffix.is_empty())
}

/// Whether `join(" ")` round-trips these words to the same single command.
/// A word with whitespace collapses to the join of different adjacent words
/// (`-m "fix stuff"` vs `-m fix stuff`), and a word with shell metacharacters
/// respells a different script (`-m "fix;git"` joins into a two-segment
/// chain), so a join serves as a grant key only if re-parsing it yields one
/// whole-script command with this exact argv.
pub(super) fn words_join_unambiguously(words: &[String]) -> bool {
    let joined = words.join(" ");
    try_parse_shell(&joined)
        .and_then(|tree| try_parse_word_only_commands_sequence(&tree, &joined))
        .is_some_and(|segments| {
            matches!(segments.as_slice(),
                [only] if only.spans_whole_script(&joined) && only.words() == words)
        })
}

#[cfg(test)]
mod tests {}

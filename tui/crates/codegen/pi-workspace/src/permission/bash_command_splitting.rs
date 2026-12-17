use tree_sitter::{Node, Parser, Tree};
use tree_sitter_bash::LANGUAGE as BASH;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BashCommandHighlights {
    pub prefix: Vec<String>,
    // TODO: Whatever the words looked like,, we don't handle the words differently
    pub highlighted_words: Vec<String>,
    pub suffix: Vec<String>,
}

/// Internal representation of a parsed "plain" command:
/// - `words`: the actual command + args (env assignments stripped)
/// - `span_start` / `span_end`: byte range in the original script covering
///   the highlighted command part (command name + args).
#[derive(Debug, Clone)]
pub(crate) struct PlainCommand {
    words: Vec<String>,
    span_start: usize,
    span_end: usize,
}

impl PlainCommand {
    /// Returns the command words (command name + args, env assignments stripped).
    pub(crate) fn words(&self) -> &[String] {
        &self.words
    }

    /// Whether this command's highlighted span covers the entire script
    /// (ignoring surrounding whitespace). Only then can the dequoted word join
    /// stand in for the raw script string: a leading `FOO=…` assignment or a
    /// chained sibling would otherwise be silently dropped from the compare,
    /// letting an env-injected or extended script match a narrower grant.
    ///
    /// The spans were taken from the script this command was parsed from;
    /// `get` keeps a mismatched or shorter `script` panic-safe, and `false`
    /// is the conservative answer for one.
    pub(crate) fn spans_whole_script(&self, script: &str) -> bool {
        let (Some(before), Some(after)) =
            (script.get(..self.span_start), script.get(self.span_end..))
        else {
            return false;
        };
        before.trim().is_empty() && after.trim().is_empty()
    }
}

/// Parse the provided bash source using tree-sitter-bash, returning a Tree on
/// success or None if parsing failed.
pub(crate) fn try_parse_shell(src: &str) -> Option<Tree> {
    let lang = BASH.into();
    let mut parser = Parser::new();
    #[expect(clippy::expect_used)]
    parser.set_language(&lang).expect("load bash grammar");
    let old_tree: Option<&Tree> = None;
    parser.parse(src, old_tree)
}

/// Parse a script which may contain multiple simple commands joined only by
/// the safe logical/pipe/sequencing operators: `&&`, `||`, `;`, `|`.
///
/// Returns `Some(Vec<PlainCommand>)` if every command is a plain word-only
/// command and the parse tree does not contain disallowed constructs
/// (parentheses, redirections, substitutions, control flow, etc.). Otherwise
/// returns `None`.
pub(crate) fn try_parse_word_only_commands_sequence(tree: &Tree, src: &str) -> Option<Vec<PlainCommand>> {
    if tree.root_node().has_error() {
        return None;
    }

    // List of allowed (named) node kinds for a "word only commands sequence".
    // If we encounter a named node that is not in this list we reject.
    const ALLOWED_KINDS: &[&str] = &[
        // top level containers
        "program",
        "list",
        "pipeline",
        // commands & words
        "command",
        "command_name",
        "word",
        "string",
        "string_content",
        "raw_string",
        "number",
        "concatenation",
        // allow simple env var assignments before commands
        "variable_assignment",
        "variable_name",
        // allow redirections (e.g., 2>&1, > file, etc.)
        "redirected_statement",
        "file_redirect",
        "file_descriptor",
        // Comments never execute.
        "comment",
        // Heredoc bodies are stdin data to the (separately classified) head
        // command, not shell-executed text. An unquoted body surfaces
        // `$(...)`/`${...}` as named child nodes outside this allowlist, so
        // substitution smuggling still fails the parse; a `> file` on the same
        // statement stays visible to the write model as a file_redirect.
        // `declaration_command` (`export K=V`) is deliberately ABSENT: it is
        // not a `command` node, so ask-mode segment evaluation (which has no
        // env guard) would never see a PATH/LD_PRELOAD hijack.
        "heredoc_redirect",
        "heredoc_start",
        "heredoc_body",
        "heredoc_content",
        "heredoc_end",
    ];

    // Allow only safe punctuation / operator tokens; anything else causes reject.
    // We add "=" so that VAR=VALUE is allowed.
    // Redirection operators: >, >>, <, >&, &>, etc.
    const ALLOWED_PUNCT_TOKENS: &[&str] = &[
        "&&", "||", ";", "|", "\"", "'", "=", ">", ">>", "<", "<<", ">&", "&>", "&>>",
    ];

    let root = tree.root_node();
    let mut cursor = root.walk();
    let mut stack = vec![root];
    let mut command_nodes = Vec::new();

    while let Some(node) = stack.pop() {
        let kind = node.kind();

        if node.is_named() {
            if !ALLOWED_KINDS.contains(&kind) {
                return None;
            }
            if kind == "command" {
                command_nodes.push(node);
            }
        } else {
            // Reject any punctuation / operator tokens that are not explicitly allowed.
            if kind.chars().any(|c| "&;|".contains(c)) && !ALLOWED_PUNCT_TOKENS.contains(&kind) {
                return None;
            }
            if !(ALLOWED_PUNCT_TOKENS.contains(&kind) || kind.trim().is_empty()) {
                // If it's a quote token or operator it's allowed above; we also allow whitespace tokens.
                // Any other punctuation like parentheses, braces, redirects, backticks, etc are rejected.
                return None;
            }
        }

        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    // Walk uses a stack (LIFO), so re-sort by position to restore source order.
    command_nodes.sort_by_key(Node::start_byte);

    let mut commands = Vec::new();
    for node in command_nodes {
        if let Some(cmd) = parse_plain_command_from_node(node, src) {
            commands.push(cmd);
        } else {
            return None;
        }
    }
    Some(commands)
}

/// A GNU `env` `NAME=VALUE` assignment operand (skipped during option scanning).
fn is_env_assignment(tok: &str) -> bool {
    let Some(eq) = tok.find('=') else {
        return false;
    };
    let name = &tok[..eq];
    !name.is_empty()
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

struct EnvScan {
    /// GNU/BSD `env -S`/`--split-string` rewrites argv; never peel past it.
    has_split_string: bool,
    /// Unknown/value-taking option arity not modeled — refuse peel + Ask.
    options_uncertain: bool,
    command_start: usize,
}

/// Decode expansion-free word/string/concatenation *source spelling* under shell
/// quote rules. For raw tree-sitter concatenations that still contain `'`/`"`.
/// Already-dequoted plain argv words must not use this (env-S metasyntax like
/// `\t` would be corrupted into shell escapes).
pub(crate) fn decode_shell_literal_spelling(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    let mut quote = None;
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(open), close) if open == close => quote = None,
            (None, '\\') => out.push(chars.next()?),
            (Some('"'), '\\') => match chars.next()? {
                n @ ('$' | '`' | '"' | '\\' | '\n') => out.push(n),
                n => {
                    out.push('\\');
                    out.push(n);
                }
            },
            // Single-quoted text is literal, including backslashes.
            _ => out.push(ch),
        }
    }
    quote.is_none().then_some(out)
}

/// Option-token spelling only: shell-decode when quote chars remain (glued/equal
/// concatenations like `-S'cmd'` / `--split-string='cmd'`). Never fold bare
/// backslashes without quotes — those are env-S metasyntax on the payload side.
fn decode_env_option_token(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains(['\'', '"']) {
        return std::borrow::Cow::Borrowed(raw);
    }
    match decode_shell_literal_spelling(raw) {
        Some(decoded) => std::borrow::Cow::Owned(decoded),
        // Unclosed quotes: keep raw so flag detection can still Ask.
        None => std::borrow::Cow::Borrowed(raw),
    }
}



/// Classification of one short-option token for GNU/BSD `env` (minimal table).
enum EnvShort {
    /// `-S`, alone or after modeled no-arg shorts (`-iS`).
    SplitString,
    NoArg,
    /// Arg-taking `u`/`C`/`P`/`a` whose operand is the next word.
    ArgNeedNext,
    /// Arg-taking short with its operand glued on (rest of the token).
    ArgGlued,
    Uncertain,
}

/// Walk one short-option token. Arg-taking `u`/`C`/`P`/`a` absorb the rest of
/// the token as their operand (do not treat `S` inside that operand as `-S`).
fn classify_env_short(tok: &str) -> EnvShort {
    if !tok.starts_with('-') || tok.starts_with("--") || tok == "-" {
        return EnvShort::Uncertain;
    }
    let body = &tok[1..];
    if body.is_empty() {
        return EnvShort::Uncertain;
    }
    if body.starts_with('S') {
        return EnvShort::SplitString;
    }
    let chars: Vec<char> = body.chars().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        match chars[idx] {
            'i' | 'v' | '0' => idx += 1,
            'S' => return EnvShort::SplitString,
            'u' | 'C' | 'P' | 'a' => {
                let has_glued = body.char_indices().nth(idx + 1).is_some();
                return if has_glued {
                    EnvShort::ArgGlued
                } else {
                    EnvShort::ArgNeedNext
                };
            }
            _ => return EnvShort::Uncertain,
        }
    }
    EnvShort::NoArg
}

/// Consume a required option operand; missing → uncertain.
fn take_option_operand<'a>(cmd: &'a [String], i: &mut usize) -> Option<&'a str> {
    match cmd.get(*i + 1).map(String::as_str) {
        Some(v) => {
            *i += 2;
            Some(v)
        }
        None => None,
    }
}

/// Scan a leading `env`'s options/assignments → whether a split-string rewrite
/// is present, whether an option's arity is unknown, and the index where the
/// inner command starts. `env` permutes options with `NAME=VALUE`. Minimal GNU/BSD table — unknown arity fails closed.
fn env_scan(cmd: &[String]) -> EnvScan {
    let mut has_split_string = false;
    let mut options_uncertain = false;
    let mut i = 1usize;
    while let Some(tok_raw) = cmd.get(i).map(String::as_str) {
        if tok_raw == "--" {
            i += 1;
            break;
        }
        // GNU: bare `-` is a synonym for `-i` (still an option, not the command).
        if tok_raw == "-" {
            i += 1;
            continue;
        }
        if !tok_raw.starts_with('-') {
            if is_env_assignment(tok_raw) {
                i += 1;
                continue;
            }
            break;
        }

        if tok_raw.starts_with("--") {
            if tok_raw == "--chdir" {
                if take_option_operand(cmd, &mut i).is_none() {
                    options_uncertain = true;
                    break;
                }
                continue;
            }
            if tok_raw.starts_with("--chdir=") {
                i += 1;
                continue;
            }
            // `--path` pairs with BSD-style `-P`; unmodeled longs (e.g. `--prefix`) uncertain.
            if tok_raw == "--unset" || tok_raw == "--path" || tok_raw == "--argv0" {
                if take_option_operand(cmd, &mut i).is_none() {
                    options_uncertain = true;
                    break;
                }
                continue;
            }
            if tok_raw.starts_with("--unset=")
                || tok_raw.starts_with("--path=")
                || tok_raw.starts_with("--argv0=")
            {
                i += 1;
                continue;
            }
            if matches!(
                tok_raw,
                "--ignore-environment" | "--null" | "--debug" | "--version" | "--help"
            ) {
                i += 1;
                continue;
            }
            if tok_raw == "--split-string" {
                // WHY: `-S` re-tokenizes a packed string; do not peel past it.
                has_split_string = true;
                break;
            }
            if tok_raw.starts_with("--split-string=") {
                has_split_string = true;
                break;
            }
            // WHY: unknown long may take a value and hide a later `-S`.
            options_uncertain = true;
            break;
        }

        let tok_decoded = decode_env_option_token(tok_raw);
        let tok = tok_decoded.as_ref();
        match classify_env_short(tok) {
            EnvShort::SplitString => {
                has_split_string = true;
                break;
            }
            EnvShort::NoArg => i += 1,
            EnvShort::ArgNeedNext => {
                if take_option_operand(cmd, &mut i).is_none() {
                    options_uncertain = true;
                    break;
                }
            }
            EnvShort::ArgGlued => i += 1,
            EnvShort::Uncertain => {
                options_uncertain = true;
                break;
            }
        }
    }
    EnvScan {
        has_split_string,
        options_uncertain,
        command_start: i,
    }
}

/// Strip a leading wrapper (`timeout`/`env`/`nice`/`stdbuf`/`ionice`/`chrt`) and
/// its args, returning the inner command (`None` if not a wrapper). Conservative:
/// under-strip when unsure so `timeout 30 rm -rf /` can't hide behind `timeout`.
pub(crate) fn strip_wrapper_command(cmd: &[String]) -> Option<&[String]> {
    // Basename so a path-qualified wrapper (e.g. `/usr/bin/env`) is still stripped.
    let head = cmd.first()?.rsplit(['/', '\\']).next()?;
    let mut i = 1usize;
    match head {
        // `timeout [OPTIONS] DURATION COMMAND [ARGS]`
        "timeout" => {
            while i < cmd.len() && cmd[i].starts_with('-') {
                if matches!(cmd[i].as_str(), "-k" | "-s" | "--kill-after" | "--signal") {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            // mandatory DURATION token
            if i >= cmd.len() {
                return None;
            }
            i += 1;
        }
        // `nice [OPTIONS] [COMMAND]`
        "nice" => {
            while i < cmd.len() && cmd[i].starts_with('-') {
                if matches!(cmd[i].as_str(), "-n" | "--adjustment") {
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        // `ionice [OPTIONS] [COMMAND]`
        "ionice" => {
            while i < cmd.len() && cmd[i].starts_with('-') {
                if matches!(
                    cmd[i].as_str(),
                    "-c" | "-n"
                        | "-p"
                        | "-P"
                        | "-u"
                        | "--class"
                        | "--classdata"
                        | "--pid"
                        | "--pgid"
                        | "--uid"
                ) {
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        // `chrt [OPTIONS] PRIORITY COMMAND [ARGS]`
        "chrt" => {
            while i < cmd.len() && cmd[i].starts_with('-') {
                i += 1;
            }
            // mandatory PRIORITY token
            if i >= cmd.len() {
                return None;
            }
            i += 1;
        }
        // `stdbuf OPTIONS COMMAND [ARGS]`
        "stdbuf" => {
            while i < cmd.len() && cmd[i].starts_with('-') {
                if matches!(cmd[i].as_str(), "-i" | "-o" | "-e") {
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
        // `env [OPTIONS]/[NAME=VALUE] (interspersed) [COMMAND] [ARGS]`
        "env" => {
            let scan = env_scan(cmd);
            // WHY: split-string rewrites argv; uncertain option arity can hide it.
            if scan.has_split_string || scan.options_uncertain {
                return None;
            }
            i = scan.command_start;
        }
        _ => return None,
    }
    let inner = cmd.get(i..)?;
    if inner.is_empty() {
        return None;
    }
    Some(inner)
}


pub(crate) const MAX_WRAPPER_DEPTH: usize = 8;

/// Repeatedly strip wrapper commands (e.g. `timeout 30 nice -n 10 rm -rf /`).
/// Bounded to avoid pathological loops. Returns the original slice if no
/// wrapper is present.
pub(crate) fn unwrap_wrappers(words: &[String]) -> &[String] {
    let mut current = words;
    for _ in 0..MAX_WRAPPER_DEPTH {
        match strip_wrapper_command(current) {
            Some(inner) => current = inner,
            None => break,
        }
    }
    current
}

/// Peel wrapper commands (`timeout`, `nice`, `env`, …) from a command's words,
/// exposing the same normalization the permission enforcer applies before
/// matching session grants. The pager's "Always allow" pattern editor uses this
/// so its pre-fill and match preview agree with enforcement on wrapped commands.
pub fn unwrap_command_wrappers(words: &[String]) -> &[String] {
    unwrap_wrappers(words)
}

/// Parse a single `command` node into a list of "words", rejecting anything
/// non-trivial (substitutions, complex strings, etc.), and also returning
/// the byte span for the *highlighted* portion (command + args, not env).
fn parse_plain_command_from_node(cmd: Node, src: &str) -> Option<PlainCommand> {
    if cmd.kind() != "command" {
        return None;
    }
    let mut words = Vec::new();
    let mut cursor = cmd.walk();

    let mut span_start: Option<usize> = None;
    let mut span_end: Option<usize> = None;

    for child in cmd.named_children(&mut cursor) {
        match child.kind() {
            // We ignore simple env var assignments in front of the command.
            // Safety of their contents is already enforced by the outer whitelist.
            "variable_assignment" => {
                // no-op, just skip for words & span
            }
            "command_name" => {
                let word_node = child.named_child(0)?;
                if word_node.kind() != "word" {
                    return None;
                }
                let text = word_node.utf8_text(src.as_bytes()).ok()?.to_owned();

                if span_start.is_none() {
                    span_start = Some(word_node.start_byte());
                }
                span_end = Some(word_node.end_byte());

                words.push(text);
            }
            "word" | "number" => {
                let text = child.utf8_text(src.as_bytes()).ok()?.to_owned();

                if span_start.is_none() {
                    span_start = Some(child.start_byte());
                }
                span_end = Some(child.end_byte());

                words.push(text);
            }
            "string"
                // Allow only simple double-quoted strings with plain content.
                if child.child_count() == 3
                    && child.child(0)?.kind() == "\""
                    && child.child(1)?.kind() == "string_content"
                    && child.child(2)?.kind() == "\""
                => {
                    let content_node = child.child(1)?;
                    let text = content_node.utf8_text(src.as_bytes()).ok()?.to_owned();

                    if span_start.is_none() {
                        // Highlight whole quoted string in the original script,
                        // so span uses the outer node.
                        span_start = Some(child.start_byte());
                    }
                    span_end = Some(child.end_byte());

                    words.push(text);
                }
            "raw_string" => {
                let raw_string = child.utf8_text(src.as_bytes()).ok()?;
                let stripped = raw_string
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''));
                if let Some(s) = stripped {
                    if span_start.is_none() {
                        span_start = Some(child.start_byte());
                    }
                    span_end = Some(child.end_byte());

                    words.push(s.to_owned());
                } else {
                    return None;
                }
            }
            "concatenation" => {
                // Handle concatenation nodes (e.g., {} in find -exec)
                let text = child.utf8_text(src.as_bytes()).ok()?.to_owned();

                if span_start.is_none() {
                    span_start = Some(child.start_byte());
                }
                span_end = Some(child.end_byte());

                words.push(text);
            }
            _ => return None,
        }
    }

    let span_start = span_start.unwrap_or_else(|| cmd.start_byte());
    let span_end = span_end.unwrap_or_else(|| cmd.end_byte());

    Some(PlainCommand {
        words,
        span_start,
        span_end,
    })
}

// ── Display soft-breaks (permission UI / formatting) ─────────────────

/// Node kinds whose descendants are payload text, not shell control flow.
/// Operators that appear only as *characters* inside these are not real
/// soft-break points (e.g. `&&` in a heredoc body or double-quoted string).
const PAYLOAD_NODE_KINDS: &[&str] = &[
    // Heredoc body / content (not the redirect operator itself on the
    // command line — `cat <<EOF && true` still has a real list `&&`).
    "heredoc_body",
    "simple_heredoc_body",
    "heredoc_content",
    "heredoc_end",
    // Quoted / expansion payload
    "string",
    "raw_string",
    "string_content",
    "ansi_c_string",
    "translated_string",
    // Comments
    "comment",
];

/// True when `kind` is a shell list/pipeline operator we may soft-break after.
fn is_soft_break_operator_kind(kind: &str) -> bool {
    matches!(kind, "&&" | "||" | "|" | ";")
}

/// True when we must not descend into this node looking for operators.
fn is_payload_node_kind(kind: &str) -> bool {
    PAYLOAD_NODE_KINDS.contains(&kind)
}

/// Byte offsets into `script` **after** real shell list/pipeline operators
/// where a display soft-wrap is safe.
///
/// Uses tree-sitter-bash so `&&` / `||` / `|` / `;` that appear only inside
/// strings, heredoc bodies, or comments are **not** returned. The command-line
/// operator in `cat <<EOF && echo after` **is** returned (it is a real `list`
/// operator); the body's `foo && bar` is not.
///
/// Returns an empty vec when the script cannot be parsed at all (caller should
/// fall back to width-only word-wrap, not naive substring splits).
///
/// Offsets are sorted ascending and de-duplicated. Each offset is
/// `operator_node.end_byte()` — i.e. the split keeps the operator on the
/// preceding display row.
pub fn soft_break_offsets_after_operators(script: &str) -> Vec<usize> {
    let Some(tree) = try_parse_shell(script) else {
        return Vec::new();
    };

    let root = tree.root_node();
    // On a broken parse, tree-sitter can still expose `|` / `&&` / `;` nodes
    // that are *not* real shell control flow (e.g. fragments of unclosed
    // strings or half-parsed heredocs). Prefer no soft-breaks over wrong ones.
    if root.has_error() {
        return Vec::new();
    }

    let mut breaks: Vec<usize> = Vec::new();
    let mut stack: Vec<Node> = vec![root];

    while let Some(node) = stack.pop() {
        let kind = node.kind();

        // Do not walk into string / heredoc / comment payload — any operator
        // characters there are not shell syntax nodes we care about, and
        // skipping the whole subtree is cheaper and safer.
        if is_payload_node_kind(kind) {
            continue;
        }

        if is_soft_break_operator_kind(kind) {
            let end = node.end_byte();
            if end > 0 && end <= script.len() && script.is_char_boundary(end) {
                breaks.push(end);
            }
        }

        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }

    breaks.sort_unstable();
    breaks.dedup();
    breaks
}

/// Byte ranges of heredoc *payload* (body / content), not the `<<WORD` opener
/// on the command line.
///
/// Used by the permission overlay so physical lines that are pure heredoc
/// body text are **not** soft-wrapped at spaces (they are free-form payload,
/// not shell syntax). Returns an empty vec when the script cannot be parsed
/// or the tree has errors (same policy as [`soft_break_offsets_after_operators`]:
/// error recovery can invent bogus heredoc spans).
pub fn heredoc_payload_byte_ranges(script: &str) -> Vec<(usize, usize)> {
    let Some(tree) = try_parse_shell(script) else {
        return Vec::new();
    };

    let root = tree.root_node();
    // Match soft-break policy: on a broken parse, tree-sitter error recovery can
    // invent or mis-bound `heredoc_body` nodes. Prefer no payload ranges (normal
    // soft-wrap / no false no-wrap) over wrong spans that overflow or skip wraps.
    if root.has_error() {
        return Vec::new();
    }

    const HEREDOC_PAYLOAD: &[&str] = &["heredoc_body", "simple_heredoc_body", "heredoc_content"];

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut stack: Vec<Node> = vec![root];

    while let Some(node) = stack.pop() {
        let kind = node.kind();
        if HEREDOC_PAYLOAD.contains(&kind) {
            let start = node.start_byte();
            let end = node.end_byte();
            if start < end && end <= script.len() {
                ranges.push((start, end));
            }
            // Do not walk into children — the outer body/content range is enough.
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }

    ranges.sort_unstable();
    ranges.dedup();
    ranges
}

/// True when the half-open byte range `[start, end)` lies entirely inside one
/// of the given (sorted) payload ranges.
pub fn range_fully_inside(start: usize, end: usize, ranges: &[(usize, usize)]) -> bool {
    if end < start {
        return false;
    }
    ranges.iter().any(|&(rs, re)| start >= rs && end <= re)
}

#[cfg(test)]
mod tests {
    use super::{
        heredoc_payload_byte_ranges, range_fully_inside, soft_break_offsets_after_operators,
        try_parse_shell, };

    // ── soft_break_offsets_after_operators ────────────────────────────

    /// Helper: operators present at soft-break points (suffix of each prefix).
    fn break_operator_suffixes(script: &str) -> Vec<String> {
        soft_break_offsets_after_operators(script)
            .into_iter()
            .map(|b| {
                let prefix = &script[..b];
                // Take the trailing operator token (&&, ||, |, ;).
                if prefix.ends_with("&&") {
                    "&&".to_owned()
                } else if prefix.ends_with("||") {
                    "||".to_owned()
                } else if prefix.ends_with('|') {
                    "|".to_owned()
                } else if prefix.ends_with(';') {
                    ";".to_owned()
                } else {
                    prefix
                        .chars()
                        .rev()
                        .take(2)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect()
                }
            })
            .collect()
    }

    #[test]
    fn soft_break_ignores_and_inside_single_quotes() {
        let script = "echo 'x || y' || echo real";
        let ops = break_operator_suffixes(script);
        assert_eq!(ops, vec!["||"]);
    }

    #[test]
    fn soft_break_ignores_and_inside_heredoc_body() {
        let script = "cat <<EOF && echo after\nfoo && bar\nbaz || qux\nEOF";
        let ops = break_operator_suffixes(script);
        // Only the command-line list operator — not body `&&` / `||`.
        assert_eq!(
            ops,
            vec!["&&"],
            "body operators must not create soft-breaks; got {ops:?} for {script:?}"
        );
        // The single break must sit on the first physical line (after `&&`).
        let breaks = soft_break_offsets_after_operators(script);
        assert_eq!(breaks.len(), 1);
        let first_nl = script.find('\n').unwrap();
        assert!(
            breaks[0] <= first_nl,
            "break at {} should be on the opener line (nl at {first_nl})",
            breaks[0]
        );
        assert!(script[..breaks[0]].ends_with("&&"));
    }

    #[test]
    fn soft_break_ignores_and_in_heredoc_with_quoted_delimiter() {
        // Quoted delimiter still produces a heredoc body node.
        let script = "cat <<'END' && true\nkeep && this\nEND";
        let ops = break_operator_suffixes(script);
        assert_eq!(ops, vec!["&&"]);
    }

    #[test]
    fn soft_break_ignores_and_in_dash_heredoc_body() {
        // `<<-` (tab-stripping heredoc) must behave like `<<`: only the
        // command-line list operator is a break, not body operators.
        let script = "cat <<-EOF && echo after\n\tfoo && bar\n\tbaz | qux\n\tEOF";
        let ops = break_operator_suffixes(script);
        assert_eq!(
            ops,
            vec!["&&"],
            "dash-heredoc body operators must not break; got {ops:?}"
        );
    }

    #[test]
    fn soft_break_ignores_operators_in_comments() {
        let script = "echo hi # not && a break\necho real && echo also";
        let ops = break_operator_suffixes(script);
        assert_eq!(ops, vec!["&&"]);
        let breaks = soft_break_offsets_after_operators(script);
        // The break is on the second line.
        assert!(script[..breaks[0]].contains("echo real"));
    }

    #[test]
    fn soft_break_pipeline_only() {
        let script = "ps aux | grep foo | head -n 5";
        assert_eq!(break_operator_suffixes(script), vec!["|", "|"]);
    }

    #[test]
    fn soft_break_empty_script() {
        assert!(soft_break_offsets_after_operators("").is_empty());
    }

    #[test]
    fn soft_break_tight_operators_without_spaces() {
        // tree-sitter still emits `&&` nodes without surrounding spaces.
        let script = "true&&false||true";
        assert_eq!(break_operator_suffixes(script), vec!["&&", "||"]);
    }

    #[test]
    fn soft_break_does_not_split_on_ampersand_background() {
        // trailing `&` for background is not `&&` — must not produce a break.
        let script = "sleep 1 &";
        assert!(
            soft_break_offsets_after_operators(script).is_empty(),
            "background & is not a soft-break operator"
        );
    }

    #[test]
    fn soft_break_nested_command_sub_still_sees_outer_list() {
        // Operators inside $() may or may not be soft-breaks depending on
        // whether we treat command_substitution as payload. We intentionally
        // still allow breaks inside $() (they're real shell ops for that
        // subshell) — only string/heredoc/comment are payload. Assert outer
        // list op is present either way.
        let script = "echo $(true && false) && echo outer";
        let ops = break_operator_suffixes(script);
        assert!(
            ops.iter().any(|o| o == "&&"),
            "expected at least the outer &&, got {ops:?}"
        );
        // Outer break: last one should be the list joining to `echo outer`.
        assert_eq!(ops.last().map(String::as_str), Some("&&"));
    }

    #[test]
    fn soft_break_multiline_backslash_continuation_with_and() {
        // Physical layout with `\` continuations; real `&&` between commands.
        let script = "cargo test \\\n  --all && \\\n  cargo clippy";
        let ops = break_operator_suffixes(script);
        assert_eq!(ops, vec!["&&"]);
    }

    #[test]
    fn soft_break_empty_on_parse_error() {
        // Broken scripts must not emit soft-breaks from half-parsed ops.
        // Unclosed quote / paren typically marks the tree as has_error().
        let broken = r#"echo "unclosed && true | false"#;
        let tree = try_parse_shell(broken).expect("tree-sitter still returns a tree");
        assert!(
            tree.root_node().has_error(),
            "expected error node for unclosed quote"
        );
        assert!(
            soft_break_offsets_after_operators(broken).is_empty(),
            "must not soft-break on a broken parse"
        );
    }

    #[test]
    fn heredoc_payload_empty_on_parse_error() {
        // Same policy as soft_break_empty_on_parse_error: error recovery must
        // not invent bogus heredoc payload spans.
        let broken = r#"echo "unclosed && true | false"#;
        let tree = try_parse_shell(broken).expect("tree-sitter still returns a tree");
        assert!(
            tree.root_node().has_error(),
            "expected error node for unclosed quote"
        );
        assert!(
            heredoc_payload_byte_ranges(broken).is_empty(),
            "must not emit heredoc payload ranges on a broken parse"
        );
        // Broken heredoc-looking input: unclosed quote + << can confuse recovery.
        let broken_heredocish = "cat <<EOF && echo \"unclosed\nbody\nEOF";
        if let Some(tree) = try_parse_shell(broken_heredocish)
            && tree.root_node().has_error()
        {
            assert!(
                heredoc_payload_byte_ranges(broken_heredocish).is_empty(),
                "broken heredoc-ish script must not invent payload ranges"
            );
        }
    }

    #[test]
    fn heredoc_payload_ranges_cover_body_not_opener() {
        let script = "cat <<EOF && echo after\nbody line with spaces here\nEOF";
        let ranges = heredoc_payload_byte_ranges(script);
        assert!(!ranges.is_empty(), "expected heredoc payload range");
        let body = "body line with spaces here";
        let body_start = script.find(body).unwrap();
        assert!(
            range_fully_inside(body_start, body_start + body.len(), &ranges),
            "body must be inside payload ranges: {ranges:?}"
        );
        // Opener command line is not fully inside payload.
        assert!(!range_fully_inside(0, script.find('\n').unwrap(), &ranges));
    }

    #[test]
    fn soft_break_gh_jq_pipeline_inside_single_quotes_is_not_a_break() {
        // Regression: `jq '.[] | ...'` must not soft-break at the `|` — it is
        // inside a single-quoted raw_string, not a shell pipeline.
        let script = r#"gh api user --jq '.login' && echo "---" && gh search prs --author=@me --sort=updated --limit=15 --json number,title,url,state,updatedAt,repository,isDraft --jq '.[] | "\(.state)\t#\(.number)\t\(.updatedAt)\t\(.repository.nameWithOwner)\t\(.title)\t\(.url)"'"#;
        let ops = break_operator_suffixes(script);
        assert_eq!(
            ops,
            vec!["&&", "&&"],
            "only the two real list operators; got {ops:?}"
        );
        assert!(
            !ops.iter().any(|o| *o == "|"),
            "jq `|` inside quotes must not be a soft-break"
        );
    }
}

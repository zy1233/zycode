//! The detailed usage card in the Agents window: what the next model call carries, part by
//! part (ACP extension `X13`, `pi/session/context`; `docs/specs/2026-12-12-context-breakdown.md`).
//!
//! The Agents window draws only chat parts, so the card is a markdown part: a grid of 100
//! squares (one square is 1% of the window), a table with a row for each part, and a note on
//! how the parts were counted. It follows the `/context` view of `zypi`
//! (`scrollback/blocks/context_breakdown.rs`) and the card of the VS Code chat
//! (`vscode/src/core/context-breakdown.ts`). Keep the three in step.
//!
//! The user asks for it with `/context` (the local count) or `/context exact` (the
//! provider's count). The daemon answers the prompt itself; it does not go to the agent.

use serde_json::Value;

/// Squares in the grid. Each one is 1% of the window.
pub const CONTEXT_CELLS: usize = 100;

/// The line for an agent that does not report its context part by part.
pub const CONTEXT_UNSUPPORTED: &str = "This agent does not report its context part by part.";

/// The line for `/context` with an argument that is not known.
pub const CONTEXT_USAGE: &str = "Usage: /context, or /context exact for the provider's count.";

/// The name of the client command, for slash completions.
pub const CONTEXT_COMMAND: &str = "context";

/// The description of [`CONTEXT_COMMAND`] in slash completions.
pub const CONTEXT_COMMAND_DESCRIPTION: &str =
    "Show the context, part by part (/context exact: the provider's count)";

/// What a user message asks for, when it is the `/context` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCommand {
    /// `/context`: the local count.
    Local,
    /// `/context exact`: the provider's count.
    Provider,
    /// `/context` with an argument that is not known.
    Usage,
}

impl ContextCommand {
    /// The `count` parameter of `pi/session/context`: `None` for the local count.
    pub fn count(self) -> Option<&'static str> {
        match self {
            Self::Provider => Some("provider"),
            Self::Local | Self::Usage => None,
        }
    }
}

/// The `/context` command in a user message, or `None` when the message is another one.
pub fn parse_context_command(text: &str) -> Option<ContextCommand> {
    let text = text.trim();
    let rest = text.strip_prefix("/context")?;
    if !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    Some(match rest.trim().to_lowercase().as_str() {
        "" => ContextCommand::Local,
        "exact" => ContextCommand::Provider,
        _ => ContextCommand::Usage,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    kind: String,
    tokens: u64,
    count: Option<u64>,
    method: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Breakdown {
    parts: Vec<Part>,
    estimated: u64,
    prefix: u64,
    used: Option<u64>,
    size: Option<u64>,
    method: String,
    tokenizer: Option<String>,
    note: Option<String>,
    detail: Option<String>,
    /// The project instruction files with their sizes in bytes (rule U3).
    files: Vec<(String, u64)>,
    files_hint: Option<String>,
}

fn count(value: Option<&Value>) -> Option<u64> {
    let v = value?;
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|f| f.is_finite() && *f >= 0.0)
            .map(|f| f.round() as u64)
    })
}

fn text(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?.trim();
    (!s.is_empty()).then(|| s.chars().take(200).collect())
}

/// Read a `pi/session/context` result with care: an unknown or broken field is left out.
fn parse(raw: &Value) -> Option<Breakdown> {
    let parts: Vec<Part> = raw
        .get("parts")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            Some(Part {
                kind: text(item.get("kind"))?,
                tokens: count(item.get("tokens"))?,
                count: count(item.get("count")),
                method: text(item.get("method")).unwrap_or_else(|| "estimate".to_owned()),
            })
        })
        .collect();
    let sum = parts.iter().map(|p| p.tokens).sum();
    let counter = raw.get("counter").filter(|c| c.is_object());
    Some(Breakdown {
        estimated: count(raw.get("estimatedTokens")).unwrap_or(sum),
        prefix: count(raw.get("prefixTokens")).unwrap_or(0),
        used: count(raw.get("used")),
        size: count(raw.get("size")).filter(|s| *s > 0),
        method: counter
            .and_then(|c| text(c.get("method")))
            .unwrap_or_else(|| "estimate".to_owned()),
        tokenizer: counter.and_then(|c| text(c.get("tokenizer"))),
        note: counter.and_then(|c| text(c.get("note"))),
        detail: counter.and_then(|c| text(c.get("detail"))),
        files: raw
            .get("contextFiles")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| Some((text(f.get("path"))?, count(f.get("bytes"))?)))
                    .collect()
            })
            .unwrap_or_default(),
        files_hint: text(raw.get("contextFilesHint")),
        parts,
    })
}

/// Label and count nouns (singular, plural) of a part kind. An unknown kind shows under its
/// name.
fn part_label(kind: &str) -> (String, &'static str, &'static str) {
    let (label, one, many) = match kind {
        "system_prompt" => ("System prompt", "", ""),
        "context_files" => ("Project files", "file", "files"),
        "skills" => ("Skills", "skill", "skills"),
        "tool_definitions" => ("Tool definitions", "tool", "tools"),
        "user_messages" => ("Your messages", "message", "messages"),
        "assistant_text" => ("Replies", "", ""),
        "reasoning" => ("Reasoning", "", ""),
        "tool_calls" => ("Tool calls", "call", "calls"),
        "tool_results" => ("Tool results", "result", "results"),
        "summaries" => ("Summaries", "summary", "summaries"),
        other => return (escape(other), "item", "items"),
    };
    (label.to_owned(), one, many)
}

/// The square of a part kind in the grid and the table. Markdown has no colours, so the
/// card uses coloured squares; the round ones go with the part next to them.
fn part_square(kind: &str) -> &'static str {
    match kind {
        "system_prompt" => "\u{2b1b}",     // black square
        "context_files" => "\u{1f7eb}",    // brown square
        "skills" => "\u{1f7ea}",           // purple square
        "tool_definitions" => "\u{1f7e6}", // blue square
        "user_messages" => "\u{1f7e9}",    // green square
        "assistant_text" => "\u{1f7e8}",   // yellow square
        "reasoning" => "\u{1f7e1}",        // yellow circle
        "tool_calls" => "\u{1f7e7}",       // orange square
        "tool_results" => "\u{1f7e5}",     // red square
        "summaries" => "\u{1f7e3}",        // purple circle
        _ => "\u{1f533}",                  // white square button
    }
}

/// The square of a free cell.
const FREE_SQUARE: &str = "\u{2b1c}";

/// Text from the agent in a markdown table cell or line: no markup, no table break.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '#' | '!' | '~'
        ) {
            out.push('\\');
        }
        if c == '\n' || c == '\r' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// Split `cells` among `weights` in proportion, by largest remainder, so the shares add up to
/// `cells` exactly. All weights zero gives no cells.
fn split_cells(weights: &[u64], cells: usize) -> Vec<usize> {
    let total: u64 = weights.iter().sum();
    if total == 0 {
        return vec![0; weights.len()];
    }
    let exact: Vec<f64> = weights
        .iter()
        .map(|w| *w as f64 * cells as f64 / total as f64)
        .collect();
    let mut shares: Vec<usize> = exact.iter().map(|e| e.floor() as usize).collect();
    let mut left = cells.saturating_sub(shares.iter().sum());
    let mut order: Vec<usize> = (0..weights.len()).collect();
    // A stable sort: equal remainders keep the order of the wire.
    order.sort_by(|a, b| {
        let ra = exact[*a] - exact[*a].floor();
        let rb = exact[*b] - exact[*b].floor();
        rb.partial_cmp(&ra).unwrap_or(std::cmp::Ordering::Equal)
    });
    for idx in order {
        if left == 0 {
            break;
        }
        if weights[idx] > 0 {
            shares[idx] += 1;
            left -= 1;
        }
    }
    shares
}

/// A compact count of tokens: `123`, `1.2k`, `188k`, `1.0m` (the same as `zypi`).
fn fmt_tok(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    } else if n >= 99_500 {
        format!("{}k", (n + 500) / 1000)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// A share as a percent. A share above zero never shows as `0%`.
fn share(part: u64, total: u64) -> String {
    if total == 0 {
        return "-".to_owned();
    }
    let mut p = part as f64 / total as f64 * 100.0;
    if part > 0 && p < 0.1 {
        p = 0.1;
    }
    if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

impl Breakdown {
    fn counted(&self) -> bool {
        self.method != "estimate"
    }

    /// The tokens that the filled cells stand for: the provider's count, else the estimate.
    fn shown(&self) -> u64 {
        self.used.unwrap_or(self.estimated)
    }

    fn filled_cells(&self) -> usize {
        match self.size {
            Some(size) => {
                let cells = (self.shown() as f64 / size as f64 * CONTEXT_CELLS as f64).round();
                (cells as usize).min(CONTEXT_CELLS)
            }
            None if self.estimated > 0 => CONTEXT_CELLS,
            None => 0,
        }
    }

    fn header(&self) -> String {
        let pct = |n: u64, size: u64| format!("{:.2}", n as f64 / size as f64 * 100.0);
        match (self.size, self.used) {
            (Some(size), Some(used)) => format!(
                "{} / {} tokens ({}%)",
                fmt_tok(used),
                fmt_tok(size),
                pct(used, size)
            ),
            (Some(size), None) => format!(
                "~{} / {} tokens ({}%, estimated before the first reply)",
                fmt_tok(self.estimated),
                fmt_tok(size),
                pct(self.estimated, size)
            ),
            (None, Some(used)) => format!(
                "{} tokens (the model declares no context window)",
                fmt_tok(used)
            ),
            (None, None) => format!(
                "~{} tokens (the model declares no context window)",
                fmt_tok(self.estimated)
            ),
        }
    }

    /// How the parts were counted, why a count is less exact than it could be, and whether
    /// the total is the provider's.
    fn counter_note(&self) -> String {
        let name = self
            .tokenizer
            .as_deref()
            .map(escape)
            .unwrap_or_else(|| "of the model".to_owned());
        let detail = self
            .detail
            .as_deref()
            .map(|d| format!(": {}", escape(d)))
            .unwrap_or_default();
        let mut out = match self.method.as_str() {
            "tokenizer" => format!(
                "Part sizes: tokenizer {name} (text only; the provider adds a few tokens per message)."
            ),
            "provider" => "Part sizes: the provider's count, part by part.".to_owned(),
            _ => "Part sizes are estimates (4 characters \u{2248} 1 token).".to_owned(),
        };
        if self.counted()
            && self
                .parts
                .iter()
                .any(|p| p.method == "estimate" && p.tokens > 0)
        {
            out.push_str(" Parts with \\~ are estimates (images).");
        }
        match self.note.as_deref() {
            None => {}
            Some("no_tokenizer") => out.push_str(
                " No tokenizer is known for this model; /context exact asks the provider where it can count.",
            ),
            Some("downloading") => {
                out.push_str(&format!(" The tokenizer {name} is downloading; ask again soon."))
            }
            Some("download_off") => {
                out.push_str(" Tokenizer downloads are off (ZYCODE\\_TOKENIZER\\_DOWNLOAD=0).")
            }
            Some("download_failed") => out.push_str(&format!(
                " The tokenizer {name} could not be downloaded{detail}."
            )),
            Some("library_missing") => out.push_str(
                " The agent lacks the tokenizers library (pi-agent-cli-lc\\[tokens\\]).",
            ),
            Some("provider_unsupported") => {
                out.push_str(" The provider of this model cannot count tokens.")
            }
            Some("provider_failed") => {
                out.push_str(&format!(" The provider's count failed{detail}."))
            }
            Some(other) => out.push_str(&format!(" ({}{detail})", escape(other))),
        }
        if self.used.is_some() {
            out.push_str(" The total is the provider's count.");
        }
        out
    }
}

/// The markdown card for one `pi/session/context` result, or `None` when the result is not
/// one. `provider` says that the user asked for the provider's count (`/context exact`).
pub fn render_context_card(raw: &Value, provider: bool) -> Option<String> {
    let b = parse(raw)?;
    let mut md = String::new();
    let title = if provider {
        "Context (the provider's count)"
    } else {
        "Context"
    };
    md.push_str(&format!("**{title}**: {}\n\n", b.header()));

    // The grid: 10 lines of 10 squares.
    let weights: Vec<u64> = b.parts.iter().map(|p| p.tokens).collect();
    let shares = split_cells(&weights, b.filled_cells());
    let mut cells: Vec<&str> = Vec::with_capacity(CONTEXT_CELLS);
    for (part, n) in b.parts.iter().zip(&shares) {
        cells.extend(std::iter::repeat_n(part_square(&part.kind), *n));
    }
    cells.truncate(CONTEXT_CELLS);
    cells.resize(CONTEXT_CELLS, FREE_SQUARE);
    let lines: Vec<String> = cells.chunks(10).map(|row| row.concat()).collect();
    md.push_str(&lines.join("  \n"));
    md.push_str("\n\n");

    // The table: a row for each part that has tokens, then the free tokens.
    md.push_str("| Part | Tokens | Share |\n| --- | ---: | ---: |\n");
    for p in b.parts.iter().filter(|p| p.tokens > 0) {
        let (label, one, many) = part_label(&p.kind);
        let mark = if b.counted() && p.method == "estimate" {
            "\\~"
        } else {
            ""
        };
        let detail = match p.count {
            Some(n) if !one.is_empty() => format!(" ({n} {})", if n == 1 { one } else { many }),
            _ => String::new(),
        };
        md.push_str(&format!(
            "| {} {label}{detail} | {mark}{} | {} |\n",
            part_square(&p.kind),
            fmt_tok(p.tokens),
            share(p.tokens, b.estimated)
        ));
    }
    if let Some(size) = b.size {
        md.push_str(&format!(
            "| {FREE_SQUARE} Free | {} | |\n",
            fmt_tok(size.saturating_sub(b.shown()))
        ));
    }
    md.push('\n');

    // Rule U3: the size of each project instruction file, and the agent's hint.
    if !b.files.is_empty() {
        md.push_str("Project files:\n\n");
        for (path, bytes) in &b.files {
            md.push_str(&format!("- {} ({bytes} bytes)\n", escape(path)));
        }
        md.push('\n');
        if let Some(hint) = &b.files_hint {
            md.push_str(&format!("{}\n\n", escape(hint)));
        }
    }

    if b.estimated > 0 {
        md.push_str(&format!(
            "Stable prefix: {} tokens ({} of the {}): system prompt, project files, skills, tools.\n\n",
            fmt_tok(b.prefix),
            share(b.prefix, b.estimated),
            if b.counted() { "parts" } else { "estimate" }
        ));
    }
    md.push_str(&b.counter_note());
    md.push('\n');
    Some(md)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(method: &str, used: Option<u64>, size: Option<u64>) -> Value {
        let mut v = json!({
            "sessionId": "s1",
            "estimator": "chars/4",
            "counter": { "method": method },
            "parts": [
                { "kind": "system_prompt", "tokens": 3000, "method": method },
                { "kind": "context_files", "tokens": 1000, "count": 2, "method": method },
                { "kind": "tool_definitions", "tokens": 4000, "count": 1, "method": method },
                { "kind": "user_messages", "tokens": 2000, "count": 3, "method": method },
                { "kind": "reasoning", "tokens": 0, "method": method },
            ],
            "estimatedTokens": 10000,
            "prefixTokens": 8000,
        });
        if let Some(u) = used {
            v["used"] = json!(u);
        }
        if let Some(s) = size {
            v["size"] = json!(s);
        }
        v
    }

    fn grid(md: &str) -> Vec<String> {
        md.lines()
            .filter(|l| {
                l.starts_with([
                    '\u{2b1b}',
                    '\u{2b1c}',
                    '\u{1f7eb}',
                    '\u{1f7e6}',
                    '\u{1f7e9}',
                ])
            })
            .filter(|l| !l.starts_with('|'))
            .map(|l| l.trim_end().to_owned())
            .collect()
    }

    #[test]
    fn the_command_is_read_only_from_a_whole_word() {
        assert_eq!(
            parse_context_command("/context"),
            Some(ContextCommand::Local)
        );
        assert_eq!(
            parse_context_command("  /context  "),
            Some(ContextCommand::Local)
        );
        assert_eq!(
            parse_context_command("/context exact"),
            Some(ContextCommand::Provider)
        );
        assert_eq!(
            parse_context_command("/context EXACT"),
            Some(ContextCommand::Provider)
        );
        assert_eq!(
            parse_context_command("/context please"),
            Some(ContextCommand::Usage)
        );
        assert_eq!(parse_context_command("/contexts"), None);
        assert_eq!(parse_context_command("what is /context"), None);
        assert_eq!(parse_context_command("/compact"), None);
        assert_eq!(ContextCommand::Provider.count(), Some("provider"));
        assert_eq!(ContextCommand::Local.count(), None);
    }

    #[test]
    fn the_grid_fills_the_share_of_the_window_that_the_provider_counted() {
        // 50k of 200k: 25 of 100 cells; the parts split them 3:1:4:2.
        let md =
            render_context_card(&sample("tokenizer", Some(50_000), Some(200_000)), false).unwrap();
        let rows = grid(&md);
        assert_eq!(rows.len(), 10, "{md}");
        let all: String = rows.concat();
        let n = |sq: &str| all.matches(sq).count();
        assert_eq!(n("\u{2b1b}"), 8); // 7.5 -> 8 (largest remainder)
        assert_eq!(n("\u{1f7eb}"), 2); // 2.5 -> 2
        assert_eq!(n("\u{1f7e6}"), 10);
        assert_eq!(n("\u{1f7e9}"), 5);
        assert_eq!(n("\u{2b1c}"), 75);
        assert!(
            md.starts_with("**Context**: 50.0k / 200k tokens (25.00%)"),
            "{md}"
        );
        assert!(md.contains("| \u{2b1c} Free | 150k | |"), "{md}");
        assert!(md.contains("The total is the provider's count."), "{md}");
    }

    #[test]
    fn before_the_first_reply_the_grid_is_the_estimate() {
        let md = render_context_card(&sample("estimate", None, Some(100_000)), false).unwrap();
        assert!(md.contains("~10.0k / 100k tokens (10.00%, estimated before the first reply)"));
        let all: String = grid(&md).concat();
        assert_eq!(all.matches('\u{2b1c}').count(), 90);
        assert!(md.contains("Part sizes are estimates"), "{md}");
        assert!(!md.contains("provider's count."), "{md}");
    }

    #[test]
    fn without_a_window_every_cell_is_a_part() {
        let md = render_context_card(&sample("estimate", None, None), false).unwrap();
        assert!(md.contains("the model declares no context window"));
        assert_eq!(grid(&md).concat().matches('\u{2b1c}').count(), 0);
        assert!(!md.contains("Free"));
    }

    #[test]
    fn the_table_lists_parts_with_tokens_and_their_counts() {
        let md =
            render_context_card(&sample("tokenizer", Some(50_000), Some(200_000)), true).unwrap();
        assert!(md.starts_with("**Context (the provider's count)**"));
        assert!(
            md.contains("| \u{2b1b} System prompt | 3.0k | 30% |"),
            "{md}"
        );
        assert!(
            md.contains("| \u{1f7eb} Project files (2 files) | 1.0k | 10% |"),
            "{md}"
        );
        assert!(
            md.contains("Tool definitions (1 tool) | 4.0k | 40% |"),
            "{md}"
        );
        assert!(md.contains("Your messages (3 messages)"), "{md}");
        assert!(
            !md.contains("Reasoning"),
            "a part with no tokens has no row: {md}"
        );
        assert!(
            md.contains("Stable prefix: 8.0k tokens (80% of the parts)"),
            "{md}"
        );
    }

    #[test]
    fn a_counted_card_marks_the_estimated_parts() {
        let mut raw = sample("tokenizer", Some(50_000), Some(200_000));
        raw["parts"][3]["method"] = json!("estimate");
        let md = render_context_card(&raw, false).unwrap();
        assert!(md.contains("| \\~2.0k |"), "{md}");
        assert!(
            md.contains("Parts with \\~ are estimates (images)."),
            "{md}"
        );
    }

    #[test]
    fn the_notes_say_why_a_count_is_less_exact() {
        let mut raw = sample("estimate", None, Some(200_000));
        raw["counter"]["note"] = json!("no_tokenizer");
        let md = render_context_card(&raw, false).unwrap();
        assert!(md.contains("/context exact asks the provider"), "{md}");
        raw["counter"] =
            json!({ "method": "estimate", "note": "provider_failed", "detail": "HTTP 500 | <b>" });
        let md = render_context_card(&raw, true).unwrap();
        assert!(
            md.contains("The provider's count failed: HTTP 500 \\| \\<b\\>."),
            "{md}"
        );
    }

    #[test]
    fn agent_text_cannot_break_the_table() {
        let mut raw = sample("estimate", None, None);
        raw["parts"] = json!([{ "kind": "odd|*kind*", "tokens": 5 }]);
        raw["estimatedTokens"] = json!(5);
        let md = render_context_card(&raw, false).unwrap();
        assert!(
            md.contains("odd\\|\\*kind\\* (") || md.contains("odd\\|\\*kind\\* |"),
            "{md}"
        );
    }

    #[test]
    fn a_result_without_parts_is_not_a_card() {
        assert_eq!(
            render_context_card(&json!({ "sessionId": "s1" }), false),
            None
        );
        assert_eq!(render_context_card(&json!("nope"), false), None);
    }

    #[test]
    fn token_counts_and_shares_read_like_zypi() {
        assert_eq!(fmt_tok(123), "123");
        assert_eq!(fmt_tok(1234), "1.2k");
        assert_eq!(fmt_tok(99_499), "99.5k");
        assert_eq!(fmt_tok(187_600), "188k");
        assert_eq!(fmt_tok(1_000_000), "1.0m");
        assert_eq!(share(0, 0), "-");
        assert_eq!(share(1, 100_000), "0.1%");
        assert_eq!(share(55, 100), "55%");
        assert_eq!(split_cells(&[1, 1, 1], 10), vec![4, 3, 3]);
        assert_eq!(split_cells(&[0, 0], 10), vec![0, 0]);
    }

    #[test]
    fn the_card_lists_the_project_files_and_the_hint() {
        let md = render_context_card(&sample("estimate", None, Some(100_000)), false).unwrap();
        assert!(!md.contains("Project files:\n"));
        let mut raw = sample("estimate", None, Some(100_000));
        raw["contextFiles"] = json!([
            {"path": "/w/AGENTS_x.md", "bytes": 9000},
            {"path": "/w/CLAUDE.md", "bytes": 12},
        ]);
        raw["contextFilesHint"] = json!("Rules that a tool can check work better as a lint rule.");
        let md = render_context_card(&raw, false).unwrap();
        assert!(md.contains(
            "Project files:\n\n- /w/AGENTS\\_x.md (9000 bytes)\n- /w/CLAUDE.md (12 bytes)\n\nRules that a tool can check work better as a lint rule.\n\nStable prefix"
        ), "{md}");
    }
}

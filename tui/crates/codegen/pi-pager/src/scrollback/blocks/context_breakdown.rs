//! ContextBreakdownBlock — the `/context` view: what the next model call carries, part by part
//! (ACP extension X13, `pi/session/context`).
//!
//! Keeps the typed response and formats at render time, like [`super::ContextInfoBlock`], so a
//! theme switch recolors the view without asking the agent again.
//!
//! ```text
//! Context
//!
//! 12.0k / 200k tokens (6.00%)
//!
//! ■ ■ ■ ■ ■ ■ □ □ □ □ □ □ □ □ □ □ □ □ □ □
//! □ □ □ □ □ □ □ □ □ □ □ □ □ □ □ □ □ □ □ □
//! ...
//!
//! ■ System prompt    1.2k tokens  (12%)
//! ■ Project files     800 tokens   (8%) · 2 files
//! ■ Tool definitions 5.6k tokens  (57%) · 12 tools
//! ■ Tool results     2.2k tokens  (23%) · 3 results
//! □ Free             188k tokens
//!
//! Stable prefix: 7.6k tokens (78% of the parts): system prompt, project files, skills, tools.
//! Part sizes: tokenizer o200k (text only; the provider adds a few tokens per message). The total
//! is the provider's count.
//! ```
//!
//! Each part says how the agent counted it (`method`). When the parts are counted with a
//! tokenizer or by the provider, a part that is still an estimate (one with an image) shows `~`
//! before its tokens. The last line says what counted the parts and, from `counter.note`, why a
//! count is less exact than it could be.
//!
//! The grid is a heatmap of the window: one cell is 1% of it. The filled cells are the provider's
//! count from the last `usage_update` (the estimate before the first reply); they are split among
//! the parts by the estimated share of each part. Without a declared window the grid is the
//! estimate itself, and the header says so.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::appearance::AppearanceConfig;
use crate::render::wrapping::word_wrap_lines;
use crate::scrollback::block::BlockContent;
use crate::scrollback::types::{AccentStyle, BlockContext, BlockLine, BlockOutput};
use crate::theme::{Theme, quantize};
use pi_acp_lib::extensions::context::{ContextBreakdownResponse, METHOD_ESTIMATE};

/// Cells in the grid. Each one is 1% of the window.
const CELLS: usize = 100;

/// Terminal width under which the grid is 10×10 instead of 5×20.
const NARROW_BREAKPOINT: u16 = 50;

/// Block that renders one `pi/session/context` response in scrollback.
#[derive(Debug, Clone)]
pub struct ContextBreakdownBlock {
    pub snapshot: ContextBreakdownResponse,
}

/// Label and count noun (singular, plural) of a part kind. A kind this client does not know shows
/// under its raw name.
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
        other => return (other.to_string(), "item", "items"),
    };
    (label.to_string(), one, many)
}

/// Color of a part kind in the grid and the legend.
fn part_color(kind: &str, theme: &Theme) -> Color {
    quantize(match kind {
        "system_prompt" => theme.gray_bright,
        "context_files" => theme.path,
        "skills" => theme.accent_skill,
        "tool_definitions" => theme.accent_tool,
        "user_messages" => theme.accent_user,
        "assistant_text" => theme.accent_assistant,
        "reasoning" => theme.accent_thinking,
        "tool_calls" => theme.command,
        "tool_results" => theme.running,
        "summaries" => theme.accent_verify,
        _ => theme.text_secondary,
    })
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
        .map(|&w| w as f64 * cells as f64 / total as f64)
        .collect();
    let mut shares: Vec<usize> = exact.iter().map(|e| e.floor() as usize).collect();
    let mut left = cells.saturating_sub(shares.iter().sum());
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|&a, &b| {
        let ra = exact[a] - exact[a].floor();
        let rb = exact[b] - exact[b].floor();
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

/// Compact token count (`123`, `1.2k`, `188k`, `1.0m`).
fn fmt_tok(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    } else if n >= 99_500 {
        format!("{}k", (n + 500) / 1000)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        format!("{n}")
    }
}

/// Share as a percent string; a nonzero share never shows as `0%`.
fn percent(part: u64, total: u64) -> String {
    if total == 0 {
        return "-".to_string();
    }
    let p = (part as f64 / total as f64 * 100.0).max(if part > 0 { 0.1 } else { 0.0 });
    if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

/// One legend row before the columns are aligned.
struct Row {
    color: Color,
    glyph: &'static str,
    label: String,
    tokens: u64,
    /// An estimate among counted parts: shows `~` before the tokens.
    approximate: bool,
    share: Option<String>,
    detail: Option<String>,
}

impl ContextBreakdownBlock {
    pub fn new(snapshot: ContextBreakdownResponse) -> Self {
        Self { snapshot }
    }

    /// Whether the parts were counted (with a tokenizer or by the provider), not estimated.
    fn counted(&self) -> bool {
        self.snapshot.counter.method != METHOD_ESTIMATE
    }

    /// The last line: what counted the parts, why a count is less exact than it could be, and
    /// whether the total is the provider's.
    fn counter_note(&self) -> String {
        let s = &self.snapshot;
        let counter = &s.counter;
        let name = counter.tokenizer.as_deref().unwrap_or("of the model");
        let detail = counter
            .detail
            .as_deref()
            .map(|d| format!(": {d}"))
            .unwrap_or_default();
        let mut out = match counter.method.as_str() {
            "tokenizer" => format!(
                "Part sizes: tokenizer {name} (text only; the provider adds a few tokens per message)."
            ),
            "provider" => "Part sizes: the provider's count, part by part.".to_string(),
            _ => "Part sizes are estimates (4 characters \u{2248} 1 token).".to_string(),
        };
        if self.counted()
            && s.parts
                .iter()
                .any(|p| p.method == METHOD_ESTIMATE && p.tokens > 0)
        {
            out.push_str(" Parts with ~ are estimates (images).");
        }
        let why = match counter.note.as_deref() {
            Some("no_tokenizer") => " No tokenizer is known for this model; /context exact asks \
                                     the provider where it can count."
                .to_string(),
            Some("downloading") => {
                format!(" The tokenizer {name} is downloading; run /context again soon.")
            }
            Some("download_off") => {
                " Tokenizer downloads are off (ZYCODE_TOKENIZER_DOWNLOAD=0).".to_string()
            }
            Some("download_failed") => {
                format!(" The tokenizer {name} could not be downloaded{detail}.")
            }
            Some("library_missing") => {
                " The agent lacks the tokenizers library (pi-agent-cli-lc[tokens]).".to_string()
            }
            Some("provider_unsupported") => {
                " The provider of this model cannot count tokens.".to_string()
            }
            Some("provider_failed") => format!(" The provider's count failed{detail}."),
            Some(other) => format!(" ({other}{detail})"),
            None => String::new(),
        };
        out.push_str(&why);
        if s.used.is_some() {
            out.push_str(" The total is the provider's count.");
        }
        out
    }

    /// Tokens the filled cells stand for: the provider's count, or the estimate before the first
    /// reply.
    fn shown_tokens(&self) -> u64 {
        self.snapshot.used.unwrap_or(self.snapshot.estimated_tokens)
    }

    /// Filled cells of the grid. With a window: its share of the window. Without: the whole grid
    /// is the estimate.
    fn filled_cells(&self) -> usize {
        let shown = self.shown_tokens();
        match self.snapshot.size {
            Some(size) if size > 0 => {
                ((shown as f64 / size as f64 * CELLS as f64).round() as usize).min(CELLS)
            }
            _ if self.snapshot.estimated_tokens > 0 => CELLS,
            _ => 0,
        }
    }

    /// The color of each grid cell, in reading order. `None` is a free cell.
    fn cell_kinds(&self) -> Vec<Option<usize>> {
        let weights: Vec<u64> = self.snapshot.parts.iter().map(|p| p.tokens).collect();
        let shares = split_cells(&weights, self.filled_cells());
        let mut cells: Vec<Option<usize>> = Vec::with_capacity(CELLS);
        for (idx, share) in shares.iter().enumerate() {
            cells.extend(std::iter::repeat_n(Some(idx), *share));
        }
        cells.resize(CELLS, None);
        cells
    }

    fn header(&self) -> String {
        let s = &self.snapshot;
        match (s.used, s.size) {
            (Some(used), Some(size)) if size > 0 => format!(
                "{} / {} tokens ({:.2}%)",
                fmt_tok(used),
                fmt_tok(size),
                used as f64 / size as f64 * 100.0
            ),
            (None, Some(size)) if size > 0 => format!(
                "~{} / {} tokens ({:.2}%, estimated before the first reply)",
                fmt_tok(s.estimated_tokens),
                fmt_tok(size),
                s.estimated_tokens as f64 / size as f64 * 100.0
            ),
            (Some(used), _) => format!(
                "{} tokens (the model declares no context window)",
                fmt_tok(used)
            ),
            (None, _) => format!(
                "~{} tokens (the model declares no context window)",
                fmt_tok(s.estimated_tokens)
            ),
        }
    }

    fn rows(&self, theme: &Theme) -> Vec<Row> {
        let s = &self.snapshot;
        let mut rows: Vec<Row> = s
            .parts
            .iter()
            .filter(|p| p.tokens > 0)
            .map(|p| {
                let (label, one, many) = part_label(&p.kind);
                let detail = p.count.filter(|_| !one.is_empty()).map(|n| {
                    let noun = if n == 1 { one } else { many };
                    format!("{n} {noun}")
                });
                Row {
                    color: part_color(&p.kind, theme),
                    glyph: crate::glyphs::square_filled(),
                    label,
                    tokens: p.tokens,
                    approximate: self.counted() && p.method == METHOD_ESTIMATE,
                    share: Some(percent(p.tokens, s.estimated_tokens)),
                    detail,
                }
            })
            .collect();
        if let Some(size) = s.size.filter(|&size| size > 0) {
            rows.push(Row {
                color: quantize(theme.gray_dim),
                glyph: crate::glyphs::square_hollow(),
                label: "Free".to_string(),
                tokens: size.saturating_sub(self.shown_tokens()),
                approximate: false,
                share: None,
                detail: None,
            });
        }
        rows
    }

    fn build_lines(&self, theme: &Theme, width: u16) -> Vec<Line<'static>> {
        let s = &self.snapshot;
        let muted = theme.muted();
        let bold = Style::default()
            .fg(theme.text_primary)
            .add_modifier(Modifier::BOLD);
        let label_style = Style::default().fg(theme.text_secondary);
        let free_color = quantize(theme.gray_dim);

        let mut lines = vec![
            Line::from(Span::styled("Context", bold)),
            Line::from(""),
            Line::from(Span::styled(self.header(), label_style)),
            Line::from(""),
        ];

        let row_len = if width < NARROW_BREAKPOINT { 10 } else { 20 };
        let colors: Vec<Color> = s.parts.iter().map(|p| part_color(&p.kind, theme)).collect();
        let cells = self.cell_kinds();
        for chunk in cells.chunks(row_len) {
            let mut spans = Vec::with_capacity(row_len * 2);
            for (i, cell) in chunk.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(" "));
                }
                let (glyph, color) = match cell {
                    Some(idx) => (crate::glyphs::square_filled(), colors[*idx]),
                    None => (crate::glyphs::square_hollow(), free_color),
                };
                spans.push(Span::styled(glyph.to_string(), Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));

        let rows = self.rows(theme);
        let label_width = rows
            .iter()
            .map(|r| r.label.chars().count())
            .max()
            .unwrap_or(0)
            + 1;
        let tokens_text = |r: &Row| {
            let mark = if r.approximate { "~" } else { "" };
            format!("{mark}{}", fmt_tok(r.tokens))
        };
        let tokens_width = rows
            .iter()
            .map(|r| tokens_text(r).chars().count())
            .max()
            .unwrap_or(0);
        let share_width = rows
            .iter()
            .filter_map(|r| r.share.as_ref().map(|p| p.chars().count() + 2))
            .max()
            .unwrap_or(0);
        for row in &rows {
            let mut spans = vec![
                Span::styled(format!("{} ", row.glyph), Style::default().fg(row.color)),
                Span::styled(format!("{:<label_width$}", row.label), label_style),
                Span::styled(format!("{:>tokens_width$} tokens", tokens_text(row)), muted),
            ];
            if let Some(share) = &row.share {
                spans.push(Span::styled(
                    format!("  {:>share_width$}", format!("({share})")),
                    muted,
                ));
            }
            if let Some(detail) = &row.detail {
                spans.push(Span::styled(format!(" \u{00b7} {detail}"), muted));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));

        // Rule U3: the size of each project instruction file, and the agent's hint when they
        // are large together.
        if !s.context_files.is_empty() {
            lines.push(Line::from(Span::styled("Project files:", label_style)));
            let bytes_width = s
                .context_files
                .iter()
                .map(|f| f.bytes.to_string().len())
                .max()
                .unwrap_or(0);
            for file in &s.context_files {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {:>bytes_width$} bytes  ", file.bytes), muted),
                    Span::styled(file.path.clone(), label_style),
                ]));
            }
            if let Some(hint) = &s.context_files_hint {
                lines.push(Line::from(Span::styled(
                    hint.clone(),
                    Style::default().fg(theme.warning),
                )));
            }
            lines.push(Line::from(""));
        }

        if s.estimated_tokens > 0 {
            lines.push(Line::from(Span::styled(
                format!(
                    "Stable prefix: {} tokens ({} of the {}): system prompt, project files, skills, tools.",
                    fmt_tok(s.prefix_tokens),
                    percent(s.prefix_tokens, s.estimated_tokens),
                    if self.counted() { "parts" } else { "estimate" }
                ),
                muted,
            )));
        }
        lines.push(Line::from(Span::styled(self.counter_note(), muted)));
        lines
    }
}

impl BlockContent for ContextBreakdownBlock {
    fn output(&self, ctx: &BlockContext) -> BlockOutput {
        let theme = Theme::current();
        let styled = self.build_lines(&theme, ctx.width);
        let mut lines: Vec<BlockLine> = word_wrap_lines(styled, ctx.width as usize)
            .into_iter()
            .map(|line| BlockLine::styled(line).with_selection_range(Some(0)))
            .collect();
        if let Some(max) = ctx.max_lines.map(|m| m as usize)
            && max > 0
            && lines.len() > max
        {
            lines.truncate(max);
        }
        if lines.is_empty() {
            lines.push(BlockLine::styled(Line::from("")).with_selection_range(Some(0)));
        }
        BlockOutput { lines }
    }

    fn accent(&self, _ctx: &BlockContext) -> Option<AccentStyle> {
        None
    }

    fn has_vpad_for(&self, _appearance: &AppearanceConfig) -> bool {
        false
    }

    fn has_raw_mode(&self) -> bool {
        false
    }

    fn is_foldable(&self) -> bool {
        false
    }

    fn is_selectable(&self) -> bool {
        false
    }

    fn is_groupable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pi_acp_lib::extensions::context::{ContextCounter, ContextFileSize, ContextPart};

    fn part(kind: &str, tokens: u64, count: Option<u64>) -> ContextPart {
        ContextPart {
            kind: kind.to_string(),
            tokens,
            count,
            method: METHOD_ESTIMATE.to_string(),
        }
    }

    fn snapshot(used: Option<u64>, size: Option<u64>) -> ContextBreakdownResponse {
        let parts = vec![
            part("system_prompt", 1_000, None),
            part("context_files", 500, Some(2)),
            part("skills", 0, Some(0)),
            part("tool_definitions", 3_500, Some(12)),
            part("user_messages", 100, Some(1)),
            part("assistant_text", 400, None),
            part("reasoning", 0, None),
            part("tool_calls", 0, Some(0)),
            part("tool_results", 4_500, Some(3)),
            part("summaries", 0, Some(0)),
        ];
        ContextBreakdownResponse {
            session_id: "s1".into(),
            estimator: "chars/4".into(),
            counter: ContextCounter::default(),
            estimated_tokens: parts.iter().map(|p| p.tokens).sum(),
            prefix_tokens: 5_000,
            parts,
            used,
            size,
            context_files: Vec::new(),
            context_files_hint: None,
        }
    }

    fn text(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn split_cells_adds_up_and_follows_the_weights() {
        assert_eq!(split_cells(&[1, 1, 1], 10).iter().sum::<usize>(), 10);
        assert_eq!(split_cells(&[3, 1, 0], 4), vec![3, 1, 0]);
        assert_eq!(split_cells(&[0, 0], 5), vec![0, 0]);
        // A zero part never gets a remainder cell.
        assert_eq!(split_cells(&[1, 0, 1], 3)[1], 0);
    }

    #[test]
    fn the_filled_cells_are_the_provider_count_split_by_the_estimate() {
        // 20k of a 200k window: 10 cells, split 1k:0.5k:3.5k:0.1k:0.4k:4.5k of 10k.
        let block = ContextBreakdownBlock::new(snapshot(Some(20_000), Some(200_000)));
        let cells = block.cell_kinds();
        assert_eq!(cells.len(), CELLS);
        assert_eq!(cells.iter().filter(|c| c.is_some()).count(), 10);
        let of = |idx: usize| cells.iter().filter(|c| **c == Some(idx)).count();
        assert_eq!(of(3), 4); // tool definitions: 3.5 cells, rounded up by remainder
        assert_eq!(of(8), 4); // tool results: 4.5 cells
        assert_eq!(of(2), 0); // skills: zero tokens
    }

    #[test]
    fn before_the_first_reply_the_grid_shows_the_estimate() {
        let block = ContextBreakdownBlock::new(snapshot(None, Some(100_000)));
        assert_eq!(block.filled_cells(), 10);
        assert!(block.header().starts_with("~10.0k / 100k tokens"));
        assert!(block.header().contains("estimated"));
    }

    #[test]
    fn without_a_window_the_grid_is_the_estimate_and_there_is_no_free_row() {
        let block = ContextBreakdownBlock::new(snapshot(Some(12_000), None));
        assert_eq!(block.filled_cells(), CELLS);
        let all = text(&block.build_lines(&Theme::current(), 80));
        assert!(all.contains("declares no context window"));
        assert!(!all.contains("Free"));
    }

    #[test]
    fn the_legend_lists_the_nonzero_parts_with_counts_and_the_prefix() {
        let block = ContextBreakdownBlock::new(snapshot(Some(20_000), Some(200_000)));
        let lines = block.build_lines(&Theme::current(), 80);
        let all = text(&lines);
        assert!(all.contains("20.0k / 200k tokens (10.00%)"));
        assert!(all.contains("Tool definitions"));
        assert!(all.contains("12 tools"));
        assert!(all.contains("2 files"));
        assert!(all.contains("1 message"));
        assert!(all.contains("3 results"));
        assert!(!all.contains("Skills"), "zero parts stay out of the legend");
        assert!(!all.contains("Reasoning"));
        assert!(all.contains("Free"));
        assert!(all.contains("180k tokens"));
        assert!(all.contains("Stable prefix: 5.0k tokens (50% of the estimate)"));
        assert!(all.contains("estimates"));
        assert!(all.contains("provider's count"));
        // Five rows of twenty cells in the wide layout.
        let grid_rows = lines.iter().filter(|l| l.spans.len() == 39).count();
        assert_eq!(grid_rows, 5);
    }

    #[test]
    fn the_project_files_show_with_their_sizes_and_the_hint() {
        let mut snap = snapshot(Some(20_000), Some(200_000));
        let all =
            text(&ContextBreakdownBlock::new(snap.clone()).build_lines(&Theme::current(), 80));
        assert!(
            !all.contains("Project files:"),
            "an agent with no list shows none"
        );
        snap.context_files = vec![
            ContextFileSize {
                path: "/w/AGENTS.md".into(),
                bytes: 9_000,
            },
            ContextFileSize {
                path: "/w/CLAUDE.md".into(),
                bytes: 12,
            },
        ];
        let all =
            text(&ContextBreakdownBlock::new(snap.clone()).build_lines(&Theme::current(), 80));
        assert!(
            all.contains("Project files:\n  9000 bytes  /w/AGENTS.md\n    12 bytes  /w/CLAUDE.md")
        );
        assert!(!all.contains("lint rule"));
        snap.context_files_hint =
            Some("Rules that a tool can check work better as a lint rule.".into());
        let all = text(&ContextBreakdownBlock::new(snap).build_lines(&Theme::current(), 80));
        assert!(
            all.contains("/w/CLAUDE.md\nRules that a tool can check work better as a lint rule.")
        );
    }

    #[test]
    fn a_narrow_terminal_gets_ten_rows_of_ten() {
        let block = ContextBreakdownBlock::new(snapshot(Some(20_000), Some(200_000)));
        let lines = block.build_lines(&Theme::current(), 40);
        assert_eq!(lines.iter().filter(|l| l.spans.len() == 19).count(), 10);
    }

    #[test]
    fn an_unknown_kind_shows_under_its_raw_name() {
        let mut snap = snapshot(None, Some(100_000));
        snap.parts.push(part("images", 1_200, Some(1)));
        snap.estimated_tokens += 1_200;
        let all = text(&ContextBreakdownBlock::new(snap).build_lines(&Theme::current(), 80));
        assert!(all.contains("images"));
        assert!(all.contains("1 item"));
    }

    /// Counted parts: a part that is still an estimate shows `~`, and the last line names the
    /// tokenizer. An estimate says why, and points at `/context exact`.
    #[test]
    fn the_last_line_says_how_the_parts_were_counted() {
        let mut snap = snapshot(Some(20_000), Some(200_000));
        for p in &mut snap.parts {
            p.method = if p.kind == "user_messages" {
                METHOD_ESTIMATE.into()
            } else {
                "tokenizer".into()
            };
        }
        snap.counter = ContextCounter {
            method: "tokenizer".into(),
            tokenizer: Some("o200k".into()),
            note: None,
            detail: None,
        };
        let all = text(&ContextBreakdownBlock::new(snap).build_lines(&Theme::current(), 120));
        assert!(all.contains("~100 tokens"), "{all}");
        assert!(!all.contains("~3.5k"));
        assert!(all.contains("tokenizer o200k"));
        assert!(all.contains("Parts with ~ are estimates"));
        assert!(all.contains("of the parts"));
        assert!(all.contains("The total is the provider's count."));

        let mut snap = snapshot(None, Some(200_000));
        snap.counter.note = Some("no_tokenizer".into());
        let all = text(&ContextBreakdownBlock::new(snap).build_lines(&Theme::current(), 120));
        assert!(all.contains("Part sizes are estimates"));
        assert!(all.contains("/context exact"));
        assert!(
            !all.contains('~') || all.contains("~10.0k"),
            "no part is marked: {all}"
        );

        let mut snap = snapshot(None, None);
        snap.counter = ContextCounter {
            method: "tokenizer".into(),
            tokenizer: Some("qwen3".into()),
            note: Some("provider_failed".into()),
            detail: Some("HTTP 429".into()),
        };
        let all = text(&ContextBreakdownBlock::new(snap).build_lines(&Theme::current(), 120));
        assert!(all.contains("The provider's count failed: HTTP 429."));
    }
}

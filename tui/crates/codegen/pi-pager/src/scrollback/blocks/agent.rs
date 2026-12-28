//! AgentMessageBlock - displays agent responses with markdown.

use crate::scrollback::block::BlockContent;
use crate::scrollback::types::{AccentStyle, BlockContext, BlockOutput};

use super::markdown_content::MarkdownContent;
use super::mermaid_content::{self, IuiContent, MermaidContent};
use crate::appearance::AppearanceConfig;

/// Block displaying an agent message with streaming markdown support.
///
/// This block uses [`MarkdownContent`] for incremental markdown rendering
/// with cached word-wrapping.  When text arrives in chunks, call
/// `push_chunk()` to append without re-rendering everything.
///
/// When `ctx.raw` is false, renders pretty markdown (hiding syntax).
/// When `ctx.raw` is true, renders the source markdown as-is.
#[derive(Debug, Clone)]
pub struct AgentMessageBlock {
    content: MarkdownContent,
    /// Cached image references extracted from the markdown source.
    image_refs: Vec<crate::prompt_images::ScrollbackImageRef>,
    /// Cached video references extracted from the markdown source.
    video_refs: Vec<crate::prompt_images::ScrollbackVideoRef>,
    /// Detected ` ```mermaid ` diagrams + render skeleton, populated at
    /// construction/finish (never per streaming chunk) like the media refs.
    mermaid: MermaidContent,
    /// Detected closed ` ```iui ` blocks, populated at construction/finish.
    iui: IuiContent,
}

impl AgentMessageBlock {
    /// Create a new agent message block with complete text.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let image_refs = crate::prompt_images::extract_image_refs(&text);
        let video_refs = crate::prompt_images::extract_video_refs(&text);
        let content = MarkdownContent::new_assistant(text);
        let mermaid = content.mermaid_content();
        let iui = content.iui_content();
        Self {
            content,
            image_refs,
            video_refs,
            mermaid,
            iui,
        }
    }

    /// Create an empty block for streaming.
    pub fn streaming() -> Self {
        let mut content = MarkdownContent::streaming();
        content.enable_iui();
        Self {
            content,
            image_refs: Vec::new(),
            video_refs: Vec::new(),
            mermaid: MermaidContent::default(),
            iui: IuiContent::default(),
        }
    }

    /// Push a streaming chunk of markdown text.
    pub fn push_chunk(&mut self, chunk: &str) {
        self.content.push_chunk(chunk);
    }

    /// Push a chunk without rendering immediately.
    pub fn push_chunk_deferred(&mut self, chunk: &str) {
        self.content.push_chunk_deferred(chunk);
    }

    /// Get the source markdown text.
    pub fn text(&self) -> String {
        self.content.text()
    }

    /// Whether the source markdown is empty (zero-alloc, unlike `text()`).
    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    /// Finish streaming and do a full re-render for safety.
    pub fn finish(&mut self) {
        self.content.finish();
        let text = self.content.text();
        self.image_refs = crate::prompt_images::extract_image_refs(&text);
        self.video_refs = crate::prompt_images::extract_video_refs(&text);
        // Detection runs once the render is final, after the renderer freezes —
        // never per streaming chunk.
        self.mermaid = self.content.mermaid_content();
        self.iui = self.content.iui_content();
    }

    /// The detected Mermaid diagrams for this message (empty until finished or
    /// constructed from complete text).
    pub fn mermaid(&self) -> &MermaidContent {
        &self.mermaid
    }

    /// Set the raw mode, re-rendering if it changed.
    pub fn set_raw_mode(&mut self, raw: bool) {
        self.content.set_raw_mode(raw);
    }

    /// Access the underlying markdown content (for viewer item building).
    pub fn content(&self) -> &MarkdownContent {
        &self.content
    }

    /// Mutable access to the underlying markdown content.
    pub fn content_mut(&mut self) -> &mut MarkdownContent {
        &mut self.content
    }

    /// Get copyable text for this block.
    ///
    /// When `raw` is true, returns the raw markdown source.
    /// When `raw` is false, returns the rendered text (styles stripped).
    pub fn copy_text(&self, raw: bool) -> String {
        if raw {
            self.content.text()
        } else {
            self.content.rendered_plain_text()
        }
    }
}

impl AgentMessageBlock {
    /// Resolve the diagram display mode from the user setting without building
    /// `output()` — cheap enough to gate the per-frame affordance path.
    fn mermaid_display_mode(&self) -> mermaid_content::MermaidDisplay {
        // Minimal mode commits static text with no draw loop to paint the
        // clickable affordance row, so suppress it there (the diagram art still
        // renders; its source stays natively selectable). The inline-overlay
        // force-off flag is set iff minimal.
        mermaid_content::mermaid_display_static(
            crate::appearance::cache::load_render_mermaid(),
            crate::terminal::image::scrollback_inline_overlay_forced_off(),
        )
    }

    fn iui_display_mode(&self) -> mermaid_content::MermaidDisplay {
        mermaid_content::iui_display_static(
            crate::appearance::cache::load_render_iui(),
            crate::terminal::image::scrollback_inline_overlay_forced_off(),
        )
    }

    /// Build the block's output and the diagram/`iui` affordance rows together
    /// so the inserted rows and anchored placements are always derived from the
    /// same layout.
    fn rendered_output(
        &self,
        ctx: &BlockContext,
    ) -> (BlockOutput, Vec<mermaid_content::DiagramAffordance>) {
        let mut out = self.content.output(ctx.width as usize);
        let mut entries: Vec<(std::ops::Range<usize>, String, bool)> = Vec::new();
        if !self.mermaid.is_empty()
            && self.mermaid_display_mode() == mermaid_content::MermaidDisplay::Affordances
        {
            for (idx, range) in self.content.mermaid_block_ranges().into_iter().enumerate() {
                entries.push((
                    range,
                    self.mermaid.source(idx).unwrap_or_default().to_string(),
                    false,
                ));
            }
        }
        if !self.iui.is_empty()
            && self.iui_display_mode() == mermaid_content::MermaidDisplay::Affordances
        {
            for (idx, range) in self.content.iui_block_ranges().into_iter().enumerate() {
                entries.push((
                    range,
                    self.iui.source(idx).unwrap_or_default().to_string(),
                    true,
                ));
            }
        }
        if entries.is_empty() {
            return (out, Vec::new());
        }
        let affordances = mermaid_content::apply_affordance_entries(&mut out, &entries);
        (out, affordances)
    }
}

impl BlockContent for AgentMessageBlock {
    fn output(&self, ctx: &BlockContext) -> BlockOutput {
        // Common path: no diagrams or iui blocks (or raw mode).
        if ctx.raw || (self.mermaid.is_empty() && self.iui.is_empty()) {
            return self.content.output(ctx.width as usize);
        }
        self.rendered_output(ctx).0
    }

    fn diagram_affordances(&self, ctx: &BlockContext) -> Vec<mermaid_content::DiagramAffordance> {
        let want_mermaid = !self.mermaid.is_empty()
            && self.mermaid_display_mode() == mermaid_content::MermaidDisplay::Affordances;
        let want_iui = !self.iui.is_empty()
            && self.iui_display_mode() == mermaid_content::MermaidDisplay::Affordances;
        if ctx.raw || (!want_mermaid && !want_iui) {
            return Vec::new();
        }
        self.rendered_output(ctx).1
    }

    fn estimate_extra_rows(&self) -> u16 {
        if self.content.is_raw() {
            return 0;
        }
        let mut extra = 0usize;
        if !self.mermaid.is_empty()
            && self.mermaid_display_mode() != mermaid_content::MermaidDisplay::SourceOnly
        {
            extra += self.mermaid.len();
        }
        if !self.iui.is_empty()
            && self.iui_display_mode() != mermaid_content::MermaidDisplay::SourceOnly
        {
            extra += self.iui.len();
        }
        extra as u16
    }

    fn accent(&self, _ctx: &BlockContext) -> Option<AccentStyle> {
        None
    }

    fn has_vpad_for(&self, _appearance: &AppearanceConfig) -> bool {
        false
    }

    fn has_raw_mode(&self) -> bool {
        true
    }

    fn is_foldable(&self) -> bool {
        false
    }

    fn image_references(&self) -> &[crate::prompt_images::ScrollbackImageRef] {
        &self.image_refs
    }

    fn video_references(&self) -> &[crate::prompt_images::ScrollbackVideoRef] {
        &self.video_refs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::{AppearanceConfig, RenderMermaid};
    use crate::scrollback::types::Selectable;

    fn ctx(width: u16, raw: bool) -> BlockContext {
        BlockContext {
            mode: crate::scrollback::DisplayMode::Expanded,
            is_running: false,
            width,
            raw,
            max_lines: None,
            appearance: AppearanceConfig::default(),
            is_selected: false,
            cwd: None,
        }
    }

    #[test]
    fn agent_markdown_body_uses_single_logical_range() {
        let block = AgentMessageBlock::new("hello world this should wrap across lines");
        let out = block.output(&ctx(10, false));
        assert!(out.lines.len() > 1);
        assert!(out.lines.iter().all(|line| line.selection_range == Some(0)));
        assert!(
            out.lines
                .iter()
                .all(|line| !matches!(line.selectable, Selectable::None))
        );
    }

    #[test]
    fn agent_copy_text_preserves_raw_semantics() {
        let block = AgentMessageBlock::new("**bold** text");
        assert_eq!(block.copy_text(true), "**bold** text");
        assert_eq!(
            block.copy_text(false),
            block.content().rendered_plain_text()
        );
    }

    #[test]
    fn mermaid_detected_at_construction() {
        let block = AgentMessageBlock::new("```mermaid\nflowchart TD\n  A --> B\n```\n");
        assert_eq!(block.mermaid().len(), 1);
        assert_eq!(block.mermaid().source(0), Some("flowchart TD\n  A --> B\n"));
    }

    #[test]
    fn mermaid_not_detected_during_streaming_until_finish() {
        let mut block = AgentMessageBlock::streaming();
        block.push_chunk("```mermaid\nflowchart TD\n");
        // Fence still open mid-stream → no detection.
        assert!(block.mermaid().is_empty());
        block.push_chunk("A --> B\n```\n");
        assert!(
            block.mermaid().is_empty(),
            "detection runs at finish(), not per chunk"
        );
        block.finish();
        assert_eq!(block.mermaid().len(), 1);
    }

    const MERMAID_MD: &str = "```mermaid\nflowchart TD\n  A --> B\n```\n";

    #[test]
    fn mermaid_treatment_row_shown_in_auto_not_off_not_raw() {
        let non_selectable = |o: &BlockOutput| {
            o.lines
                .iter()
                .filter(|l| matches!(l.selectable, Selectable::None))
                .count()
        };
        // off → plain code block, no extra row.
        crate::appearance::cache::set_render_mermaid(RenderMermaid::Off);
        let off = AgentMessageBlock::new(MERMAID_MD).output(&ctx(40, false));
        assert_eq!(non_selectable(&off), 0, "off mode must not add a row");

        // auto → exactly one extra non-selectable row beneath the diagram (the
        // affordance row). The row is blank in `output()` — the draw loop paints
        // its `◇ mermaid [Open Image] [Copy Image Path] [Copy Source]` buttons.
        crate::appearance::cache::set_render_mermaid(RenderMermaid::Auto);
        let auto = AgentMessageBlock::new(MERMAID_MD).output(&ctx(40, false));
        assert_eq!(
            auto.lines.len(),
            off.lines.len() + 1,
            "auto mode adds one treatment row"
        );
        assert_eq!(non_selectable(&auto), 1);

        // raw → verbatim source, no extra row even in auto.
        crate::appearance::cache::set_render_mermaid(RenderMermaid::Auto);
        let raw = AgentMessageBlock::new(MERMAID_MD).output(&ctx(40, true));
        assert_eq!(non_selectable(&raw), 0, "raw mode shows the fence verbatim");
    }

    #[test]
    fn mermaid_treatment_row_preserves_hyperlink_line_mapping() {
        // The inserted treatment row (caption or affordance) is a joiner-
        // continuation line, so it must NOT add a logical (pre-wrap) line —
        // otherwise the hyperlink overlay walk desyncs for the paragraph after
        // the diagram.
        let md = "before\n\n```mermaid\nA-->B\n```\n\n[link](https://example.com) trailing\n";
        crate::appearance::cache::set_render_mermaid(RenderMermaid::Off);
        let off = AgentMessageBlock::new(md).output(&ctx(60, false));
        crate::appearance::cache::set_render_mermaid(RenderMermaid::Auto);
        let block = AgentMessageBlock::new(md);
        let auto = block.output(&ctx(60, false));

        let logical = |o: &BlockOutput| o.lines.iter().filter(|l| l.joiner.is_none()).count();
        assert_eq!(
            logical(&auto),
            logical(&off),
            "treatment row must not introduce a new logical line",
        );

        // The renderer's hyperlinks are pre-wrap and unchanged by the inserted
        // row (it lives in the BlockOutput, not the renderer). Walk the output's
        // joiners to recover each row's pre-wrap index and confirm the link's
        // pre-wrap line still maps to its row — i.e. the row did not shift it.
        let link_line = block
            .content()
            .with_hyperlinks(|hs| hs.iter().map(|h| h.line_index).min())
            .expect("the trailing link must be detected");
        let mut prewrap = 0usize;
        let mut mapped_text = String::new();
        for (row, line) in auto.lines.iter().enumerate() {
            if row > 0 && line.joiner.is_none() {
                prewrap += 1;
            }
            if prewrap == link_line {
                mapped_text = line
                    .content
                    .spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect();
                break;
            }
        }
        assert!(
            mapped_text.contains("example.com"),
            "link pre-wrap line {link_line} must still map to the link row, got {mapped_text:?}",
        );
    }

    // -- diagram affordance rows ---------------------------------------------

    mod affordances {
        use super::*;

        fn shown_text(out: &BlockOutput) -> String {
            out.lines
                .iter()
                .flat_map(|l| l.content.spans.iter())
                .map(|s| s.content.as_ref())
                .collect()
        }

        /// A detected diagram keeps its source code block on screen and exposes a
        /// single affordance row carrying the diagram source (the data every
        /// lazy `[Open]`/`[Copy path]`/`[Copy source]` button acts on). Rendering
        /// is lazy, so no path/state is tracked on the row.
        #[test]
        fn diagram_exposes_affordance_carrying_source_and_keeps_source_block() {
            crate::appearance::cache::set_render_mermaid(RenderMermaid::On);
            let block = AgentMessageBlock::new("intro\n\n```mermaid\nA-->B\n```\n\nbye\n");

            let affs = block.diagram_affordances(&ctx(60, false));
            assert_eq!(affs.len(), 1, "one diagram → one affordance row");
            assert_eq!(affs[0].source, "A-->B\n");

            // The diagram is shown as its source code block (never an image), and
            // the affordance row sits at its reported (non-selectable) offset.
            let out = block.output(&ctx(60, false));
            assert!(
                shown_text(&out).contains("A-->B"),
                "the source code block stays on screen",
            );
            assert!(matches!(
                out.lines[affs[0].row_offset as usize].selectable,
                Selectable::None
            ));
        }

        #[test]
        fn raw_mode_suppresses_affordances_and_shows_source() {
            crate::appearance::cache::set_render_mermaid(RenderMermaid::On);
            let block = AgentMessageBlock::new("```mermaid\nA-->B\n```\n");

            assert!(
                block.diagram_affordances(&ctx(60, true)).is_empty(),
                "raw mode suppresses affordances",
            );
            assert!(shown_text(&block.output(&ctx(60, true))).contains("A-->B"));

            // Toggling back to pretty restores the affordance row.
            assert_eq!(block.diagram_affordances(&ctx(60, false)).len(), 1);
        }

        #[test]
        fn off_setting_shows_source_with_no_affordances() {
            crate::appearance::cache::set_render_mermaid(RenderMermaid::Off);
            let block = AgentMessageBlock::new("```mermaid\nA-->B\n```\n");
            assert!(block.diagram_affordances(&ctx(60, false)).is_empty());
            assert!(shown_text(&block.output(&ctx(60, false))).contains("A-->B"));
        }

        #[test]
        fn copy_over_diagram_yields_fence_body() {
            use crate::scrollback::block::RenderBlock;
            crate::appearance::cache::set_render_mermaid(RenderMermaid::On);
            // Drive the real whole-block copy path (`copy_visible_text_in_state`
            // → `plain_text_from_output`) rather than re-implementing the
            // selectable filter, so the test tracks production: the source code
            // block is selectable, the blank affordance row is excluded.
            let block = RenderBlock::AgentMessage(AgentMessageBlock::new(
                "```mermaid\nA-->B\nC-->D\n```\n",
            ));
            let copied = block
                .copy_visible_text_in_state(&ctx(60, false))
                .expect("the source code block yields selectable copy text");
            assert!(copied.contains("A-->B"), "copy yields source: {copied:?}");
            assert!(copied.contains("C-->D"), "copy yields source: {copied:?}");
        }

        /// With two diagrams, each affordance row anchors at its OWN
        /// (non-selectable) row in the final output, in document order, and
        /// carries that diagram's own source.
        #[test]
        fn two_diagrams_each_anchor_at_their_own_row() {
            crate::appearance::cache::set_render_mermaid(RenderMermaid::On);
            let md = "intro line\n\n```mermaid\nAAA-->BBB\n```\n\nmid line\n\n```mermaid\nCCC-->DDD\n```\n\nbye line\n";
            let block = AgentMessageBlock::new(md);
            assert_eq!(block.mermaid().len(), 2, "two diagrams");

            let out = block.output(&ctx(60, false));
            let affs = block.diagram_affordances(&ctx(60, false));
            assert_eq!(affs.len(), 2);
            assert!(
                affs[0].row_offset < affs[1].row_offset,
                "diagram order preserved: {} < {}",
                affs[0].row_offset,
                affs[1].row_offset,
            );
            assert_eq!(affs[0].source, "AAA-->BBB\n");
            assert_eq!(affs[1].source, "CCC-->DDD\n");
            for aff in &affs {
                assert!(matches!(
                    out.lines[aff.row_offset as usize].selectable,
                    Selectable::None
                ));
            }
            // Both diagrams' sources remain visible as code blocks.
            assert!(shown_text(&out).contains("AAA-->BBB"));
            assert!(shown_text(&out).contains("CCC-->DDD"));
        }

        const IUI_MD: &str = "Intro.\n\n```iui\nconst [n, setN] = useState(7)\n<Card title=\"Dough\"><Metric label=\"Flour\" value={`${Math.round(n * 122)} g`} /></Card>\n```\n\nOutro.\n";

        #[test]
        fn agent_message_renders_iui_snapshot_and_affordance_by_setting() {
            use crate::appearance::RenderIui;
            crate::appearance::cache::set_render_iui(RenderIui::Auto);
            let block = AgentMessageBlock::new(IUI_MD);
            let auto_out = block.output(&ctx(60, false));
            let auto_text = shown_text(&auto_out);
            assert!(
                auto_text.contains("Interactive view · changes only this view"),
                "auto mode must frame snapshot: {auto_text:?}"
            );
            assert!(auto_text.contains("Flour: 854 g"), "got: {auto_text:?}");
            let affs = block.diagram_affordances(&ctx(60, false));
            assert_eq!(affs.len(), 1);
            assert!(affs[0].is_iui);
            assert!(affs[0].source.contains("useState(7)"));
            assert!(matches!(
                auto_out.lines[affs[0].row_offset as usize].selectable,
                Selectable::None
            ));

            // Switching to Off live falls back to raw source and hides affordance row.
            crate::appearance::cache::set_render_iui(RenderIui::Off);
            let off_out = block.output(&ctx(60, false));
            let off_text = shown_text(&off_out);
            assert!(off_text.contains("useState(7)"), "got: {off_text:?}");
            assert!(
                !off_text.contains("Interactive view · changes only this view"),
                "off mode must not frame snapshot: {off_text:?}"
            );
            assert!(block.diagram_affordances(&ctx(60, false)).is_empty());

            // Switching back to On restores snapshot frame and affordance row.
            crate::appearance::cache::set_render_iui(RenderIui::On);
            let on_text = shown_text(&block.output(&ctx(60, false)));
            assert!(on_text.contains("Flour: 854 g"), "got: {on_text:?}");
            assert_eq!(block.diagram_affordances(&ctx(60, false)).len(), 1);
            crate::appearance::cache::set_render_iui(RenderIui::Auto);
        }

        #[test]
        fn thinking_block_never_renders_iui_even_when_on() {
            use crate::appearance::RenderIui;
            crate::appearance::cache::set_render_iui(RenderIui::On);
            let thinking = crate::scrollback::blocks::ThinkingBlock::new(IUI_MD);
            let out = thinking.output(&ctx(60, false));
            let text = shown_text(&out);
            assert!(
                text.contains("useState(7)"),
                "thinking must show raw source: {text:?}"
            );
            assert!(
                !text.contains("Interactive view · changes only this view"),
                "thinking must never interpret iui: {text:?}"
            );
            assert!(thinking.diagram_affordances(&ctx(60, false)).is_empty());
            crate::appearance::cache::set_render_iui(RenderIui::Auto);
        }

        #[test]
        fn mixed_mermaid_and_iui_affordances_keep_document_order() {
            use crate::appearance::RenderIui;
            crate::appearance::cache::set_render_mermaid(RenderMermaid::On);
            crate::appearance::cache::set_render_iui(RenderIui::On);
            let md = "```mermaid\nA-->B\n```\n\n```iui\nconst [x, setX] = useState(2)\n<Card title=\"T\"><Text>{x}</Text></Card>\n```\n\n```mermaid\nC-->D\n```\n";
            let block = AgentMessageBlock::new(md);
            let affs = block.diagram_affordances(&ctx(60, false));
            assert_eq!(affs.len(), 3);
            assert_eq!(
                affs.iter().map(|a| a.is_iui).collect::<Vec<_>>(),
                vec![false, true, false]
            );
            assert!(affs[0].row_offset < affs[1].row_offset);
            assert!(affs[1].row_offset < affs[2].row_offset);
            crate::appearance::cache::set_render_iui(RenderIui::Auto);
        }
    }
}

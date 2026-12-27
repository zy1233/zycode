use pi_markdown::{MarkdownStyle, StreamingMarkdownRenderer};

fn render_plain(renderer: &StreamingMarkdownRenderer) -> String {
    renderer
        .view()
        .lines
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
fn closed_iui_renders_snapshot_frame_only_when_enabled() {
    let md = "Intro.\n\n```iui\nconst [n, setN] = useState(7)\n<Card title=\"Dough\"><Metric label=\"Flour\" value={`${Math.round(n * 122)} g`} /></Card>\n```\n\nOutro.";

    // Default render_iui == false keeps raw source.
    let mut off = StreamingMarkdownRenderer::new(MarkdownStyle::default(), true);
    off.push(md);
    off.finish(None);
    let off_text = render_plain(&off);
    assert!(off_text.contains("useState(7)"), "got:\n{off_text}");
    assert!(
        !off_text.contains("Interactive view · changes only this view"),
        "must not draw frame when render_iui is false:\n{off_text}"
    );

    // Enabled renders framed snapshot() while preserving CodeBlockSpan for Copy Source.
    let mut on = StreamingMarkdownRenderer::new(MarkdownStyle::default(), true);
    on.set_render_iui(true);
    on.push(md);
    on.finish(None);
    let on_text = render_plain(&on);
    assert!(
        on_text.contains("Interactive view · changes only this view"),
        "missing frame header:\n{on_text}"
    );
    assert!(on_text.contains("Dough"), "missing card title:\n{on_text}");
    assert!(
        on_text.contains("Flour: 854 g"),
        "missing computed metric:\n{on_text}"
    );
    assert!(
        !on_text.contains("useState(7)"),
        "snapshot should replace raw source:\n{on_text}"
    );
    let iui_span = on
        .view()
        .code_blocks
        .iter()
        .find(|s| s.info == "iui")
        .expect("iui CodeBlockSpan preserved for Copy Source");
    assert!(iui_span.body.contains("useState(7)"));

    // Clone preserves render_iui.
    let cloned = on.clone();
    assert!(render_plain(&cloned).contains("Flour: 854 g"));
}

#[test]
fn open_iui_fence_shows_raw_source_until_closed() {
    let open = "```iui\nconst [n, setN] = useState(3)\n<Card title=\"Live\"><Metric label=\"X\" value={`${n}`} /></Card>\n";
    let mut r = StreamingMarkdownRenderer::new(MarkdownStyle::default(), true);
    r.set_render_iui(true);
    r.push_and_render(open, None);
    let open_text = render_plain(&r);
    assert!(
        open_text.contains("useState(3)"),
        "open fence must show raw source:\n{open_text}"
    );
    assert!(
        !open_text.contains("Interactive view · changes only this view"),
        "open fence must not frame before closing fence:\n{open_text}"
    );

    r.push_and_render("```\n", None);
    let closed_text = render_plain(&r);
    assert!(
        closed_text.contains("Interactive view · changes only this view"),
        "closing fence should switch to snapshot frame:\n{closed_text}"
    );
    assert!(closed_text.contains("X: 3"), "got:\n{closed_text}");
}

#[test]
fn invalid_closed_iui_shows_error_line_and_raw_source() {
    let md = "```iui\n<Text>{missing}</Text>\n```\n";
    let mut r = StreamingMarkdownRenderer::new(MarkdownStyle::default(), true);
    r.set_render_iui(true);
    r.push(md);
    r.finish(None);
    let text = render_plain(&r);
    assert!(
        text.contains("This view cannot be drawn: unknown name \"missing\" (line 1)"),
        "missing error line:\n{text}"
    );
    assert!(
        text.contains("<Text>{missing}</Text>"),
        "raw source must stay visible on error:\n{text}"
    );
}

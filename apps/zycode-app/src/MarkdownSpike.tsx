import { List, type ListRef, signal, Text, View } from "nsh";
import { Button, TextView } from "nsh/base";
import { DaemonBridge, SpikeFixtures } from "zycode-nshm";

interface StreamBurstReport {
  chunks_sent: number;
  total_lines: number;
  total_bytes: number;
  elapsed_ms: number;
  chunks_per_sec: number;
  emit_p50_us: number;
  emit_p95_us: number;
  emit_p99_us: number;
  rss_before_kib: number;
  rss_after_kib: number;
  rss_delta_kib: number;
}

interface EventPayload {
  seq: number;
  type: string;
  delta?: string;
}

interface MarkdownBlock {
  id: string;
  markdown: string;
}

export function MarkdownSpike() {
  const bridge = new DaemonBridge("epoch-md-spike", 2048);
  const blocks = signal<MarkdownBlock[]>([]);
  const activeChunk = signal("");
  const streaming = signal(false);
  const receivedChunks = signal(0);
  const uiCommits = signal(0);
  const status = signal("ready");
  const details = signal("Press 'Stream 2k Markdown' to benchmark >=60 chunks/s streaming.");
  const followBottom = signal(true);
  let listRef: ListRef | undefined;
  let nextBlockId = 0;

  // Frame-coalesced delta buffer: incoming Rust Callback::post deltas arrive at >=60-200 chunks/s
  // while UI signal updates flush at most once per animation frame. Completed chunks are committed
  // as immutable virtualized <List> rows (O(1) parse per chunk instead of O(N^2) whole-doc reparse).
  let pendingDeltas: string[] = [];
  let pendingCount = 0;
  let flushScheduled = false;

  const commitBlock = (items: MarkdownBlock[], markdown: string) => {
    if (!markdown) return;
    items.push({ id: `chunk-${nextBlockId++}`, markdown });
  };

  const flushPending = () => {
    flushScheduled = false;
    if (pendingDeltas.length === 0) return;
    const deltas = pendingDeltas;
    const count = pendingCount;
    pendingDeltas = [];
    pendingCount = 0;

    const toCommit: MarkdownBlock[] = [];
    const prevActive = activeChunk();
    if (prevActive) {
      commitBlock(toCommit, prevActive);
    }
    for (let i = 0; i < deltas.length - 1; i++) {
      commitBlock(toCommit, deltas[i]);
    }
    if (toCommit.length > 0) {
      blocks.update((prev) => prev.concat(toCommit));
    }
    activeChunk.set(deltas[deltas.length - 1] ?? "");
    receivedChunks.update((n) => n + count);
    uiCommits.update((n) => n + 1);
    if (followBottom() && listRef) {
      listRef.scrollToEnd({ animated: false });
    }
  };

  bridge.onEvent((raw: string) => {
    const ev = JSON.parse(raw) as EventPayload;
    if (ev.type === "text_delta" && ev.delta) {
      pendingDeltas.push(ev.delta);
      pendingCount += 1;
      if (!flushScheduled) {
        flushScheduled = true;
        requestAnimationFrame(flushPending);
      }
    }
  });

  const runStream = async () => {
    if (streaming()) return;
    bridge.reset();
    pendingDeltas = [];
    pendingCount = 0;
    flushScheduled = false;
    nextBlockId = 0;
    blocks.set([]);
    activeChunk.set("");
    receivedChunks.set(0);
    uiCommits.set(0);
    streaming.set(true);
    status.set("streaming");
    const totalChunks = SpikeFixtures.markdownChunkCount();
    const jsStart = performance.now();
    // Pace Rust Callback::post at 2ms so macOS/Windows timer coalescing stays well above >=60 chunks/s.
    const rawReport = await bridge.streamMarkdownBurst(totalChunks, 2);
    // Flush any remaining deltas buffered in the final frame after stream completion.
    await new Promise<void>((resolve) => queueMicrotask(() => resolve()));
    flushPending();
    const tail = activeChunk();
    if (tail) {
      const finalItems: MarkdownBlock[] = [];
      commitBlock(finalItems, tail);
      blocks.update((prev) => prev.concat(finalItems));
      activeChunk.set("");
    }
    const report = JSON.parse(rawReport) as StreamBurstReport;
    const wallMs = Math.round((performance.now() - jsStart) * 100) / 100;
    const rate = wallMs > 0 ? Math.round((report.chunks_sent / (wallMs / 1000)) * 10) / 10 : 0;
    streaming.set(false);
    status.set(
      `done: lines=${report.total_lines} chunks=${report.chunks_sent} rate=${rate}/s commits=${uiCommits()} wall_ms=${wallMs}`,
    );
    details.set(
      `Rust emit p50=${report.emit_p50_us}us p95=${report.emit_p95_us}us p99=${report.emit_p99_us}us | ` +
        `bytes=${report.total_bytes} | rss=${report.rss_before_kib}->${report.rss_after_kib}KiB (delta=${report.rss_delta_kib}KiB)`,
    );
  };

  const loadFull = () => {
    const rssBefore = SpikeFixtures.rssKib();
    const t0 = performance.now();
    const count = SpikeFixtures.markdownChunkCount();
    const loaded: MarkdownBlock[] = [];
    let lines = 0;
    nextBlockId = 0;
    for (let i = 0; i < count; i++) {
      const chunk = SpikeFixtures.markdownChunk(i);
      lines += chunk.split("\n").length;
      commitBlock(loaded, chunk);
    }
    blocks.set(loaded);
    activeChunk.set("");
    streaming.set(false);
    const elapsedMs = Math.round((performance.now() - t0) * 100) / 100;
    const rssAfter = SpikeFixtures.rssKib();
    status.set(`loaded: lines=${lines} elapsed_ms=${elapsedMs}`);
    details.set(`Full 2k+ Markdown mounted (${count} virtualized blocks) | rss=${rssBefore}->${rssAfter}KiB`);
  };

  const reset = () => {
    bridge.reset();
    pendingDeltas = [];
    pendingCount = 0;
    flushScheduled = false;
    nextBlockId = 0;
    blocks.set([]);
    activeChunk.set("");
    receivedChunks.set(0);
    uiCommits.set(0);
    streaming.set(false);
    status.set("ready");
    details.set("Reset complete.");
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="md-stream-btn"
          onPress={runStream}
          class="rounded-md bg-primary px-3 py-2"
        >
          <Text class="text-sm text-primary-foreground">Stream 2k Markdown</Text>
        </Button>
        <Button
          testID="md-load-full-btn"
          onPress={loadFull}
          class="rounded-md bg-secondary px-3 py-2"
        >
          <Text class="text-sm text-secondary-foreground">Load Full 2k Markdown</Text>
        </Button>
        <Button
          testID="md-follow-btn"
          onPress={() => followBottom.update((v) => !v)}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">
            {followBottom() ? "AutoScroll: ON" : "AutoScroll: OFF"}
          </Text>
        </Button>
        <Button
          testID="md-reset-btn"
          onPress={reset}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">Reset</Text>
        </Button>
      </View>

      <View class="rounded-md border border-border bg-card p-3 gap-1">
        <Text testID="md-status" class="text-sm font-semibold text-foreground">
          {status()}
        </Text>
        <Text testID="md-details" class="text-xs text-muted-foreground">
          {details()}
        </Text>
        <Text testID="md-received" class="text-xs text-muted-foreground">
          {`JS chunks received: ${receivedChunks()}`}
        </Text>
      </View>

      <List<MarkdownBlock>
        testID="md-scroll"
        ref={(r) => {
          listRef = r;
        }}
        each={blocks()}
        keyExtractor={(item) => item.id}
        class="flex-1 rounded-md border border-border bg-background"
        contentClass="p-4 gap-2"
        footer={
          activeChunk() || streaming() ? (
            <TextView
              testID="md-textview"
              markdown={activeChunk()}
              selectable
              options={{ streaming: streaming() }}
              streamingCaret={
                streaming() ? (
                  <View testID="md-caret" class="ml-1 h-4 w-2 rounded-sm bg-primary" />
                ) : undefined
              }
              class="text-sm text-foreground"
            />
          ) : undefined
        }
      >
        {(item) => <TextView markdown={item().markdown} selectable class="text-sm text-foreground" />}
      </List>
    </View>
  );
}

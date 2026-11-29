import { Scroll, type ScrollRef, signal, Text, View } from "nsh";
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

export function MarkdownSpike() {
  const bridge = new DaemonBridge("epoch-md-spike", 2048);
  const markdown = signal("");
  const streaming = signal(false);
  const receivedChunks = signal(0);
  const uiCommits = signal(0);
  const status = signal("ready");
  const details = signal("Press 'Stream 2k Markdown' to benchmark >=60 chunks/s streaming.");
  const followBottom = signal(true);
  let scrollRef: ScrollRef | undefined;

  // Frame-coalesced delta buffer: incoming Rust Callback::post deltas arrive at >=60-200 chunks/s
  // while UI signal updates flush at most once per animation frame (avoiding redundant Taffy passes).
  let pendingDeltas: string[] = [];
  let pendingCount = 0;
  let flushScheduled = false;

  const flushPending = () => {
    flushScheduled = false;
    if (pendingDeltas.length === 0) return;
    const batch = pendingDeltas.join("");
    const count = pendingCount;
    pendingDeltas = [];
    pendingCount = 0;
    markdown.update((prev) => prev + batch);
    receivedChunks.update((n) => n + count);
    uiCommits.update((n) => n + 1);
    if (followBottom() && scrollRef) {
      scrollRef.scrollTo({ y: 999_999, animated: false });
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
    markdown.set("");
    receivedChunks.set(0);
    uiCommits.set(0);
    streaming.set(true);
    status.set("streaming");
    const totalChunks = SpikeFixtures.markdownChunkCount();
    const jsStart = performance.now();
    // Pace Rust Callback::post at 5ms (~200 chunks/s target) to stress >=60 chunks/s ingestion.
    const rawReport = await bridge.streamMarkdownBurst(totalChunks, 5);
    // Flush any remaining deltas buffered in the final frame after stream completion.
    await new Promise<void>((resolve) => queueMicrotask(() => resolve()));
    flushPending();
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
    const doc = SpikeFixtures.fullMarkdown();
    markdown.set(doc);
    streaming.set(false);
    const elapsedMs = Math.round((performance.now() - t0) * 100) / 100;
    const lines = doc.split("\n").length;
    const rssAfter = SpikeFixtures.rssKib();
    status.set(`loaded: lines=${lines} elapsed_ms=${elapsedMs}`);
    details.set(`Full 2k+ Markdown mounted | rss=${rssBefore}->${rssAfter}KiB`);
  };

  const reset = () => {
    bridge.reset();
    pendingDeltas = [];
    pendingCount = 0;
    flushScheduled = false;
    markdown.set("");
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

      <Scroll
        testID="md-scroll"
        ref={(r) => {
          scrollRef = r;
        }}
        class="flex-1 rounded-md border border-border bg-background"
        contentClass="p-4"
      >
        <TextView
          testID="md-textview"
          markdown={markdown()}
          selectable
          options={{ streaming: streaming() }}
          streamingCaret={
            streaming() ? (
              <View testID="md-caret" class="ml-1 h-4 w-2 rounded-sm bg-primary" />
            ) : undefined
          }
          class="text-sm text-foreground"
        />
      </Scroll>
    </View>
  );
}

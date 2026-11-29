import { signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { DaemonBridge, SpikeFixtures } from "zycode-nshm";

interface PendingApproval {
  request_id: string;
  command: string;
  seq: number;
}

interface PendingSteer {
  steer_id: string;
  preview: string;
  seq: number;
}

interface SessionStateSnapshot {
  snapshot_seq: number;
  daemon_epoch: string;
  in_flight_assistant: { text: string } | null;
  pending_approvals: PendingApproval[];
  pending_steers: PendingSteer[];
}

interface AttachResponse {
  gap: boolean;
  current_epoch: string;
  events?: Array<{ seq: number; type: string; delta?: string }>;
  snapshot?: SessionStateSnapshot;
}

interface SnapshotBenchReport {
  iterations: number;
  payload_bytes: number;
  p50_us: number;
  p95_us: number;
  p99_us: number;
  rss_before_kib: number;
  rss_after_kib: number;
  rss_delta_kib: number;
}

export function BridgeSpike() {
  const bridge = new DaemonBridge("epoch-rm1-spike", 2048);
  const lastSeq = signal(0);
  const assistantLen = signal(0);
  const approvalIds = signal<string[]>([]);
  const steerIds = signal<string[]>([]);
  const callbackCount = signal(0);
  const resyncStatus = signal("idle");
  const benchStatus = signal("bench_idle");

  bridge.onEvent((raw: string) => {
    callbackCount.update((n) => n + 1);
    const parsed = JSON.parse(raw) as { seq?: number; type?: string; delta?: string; gap?: boolean };
    if (parsed.type === "text_delta" && parsed.delta) {
      assistantLen.update((n) => n + parsed.delta!.length);
      if (parsed.seq !== undefined) lastSeq.set(parsed.seq);
    }
  });

  const runRm1OverflowResync = () => {
    bridge.reset();
    lastSeq.set(0);
    assistantLen.set(0);
    approvalIds.set([]);
    steerIds.set([]);

    // 1. Online client receives initial seq=1 before disconnecting.
    const seqBeforeDisconnect = bridge.emitTextDelta("start:");
    const rssBefore = SpikeFixtures.rssKib();

    // 2. While offline, daemon emits >2,500 events + 1 approval + 1 steer (overflowing 2,048 ring).
    bridge.simulateOfflineOverflow(2505, "req-rm1-42", "steer-rm1-9");

    // 3. Reconnect with last_epoch + seqBeforeDisconnect and measure atomic snapshot replacement.
    const t0 = performance.now();
    const rawAttach = bridge.attach(bridge.epoch, seqBeforeDisconnect);
    const attach = JSON.parse(rawAttach) as AttachResponse;
    if (attach.gap && attach.snapshot) {
      lastSeq.set(attach.snapshot.snapshot_seq);
      assistantLen.set(attach.snapshot.in_flight_assistant?.text.length ?? 0);
      approvalIds.set(attach.snapshot.pending_approvals.map((a) => a.request_id));
      steerIds.set(attach.snapshot.pending_steers.map((s) => s.steer_id));
    }
    const elapsedMs = Math.round((performance.now() - t0) * 1000) / 1000;
    const rssAfter = SpikeFixtures.rssKib();

    resyncStatus.set(
      `gap=${attach.gap} seq=${lastSeq()} text_len=${assistantLen()} approvals=${approvalIds().join(",")} steers=${steerIds().join(",")} ring=${bridge.ringLen} attach_ms=${elapsedMs} rss=${rssBefore}->${rssAfter}KiB`,
    );
  };

  const runSnapshotBenchmark = () => {
    if (bridge.latestSeq === 0) {
      bridge.emitTextDelta("start:");
      bridge.simulateOfflineOverflow(2505, "req-rm1-42", "steer-rm1-9");
    }
    const raw = bridge.benchmarkSnapshotRoundtrip(100);
    const rep = JSON.parse(raw) as SnapshotBenchReport;
    benchStatus.set(
      `bench: iters=${rep.iterations} bytes=${rep.payload_bytes} p50=${rep.p50_us}us p95=${rep.p95_us}us p99=${rep.p99_us}us rss_delta=${rep.rss_delta_kib}KiB`,
    );
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <View class="flex-row flex-wrap gap-2">
        <Button
          testID="bridge-resync-btn"
          onPress={runRm1OverflowResync}
          class="rounded-md bg-primary px-3 py-2"
        >
          <Text class="text-sm text-primary-foreground">Run RM-1 Overflow Resync</Text>
        </Button>
        <Button
          testID="bridge-bench-btn"
          onPress={runSnapshotBenchmark}
          class="rounded-md bg-secondary px-3 py-2"
        >
          <Text class="text-sm text-secondary-foreground">Run Snapshot Benchmark</Text>
        </Button>
      </View>

      <View class="rounded-md border border-border bg-card p-3 gap-2">
        <Text testID="bridge-resync-status" class="text-sm font-semibold text-foreground">
          {resyncStatus()}
        </Text>
        <Text testID="bridge-bench-status" class="text-xs text-muted-foreground">
          {benchStatus()}
        </Text>
        <Text testID="bridge-callbacks" class="text-xs text-muted-foreground">
          {`callbacks_received=${callbackCount()} | latest_seq=${lastSeq()}`}
        </Text>
      </View>
    </View>
  );
}

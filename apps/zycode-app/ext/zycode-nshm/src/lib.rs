//! Thin Rust `nshm` bridge for the zycode Phase 1.0 NSH technical spike.
//!
//! Exports deterministic spike fixtures (2,000+ line Markdown stream chunks,
//! 2,000+ line multi-file unified diff, Linux RSS reader) and a faithful
//! RM-1 `DaemonBridge` class (bounded 2,048-event / 8 MiB ring buffer,
//! `daemon_epoch`, monotonic `event_seq`, authoritative `ApprovalBroker` and
//! `steer_queue` state, `gap: true` `SessionStateSnapshot` resync, and
//! high-frequency `Callback::post` streaming).

mod client_bridge;

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use client_bridge::{ZycodeEnv, ZycodeNativeClient};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

/// Default RM-1 bounded ring buffer event capacity (roadmap §3.2.3).
pub const DEFAULT_MAX_EVENTS: usize = 2048;
/// Default RM-1 bounded ring buffer serialized byte cap (8 MiB, roadmap §3.2.3).
pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Number of deterministic chunks in the 2,200+ line streaming Markdown fixture.
pub const MARKDOWN_CHUNK_COUNT: u32 = 200;

/// Exports `SpikeFixtures`, `DaemonBridge`, `ZycodeEnv`, and `ZycodeNativeClient` to TSX under `"zycode-nshm"`.
#[native_module("zycode-nshm")]
fn native(registry: &mut Registry) {
    registry
        .module::<SpikeFixtures>()
        .module::<ZycodeEnv>()
        .class::<DaemonBridge>()
        .class::<ZycodeNativeClient>();
}

/// Deterministic data generators and process metrics for Phase 1.0 Spike gates.
#[module]
pub struct SpikeFixtures;

#[module]
impl SpikeFixtures {
    /// Number of chunks in the 2,000+ line streaming Markdown fixture (200 chunks, ~2,200 lines).
    pub fn markdown_chunk_count() -> u32 {
        MARKDOWN_CHUNK_COUNT
    }

    /// Returns deterministic Markdown chunk `index` (containing headings, CJK emphasis, lists, and fenced code blocks).
    pub fn markdown_chunk(index: u32) -> String {
        build_markdown_chunk(index)
    }

    /// Returns the complete 2,000+ line Markdown fixture joined across all chunks.
    pub fn full_markdown() -> String {
        let mut out = String::with_capacity(MARKDOWN_CHUNK_COUNT as usize * 320);
        for i in 0..MARKDOWN_CHUNK_COUNT {
            out.push_str(&build_markdown_chunk(i));
        }
        out
    }

    /// Generates a multi-file unified diff (`git diff` format) with at least 2,000 lines when called with `(12, 8)` (2,148 lines).
    pub fn large_multifile_diff(file_count: Option<u32>, hunks_per_file: Option<u32>) -> String {
        build_multifile_diff(file_count.unwrap_or(12), hunks_per_file.unwrap_or(8))
    }

    /// Current process resident set size in KiB (read from `/proc/self/status` on Linux; `0` elsewhere).
    pub fn rss_kib() -> u64 {
        read_rss_kib()
    }
}

/// A single entry retained inside the RM-1 bounded ring buffer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct BufferedEvent {
    seq: u64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    delta: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    steer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<String>,
}

/// Pending approval item held by the authoritative `ApprovalBroker` projection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct PendingApproval {
    request_id: String,
    command: String,
    seq: u64,
}

/// Pending steer item held in `steer_queue`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct PendingSteer {
    steer_id: String,
    preview: String,
    seq: u64,
}

/// Committed message summary in `SessionStateSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CommittedMessage {
    id: String,
    role: String,
    text: String,
}

/// In-flight streaming assistant state before `message_end`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct InFlightAssistant {
    text: String,
}

/// Running tool metadata in `SessionStateSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct RunningTool {
    tool_call_id: String,
    name: String,
    status: String,
}

/// Session runtime metadata in `SessionStateSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SessionMeta {
    status: String,
    model: String,
    thinking_level: String,
    permission_mode: String,
}

/// Authoritative RM-1 `SessionStateSnapshot` returned on `gap: true` attach (roadmap §3.2.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SessionStateSnapshot {
    snapshot_seq: u64,
    daemon_epoch: String,
    committed_messages: Vec<CommittedMessage>,
    in_flight_assistant: Option<InFlightAssistant>,
    running_tools: Vec<RunningTool>,
    pending_approvals: Vec<PendingApproval>,
    pending_steers: Vec<PendingSteer>,
    session_meta: SessionMeta,
}

/// Response of `zycode/daemon/attach`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct AttachResponse {
    gap: bool,
    current_epoch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    events: Option<Vec<BufferedEvent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<SessionStateSnapshot>,
}

/// Summary metrics for high-frequency `Callback::post` streaming bursts.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StreamBurstReport {
    chunks_sent: u32,
    total_lines: usize,
    total_bytes: usize,
    elapsed_ms: f64,
    chunks_per_sec: f64,
    emit_p50_us: f64,
    emit_p95_us: f64,
    emit_p99_us: f64,
    rss_before_kib: u64,
    rss_after_kib: u64,
    rss_delta_kib: i64,
}

/// Summary metrics for repeated `gap: true` `SessionStateSnapshot` serialization + callback dispatch.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotBenchReport {
    iterations: u32,
    payload_bytes: usize,
    p50_us: f64,
    p95_us: f64,
    p99_us: f64,
    rss_before_kib: u64,
    rss_after_kib: u64,
    rss_delta_kib: i64,
}

/// Rust-owned RM-1 daemon event bridge shared with TSX via `Callback::post` and `SessionStateSnapshot`.
#[class]
pub struct DaemonBridge {
    daemon_epoch: String,
    max_events: usize,
    max_bytes: usize,
    latest_seq: u64,
    ring: VecDeque<(u64, usize, BufferedEvent)>,
    ring_bytes: usize,
    committed_messages: Vec<CommittedMessage>,
    in_flight_assistant: Option<InFlightAssistant>,
    running_tools: Vec<RunningTool>,
    pending_approvals: BTreeMap<String, PendingApproval>,
    pending_steers: Vec<PendingSteer>,
    session_meta: SessionMeta,
    listeners: Vec<Callback<String>>,
}

#[class]
impl DaemonBridge {
    /// Creates a new `DaemonBridge` with `epoch` (default `"epoch-spike-01"`) and bounded ring capacity `max_events` (default `2048`).
    pub fn new(epoch: Option<String>, max_events: Option<u32>) -> Self {
        DaemonBridge {
            daemon_epoch: epoch.unwrap_or_else(|| "epoch-spike-01".to_owned()),
            max_events: max_events
                .map(|n| n.max(1) as usize)
                .unwrap_or(DEFAULT_MAX_EVENTS),
            max_bytes: DEFAULT_MAX_BYTES,
            latest_seq: 0,
            ring: VecDeque::new(),
            ring_bytes: 0,
            committed_messages: vec![CommittedMessage {
                id: "m0".to_owned(),
                role: "user".to_owned(),
                text: "Run Phase 1.0 NSH spike verification".to_owned(),
            }],
            in_flight_assistant: None,
            running_tools: Vec::new(),
            pending_approvals: BTreeMap::new(),
            pending_steers: Vec::new(),
            session_meta: SessionMeta {
                status: "idle".to_owned(),
                model: "claude-sonnet-4-5".to_owned(),
                thinking_level: "medium".to_owned(),
                permission_mode: "ask".to_owned(),
            },
            listeners: Vec::new(),
        }
    }

    /// Current daemon epoch identifier.
    #[getter]
    pub fn epoch(&self) -> String {
        self.daemon_epoch.clone()
    }

    /// Highest `event_seq` emitted in the current epoch.
    #[getter]
    pub fn latest_seq(&self) -> u64 {
        self.latest_seq
    }

    /// Oldest `event_seq` still retained in the bounded ring buffer.
    #[getter]
    pub fn oldest_seq(&self) -> u64 {
        self.ring
            .front()
            .map(|(seq, _, _)| *seq)
            .unwrap_or(self.latest_seq + 1)
    }

    /// Number of events currently retained in the ring buffer.
    #[getter]
    pub fn ring_len(&self) -> u32 {
        self.ring.len() as u32
    }

    /// Number of authoritative pending approvals.
    #[getter]
    pub fn pending_approval_count(&self) -> u32 {
        self.pending_approvals.len() as u32
    }

    /// Number of authoritative pending steers.
    #[getter]
    pub fn pending_steer_count(&self) -> u32 {
        self.pending_steers.len() as u32
    }

    /// Subscribes a TSX listener invoked via `Callback::post` with each serialized JSON event or snapshot envelope.
    pub fn on_event(&mut self, #[args(payload)] listener: Callback<String>) {
        self.listeners.push(listener);
    }

    /// Clears all buffered events and resets in-flight state for a fresh run while keeping listeners.
    pub fn reset(&mut self) {
        self.latest_seq = 0;
        self.ring.clear();
        self.ring_bytes = 0;
        self.in_flight_assistant = None;
        self.running_tools.clear();
        self.pending_approvals.clear();
        self.pending_steers.clear();
        self.session_meta.status = "idle".to_owned();
    }

    /// Emits a `text_delta` event, updates in-flight assistant text, and notifies all TSX listeners.
    pub fn emit_text_delta(&mut self, delta: String) -> u64 {
        self.session_meta.status = "busy".to_owned();
        let entry = self
            .in_flight_assistant
            .get_or_insert_with(|| InFlightAssistant {
                text: String::new(),
            });
        entry.text.push_str(&delta);
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "text_delta".to_owned(),
                delta: Some(delta),
                request_id: None,
                command: None,
                decision: None,
                steer_id: None,
                preview: None,
            },
            true,
        )
    }

    /// Records a pending approval in the authoritative `ApprovalBroker` and emits `approval_requested`.
    pub fn request_approval(&mut self, request_id: String, command: String) -> u64 {
        let next_seq = self.latest_seq + 1;
        self.pending_approvals.insert(
            request_id.clone(),
            PendingApproval {
                request_id: request_id.clone(),
                command: command.clone(),
                seq: next_seq,
            },
        );
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "approval_requested".to_owned(),
                delta: None,
                request_id: Some(request_id),
                command: Some(command),
                decision: None,
                steer_id: None,
                preview: None,
            },
            true,
        )
    }

    /// Resolves a pending approval and emits `approval_resolved`.
    pub fn resolve_approval(&mut self, request_id: String, decision: String) -> u64 {
        self.pending_approvals.remove(&request_id);
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "approval_resolved".to_owned(),
                delta: None,
                request_id: Some(request_id),
                command: None,
                decision: Some(decision),
                steer_id: None,
                preview: None,
            },
            true,
        )
    }

    /// Queues a pending mid-turn steer and emits `steer_queued`.
    pub fn queue_steer(&mut self, steer_id: String, preview: String) -> u64 {
        let next_seq = self.latest_seq + 1;
        self.pending_steers.push(PendingSteer {
            steer_id: steer_id.clone(),
            preview: preview.clone(),
            seq: next_seq,
        });
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "steer_queued".to_owned(),
                delta: None,
                request_id: None,
                command: None,
                decision: None,
                steer_id: Some(steer_id),
                preview: Some(preview),
            },
            true,
        )
    }

    /// Simulates a client disconnect during which the daemon emits `event_count` text deltas plus one pending approval and one pending steer (without notifying listeners), forcing ring-buffer eviction.
    pub fn simulate_offline_overflow(
        &mut self,
        event_count: u32,
        approval_id: String,
        steer_id: String,
    ) -> u64 {
        self.session_meta.status = "busy".to_owned();
        let ap_seq = self.latest_seq + 1;
        self.pending_approvals.insert(
            approval_id.clone(),
            PendingApproval {
                request_id: approval_id.clone(),
                command: "rm -rf build/".to_owned(),
                seq: ap_seq,
            },
        );
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "approval_requested".to_owned(),
                delta: None,
                request_id: Some(approval_id),
                command: Some("rm -rf build/".to_owned()),
                decision: None,
                steer_id: None,
                preview: None,
            },
            false,
        );

        let st_seq = self.latest_seq + 1;
        self.pending_steers.push(PendingSteer {
            steer_id: steer_id.clone(),
            preview: "focus on tests".to_owned(),
            seq: st_seq,
        });
        self.push_event(
            BufferedEvent {
                seq: 0,
                kind: "steer_queued".to_owned(),
                delta: None,
                request_id: None,
                command: None,
                decision: None,
                steer_id: Some(steer_id),
                preview: Some("focus on tests".to_owned()),
            },
            false,
        );

        for idx in 0..event_count {
            let digit = (idx % 10).to_string();
            let entry = self
                .in_flight_assistant
                .get_or_insert_with(|| InFlightAssistant {
                    text: String::new(),
                });
            entry.text.push_str(&digit);
            self.push_event(
                BufferedEvent {
                    seq: 0,
                    kind: "text_delta".to_owned(),
                    delta: Some(digit),
                    request_id: None,
                    command: None,
                    decision: None,
                    steer_id: None,
                    preview: None,
                },
                false,
            );
        }
        self.latest_seq
    }

    /// Executes RM-1 `zycode/daemon/attach`, returning JSON with either incremental `events` (`gap: false`) or an authoritative `SessionStateSnapshot` (`gap: true`).
    pub fn attach(&self, last_epoch: Option<String>, after_seq: Option<u64>) -> String {
        let resp = self.attach_response(last_epoch.as_deref(), after_seq);
        serde_json::to_string(&resp).expect("AttachResponse serialization must succeed")
    }

    /// Streams `chunk_count` deterministic Markdown chunks (at least 60 chunks/s when `interval_ms <= 16`) via `Callback::post` and returns JSON timing & RSS stats.
    pub async fn stream_markdown_burst(
        this: Instance<Self>,
        chunk_count: Option<u32>,
        interval_ms: Option<u32>,
    ) -> String {
        let total_chunks = chunk_count.unwrap_or(MARKDOWN_CHUNK_COUNT).max(1);
        let pause = Duration::from_millis(interval_ms.unwrap_or(10) as u64);
        let rss_before = read_rss_kib();
        let start = Instant::now();
        let mut emit_us = Vec::with_capacity(total_chunks as usize);
        let mut total_lines = 0usize;
        let mut total_bytes = 0usize;

        for idx in 0..total_chunks {
            let chunk = build_markdown_chunk(idx);
            total_lines += chunk.lines().count();
            total_bytes += chunk.len();
            let t0 = Instant::now();
            this.with_mut(|bridge| {
                bridge.emit_text_delta(chunk);
            });
            emit_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
            if pause > Duration::ZERO && idx + 1 < total_chunks {
                timer(pause).await;
            }
        }

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let chunks_per_sec = if elapsed_ms > 0.0 {
            (total_chunks as f64) / (elapsed_ms / 1000.0)
        } else {
            0.0
        };
        let rss_after = read_rss_kib();
        let report = StreamBurstReport {
            chunks_sent: total_chunks,
            total_lines,
            total_bytes,
            elapsed_ms: round2(elapsed_ms),
            chunks_per_sec: round2(chunks_per_sec),
            emit_p50_us: round2(percentile(&mut emit_us, 0.50)),
            emit_p95_us: round2(percentile(&mut emit_us, 0.95)),
            emit_p99_us: round2(percentile(&mut emit_us, 0.99)),
            rss_before_kib: rss_before,
            rss_after_kib: rss_after,
            rss_delta_kib: rss_after as i64 - rss_before as i64,
        };
        serde_json::to_string(&report).expect("StreamBurstReport serialization must succeed")
    }

    /// Benchmarks `iterations` full `gap: true` `SessionStateSnapshot` serializations + `Callback::post` dispatches and returns JSON latency percentiles and RSS delta.
    pub fn benchmark_snapshot_roundtrip(&mut self, iterations: Option<u32>) -> String {
        let count = iterations.unwrap_or(100).max(1);
        let rss_before = read_rss_kib();
        let mut samples_us = Vec::with_capacity(count as usize);
        let mut payload_bytes = 0usize;

        for _ in 0..count {
            let t0 = Instant::now();
            let resp = self.attach_response(None, None);
            let json = serde_json::to_string(&resp).expect("snapshot json");
            payload_bytes = json.len();
            for listener in &self.listeners {
                listener.post(json.clone());
            }
            samples_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }

        let rss_after = read_rss_kib();
        let report = SnapshotBenchReport {
            iterations: count,
            payload_bytes,
            p50_us: round2(percentile(&mut samples_us, 0.50)),
            p95_us: round2(percentile(&mut samples_us, 0.95)),
            p99_us: round2(percentile(&mut samples_us, 0.99)),
            rss_before_kib: rss_before,
            rss_after_kib: rss_after,
            rss_delta_kib: rss_after as i64 - rss_before as i64,
        };
        serde_json::to_string(&report).expect("SnapshotBenchReport serialization must succeed")
    }

    fn push_event(&mut self, mut event: BufferedEvent, notify: bool) -> u64 {
        self.latest_seq += 1;
        event.seq = self.latest_seq;
        let json = serde_json::to_string(&event).expect("BufferedEvent serialization must succeed");
        let byte_len = json.len();
        self.ring.push_back((event.seq, byte_len, event));
        self.ring_bytes += byte_len;
        while !self.ring.is_empty()
            && (self.ring.len() > self.max_events || self.ring_bytes > self.max_bytes)
        {
            if let Some((_, evicted_bytes, _)) = self.ring.pop_front() {
                self.ring_bytes = self.ring_bytes.saturating_sub(evicted_bytes);
            }
        }
        if notify {
            for listener in &self.listeners {
                listener.post(json.clone());
            }
        }
        self.latest_seq
    }

    fn build_snapshot(&self) -> SessionStateSnapshot {
        SessionStateSnapshot {
            snapshot_seq: self.latest_seq,
            daemon_epoch: self.daemon_epoch.clone(),
            committed_messages: self.committed_messages.clone(),
            in_flight_assistant: self.in_flight_assistant.clone(),
            running_tools: self.running_tools.clone(),
            pending_approvals: self.pending_approvals.values().cloned().collect(),
            pending_steers: self.pending_steers.clone(),
            session_meta: self.session_meta.clone(),
        }
    }

    fn attach_response(&self, last_epoch: Option<&str>, after_seq: Option<u64>) -> AttachResponse {
        let oldest = self.oldest_seq();
        let needs_snapshot = match (last_epoch, after_seq) {
            (Some(ep), Some(seq)) => {
                ep != self.daemon_epoch || seq.saturating_add(1) < oldest || seq > self.latest_seq
            }
            _ => true,
        };
        if needs_snapshot {
            AttachResponse {
                gap: true,
                current_epoch: self.daemon_epoch.clone(),
                events: None,
                snapshot: Some(self.build_snapshot()),
            }
        } else {
            let after = after_seq.unwrap_or(0);
            let replayed = self
                .ring
                .iter()
                .filter(|(seq, _, _)| *seq > after)
                .map(|(_, _, ev)| ev.clone())
                .collect();
            AttachResponse {
                gap: false,
                current_epoch: self.daemon_epoch.clone(),
                events: Some(replayed),
                snapshot: None,
            }
        }
    }
}

fn build_markdown_chunk(index: u32) -> String {
    let lang = match index % 3 {
        0 => "rust",
        1 => "python",
        _ => "tsx",
    };
    let code_body = match index % 3 {
        0 => format!(
            "fn step_{index}(seq: u64) -> Result<u64, &'static str> {{\n    let next = seq.saturating_add(1);\n    Ok(next)\n}}"
        ),
        1 => format!(
            "async def step_{index}(seq: int) -> dict[str, int]:\n    return {{\"seq\": seq + 1, \"chunk\": {index}}}"
        ),
        _ => format!(
            "export function Step{index}(props: {{ seq: number }}) {{\n  return <Text>{{`seq=${{props.seq}}`}}</Text>;\n}}"
        ),
    };
    format!(
        "### Chunk {index}: **进度：**{pct}% (`event_seq={seq}`)\n\n\
         - 验证流式 Markdown 块缓存与 CJK 强调（中文 / 日本語 / 한국어）\n\
         - 任务检查项：[x] `nsh-base` `TextView` 增量解析第 {index} 节\n\n\
         ```{lang}\n{code_body}\n```\n\n",
        pct = ((index + 1) * 100) / MARKDOWN_CHUNK_COUNT.max(1),
        seq = index + 1,
    )
}

fn build_multifile_diff(file_count: u32, hunks_per_file: u32) -> String {
    let mut out = String::with_capacity(file_count as usize * hunks_per_file as usize * 600);
    for f in 0..file_count {
        let ext = match f % 3 {
            0 => "rs",
            1 => "py",
            _ => "tsx",
        };
        let path = format!("crates/zycode-daemon/src/module_{f:02}.{ext}");
        out.push_str(&format!("diff --git a/{path} b/{path}\n"));
        out.push_str(&format!("--- a/{path}\n"));
        out.push_str(&format!("+++ b/{path}\n"));
        for h in 0..hunks_per_file {
            let start = h * 40 + 1;
            out.push_str(&format!(
                "@@ -{start},14 +{start},16 @@ fn handler_{f}_{h}(ctx: &Context)\n"
            ));
            for c in 0..3 {
                out.push_str(&format!(" // context before file={f} hunk={h} line={c}\n"));
            }
            for d in 0..5 {
                out.push_str(&format!(
                    "-let legacy_{d} = old_dispatch({f}, {h}, {d}); // deprecated path\n"
                ));
            }
            for a in 0..7 {
                out.push_str(&format!(
                    "+let guarded_{a} = trusted_repo_gate({f}, {h}, {a})?; // RM-3 enforced\n"
                ));
            }
            for c in 0..6 {
                out.push_str(&format!(" // context after file={f} hunk={h} line={c}\n"));
            }
        }
    }
    out
}

fn read_rss_kib() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:")
                    && let Some(val) = rest.split_whitespace().next()
                    && let Ok(kib) = val.parse::<u64>()
                {
                    return kib;
                }
            }
        }
        0
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

fn percentile(samples: &mut [f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples.len() - 1) as f64 * p).round() as usize;
    samples[idx.min(samples.len() - 1)]
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_fixture_exceeds_2000_lines_and_contains_code_fences() {
        let doc = SpikeFixtures::full_markdown();
        let line_count = doc.lines().count();
        assert!(
            line_count >= 2000,
            "expected >=2000 lines, got {line_count}"
        );
        assert!(doc.contains("```rust"));
        assert!(doc.contains("```python"));
        assert!(doc.contains("```tsx"));
    }

    #[test]
    fn multifile_diff_fixture_exceeds_2000_lines() {
        let diff = SpikeFixtures::large_multifile_diff(Some(12), Some(8));
        let line_count = diff.lines().count();
        assert!(
            line_count >= 2000,
            "expected >=2000 diff lines, got {line_count}"
        );
        assert_eq!(diff.matches("diff --git ").count(), 12);
        assert_eq!(diff.matches("\n@@ -").count(), 96);
    }

    #[test]
    fn rm1_ring_buffer_overflow_returns_gap_true_with_authoritative_approval_and_steer() {
        let mut bridge = DaemonBridge::new(Some("epoch-01".to_owned()), Some(2048));
        let seq_before = bridge.emit_text_delta("start:".to_owned());
        assert_eq!(seq_before, 1);

        let latest = bridge.simulate_offline_overflow(2505, "req-42".to_owned(), "st-9".to_owned());
        assert_eq!(latest, 2508);
        assert_eq!(bridge.ring_len(), 2048);
        assert!(bridge.oldest_seq() > seq_before + 10);

        let raw = bridge.attach(Some("epoch-01".to_owned()), Some(seq_before));
        let parsed: AttachResponse = serde_json::from_str(&raw).unwrap();
        assert!(parsed.gap);
        let snap = parsed.snapshot.expect("snapshot present on gap:true");
        assert_eq!(snap.snapshot_seq, latest);
        assert_eq!(snap.daemon_epoch, "epoch-01");
        assert_eq!(snap.pending_approvals.len(), 1);
        assert_eq!(snap.pending_approvals[0].request_id, "req-42");
        assert_eq!(snap.pending_steers.len(), 1);
        assert_eq!(snap.pending_steers[0].steer_id, "st-9");
        assert_eq!(
            snap.in_flight_assistant.unwrap().text.len(),
            "start:".len() + 2505
        );
    }

    #[test]
    fn rm1_epoch_mismatch_and_incremental_attach_behave_per_spec() {
        let mut bridge = DaemonBridge::new(Some("epoch-02".to_owned()), Some(64));
        bridge.emit_text_delta("a".to_owned());
        bridge.emit_text_delta("b".to_owned());
        bridge.emit_text_delta("c".to_owned());

        let inc_raw = bridge.attach(Some("epoch-02".to_owned()), Some(1));
        let inc: AttachResponse = serde_json::from_str(&inc_raw).unwrap();
        assert!(!inc.gap);
        let seqs: Vec<u64> = inc.events.unwrap().into_iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![2, 3]);

        let mismatch_raw = bridge.attach(Some("epoch-01".to_owned()), Some(2));
        let mismatch: AttachResponse = serde_json::from_str(&mismatch_raw).unwrap();
        assert!(mismatch.gap);
        assert!(mismatch.snapshot.is_some());
    }
}

// Pure data extraction and formatting helpers for the desktop Swarm Board view.
// Derives structured board, worker, verifier, note, transcript, live usage, and approval
// attribution state from ToolCallRecord fields (`raw_input`, X14 `progress`, X15 `blocks`,
// X16 `subagent_events`, `progress_lines`, `output`).

import type {
  CommittedMessage,
  PendingApproval,
  PersistedSessionSummary,
  ResultBlock,
  SessionMeta,
  SessionStateSnapshot,
  SubagentEvent,
  SubagentUsageEntry,
  ToolCallRecord,
} from "./types";

export type SwarmTaskStatus = "todo" | "doing" | "done" | "failed" | "skipped";
export type SwarmTaskOrigin = "plan" | "worker" | "verifier";
export type SwarmRunStatus = "running" | "completed" | "failed" | "cancelled";
export type SwarmVerifierState =
  | "pending"
  | "running"
  | "PASS"
  | "FAIL"
  | "ERROR"
  | "UNCLEAR"
  | "NONE";

export interface SwarmTaskView {
  id: string;
  title: string;
  status: SwarmTaskStatus;
  worker: string | null;
  dependsOn: string[];
  origin: SwarmTaskOrigin;
  prompt: string | null;
  summary: string | null;
  resultText: string | null;
  durationText: string | null;
  tokens: number | null;
  lastAction: string | null;
}

export interface SwarmWorkerView {
  name: string;
  role: "worker" | "verifier";
  state: "working" | "idle" | "done" | "failed";
  currentTaskId: string | null;
  currentTaskTitle: string | null;
  lastAction: string | null;
  completedCount: number;
  failedCount: number;
  liveTokens: number | null;
  liveCost: number | null;
}

export interface SwarmNoteEntry {
  author: string;
  text: string;
}

export interface SwarmActivityEntry {
  actor: string;
  text: string;
  kind: "start" | "tool" | "note" | "add" | "done" | "failed" | "verifier" | "other";
}

export interface SwarmVerifierView {
  state: SwarmVerifierState;
  rounds: number | null;
  instructions: string | null;
  lastAction: string | null;
  answer: string | null;
  droppedFindings: string[];
  liveTokens: number | null;
  liveCost: number | null;
}

export interface SwarmCounts {
  todo: number;
  doing: number;
  done: number;
  failed: number;
  skipped: number;
  total: number;
}

export interface SwarmRunView {
  id: string;
  sessionId: string;
  sessionLabel: string;
  workspaceLabel: string;
  isActiveSession: boolean;
  toolCallId: string;
  title: string;
  goal: string;
  status: SwarmRunStatus;
  startedAtMs: number;
  finishedAtMs: number | null;
  plannedWorkers: number | null;
  tasks: SwarmTaskView[];
  counts: SwarmCounts;
  more: number;
  workers: SwarmWorkerView[];
  verifier: SwarmVerifierView;
  notes: SwarmNoteEntry[];
  activity: SwarmActivityEntry[];
  subagentEvents: SubagentEvent[];
  subagentEventsDropped: number;
  totalTokens: number | null;
  totalCost: number | null;
  refusal: string | null;
  rawOutput: string | null;
}

export interface ParsedBoardOutputTask {
  id: string;
  title: string;
  status: SwarmTaskStatus;
  worker: string | null;
  dependsOn: string[];
  summary: string | null;
}

export interface ParsedSwarmOutput {
  refusal: string | null;
  cancelled: boolean;
  verdict: SwarmVerifierState | null;
  rounds: number | null;
  boardTasks: ParsedBoardOutputTask[];
  notes: SwarmNoteEntry[];
  taskResults: Record<string, string>;
  verifierAnswer: string | null;
  droppedFindings: string[];
}

export interface ParsedSwarmActivity {
  entries: SwarmActivityEntry[];
  workerNotes: SwarmNoteEntry[];
  addedByWorker: Set<string>;
  workerLastAction: Map<string, string>;
  workerNames: Set<string>;
  verifierRunning: boolean;
  verifierRound: number | null;
  verifierVerdict: SwarmVerifierState | null;
  verifierLastAction: string | null;
}

export interface ParsedBoardTableRow {
  id: string;
  title: string;
  status: SwarmTaskStatus;
  worker: string | null;
  durationText: string | null;
  tokens: number | null;
}

export interface ParsedBoardTable {
  rows: ParsedBoardTableRow[];
  more: number;
}

interface RawSwarmTaskInput {
  id: string;
  title: string;
  prompt: string | null;
  dependsOn: string[];
}

interface RawSwarmInput {
  goal: string | null;
  verify: string | null;
  workers: number | null;
  tasks: RawSwarmTaskInput[];
}

const VALID_STATUSES = new Set<SwarmTaskStatus>(["todo", "doing", "done", "failed", "skipped"]);
const VALID_VERDICTS = new Set<SwarmVerifierState>(["PASS", "FAIL", "ERROR", "UNCLEAR", "NONE"]);

function normalizeTaskStatus(raw: string | undefined | null): SwarmTaskStatus {
  if (raw && VALID_STATUSES.has(raw as SwarmTaskStatus)) {
    return raw as SwarmTaskStatus;
  }
  return "todo";
}

function normalizeVerdict(raw: string | undefined | null): SwarmVerifierState | null {
  if (!raw) return null;
  const upper = raw.toUpperCase();
  if (VALID_VERDICTS.has(upper as SwarmVerifierState)) {
    return upper as SwarmVerifierState;
  }
  return null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asNonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

function parseRawSwarmInput(rawInput: unknown): RawSwarmInput {
  if (!isRecord(rawInput)) {
    return { goal: null, verify: null, workers: null, tasks: [] };
  }
  const goal = asNonEmptyString(rawInput.goal);
  const verify = asNonEmptyString(rawInput.verify);
  const workersRaw = rawInput.workers;
  const workers =
    typeof workersRaw === "number" && Number.isFinite(workersRaw) && workersRaw >= 1
      ? Math.floor(workersRaw)
      : null;

  const tasks: RawSwarmTaskInput[] = [];
  if (Array.isArray(rawInput.tasks)) {
    for (const item of rawInput.tasks) {
      if (!isRecord(item)) continue;
      const id = asNonEmptyString(item.id);
      if (!id) continue;
      const title = asNonEmptyString(item.title) ?? id;
      const prompt = typeof item.prompt === "string" && item.prompt.trim() ? item.prompt : null;
      const dependsOn: string[] = [];
      if (Array.isArray(item.depends_on)) {
        for (const dep of item.depends_on) {
          const clean = asNonEmptyString(dep);
          if (clean && !dependsOn.includes(clean)) {
            dependsOn.push(clean);
          }
        }
      }
      tasks.push({ id, title, prompt, dependsOn });
    }
  }
  return { goal, verify, workers, tasks };
}

/** True when a `ToolCallRecord` represents a `swarm` call. */
export function isSwarmToolCall(tc: ToolCallRecord): boolean {
  return tc.tool_name === "swarm" || tc.progress?.kind === "swarm";
}

function isOutputSectionHeader(line: string): boolean {
  return (
    line === "Board:" ||
    line === "Last verifier answer:" ||
    line === "Findings that did not fit on the board:" ||
    /^Result of [A-Za-z0-9][A-Za-z0-9_-]*(?:\s+\([^)]*\))?:$/.test(line)
  );
}

/**
 * Parses `result_text()` produced identically by `crates/zycode-acp/src/swarm.rs` and
 * `packages/pi-dynamic-workflows/pi_dynamic_workflows/swarm.py`.
 */
export function parseSwarmOutput(output: string | undefined): ParsedSwarmOutput {
  const empty: ParsedSwarmOutput = {
    refusal: null,
    cancelled: false,
    verdict: null,
    rounds: null,
    boardTasks: [],
    notes: [],
    taskResults: {},
    verifierAnswer: null,
    droppedFindings: [],
  };
  if (!output) return empty;
  const trimmed = output.trim();
  if (!trimmed) return empty;

  if (trimmed.startsWith("The swarm was not run:")) {
    return { ...empty, refusal: trimmed };
  }
  if (trimmed.startsWith("The swarm was cancelled")) {
    return { ...empty, cancelled: true };
  }

  const lines = trimmed.split(/\r?\n/);
  const result: ParsedSwarmOutput = { ...empty, boardTasks: [], notes: [], taskResults: {}, droppedFindings: [] };

  const headerMatch = /^Swarm finished\. Verifier:\s*([A-Z]+)\s*\(after\s+(\d+)\s+check\(s\)\)\./.exec(
    lines[0] ?? "",
  );
  if (headerMatch) {
    result.verdict = normalizeVerdict(headerMatch[1]);
    result.rounds = Number.parseInt(headerMatch[2], 10);
  }

  let i = 0;
  while (i < lines.length) {
    const line = lines[i];

    if (line === "Board:") {
      i += 1;
      let inNotes = false;
      while (i < lines.length) {
        const boardLine = lines[i];
        if (!boardLine.trim() || isOutputSectionHeader(boardLine)) {
          break;
        }
        if (boardLine === "Notes:") {
          inNotes = true;
          i += 1;
          continue;
        }
        if (inNotes) {
          const noteMatch = /^-\s+([^:]+):\s*(.*)$/.exec(boardLine);
          if (noteMatch) {
            const author = noteMatch[1].trim();
            const text = noteMatch[2].trim();
            if (author && text) {
              result.notes.push({ author, text });
            }
          }
        } else {
          const taskMatch = /^-\s+\[([a-z]+)\]\s+([A-Za-z0-9][A-Za-z0-9_-]*):\s*(.*)$/.exec(
            boardLine,
          );
          if (taskMatch) {
            const status = normalizeTaskStatus(taskMatch[1]);
            const id = taskMatch[2];
            let head = taskMatch[3];
            let summary: string | null = null;
            const arrowIdx = head.indexOf(" -> ");
            if (arrowIdx !== -1) {
              summary = head.slice(arrowIdx + 4).trim() || null;
              head = head.slice(0, arrowIdx);
            }
            let worker: string | null = null;
            const workerMatch = /\s+\[(w\d+)\]$/.exec(head);
            if (workerMatch) {
              worker = workerMatch[1];
              head = head.slice(0, workerMatch.index);
            }
            let dependsOn: string[] = [];
            const depsMatch = /\s+\(after ([^)]+)\)$/.exec(head);
            if (depsMatch) {
              dependsOn = depsMatch[1]
                .split(/,\s*/)
                .map((s) => s.trim())
                .filter(Boolean);
              head = head.slice(0, depsMatch.index);
            }
            const title = head.trim() || id;
            result.boardTasks.push({ id, title, status, worker, dependsOn, summary });
          }
        }
        i += 1;
      }
      continue;
    }

    const resMatch = /^Result of ([A-Za-z0-9][A-Za-z0-9_-]*)(?:\s+\([^)]*\))?:$/.exec(line);
    if (resMatch) {
      const taskId = resMatch[1];
      i += 1;
      const bodyLines: string[] = [];
      while (i < lines.length && !isOutputSectionHeader(lines[i])) {
        bodyLines.push(lines[i]);
        i += 1;
      }
      const body = bodyLines.join("\n").trim();
      if (body) {
        result.taskResults[taskId] = body;
      }
      continue;
    }

    if (line === "Last verifier answer:") {
      i += 1;
      const bodyLines: string[] = [];
      while (i < lines.length && !isOutputSectionHeader(lines[i])) {
        bodyLines.push(lines[i]);
        i += 1;
      }
      const body = bodyLines.join("\n").trim();
      result.verifierAnswer = body || null;
      continue;
    }

    if (line === "Findings that did not fit on the board:") {
      i += 1;
      while (i < lines.length && !isOutputSectionHeader(lines[i])) {
        const findingMatch = /^-\s+(.+)$/.exec(lines[i].trim());
        if (findingMatch) {
          result.droppedFindings.push(findingMatch[1].trim());
        }
        i += 1;
      }
      continue;
    }

    i += 1;
  }

  return result;
}

/**
 * Extracts structured activity, worker notes, added task IDs, per-worker live actions, and
 * verifier state from `progress_lines`. Intentionally ignores lines appended from `result_text()`
 * when `ToolEnd` arrives.
 */
export function parseSwarmActivity(progressLines: string[] | undefined): ParsedSwarmActivity {
  const parsed: ParsedSwarmActivity = {
    entries: [],
    workerNotes: [],
    addedByWorker: new Set<string>(),
    workerLastAction: new Map<string, string>(),
    workerNames: new Set<string>(),
    verifierRunning: false,
    verifierRound: null,
    verifierVerdict: null,
    verifierLastAction: null,
  };
  if (!progressLines || progressLines.length === 0) return parsed;

  for (const rawLine of progressLines) {
    const line = rawLine.trim();
    const match = /^(w\d+|verifier)\s+(.+)$/.exec(line);
    if (!match) continue;

    const actor = match[1];
    const body = match[2].trim();
    if (!body) continue;

    if (actor === "verifier") {
      const roundMatch = /^start \(round (\d+)\)$/.exec(body);
      if (roundMatch) {
        parsed.verifierRunning = true;
        parsed.verifierRound = Number.parseInt(roundMatch[1], 10);
        parsed.verifierLastAction = null;
        parsed.entries.push({ actor, text: body, kind: "verifier" });
        continue;
      }
      const verdictMatch = /^(PASS|FAIL|ERROR|UNCLEAR)$/.exec(body);
      if (verdictMatch) {
        parsed.verifierRunning = false;
        parsed.verifierVerdict = normalizeVerdict(verdictMatch[1]);
        parsed.verifierLastAction = null;
        parsed.entries.push({ actor, text: body, kind: "verifier" });
        continue;
      }
      parsed.verifierLastAction = body;
      parsed.entries.push({ actor, text: body, kind: "tool" });
      continue;
    }

    parsed.workerNames.add(actor);

    const startMatch = /^start ([A-Za-z0-9][A-Za-z0-9_-]*):\s*(.*)$/.exec(body);
    if (startMatch) {
      parsed.workerLastAction.delete(actor);
      parsed.entries.push({ actor, text: body, kind: "start" });
      continue;
    }

    const noteMatch = /^note:\s*(.+)$/.exec(body);
    if (noteMatch) {
      parsed.workerNotes.push({ author: actor, text: noteMatch[1].trim() });
      parsed.entries.push({ actor, text: body, kind: "note" });
      continue;
    }

    const addMatch = /^added ([A-Za-z0-9][A-Za-z0-9_-]*):\s*(.*)$/.exec(body);
    if (addMatch) {
      parsed.addedByWorker.add(addMatch[1]);
      parsed.entries.push({ actor, text: body, kind: "add" });
      continue;
    }

    const doneMatch = /^done ([A-Za-z0-9][A-Za-z0-9_-]*)$/.exec(body);
    if (doneMatch) {
      parsed.workerLastAction.delete(actor);
      parsed.entries.push({ actor, text: body, kind: "done" });
      continue;
    }

    const failedMatch = /^failed ([A-Za-z0-9][A-Za-z0-9_-]*)$/.exec(body);
    if (failedMatch) {
      parsed.workerLastAction.delete(actor);
      parsed.entries.push({ actor, text: body, kind: "failed" });
      continue;
    }

    parsed.workerLastAction.set(actor, body);
    parsed.entries.push({ actor, text: body, kind: "tool" });
  }

  return parsed;
}

/**
 * Extracts structured activity, worker notes, added task IDs, per-worker live actions, and
 * verifier state directly from X16 `SubagentEvent[]` so the Board Feed stays populated even
 * when daemon `progress_lines` omits raw swarm lines.
 */
export function parseSwarmActivityFromEvents(events: SubagentEvent[]): ParsedSwarmActivity {
  const parsed: ParsedSwarmActivity = {
    entries: [],
    workerNotes: [],
    addedByWorker: new Set<string>(),
    workerLastAction: new Map<string, string>(),
    workerNames: new Set<string>(),
    verifierRunning: false,
    verifierRound: null,
    verifierVerdict: null,
    verifierLastAction: null,
  };
  if (events.length === 0) return parsed;

  for (const ev of events) {
    if (ev.actor === "verifier") {
      if (ev.kind === "status") {
        if (ev.state === "verifier_start") {
          parsed.verifierRunning = true;
          const detail = (ev.detail ?? "").trim();
          const roundMatch = /round\s+(\d+)/i.exec(detail);
          if (roundMatch) {
            parsed.verifierRound = Number.parseInt(roundMatch[1], 10);
          } else if (/^\d+$/.test(detail)) {
            parsed.verifierRound = Number.parseInt(detail, 10);
          }
          parsed.verifierLastAction = null;
          parsed.entries.push({
            actor: "verifier",
            text: detail ? `start (${detail})` : "start",
            kind: "verifier",
          });
        } else if (ev.state === "verifier_done") {
          parsed.verifierRunning = false;
          const detail = (ev.detail ?? "").trim();
          const verdict = normalizeVerdict(detail);
          if (verdict) parsed.verifierVerdict = verdict;
          parsed.verifierLastAction = null;
          parsed.entries.push({
            actor: "verifier",
            text: detail || "done",
            kind: "verifier",
          });
        }
      } else if (ev.kind === "tool_start") {
        const summary = ev.summary.trim() || ev.toolName;
        parsed.verifierLastAction = summary;
        parsed.entries.push({ actor: "verifier", text: summary, kind: "tool" });
      }
      continue;
    }

    if (!/^w\d+$/.test(ev.actor)) continue;
    parsed.workerNames.add(ev.actor);

    if (ev.kind === "status") {
      const detail = (ev.detail ?? "").trim();
      const tid = ev.taskId?.trim() || null;
      if (ev.state === "started") {
        parsed.workerLastAction.delete(ev.actor);
        const text = tid
          ? detail
            ? `start ${tid}: ${detail}`
            : `start ${tid}`
          : detail || "started";
        parsed.entries.push({ actor: ev.actor, text, kind: "start" });
      } else if (ev.state === "note") {
        if (detail) {
          parsed.workerNotes.push({ author: ev.actor, text: detail });
          parsed.entries.push({ actor: ev.actor, text: `note: ${detail}`, kind: "note" });
        }
      } else if (ev.state === "task_added") {
        const addedMatch = /^([A-Za-z0-9][A-Za-z0-9_-]*)(?::|\s|$)/.exec(detail);
        if (addedMatch) {
          parsed.addedByWorker.add(addedMatch[1]);
        }
        parsed.entries.push({
          actor: ev.actor,
          text: detail ? `added ${detail}` : "added",
          kind: "add",
        });
      } else if (ev.state === "done") {
        parsed.workerLastAction.delete(ev.actor);
        parsed.entries.push({
          actor: ev.actor,
          text: tid ? `done ${tid}` : detail || "done",
          kind: "done",
        });
      } else if (ev.state === "failed") {
        parsed.workerLastAction.delete(ev.actor);
        parsed.entries.push({
          actor: ev.actor,
          text: tid ? `failed ${tid}` : detail || "failed",
          kind: "failed",
        });
      }
      continue;
    }

    if (ev.kind === "tool_start") {
      const summary = ev.summary.trim() || ev.toolName;
      parsed.workerLastAction.set(ev.actor, summary);
      parsed.entries.push({ actor: ev.actor, text: summary, kind: "tool" });
    }
  }

  return parsed;
}

/** Parses the X15 `Board` table block for per-task duration and token counts. */
export function parseBoardTableBlock(
  blocks: ResultBlock[] | null | undefined,
): ParsedBoardTable | null {
  if (!blocks || blocks.length === 0) return null;
  const table = blocks.find((b) => {
    if (b.kind !== "table") return false;
    if (b.title === "Board") return true;
    const cols = b.columns ?? [];
    return cols.length >= 2 && cols[0]?.name === "Task" && cols[1]?.name === "Status";
  });
  if (!table || table.kind !== "table") return null;

  const rows: ParsedBoardTableRow[] = [];
  for (const row of table.rows ?? []) {
    const taskCell = (row[0] ?? "").trim();
    if (!taskCell) continue;
    const wsIdx = taskCell.search(/\s/);
    const id = wsIdx === -1 ? taskCell : taskCell.slice(0, wsIdx);
    const title = wsIdx === -1 ? id : taskCell.slice(wsIdx).trim() || id;
    const status = normalizeTaskStatus((row[1] ?? "").trim());
    const workerRaw = (row[2] ?? "").trim();
    const worker = workerRaw && workerRaw !== "-" ? workerRaw : null;
    const timeRaw = (row[3] ?? "").trim();
    const durationText = timeRaw || null;
    const tokensRaw = (row[4] ?? "").trim();
    const tokens = /^\d+$/.test(tokensRaw) ? Number.parseInt(tokensRaw, 10) : null;
    rows.push({ id, title, status, worker, durationText, tokens });
  }

  return { rows, more: Math.max(0, table.more ?? 0) };
}

/** Formats an elapsed duration in milliseconds as a concise label. */
export function formatDurationMs(
  startedAtMs: number,
  finishedAtMs: number | null | undefined,
): string | null {
  if (typeof finishedAtMs !== "number" || !Number.isFinite(finishedAtMs)) return null;
  if (!Number.isFinite(startedAtMs) || finishedAtMs < startedAtMs) return null;
  const ms = Math.round(finishedAtMs - startedAtMs);
  if (ms < 1000) return `${ms}ms`;
  const sec = ms / 1000;
  if (sec < 60) return `${sec.toFixed(1)}s`;
  const mins = Math.floor(sec / 60);
  const rem = Math.round(sec % 60);
  return rem === 60 ? `${mins + 1}m 0s` : `${mins}m ${rem}s`;
}

function workerSortKey(name: string): number {
  const m = /^w(\d+)$/.exec(name);
  return m ? Number.parseInt(m[1], 10) : Number.MAX_SAFE_INTEGER;
}

function pathTailLocal(p: string): string {
  const parts = p.replace(/[\\/]+$/, "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? p;
}

function computeCounts(
  tasks: SwarmTaskView[],
  progressCounts: Record<string, number> | undefined,
): SwarmCounts {
  const counts: SwarmCounts = { todo: 0, doing: 0, done: 0, failed: 0, skipped: 0, total: 0 };
  if (progressCounts && Object.keys(progressCounts).length > 0) {
    let total = 0;
    for (const [k, v] of Object.entries(progressCounts)) {
      if (typeof v !== "number" || !Number.isFinite(v) || v <= 0) continue;
      total += v;
      if (VALID_STATUSES.has(k as SwarmTaskStatus)) {
        counts[k as SwarmTaskStatus] += v;
      }
    }
    counts.total = total;
    return counts;
  }
  for (const task of tasks) {
    counts[task.status] += 1;
    counts.total += 1;
  }
  return counts;
}

function resolveRunStatus(tc: ToolCallRecord, parsedOutput: ParsedSwarmOutput): SwarmRunStatus {
  const s = tc.status.toLowerCase();
  if (s === "running" || s === "in_progress" || s === "pending") return "running";
  if (s === "cancelled" || parsedOutput.cancelled) return "cancelled";
  if (s === "failed" || Boolean(parsedOutput.refusal)) return "failed";
  return "completed";
}

/** Builds a unified `SwarmRunView` by merging all data available on a `ToolCallRecord`. */
export function buildSwarmRunView(input: {
  sessionId: string;
  sessionLabel: string;
  workspaceLabel: string;
  isActiveSession: boolean;
  record: ToolCallRecord;
}): SwarmRunView {
  const { sessionId, sessionLabel, workspaceLabel, isActiveSession, record: tc } = input;
  const rawInput = parseRawSwarmInput(tc.raw_input);
  const progress = tc.progress?.kind === "swarm" ? tc.progress : null;
  const table = parseBoardTableBlock(tc.blocks);
  const parsedOutput = parseSwarmOutput(tc.output);
  const subagentEvents = tc.subagent_events ?? [];
  const subagentUsageEntries: SubagentUsageEntry[] = tc.subagent_usage ?? [];
  const activity =
    subagentEvents.length > 0
      ? parseSwarmActivityFromEvents(subagentEvents)
      : parseSwarmActivity(tc.progress_lines);
  const runStatus = resolveRunStatus(tc, parsedOutput);

  const usageByActorTask = new Map<
    string,
    {
      actor: string;
      taskId: string | null;
      input: number;
      output: number;
      totalTokens: number;
      cost: number | null;
    }
  >();
  const mergeActorTaskUsage = (
    actor: string,
    taskId: string | null,
    inp: number,
    out: number,
    tot: number,
    cost: number | null,
  ) => {
    const cleanInp = Number.isFinite(inp) && inp > 0 ? inp : 0;
    const cleanOut = Number.isFinite(out) && out > 0 ? out : 0;
    const cleanTot = Number.isFinite(tot) && tot > 0 ? tot : 0;
    const cleanCost =
      cost !== null && Number.isFinite(cost) && cost > 0 ? cost : null;
    if (cleanInp === 0 && cleanOut === 0 && cleanTot === 0 && cleanCost === null) return;
    const key = `${actor}\0${taskId ?? ""}`;
    const prev = usageByActorTask.get(key) ?? {
      actor,
      taskId,
      input: 0,
      output: 0,
      totalTokens: 0,
      cost: null,
    };
    prev.input = Math.max(prev.input, cleanInp);
    prev.output = Math.max(prev.output, cleanOut);
    prev.totalTokens = Math.max(prev.totalTokens, cleanTot, prev.input + prev.output);
    if (cleanCost !== null) {
      prev.cost = prev.cost === null ? cleanCost : Math.max(prev.cost, cleanCost);
    }
    usageByActorTask.set(key, prev);
  };

  for (const entry of subagentUsageEntries) {
    mergeActorTaskUsage(
      entry.actor,
      entry.taskId ?? null,
      entry.input ?? 0,
      entry.output ?? 0,
      entry.totalTokens ?? 0,
      entry.costTotal ?? null,
    );
  }

  const liveToolByActor = new Map<string, string>();
  const liveWorkerNames = new Set<string>();

  for (const ev of subagentEvents) {
    if (/^w\d+$/.test(ev.actor)) {
      liveWorkerNames.add(ev.actor);
    }
    if (ev.kind === "tool_start") {
      liveToolByActor.set(ev.actor, ev.summary);
    } else if (ev.kind === "status") {
      if (
        ev.state === "done" ||
        ev.state === "failed" ||
        ev.state === "verifier_done"
      ) {
        liveToolByActor.delete(ev.actor);
      }
    } else if (ev.kind === "usage") {
      mergeActorTaskUsage(
        ev.actor,
        ev.taskId ?? null,
        ev.input ?? 0,
        ev.output ?? 0,
        ev.totalTokens ?? 0,
        ev.costTotal ?? null,
      );
    }
  }

  const usageByActor = new Map<string, { tokens: number; cost: number; hasCost: boolean }>();
  const usageByTask = new Map<string, { tokens: number; cost: number; hasCost: boolean }>();
  let liveTotalTokens = 0;
  let liveTotalCost = 0;
  let hasLiveUsage = false;
  let hasLiveCost = false;

  const addAggregatedUsage = (
    map: Map<string, { tokens: number; cost: number; hasCost: boolean }>,
    key: string,
    tokens: number,
    cost: number | null,
  ) => {
    const prev = map.get(key) ?? { tokens: 0, cost: 0, hasCost: false };
    prev.tokens += tokens;
    if (cost !== null) {
      prev.cost += cost;
      prev.hasCost = true;
    }
    map.set(key, prev);
  };

  for (const entry of usageByActorTask.values()) {
    const tok = Math.max(entry.totalTokens, entry.input + entry.output);
    if (tok > 0 || entry.cost !== null) {
      hasLiveUsage = true;
      liveTotalTokens += tok;
      if (/^w\d+$/.test(entry.actor)) {
        liveWorkerNames.add(entry.actor);
      }
      addAggregatedUsage(usageByActor, entry.actor, tok, entry.cost);
      if (entry.taskId) {
        addAggregatedUsage(usageByTask, entry.taskId, tok, entry.cost);
      }
      if (entry.cost !== null) {
        hasLiveCost = true;
        liveTotalCost += entry.cost;
      }
    }
  }

  const rawById = new Map<string, RawSwarmTaskInput>();
  for (const t of rawInput.tasks) rawById.set(t.id, t);

  const progressById = new Map<
    string,
    { id: string; title: string; status: SwarmTaskStatus; worker: string | null }
  >();
  for (const t of progress?.tasks ?? []) {
    progressById.set(t.id, {
      id: t.id,
      title: t.title || t.id,
      status: normalizeTaskStatus(t.status),
      worker: t.worker ?? null,
    });
  }

  const tableById = new Map<string, ParsedBoardTableRow>();
  for (const r of table?.rows ?? []) tableById.set(r.id, r);

  const outputById = new Map<string, ParsedBoardOutputTask>();
  for (const t of parsedOutput.boardTasks) outputById.set(t.id, t);

  // Union of task IDs preserving board order: progress -> table -> output -> raw_input.
  const orderedIds: string[] = [];
  const pushId = (id: string) => {
    if (!orderedIds.includes(id)) orderedIds.push(id);
  };
  for (const t of progress?.tasks ?? []) pushId(t.id);
  for (const r of table?.rows ?? []) pushId(r.id);
  for (const t of parsedOutput.boardTasks) pushId(t.id);
  for (const t of rawInput.tasks) pushId(t.id);

  const tasks: SwarmTaskView[] = orderedIds.map((id) => {
    const prog = progressById.get(id);
    const tbl = tableById.get(id);
    const out = outputById.get(id);
    const raw = rawById.get(id);

    const status: SwarmTaskStatus = prog
      ? prog.status
      : tbl
        ? tbl.status
        : out
          ? out.status
          : "todo";
    const worker = prog?.worker ?? tbl?.worker ?? out?.worker ?? null;
    const title = prog?.title || tbl?.title || out?.title || raw?.title || id;

    let origin: SwarmTaskOrigin = "plan";
    if (raw) {
      origin = "plan";
    } else if (/^fix\d+-/.test(id)) {
      origin = "verifier";
    } else if (activity.addedByWorker.has(id) || /^a\d+$/.test(id)) {
      origin = "worker";
    }

    const dependsOn = raw?.dependsOn.length ? raw.dependsOn : (out?.dependsOn ?? []);
    const lastAction =
      status === "doing" && worker
        ? (activity.workerLastAction.get(worker) ?? liveToolByActor.get(worker) ?? null)
        : null;
    const liveTask = usageByTask.get(id);

    return {
      id,
      title,
      status,
      worker,
      dependsOn,
      origin,
      prompt: raw?.prompt ?? null,
      summary: out?.summary ?? null,
      resultText: parsedOutput.taskResults[id] ?? null,
      durationText: tbl?.durationText ?? null,
      tokens: tbl?.tokens ?? (liveTask && liveTask.tokens > 0 ? liveTask.tokens : null),
      lastAction,
    };
  });

  const counts = computeCounts(tasks, progress?.counts);
  const more = Math.max(progress?.more ?? 0, table?.more ?? 0);

  let tokenSum = 0;
  let hasAnyTokens = false;
  for (const task of tasks) {
    if (typeof task.tokens === "number") {
      tokenSum += task.tokens;
      hasAnyTokens = true;
    }
  }
  const totalTokens =
    hasLiveUsage && liveTotalTokens > 0
      ? Math.max(liveTotalTokens, tokenSum)
      : hasAnyTokens
        ? tokenSum
        : null;
  const totalCost = hasLiveCost ? liveTotalCost : null;

  // Deduplicate notes from output.notes + activity.workerNotes preserving order.
  const notes: SwarmNoteEntry[] = [];
  const seenNotes = new Set<string>();
  const addNote = (entry: SwarmNoteEntry) => {
    const key = `${entry.author}:${entry.text}`;
    if (seenNotes.has(key)) return;
    seenNotes.add(key);
    notes.push(entry);
  };
  for (const n of parsedOutput.notes) addNote(n);
  for (const n of activity.workerNotes) addNote(n);

  // Build worker summaries sorted numerically (w1, w2, ...).
  const workerNameSet = new Set<string>();
  for (const t of tasks) {
    if (t.worker) workerNameSet.add(t.worker);
  }
  for (const w of activity.workerNames) workerNameSet.add(w);
  for (const w of liveWorkerNames) workerNameSet.add(w);
  if (rawInput.workers !== null) {
    for (let idx = 1; idx <= rawInput.workers; idx += 1) {
      workerNameSet.add(`w${idx}`);
    }
  }

  const workers: SwarmWorkerView[] = Array.from(workerNameSet)
    .sort((a, b) => {
      const diff = workerSortKey(a) - workerSortKey(b);
      return diff !== 0 ? diff : a.localeCompare(b);
    })
    .map((name) => {
      const assigned = tasks.filter((t) => t.worker === name);
      const current = assigned.find((t) => t.status === "doing") ?? null;
      const completedCount = assigned.filter((t) => t.status === "done").length;
      const failedCount = assigned.filter((t) => t.status === "failed").length;
      let state: SwarmWorkerView["state"] = "idle";
      if (current) {
        state = "working";
      } else if (runStatus !== "running" && failedCount > 0 && completedCount === 0) {
        state = "failed";
      } else if (completedCount > 0 && failedCount === 0) {
        state = "done";
      } else if (failedCount > 0) {
        state = "failed";
      }
      const liveW = usageByActor.get(name);
      return {
        name,
        role: "worker",
        state,
        currentTaskId: current?.id ?? null,
        currentTaskTitle: current?.title ?? null,
        lastAction: current
          ? (activity.workerLastAction.get(name) ?? liveToolByActor.get(name) ?? null)
          : null,
        completedCount,
        failedCount,
        liveTokens: liveW && liveW.tokens > 0 ? liveW.tokens : null,
        liveCost: liveW?.hasCost ? liveW.cost : null,
      };
    });

  const verifierState: SwarmVerifierState =
    parsedOutput.verdict ??
    (activity.verifierRunning
      ? "running"
      : (activity.verifierVerdict ?? (runStatus === "running" ? "pending" : "NONE")));
  const verifierRounds =
    parsedOutput.rounds ??
    (activity.verifierRound !== null ? activity.verifierRound + 1 : null);
  const liveV = usageByActor.get("verifier");

  const verifier: SwarmVerifierView = {
    state: verifierState,
    rounds: verifierRounds,
    instructions: rawInput.verify,
    lastAction:
      verifierState === "running"
        ? (activity.verifierLastAction ?? liveToolByActor.get("verifier") ?? null)
        : null,
    answer: parsedOutput.verifierAnswer,
    droppedFindings: parsedOutput.droppedFindings,
    liveTokens: liveV && liveV.tokens > 0 ? liveV.tokens : null,
    liveCost: liveV?.hasCost ? liveV.cost : null,
  };

  const fallbackGoal = tc.title.replace(/^swarm\s+/i, "").trim();
  const goal = rawInput.goal || progress?.goal?.trim() || fallbackGoal || tc.title;

  return {
    id: `${sessionId}:${tc.tool_call_id}`,
    sessionId,
    sessionLabel,
    workspaceLabel,
    isActiveSession,
    toolCallId: tc.tool_call_id,
    title: tc.title,
    goal,
    status: runStatus,
    startedAtMs: tc.started_at_ms,
    finishedAtMs: tc.finished_at_ms ?? null,
    plannedWorkers: rawInput.workers,
    tasks,
    counts,
    more,
    workers,
    verifier,
    notes,
    activity: activity.entries,
    subagentEvents,
    subagentEventsDropped:
      typeof tc.subagent_events_dropped === "number" && Number.isFinite(tc.subagent_events_dropped)
        ? Math.max(0, Math.floor(tc.subagent_events_dropped))
        : 0,
    totalTokens,
    totalCost,
    refusal: parsedOutput.refusal,
    rawOutput: tc.output?.trim() ? tc.output.trim() : null,
  };
}

export type SwarmRunViewCache = WeakMap<ToolCallRecord, { key: string; view: SwarmRunView }>;

/**
 * Compares two `ToolCallRecord` snapshots for UI equivalence so unchanged active tool calls keep
 * their object reference across streaming frames. Inspects every X16 `subagent_events` entry
 * (not just the last) because `apply_subagent_events` merges `text_delta`/`thought_delta` chunks
 * into an actor's earlier event and evicts older `tool_end` outputs when the byte budget fills.
 */
export function sameToolCallRecord(a: ToolCallRecord, b: ToolCallRecord): boolean {
  if (a === b) return true;
  if (
    a.tool_call_id !== b.tool_call_id ||
    a.status !== b.status ||
    a.title !== b.title ||
    a.tool_name !== b.tool_name ||
    a.exit_code !== b.exit_code ||
    a.started_at_ms !== b.started_at_ms ||
    a.finished_at_ms !== b.finished_at_ms ||
    (a.output ?? "") !== (b.output ?? "") ||
    (a.subagent_events_dropped ?? 0) !== (b.subagent_events_dropped ?? 0) ||
    (a.progress_lines?.length ?? 0) !== (b.progress_lines?.length ?? 0) ||
    (a.diffs?.length ?? 0) !== (b.diffs?.length ?? 0) ||
    (a.blocks?.length ?? 0) !== (b.blocks?.length ?? 0) ||
    (a.subagent_events?.length ?? 0) !== (b.subagent_events?.length ?? 0) ||
    (a.subagent_usage?.length ?? 0) !== (b.subagent_usage?.length ?? 0) ||
    Boolean(a.mcp_app) !== Boolean(b.mcp_app)
  ) {
    return false;
  }
  const evA = a.subagent_events ?? [];
  const evB = b.subagent_events ?? [];
  for (let i = 0; i < evA.length; i += 1) {
    const ea = evA[i];
    const eb = evB[i];
    if (
      ea.seq !== eb.seq ||
      ea.endSeq !== eb.endSeq ||
      ea.kind !== eb.kind ||
      ea.actor !== eb.actor ||
      (ea.taskId ?? null) !== (eb.taskId ?? null)
    ) {
      return false;
    }
    if (ea.kind === "text_delta" || ea.kind === "thought_delta") {
      if (eb.kind !== ea.kind || ea.text.length !== eb.text.length || ea.text !== eb.text) {
        return false;
      }
    } else if (ea.kind === "tool_end") {
      if (
        eb.kind !== "tool_end" ||
        ea.toolCallId !== eb.toolCallId ||
        Boolean(ea.isError) !== Boolean(eb.isError) ||
        (ea.output?.length ?? 0) !== (eb.output?.length ?? 0) ||
        (ea.output ?? "") !== (eb.output ?? "")
      ) {
        return false;
      }
    } else if (ea.kind === "tool_start") {
      if (
        eb.kind !== "tool_start" ||
        ea.toolCallId !== eb.toolCallId ||
        ea.toolName !== eb.toolName ||
        ea.summary !== eb.summary
      ) {
        return false;
      }
    } else if (ea.kind === "status") {
      if (
        eb.kind !== "status" ||
        ea.state !== eb.state ||
        (ea.detail ?? null) !== (eb.detail ?? null)
      ) {
        return false;
      }
    } else if (ea.kind === "usage") {
      if (
        eb.kind !== "usage" ||
        (ea.input ?? 0) !== (eb.input ?? 0) ||
        (ea.output ?? 0) !== (eb.output ?? 0) ||
        (ea.totalTokens ?? 0) !== (eb.totalTokens ?? 0) ||
        (ea.costTotal ?? null) !== (eb.costTotal ?? null)
      ) {
        return false;
      }
    }
  }
  const plA = a.progress_lines ?? [];
  const plB = b.progress_lines ?? [];
  for (let i = 0; i < plA.length; i += 1) {
    if (plA[i] !== plB[i]) return false;
  }
  if (JSON.stringify(a.progress ?? null) !== JSON.stringify(b.progress ?? null)) {
    return false;
  }
  if (JSON.stringify(a.subagent_usage ?? null) !== JSON.stringify(b.subagent_usage ?? null)) {
    return false;
  }
  if ((a.blocks?.length ?? 0) > 0 && JSON.stringify(a.blocks) !== JSON.stringify(b.blocks)) {
    return false;
  }
  return true;
}

/**
 * Reuses unchanged `ToolCallRecord` object references from `prior` so downstream caches and
 * keyed `<Each>` rows do not rebuild untouched runs when unrelated snapshot fields change.
 */
export function mergeStableActiveToolCalls(
  prior: ToolCallRecord[] | undefined,
  next: ToolCallRecord[] | undefined,
): ToolCallRecord[] | undefined {
  if (!prior || !next || prior.length === 0 || next.length === 0) return next;
  let allSame = prior.length === next.length;
  const priorById = new Map<string, ToolCallRecord>();
  for (const tc of prior) priorById.set(tc.tool_call_id, tc);
  const merged = next.map((tc, idx) => {
    const prev = priorById.get(tc.tool_call_id);
    if (prev && sameToolCallRecord(prev, tc)) {
      if (allSame && prior[idx] !== prev) allSame = false;
      return prev;
    }
    allSame = false;
    return tc;
  });
  return allSame ? prior : merged;
}

/** True when two swarm run lists contain the exact same cached `SwarmRunView` objects in order. */
export function sameSwarmRunList(a: SwarmRunView[], b: SwarmRunView[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

/**
 * Collects all swarm runs across every attached session snapshot (active + committed + older
 * paged history), deduplicating by `${sessionId}:${tool_call_id}` with active records winning,
 * sorted with running runs first and newest runs first.
 *
 * When `cache` is provided, unchanged `ToolCallRecord` references reuse their previous
 * `SwarmRunView` object so high-frequency streaming deltas avoid rebuilding untouched runs.
 */
export function collectSwarmRuns(
  snapshots: Record<string, SessionStateSnapshot>,
  olderMessages: Record<string, CommittedMessage[]>,
  sessions: SessionMeta[],
  historySessions: PersistedSessionSummary[],
  activeSessionId: string,
  cache?: SwarmRunViewCache,
): SwarmRunView[] {
  const historyTitleById = new Map<string, string>();
  for (const h of historySessions) {
    if (h.title?.trim()) historyTitleById.set(h.session_id, h.title.trim());
  }
  const sessionMetaById = new Map<string, SessionMeta>();
  for (const s of sessions) {
    sessionMetaById.set(s.session_id, s);
  }

  const byKey = new Map<string, SwarmRunView>();

  const getOrBuild = (
    sid: string,
    sessionLabel: string,
    workspaceLabel: string,
    isActiveSession: boolean,
    tc: ToolCallRecord,
  ): SwarmRunView => {
    if (cache) {
      const cacheKey = `${sid}\0${sessionLabel}\0${workspaceLabel}\0${isActiveSession ? "1" : "0"}`;
      const hit = cache.get(tc);
      if (hit && hit.key === cacheKey) {
        return hit.view;
      }
      const view = buildSwarmRunView({
        sessionId: sid,
        sessionLabel,
        workspaceLabel,
        isActiveSession,
        record: tc,
      });
      cache.set(tc, { key: cacheKey, view });
      return view;
    }
    return buildSwarmRunView({
      sessionId: sid,
      sessionLabel,
      workspaceLabel,
      isActiveSession,
      record: tc,
    });
  };

  for (const [sid, snap] of Object.entries(snapshots)) {
    const meta = sessionMetaById.get(sid) ?? snap.session_meta;
    const older = olderMessages[sid] ?? [];
    const seenMsg = new Set(older.map((m) => m.id));
    const allMsgs = [...older, ...snap.committed_messages.filter((m) => !seenMsg.has(m.id))];
    const firstUser = allMsgs.find((m) => m.role === "user")?.text.trim();
    const sessionLabel = firstUser || historyTitleById.get(sid) || sid.slice(0, 12);
    const workspaceLabel = pathTailLocal(meta.worktree_path || meta.workspace_root || meta.cwd);
    const isActiveSession = sid === activeSessionId;

    // Committed messages first so active_tool_calls override on matching tool_call_id.
    for (const msg of allMsgs) {
      for (const tc of msg.tool_calls ?? []) {
        if (!isSwarmToolCall(tc)) continue;
        const view = getOrBuild(sid, sessionLabel, workspaceLabel, isActiveSession, tc);
        byKey.set(view.id, view);
      }
    }

    for (const tc of snap.active_tool_calls ?? []) {
      if (!isSwarmToolCall(tc)) continue;
      const view = getOrBuild(sid, sessionLabel, workspaceLabel, isActiveSession, tc);
      byKey.set(view.id, view);
    }
  }

  const runs = Array.from(byKey.values());
  runs.sort((a, b) => {
    const aRunning = a.status === "running" ? 1 : 0;
    const bRunning = b.status === "running" ? 1 : 0;
    if (aRunning !== bRunning) return bRunning - aRunning;
    if (aRunning === 1) {
      if (b.startedAtMs !== a.startedAtMs) return b.startedAtMs - a.startedAtMs;
      return a.id.localeCompare(b.id);
    }
    const aTime = a.finishedAtMs ?? a.startedAtMs;
    const bTime = b.finishedAtMs ?? b.startedAtMs;
    if (aTime !== bTime) return bTime - aTime;
    if (a.isActiveSession !== b.isActiveSession) return a.isActiveSession ? -1 : 1;
    return a.id.localeCompare(b.id);
  });

  return runs;
}

export type SwarmDependencyRole = "selected" | "upstream" | "downstream" | "unrelated" | "none";

export interface SwarmDependencyRelation {
  focusId: string;
  directUpstream: string[];
  upstream: Set<string>;
  directDownstream: string[];
  downstream: Set<string>;
}

/**
 * Computes direct and transitive upstream/downstream dependency sets for `focusTaskId`.
 * Guards against cycles using visited sets so malformed plans never loop infinitely.
 */
export function computeDependencyChain(
  tasks: SwarmTaskView[],
  focusTaskId: string | null,
): SwarmDependencyRelation | null {
  if (!focusTaskId) return null;
  const byId = new Map<string, SwarmTaskView>();
  for (const t of tasks) byId.set(t.id, t);
  const focus = byId.get(focusTaskId);
  if (!focus) return null;

  const reverseDeps = new Map<string, string[]>();
  for (const t of tasks) {
    for (const dep of t.dependsOn) {
      if (!byId.has(dep)) continue;
      let list = reverseDeps.get(dep);
      if (!list) {
        list = [];
        reverseDeps.set(dep, list);
      }
      if (!list.includes(t.id)) {
        list.push(t.id);
      }
    }
  }

  const directUpstream = focus.dependsOn.filter((dep) => dep !== focusTaskId && byId.has(dep));
  const upstream = new Set<string>();
  const upQueue = [...directUpstream];
  while (upQueue.length > 0) {
    const cur = upQueue.shift()!;
    if (cur === focusTaskId || upstream.has(cur)) continue;
    upstream.add(cur);
    const curTask = byId.get(cur);
    if (!curTask) continue;
    for (const nextDep of curTask.dependsOn) {
      if (nextDep !== focusTaskId && byId.has(nextDep) && !upstream.has(nextDep)) {
        upQueue.push(nextDep);
      }
    }
  }

  const directDownstream = (reverseDeps.get(focusTaskId) ?? []).filter((id) => id !== focusTaskId);
  const downstream = new Set<string>();
  const downQueue = [...directDownstream];
  while (downQueue.length > 0) {
    const cur = downQueue.shift()!;
    if (cur === focusTaskId || downstream.has(cur)) continue;
    downstream.add(cur);
    const children = reverseDeps.get(cur);
    if (!children) continue;
    for (const child of children) {
      if (child !== focusTaskId && !downstream.has(child)) {
        downQueue.push(child);
      }
    }
  }

  return {
    focusId: focusTaskId,
    directUpstream,
    upstream,
    directDownstream,
    downstream,
  };
}

/** Classifies a task's visual role relative to the currently focused dependency chain. */
export function taskDependencyRole(
  rel: SwarmDependencyRelation | null,
  taskId: string,
): SwarmDependencyRole {
  if (!rel) return "none";
  if (taskId === rel.focusId) return "selected";
  if (rel.directUpstream.includes(taskId)) return "upstream";
  if (rel.directDownstream.includes(taskId)) return "downstream";
  if (rel.upstream.has(taskId)) return "upstream";
  if (rel.downstream.has(taskId)) return "downstream";
  return "unrelated";
}

export type SwarmFeedKind =
  | "plan"
  | "note"
  | "start"
  | "add"
  | "done"
  | "failed"
  | "verifier"
  | "tool"
  | "other";

export interface SwarmFeedItem {
  id: string;
  actor: string;
  kind: SwarmFeedKind;
  text: string;
  detail: string | null;
  taskId: string | null;
}

const TASK_ID_PATTERNS: Partial<Record<SwarmFeedKind, RegExp>> = {
  start: /^start\s+([A-Za-z0-9][A-Za-z0-9_-]*)(?::|\s|$)/,
  add: /^added\s+([A-Za-z0-9][A-Za-z0-9_-]*)(?::|\s|$)/,
  done: /^done\s+([A-Za-z0-9][A-Za-z0-9_-]*)$/,
  failed: /^failed\s+([A-Za-z0-9][A-Za-z0-9_-]*)$/,
};

/**
 * Merges the Coordinator goal, worker activity lines, deduplicated shared board notes, and final
 * verifier verdict into a single chronological shared Board Feed.
 */
export function buildSwarmFeed(run: SwarmRunView): SwarmFeedItem[] {
  const items: SwarmFeedItem[] = [];
  const taskIdSet = new Set(run.tasks.map((t) => t.id));
  const seenNotes = new Set<string>();
  let verifierVerdictSeen = false;
  let seq = 0;

  if (run.goal.trim()) {
    items.push({
      id: `plan-${seq++}`,
      actor: "coordinator",
      kind: "plan",
      text: run.goal.trim(),
      detail: null,
      taskId: null,
    });
  }

  for (const entry of run.activity) {
    let text = entry.text;
    let taskId: string | null = null;
    const pat = TASK_ID_PATTERNS[entry.kind];
    if (pat) {
      const m = pat.exec(entry.text);
      if (m) {
        const candidate = m[1];
        if (taskIdSet.has(candidate) || /^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$/.test(candidate)) {
          taskId = candidate;
        }
      }
    }
    if (entry.kind === "note") {
      text = entry.text.replace(/^note:\s*/i, "").trim();
      seenNotes.add(`${entry.actor}:${text}`);
    }
    if (
      entry.actor === "verifier" &&
      /^(PASS|FAIL|ERROR|UNCLEAR)$/.test(entry.text.trim())
    ) {
      verifierVerdictSeen = true;
    }
    items.push({
      id: `act-${seq++}`,
      actor: entry.actor,
      kind: entry.kind,
      text,
      detail: null,
      taskId,
    });
  }

  for (const note of run.notes) {
    const cleanText = note.text.trim();
    const key = `${note.author}:${cleanText}`;
    if (!cleanText || seenNotes.has(key)) continue;
    seenNotes.add(key);
    items.push({
      id: `note-${seq++}`,
      actor: note.author,
      kind: "note",
      text: cleanText,
      detail: null,
      taskId: null,
    });
  }

  if (run.verifier.answer && !verifierVerdictSeen) {
    items.push({
      id: `verifier-${seq++}`,
      actor: "verifier",
      kind: "verifier",
      text: run.verifier.state,
      detail: run.verifier.answer,
      taskId: null,
    });
  }

  return items;
}

/** Filters shared Board Feed entries by preset (`all`, `milestones`, `notes`) or actor name. */
export function filterSwarmFeed(items: SwarmFeedItem[], filter: string): SwarmFeedItem[] {
  if (!filter || filter === "all") return items;
  if (filter === "notes") return items.filter((item) => item.kind === "note");
  if (filter === "milestones") {
    return items.filter((item) => item.kind !== "tool" && item.kind !== "other");
  }
  return items.filter((item) => item.actor === filter);
}

/**
 * Formats finished durations via `formatDurationMs` and live running durations in whole seconds
 * (`5s`, `1m 04s`, `1h 02m`) so a 1-second UI ticker stays crisp without sub-second jitter.
 */
export function formatLiveElapsedMs(
  startedAtMs: number,
  finishedAtMs: number | null | undefined,
  nowMs: number,
): string | null {
  if (typeof finishedAtMs === "number" && Number.isFinite(finishedAtMs)) {
    return formatDurationMs(startedAtMs, finishedAtMs);
  }
  if (!Number.isFinite(startedAtMs) || !Number.isFinite(nowMs) || nowMs < startedAtMs) {
    return null;
  }
  const totalSec = Math.floor((nowMs - startedAtMs) / 1000);
  if (totalSec < 60) return `${totalSec}s`;
  if (totalSec < 3600) {
    const mins = Math.floor(totalSec / 60);
    const rem = totalSec % 60;
    return `${mins}m ${String(rem).padStart(2, "0")}s`;
  }
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  return `${hours}h ${String(mins).padStart(2, "0")}m`;
}

export interface SwarmWorkerDetail {
  worker: SwarmWorkerView;
  tasks: SwarmTaskView[];
  notes: SwarmNoteEntry[];
  activity: SwarmActivityEntry[];
  totalTokens: number | null;
}

/** Aggregates assigned tasks, notes, activity, and token sum for a single worker. */
export function buildWorkerDetail(
  run: SwarmRunView,
  workerName: string,
): SwarmWorkerDetail | null {
  const worker = run.workers.find((w) => w.name === workerName);
  if (!worker) return null;

  const assigned = run.tasks
    .map((task, idx) => ({ task, idx }))
    .filter(({ task }) => task.worker === workerName)
    .sort((a, b) => {
      const aDoing = a.task.status === "doing" ? 0 : 1;
      const bDoing = b.task.status === "doing" ? 0 : 1;
      if (aDoing !== bDoing) return aDoing - bDoing;
      return a.idx - b.idx;
    })
    .map(({ task }) => task);

  let tokenSum = 0;
  let hasTokens = false;
  for (const task of assigned) {
    if (typeof task.tokens === "number") {
      tokenSum += task.tokens;
      hasTokens = true;
    }
  }

  return {
    worker,
    tasks: assigned,
    notes: run.notes.filter((n) => n.author === workerName),
    activity: run.activity.filter((a) => a.actor === workerName),
    totalTokens: hasTokens ? tokenSum : null,
  };
}

/** Deterministic 0..5 color tone index for worker/actor badges. */
export function actorToneIndex(actor: string): number {
  const wMatch = /^w(\d+)$/.exec(actor);
  if (wMatch) {
    const num = Number.parseInt(wMatch[1], 10);
    return Math.abs(num - 1) % 6;
  }
  let hash = 0;
  for (let i = 0; i < actor.length; i += 1) {
    hash = (hash * 31 + actor.charCodeAt(i)) | 0;
  }
  return Math.abs(hash) % 6;
}

export type SwarmTranscriptBlock =
  | { kind: "thought"; key: string; text: string }
  | { kind: "text"; key: string; text: string }
  | {
      kind: "tool";
      key: string;
      toolCallId: string;
      toolName: string;
      summary: string;
      output: string | null;
      isError: boolean;
      done: boolean;
      interrupted?: boolean;
    }
  | { kind: "status"; key: string; state: string; detail: string | null };

/**
 * Projects raw X16 `SubagentEvent[]` into ordered UI blocks for one actor (and optionally one task),
 * coalescing adjacent thinking/text deltas and pairing `tool_start`/`tool_end` by `toolCallId`.
 */
export function buildActorTranscript(
  events: SubagentEvent[],
  actor: string,
  taskId?: string | null,
  runStatus?: SwarmRunStatus,
): SwarmTranscriptBlock[] {
  if (!actor || events.length === 0) return [];
  const blocks: SwarmTranscriptBlock[] = [];
  const toolIndexById = new Map<string, number>();

  for (const ev of events) {
    if (ev.actor !== actor) continue;
    if (taskId !== undefined && taskId !== null && ev.taskId !== taskId) continue;

    if (ev.kind === "thought_delta") {
      if (!ev.text) continue;
      const last = blocks[blocks.length - 1];
      if (last && last.kind === "thought") {
        last.text += ev.text;
      } else {
        blocks.push({ kind: "thought", key: `t-${ev.seq}`, text: ev.text });
      }
      continue;
    }

    if (ev.kind === "text_delta") {
      if (!ev.text) continue;
      const last = blocks[blocks.length - 1];
      if (last && last.kind === "text") {
        last.text += ev.text;
      } else {
        blocks.push({ kind: "text", key: `x-${ev.seq}`, text: ev.text });
      }
      continue;
    }

    if (ev.kind === "tool_start") {
      const idx = blocks.length;
      blocks.push({
        kind: "tool",
        key: `c-${ev.seq}-${ev.toolCallId}`,
        toolCallId: ev.toolCallId,
        toolName: ev.toolName,
        summary: ev.summary,
        output: null,
        isError: false,
        done: false,
      });
      toolIndexById.set(ev.toolCallId, idx);
      continue;
    }

    if (ev.kind === "tool_end") {
      const existingIdx = toolIndexById.get(ev.toolCallId);
      const output = ev.output && ev.output.length > 0 ? ev.output : null;
      if (existingIdx !== undefined) {
        const block = blocks[existingIdx];
        if (block && block.kind === "tool") {
          block.output = output;
          block.isError = Boolean(ev.isError);
          block.done = true;
          continue;
        }
      }
      blocks.push({
        kind: "tool",
        key: `c-${ev.seq}-${ev.toolCallId}`,
        toolCallId: ev.toolCallId,
        toolName: ev.toolName,
        summary: "",
        output,
        isError: Boolean(ev.isError),
        done: true,
      });
      continue;
    }

    if (ev.kind === "status") {
      blocks.push({
        kind: "status",
        key: `s-${ev.seq}`,
        state: ev.state,
        detail: ev.detail ?? null,
      });
    }
  }

  if (runStatus && runStatus !== "running") {
    for (const block of blocks) {
      if (block.kind === "tool" && !block.done) {
        block.done = true;
        block.interrupted = true;
      }
    }
  }

  return blocks;
}

export interface SwarmMatchedApprovals {
  relevant: PendingApproval[];
  byActor: Record<string, PendingApproval[]>;
  byTaskId: Record<string, PendingApproval[]>;
  unattributed: PendingApproval[];
}

/**
 * Attributes pending session approvals to a specific `SwarmRunView` using X16 `origin`.
 * Matches `parentToolCallId === run.toolCallId` strictly; approvals with no origin are only
 * shown while `run.status === "running"` so finished swarms never display unrelated requests.
 */
export function matchSwarmApprovals(
  approvals: PendingApproval[],
  run: SwarmRunView,
): SwarmMatchedApprovals {
  const relevant: PendingApproval[] = [];
  const byActor: Record<string, PendingApproval[]> = {};
  const byTaskId: Record<string, PendingApproval[]> = {};
  const unattributed: PendingApproval[] = [];

  for (const ap of approvals) {
    const parentId = ap.origin?.parentToolCallId || null;
    if (parentId) {
      if (parentId !== run.toolCallId) continue;
    } else if (run.status !== "running") {
      continue;
    }
    relevant.push(ap);
    const actor = ap.origin?.actor || null;
    const taskId = ap.origin?.taskId || null;
    if (actor) {
      (byActor[actor] ??= []).push(ap);
    }
    if (taskId) {
      (byTaskId[taskId] ??= []).push(ap);
    }
    if (!actor && !taskId) {
      unattributed.push(ap);
    }
  }

  return { relevant, byActor, byTaskId, unattributed };
}

/** Formats a positive USD cost concisely for live metering badges. */
export function formatCostUsd(cost: number | null | undefined): string | null {
  if (typeof cost !== "number" || !Number.isFinite(cost) || cost <= 0) return null;
  if (cost < 0.01) return `$${cost.toFixed(4)}`;
  return `$${cost.toFixed(2)}`;
}


// TypeScript mirrors of canonical crates/zycode-protocol JSON wire contracts.

import type { AvatarConfig } from "./avatarModel";

export type SessionStatus = "idle" | "busy" | "aborting";

export interface ContextUsage {
  used: number;
  size: number;
}

export interface TokenUsage {
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cache_read_tokens?: number | null;
  cache_write_tokens?: number | null;
  thought_tokens?: number | null;
}

export interface FileDiff {
  path: string;
  old_text?: string | null;
  new_text: string;
}

export type ApprovalKind = "tool_call" | "project_trust";

export interface ApprovalOption {
  option_id: string;
  name: string;
  kind: string;
}

/** One task of a swarm progress card. */
export interface ProgressTask {
  id: string;
  title: string;
  status: string;
  worker?: string | null;
}

/** The progress card of a sub-agent tool (`task`, `swarm`): ACP extension X14. */
export type ToolProgress =
  | {
      kind: "swarm";
      goal?: string;
      counts?: Record<string, number>;
      tasks?: ProgressTask[];
      more?: number;
    }
  | { kind: "task"; description?: string; toolCalls?: number; last?: string };

/** A result block of a tool call: ACP extension X15. A block of another kind has only `kind`. */
export type ResultBlock =
  | { kind: "facts"; title?: string; items?: { label: string; value: string }[] }
  | {
      kind: "table";
      title?: string;
      columns?: { name: string; align?: string | null }[];
      rows?: string[][];
      more?: number;
    }
  | {
      kind: "files";
      title?: string;
      items?: { path: string; line?: number | null; count?: number | null }[];
      more?: number;
    }
  | { kind: "checklist"; title?: string; items?: { text: string; status?: string }[] };

/** Runtime-assigned X16 origin attribution carried on sub-agent permission requests. */
export interface ApprovalOrigin {
  kind: string;
  actor?: string | null;
  taskId?: string | null;
  parentToolCallId?: string | null;
}

/** One live event streamed by a running sub-agent (`w1`, `w2`, ..., `verifier`): ACP extension X16. */
export type SubagentEvent =
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "thought_delta";
      text: string;
    }
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "text_delta";
      text: string;
    }
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "tool_start";
      toolCallId: string;
      toolName: string;
      summary: string;
    }
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "tool_end";
      toolCallId: string;
      toolName: string;
      isError?: boolean;
      output?: string;
    }
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "usage";
      input?: number;
      output?: number;
      totalTokens?: number;
      costTotal?: number | null;
    }
  | {
      seq: number;
      endSeq?: number;
      actor: string;
      taskId?: string | null;
      kind: "status";
      state: string;
      detail?: string | null;
    };

/** Cumulative token and cost totals per `(actor, taskId)` retained outside the event ring. */
export interface SubagentUsageEntry {
  actor: string;
  taskId?: string | null;
  input: number;
  output: number;
  totalTokens: number;
  costTotal?: number | null;
}

/** The page of a tool of an MCP server (MCP Apps, ACP extension X17). */
export interface McpAppRef {
  server: string;
  tool: string;
  resourceUri: string;
}

export interface ToolCallRecord {
  tool_call_id: string;
  title: string;
  tool_name?: string | null;
  raw_input?: unknown;
  status: string;
  exit_code?: number | null;
  output?: string;
  diffs?: FileDiff[];
  progress_lines?: string[];
  /** The last progress card of a sub-agent tool (ACP extension X14). */
  progress?: ToolProgress | null;
  /** The last result blocks of the call (ACP extension X15). */
  blocks?: ResultBlock[] | null;
  /** The page of the call, when its MCP server has one (ACP extension X17). */
  mcp_app?: McpAppRef | null;
  /** Bounded live sub-agent event stream retained in memory by daemon (ACP extension X16). */
  subagent_events?: SubagentEvent[];
  /** Cumulative per-`(actor, taskId)` usage retained outside the bounded event ring. */
  subagent_usage?: SubagentUsageEntry[];
  /** Number of older sub-agent events evicted from the bounded ring buffer. */
  subagent_events_dropped?: number;
  started_at_ms: number;
  finished_at_ms?: number | null;
}

export interface PromptAttachment {
  kind: string;
  mime_type: string;
  data: string;
  name?: string | null;
}

export interface ModelChoice {
  id: string;
  name: string;
}

export interface SlashCommand {
  name: string;
  description?: string;
}

export interface MessageAttachment {
  kind: string;
  mime_type: string;
  name?: string | null;
  size_bytes?: number | null;
}

export interface CommittedMessage {
  id: string;
  role: string;
  text: string;
  thinking?: string;
  timestamp_ms: number;
  steered?: boolean;
  steer_id?: string | null;
  attachments?: MessageAttachment[];
  tool_calls?: ToolCallRecord[];
}

export interface InFlightAssistant {
  text: string;
  thinking: string;
  partial_tool_calls: string[];
}

export interface RunningTool {
  tool_call_id: string;
  name: string;
  status: string;
  output_tail: string;
}

export interface PendingApproval {
  request_id: string;
  session_id: string;
  tool_name: string;
  summary: string;
  payload: unknown;
  requested_at_ms: number;
  seq: number;
  kind?: ApprovalKind;
  options?: ApprovalOption[];
  /** Runtime-assigned X16 attribution (`actor`, `taskId`, `parentToolCallId`). */
  origin?: ApprovalOrigin | null;
}

/** A form question of the agent (`ask_user_question`) that waits for the user's answer. */
export interface PendingQuestion {
  request_id: string;
  session_id: string;
  /** The agent's ACP `session/elicitation` parameters (see `formQuestions.ts`). */
  params: unknown;
  requested_at_ms: number;
}

export interface QuestionRespondResponse {
  claimed: boolean;
  request_id: string;
}

export interface PendingSteer {
  steer_id: string;
  preview: string;
  seq: number;
}

export interface SessionMeta {
  session_id: string;
  cwd: string;
  status: SessionStatus;
  engine: string;
  model?: string;
  thinking_level: string;
  permission_mode: string;
  worktree_path?: string;
  workspace_root?: string;
  context_usage?: ContextUsage | null;
  last_usage?: TokenUsage | null;
  last_error?: string | null;
  last_stop_reason?: string | null;
  models?: ModelChoice[];
  thinking_levels?: string[];
  commands?: SlashCommand[];
}

export interface SessionStateSnapshot {
  snapshot_seq: number;
  daemon_epoch: string;
  committed_messages: CommittedMessage[];
  has_more_history?: boolean;
  total_messages?: number;
  history_start_index?: number;
  in_flight_assistant: InFlightAssistant | null;
  running_tools: RunningTool[];
  active_tool_calls?: ToolCallRecord[];
  pending_approvals: PendingApproval[];
  pending_steers: PendingSteer[];
  session_meta: SessionMeta;
}

export type SessionEventKind =
  | { type: "session_status_changed"; status: SessionStatus }
  | { type: "session_meta_updated"; meta: SessionMeta }
  | { type: "text_delta"; delta: string }
  | { type: "thinking_delta"; delta: string }
  | {
      type: "tool_start";
      tool_call_id: string;
      name: string;
      tool_name?: string | null;
      raw_input?: unknown;
    }
  | { type: "tool_update"; tool_call_id: string; chunk: string }
  | { type: "tool_progress"; tool_call_id: string; progress?: ToolProgress | null }
  | { type: "tool_blocks"; tool_call_id: string; blocks: ResultBlock[] }
  | { type: "tool_mcp_app"; tool_call_id: string; app: McpAppRef }
  | { type: "subagent_events"; tool_call_id: string; events: SubagentEvent[] }
  | {
      type: "tool_end";
      tool_call_id: string;
      status: string;
      diffs?: FileDiff[];
      exit_code?: number | null;
      output?: string | null;
    }
  | { type: "message_committed"; message: CommittedMessage }
  | { type: "approval_requested"; approval: PendingApproval }
  | { type: "approval_resolved"; request_id: string; decision: string }
  | { type: "question_requested"; question: PendingQuestion }
  | { type: "question_resolved"; request_id: string; action: string }
  | { type: "steer_queued"; steer_id: string; preview: string }
  | { type: "steer_announced"; steer_id: string }
  | { type: "steer_cleared"; steer_id: string; reason: string }
  | { type: "btw_delta"; btw_id: string; delta: string }
  | { type: "btw_done"; btw_id: string; stop_reason: string; error?: string }
  | { type: "context_usage_updated"; usage: ContextUsage }
  | { type: "turn_usage"; usage: TokenUsage }
  | { type: "turn_finished"; stop_reason: string }
  | { type: "error"; message: string };

export interface EventEnvelope {
  session_id: string;
  daemon_epoch: string;
  seq: number;
  timestamp_ms: number;
  event: SessionEventKind;
}

export interface AttachResponse {
  gap: boolean;
  current_epoch: string;
  snapshot_seq?: number;
  events?: EventEnvelope[];
  snapshot?: SessionStateSnapshot;
}

export interface AttachPayload {
  attach: AttachResponse;
  snapshot: SessionStateSnapshot;
}

export interface NativeEventMessage {
  kind: "event";
  session_id: string;
  envelope: EventEnvelope;
  snapshot: SessionStateSnapshot;
  committed_transcripts_omitted?: boolean;
}

/** Events of the session are missing, and the bridge sends no more of them: attach again. */
export interface NativeGapMessage {
  kind: "gap";
  session_id: string;
}

/** `zycode/daemon/sessions_changed`: a session opened in or left the daemon (any client's). */
export interface SessionsChangedMessage {
  kind: "sessions_changed";
  session_id: string;
  change: "added" | "removed" | "unknown";
}

export interface HistoryPageResponse {
  messages: CommittedMessage[];
  start_index: number;
  has_more: boolean;
  total_messages: number;
}

export interface HandshakeResponse {
  daemon_epoch: string;
  daemon_version: string;
  protocol_version: string;
  compatible: boolean;
  /** The engine of the sessions that this app opens, not the default of the daemon. */
  engine_default: string;
  /** The app wants `rust`, and the daemon found no `pi-rust`: its sessions run on `python`. */
  rust_missing?: boolean;
}

export interface DaemonStatusResponse {
  daemon_epoch: string;
  pid: number;
  active_turns: number;
  pending_approvals: number;
  attached_clients: number;
  session_count: number;
}

/** `zycode/remote/pair_start`: a link that lets one device pair, once. It is a secret. */
export interface PairStartResponse {
  link: string;
  expires_at_ms: number;
  /** The link as a QR code: a text for each row, `1` for a dark square. An older daemon has none. */
  qr?: string[];
}

export interface RemoteDevice {
  id: string;
  name: string;
  created_at_ms: number;
  last_seen_at_ms?: number;
  connected: boolean;
}

/**
 * `zycode/remote/devices`. The daemon has a port, a relay, both, or none: then remote access is
 * off. Each way has its address when it works, and the reason when it does not.
 */
export interface RemoteDevicesResponse {
  devices: RemoteDevice[];
  listen?: string;
  problem?: string;
  relay?: string;
  relay_problem?: string;
}

export interface DrainAndRestartResponse {
  drained: boolean;
  active_turns: number;
  pending_approvals: number;
  daemon_epoch: string;
}

export interface CreateSessionResponse {
  session_id: string;
  daemon_epoch: string;
  engine: string;
}

export interface PersistedSessionSummary {
  session_id: string;
  cwd: string;
  title: string;
  created_at: string;
  updated_at_ms: number;
}

export interface LoadSessionResponse {
  session_id: string;
  daemon_epoch: string;
  engine: string;
  cwd: string;
  already_open: boolean;
}

export interface SteerResponse {
  queued: boolean;
  steer_id: string;
  reason?: string;
}

export interface BtwResponse {
  btw_id: string;
  text: string;
  stop_reason: string;
  error?: string;
}

export interface ApprovalRespondResponse {
  claimed: boolean;
  request_id: string;
  decision: string;
}

export interface WorkspaceRecord {
  path: string;
  trusted: boolean;
  registered_at_ms: number;
}

export interface WorktreeInfo {
  path: string;
  branch?: string;
  head?: string;
  is_main: boolean;
}

export interface GitStatusSummary {
  branch: string;
  staged: string[];
  modified: string[];
  untracked: string[];
}

export interface WorkspaceCreatePrResponse {
  url?: string | null;
  output: string;
}

export interface HomeSummary {
  read_path: string;
  write_path: string;
  source: string;
  dual_home_notice: boolean;
  legacy_path: string | null;
  legacy_exists: boolean;
  legacy_config_exists: boolean;
  needs_migration: boolean;
  daemon_endpoint: string;
  daemon_discovery_path: string;
  trust_store_path: string;
  config_path: string;
  config_exists: boolean;
  has_model: boolean;
  daemon_binary: string | null;
  agent_binary: string | null;
}

export type ComputerUsePermissionMode = "standard" | "bounded";
export type ComputerUseExposure = "curated" | "deferred" | "all";

export interface ComputerUseConfig {
  enabled: boolean;
  command: string;
  socket: string;
  direct: boolean;
  permission_mode: ComputerUsePermissionMode;
  capability_manifest: string;
  approve_capability_manifest: boolean;
  text_only: boolean | null;
  overlay: boolean | null;
  native_wayland: boolean;
  telemetry: boolean;
  exposure: ComputerUseExposure;
  startup_timeout_seconds: number;
  call_timeout_seconds: number;
  max_screenshots_in_context: number;
  save_screenshots: boolean;
}

export interface ComputerUseConfigResult {
  home: string;
  config_path: string;
}

export interface ModelEntryConfig {
  id: string;
  name?: string | null;
  provider?: string | null;
  base_url?: string | null;
  api_key_env?: string | null;
  context_window?: number | null;
  thinking_format?: string | null;
  replay_reasoning?: boolean | null;
  supports_images?: boolean | null;
  stream_chunk_timeout_seconds?: number | null;
}

export interface SkillsConfigSummary {
  include_builtin: boolean;
  paths: string[];
  disabled: string[];
}

export interface SkillInfo {
  name: string;
  description: string;
  path: string;
  source: string;
  enabled: boolean;
}

export interface SkillsListResponse {
  skills: SkillInfo[];
  config: SkillsConfigSummary;
}

export interface McpServerConfig {
  name: string;
  transport: string;
  enabled: boolean;
  command?: string | null;
  args: string[];
  env: Record<string, string>;
  url?: string | null;
  headers: Record<string, string>;
}

export interface AgentConfigDocument {
  home: string;
  config_path: string;
  config_exists: boolean;
  permission: string;
  thinking_level: string;
  auto_compact?: boolean | null;
  daemon_idle_timeout_secs?: number | null;
  primary_model?: ModelEntryConfig | null;
  models: ModelEntryConfig[];
  skills: SkillsConfigSummary;
  computer_use: ComputerUseConfig;
  avatar?: AvatarConfig;
}

export interface AgentConfigUpdateRequest {
  permission?: string | null;
  thinking_level?: string | null;
  auto_compact?: boolean | null | undefined;
  daemon_idle_timeout_secs?: number | null | undefined;
  primary_model?: ModelEntryConfig | null;
  models?: ModelEntryConfig[] | null;
  skills?: SkillsConfigSummary | null;
  avatar?: AvatarConfig | null;
}

export interface SecretStatusEntry {
  env_name: string;
  configured: boolean;
  backend: string;
}

export interface ConfigGetResponse {
  home: string;
  daemon_epoch: string;
  engine_default: string;
  document: AgentConfigDocument;
  overview: {
    config_path: string;
    config_exists: boolean;
    has_model: boolean;
    provider: string | null;
    model_id: string | null;
    base_url: string | null;
    api_key_env: string | null;
    permission: string | null;
    thinking_level: string | null;
    has_api_key: boolean;
    computer_use: ComputerUseConfig;
  };
  secret_statuses: SecretStatusEntry[];
}

export interface ConfigSummary {
  config_path: string;
  config_exists: boolean;
  has_model: boolean;
  provider: string | null;
  model_id: string | null;
  base_url: string | null;
  api_key_env: string | null;
  permission: string | null;
  thinking_level: string | null;
  has_api_key: boolean;
  trust_store_path: string;
  trusted_project_count: number;
  skills_dir: string;
  skills_count: number;
  computer_use: ComputerUseConfig;
  cua_driver_binary: string | null;
  settings: [string, string][];
}

export interface HomeMigrationReport {
  source: string;
  target: string;
  copied: string[];
  overwritten: string[];
  skipped_existing: string[];
}

export interface InitialConfigRequest {
  provider: string;
  model_id: string;
  base_url?: string | null;
  api_key_env: string;
  api_key?: string | null;
  permission?: string | null;
  thinking_level?: string | null;
}

export interface InitialConfigResult {
  home: string;
  config_path: string;
  local_env_path: string;
  wrote_api_key: boolean;
}

export interface BtwTurn {
  id: string;
  question: string;
  answer: string;
  status: "streaming" | "done" | "error";
  error?: string;
}

export interface ResolvedApprovalLog {
  request_id: string;
  session_id: string;
  tool_name: string;
  decision: string;
  claimed: boolean;
  resolved_at_ms: number;
}

export type AdeTab = "chat" | "swarm" | "diff" | "approvals" | "settings" | "spike";

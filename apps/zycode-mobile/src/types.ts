// What the Rust side sends as JSON: `zycode_client::phone`.

/** A session of a computer: one that runs, or a saved one. */
export interface Listed {
  id: string;
  title: string;
  cwd: string;
  /** The agent works in it. */
  busy: boolean;
}

export type Link =
  | { state: "connecting" }
  | { state: "online" }
  /** `retry`: the app connects again by itself. */
  | { state: "offline"; why: string; retry: boolean };

export interface Row {
  id: string;
  kind: "user" | "assistant" | "thinking" | "tool" | "waiting";
  text: string;
  tool?: { status: string; output: string };
}

export interface Approval {
  request_id: string;
  tool: string;
  summary: string;
  detail: string;
  /** Empty: the phone cannot answer this question. */
  options: { id: string; name: string; kind: string }[];
}

export type AvatarMood =
  | "idle"
  | "thinking"
  | "working"
  | "waiting_approval"
  | "done"
  | "error";

export type CompanionActivity =
  | "idle"
  | "offline"
  | "connecting"
  | "thinking"
  | "responding"
  | "tool"
  | "swarm"
  | "approval"
  | "question"
  | "done"
  | "error";

export interface CompanionState {
  mood: AvatarMood;
  activity: CompanionActivity;
  tool_name?: string;
  swarm_done?: number;
  swarm_total?: number;
  waiting_count?: number;
}

export interface Status {
  link: Link;
  cwd: string;
  busy: boolean;
  model: string | null;
  permission_mode: string;
  error: string | null;
  approvals: Approval[];
  companion: CompanionState;
}

/** The new rows are the first `head` old ones, then `rows`, then the last `tail` old ones. */
export interface Change {
  head: number;
  tail: number;
  rows: Row[];
  status?: Status;
}

/**
 * The first-run guide (docs/specs/2026-11-04-vscode-extension-design.md, section 7). It adds no wire
 * item and no agent change: it reads what the agent already says, and it uses `--setup`.
 *
 * What the agent says, measured on the 0.9.0 binary with an empty home (packages/pi-agent-cli/AGENTS.md,
 * "First run"):
 * - no `agent.toml`: `session/new` answers `auth_required` (-32000), "No model is set. ...";
 * - a `[model]` whose key variable has no value: `auth_required`, "The variable NAME has no value. ...";
 * - a key that the provider rejects, a wrong model id, a wrong `base_url`: the session opens, and the
 *   turn answers an agent message `Error: <text of the provider>` (`events.py`, `project_event`).
 */

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import type { NoticeAction, SetupInfo } from "./protocol.js";
import { agentVersionAtLeast } from "./version.js";

/** What `session/new` said when the agent has no model or key. */
export function classifyAuthRequired(message: string): SetupInfo {
  if (/no model is set/i.test(message)) return { reason: "no-model" };
  const variable = /variable\s+(\S+)\s+has no value/i.exec(message)?.[1];
  if (variable !== undefined) return { reason: "no-key", variable };
  return { reason: "unknown" };
}

export function setupText(info: SetupInfo | undefined): string {
  switch (info?.reason) {
    case "no-model":
      return "zycode has no model yet. Run the setup: it asks for a provider, a model and an API key.";
    case "no-key":
      return `The model is set, but its key is missing: the variable ${info.variable ?? "of the key"} has no value. Run the setup to save the key.`;
    default:
      return "zycode needs a model and an API key. Run the setup in a terminal.";
  }
}

export type TurnFailure = "setup" | "key" | "model" | "connection" | "stalled";

/**
 * The turn of an agent that has no model or key. `pi-rust` opens the session and answers so; the
 * Python agent refuses the session instead (`classifyAuthRequired`).
 */
const NOT_SET_UP = /^Error: (?:No model is set\.|The variable \S+ has no value\.)/;

const KEY = /error code:\s*(401|403)\b|incorrect api key|invalid[ _]api[ _]key|missing credentials|authentication|unauthori[sz]ed|permission denied for this key/i;
const MODEL = /error code:\s*404\b|model\b[^\n]{0,80}(not found|does not exist|not exist)|no such model|unknown model|unsupported model/i;
const CONNECTION = /connection error|timed? ?out|econn(refused|reset)|enotfound|getaddrinfo|name or service not known|certificate verify|ssl:/i;
/**
 * A stream that sent nothing for the whole limit (langchain-openai: `No streaming chunk received for 120.0s
 * (model=..., chunks_received=11). ...`). It is not a failure of the connection: the request was sent, and
 * the server did not send the next chunk in time (a model that thinks hard can do that). The text ends with a
 * hint that has the word `stream_chunk_timeout`, which `CONNECTION` reads as a time-out. So
 * `classifyTurnFailure` tests this pattern first: the text also holds the model id, which is the user's own
 * text and must not decide the kind.
 */
const STALLED = /no streaming chunk received for/i;
/** The seconds of the limit in that text (`received for 120.0s`). */
const STALLED_SECONDS = /received for\s+(\d+(?:\.\d+)?)\s*s\b/i;

/**
 * The first agent release that reads `stream_chunk_timeout_seconds` in `[model]` of agent.toml (and that gives
 * the thinking levels high, xhigh and max a longer wait of their own). The notice for a stalled stream names
 * the key only to an agent of this version or later; an older agent gets the variable
 * `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` in local.env, which every release reads. It is a statement about a
 * release that is not made yet: it must be the first release that has the key, or a later one. A number that
 * is too high only hides the key from the notice. A number that is too low names a key that an older agent
 * ignores. Check it at each change of the agent version (vscode/PACKAGING.md, "Change the agent version").
 */
export const STREAM_TIMEOUT_KEY_SINCE = "1.5.0";

/**
 * The kind of failure that an agent message names, or `undefined`. The agent writes a failed model
 * call as one message `Error: <text>`. Only the text from the last `Error: ` on is read, so the
 * words of a normal answer do not count.
 */
export function classifyTurnFailure(agentText: string): TurnFailure | undefined {
  const at = agentText.lastIndexOf("Error: ");
  if (at < 0) return undefined;
  const text = agentText.slice(at, at + 1500);
  if (NOT_SET_UP.test(text)) return "setup";
  if (STALLED.test(text)) return "stalled";
  if (KEY.test(text)) return "key";
  if (MODEL.test(text)) return "model";
  if (CONNECTION.test(text)) return "connection";
  return undefined;
}

/**
 * Whether a turn ended with a failed model call: some agent message of it starts with `Error: `. The
 * agent writes the message of a failed call as one message of its own, so a line that starts so is a
 * failure; the same words in the middle of a line of a normal answer are not.
 */
export function turnFailed(agentText: string): boolean {
  return /^Error: /m.test(agentText);
}

/** What the notice may say about the failed turn. */
export interface FailureContext {
  /** The text of the failed message. The notice names the numbers that it holds. */
  text?: string;
  /** `agentInfo.version` of `initialize`. The notice names only what this agent can do. */
  agentVersion?: string;
}

export function failureNotice(kind: TurnFailure, context: FailureContext = {}): { text: string; actions: NoticeAction[] } {
  switch (kind) {
    case "setup":
      return {
        text: "zycode has no model or no key yet. Run the setup: it asks for a provider, a model and an API key.",
        actions: [
          { id: "runSetup", label: "Run setup" },
          { id: "openGuide", label: "Open the guide" },
        ],
      };
    case "stalled": {
      // The text does not say whether the server sent a part of the answer (`chunks_received` can be 0), so the
      // notice does not either.
      const seconds = STALLED_SECONDS.exec(context.text ?? "")?.[1];
      const whole = seconds === undefined ? undefined : Math.round(Number(seconds));
      const waited = whole === undefined ? "for a long time" : `for ${whole} ${whole === 1 ? "second" : "seconds"}`;
      const raise = agentVersionAtLeast(context.agentVersion, STREAM_TIMEOUT_KEY_SINCE)
        ? "raise stream_chunk_timeout_seconds in agent.toml (0 turns the limit off)"
        : "raise the limit with the variable LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S in local.env (0 turns the limit off)";
      return {
        text:
          `The model server sent nothing ${waited}, so zycode stopped waiting. ` +
          `A model that thinks hard can need more time: lower the thinking level, or ${raise}, then restart the agent.`,
        actions: [
          { id: "openAgentConfig", label: "Open agent.toml" },
          { id: "openLog", label: "Show log" },
        ],
      };
    }
    case "key":
      return {
        text:
          "The model provider did not accept the API key. Run the setup again and replace the key. " +
          "Type the key only in the setup terminal, never in this chat.",
        actions: [
          { id: "runSetup", label: "Change the key" },
          { id: "openGuide", label: "Open the guide" },
        ],
      };
    case "model":
      return {
        text: "The provider does not know this model. Check the model id and the base URL in agent.toml, then restart the agent.",
        actions: [
          { id: "openAgentConfig", label: "Open agent.toml" },
          { id: "openGuide", label: "Open the guide" },
        ],
      };
    case "connection":
      return {
        text: "zycode could not reach the model server. Check the base URL in agent.toml and your network, then try again.",
        actions: [
          { id: "openAgentConfig", label: "Open agent.toml" },
          { id: "openLog", label: "Show log" },
        ],
      };
  }
}

export const ZYCODE_HOME_ENV = "ZYCODE_HOME";
export const PI_HOME_ENV = "PI_HOME";
export const ZYCODE_DIR_NAME = ".zycode";
export const LEGACY_DIR_NAME = ".pi-python";
export const MIGRATION_MARKER = ".migrated-from-pi-python";

export type HomeSource =
  | "override"
  | "ZYCODE_HOME"
  | "PI_HOME"
  | "default_zycode"
  | "legacy_pi_python";

export interface HomeResolution {
  readPath: string;
  writePath: string;
  source: HomeSource;
  dualHomeNotice: boolean;
  legacyPath?: string;
}

/**
 * Single source of truth for the zycode / pi-python home directory (RM-7 §2.4.1;
 * matches Python `pi_agent_core.home.resolve_home` and Rust `pi_home::resolve_home`).
 */
export function resolveAgentHome(
  env: NodeJS.ProcessEnv = process.env,
  homeDir: string = os.homedir(),
  exists: (p: string) => boolean = fs.existsSync,
  override?: string,
): HomeResolution {
  if (override !== undefined) {
    const resolved = expandHome(override.trim(), homeDir);
    return { readPath: resolved, writePath: resolved, source: "override", dualHomeNotice: false };
  }

  for (const envName of [ZYCODE_HOME_ENV, PI_HOME_ENV] as const) {
    const raw = env[envName];
    if (raw !== undefined) {
      const trimmed = raw.trim();
      if (trimmed !== "") {
        const resolved = expandHome(trimmed, homeDir);
        return { readPath: resolved, writePath: resolved, source: envName, dualHomeNotice: false };
      }
    }
  }

  const zycodeDir = path.join(homeDir, ZYCODE_DIR_NAME);
  const legacyDir = path.join(homeDir, LEGACY_DIR_NAME);
  const zycodeExists = exists(zycodeDir);
  const legacyExists = exists(legacyDir);

  if (zycodeExists) {
    const migrated = exists(path.join(zycodeDir, MIGRATION_MARKER));
    return {
      readPath: zycodeDir,
      writePath: zycodeDir,
      source: "default_zycode",
      dualHomeNotice: legacyExists && !migrated,
      legacyPath: legacyExists ? legacyDir : undefined,
    };
  }

  if (legacyExists) {
    return {
      readPath: legacyDir,
      writePath: legacyDir,
      source: "legacy_pi_python",
      dualHomeNotice: false,
      legacyPath: legacyDir,
    };
  }

  return {
    readPath: zycodeDir,
    writePath: zycodeDir,
    source: "default_zycode",
    dualHomeNotice: false,
  };
}

/** `agent.toml` of the agent: resolved via `resolveAgentHome` (RM-7). */
export function agentConfigPath(
  env: NodeJS.ProcessEnv = process.env,
  homeDir: string = os.homedir(),
  exists: (p: string) => boolean = fs.existsSync,
): string {
  return path.join(resolveAgentHome(env, homeDir, exists).readPath, "agent.toml");
}

function expandHome(value: string, homeDir: string): string {
  if (value === "~") return homeDir;
  if (value.startsWith("~/") || value.startsWith("~\\")) {
    const parts = value
      .slice(2)
      .split(/[/\\]+/)
      .filter((part) => part.length > 0);
    return parts.length > 0 ? path.join(homeDir, ...parts) : homeDir;
  }
  return value;
}

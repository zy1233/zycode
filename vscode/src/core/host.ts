/**
 * What the core needs from VS Code. `src/ui` implements it with the `vscode` module, and the
 * tests implement it with plain objects (docs/specs/2026-11-04-vscode-extension-design.md, section 2).
 */

import type { EngineName } from "./locate.js";
import type { AppPage } from "./mcp-app.js";
import type { RankedMention } from "./mentions.js";
import type { ChatFontName, PermissionModeName } from "./protocol.js";

export interface Logger {
  info(message: string): void;
  warn(message: string): void;
  error(message: string): void;
}

export type McpServerConfig =
  | {
      name: string;
      command: string;
      args: string[];
      env: { name: string; value: string }[];
    }
  | {
      type: "http" | "sse";
      name: string;
      url: string;
      headers: { name: string; value: string }[];
    };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseNameValuePairs(raw: unknown): { name: string; value: string }[] | undefined {
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) return undefined;
  const out: { name: string; value: string }[] = [];
  for (const item of raw) {
    if (!isRecord(item) || typeof item.name !== "string" || item.name.trim() === "" || typeof item.value !== "string") {
      return undefined;
    }
    out.push({ name: item.name.trim(), value: item.value });
  }
  return out;
}

/** Validates user-configured MCP server entries from `zycode.mcpServers`, skipping malformed items. */
export function parseMcpServers(raw: unknown): McpServerConfig[] {
  if (!Array.isArray(raw)) return [];
  const out: McpServerConfig[] = [];
  for (const entry of raw) {
    if (!isRecord(entry) || typeof entry.name !== "string" || entry.name.trim() === "") continue;
    const name = entry.name.trim();
    if (entry.type === "http" || entry.type === "sse") {
      if (typeof entry.url !== "string" || entry.url.trim() === "") continue;
      const headers = parseNameValuePairs(entry.headers);
      if (!headers) continue;
      out.push({ type: entry.type, name, url: entry.url.trim(), headers });
    } else if (entry.type === undefined || entry.type === "stdio") {
      if (typeof entry.command !== "string" || entry.command.trim() === "") continue;
      if (entry.args !== undefined && (!Array.isArray(entry.args) || !entry.args.every((a): a is string => typeof a === "string"))) {
        continue;
      }
      const env = parseNameValuePairs(entry.env);
      if (!env) continue;
      out.push({
        name,
        command: entry.command.trim(),
        args: entry.args ? [...entry.args] : [],
        env,
      });
    }
  }
  return out;
}

export type ComputerUsePermissionMode = "standard" | "bounded";
export type ComputerUseExposure = "curated" | "deferred" | "all";

export interface ComputerUseOverrides {
  enabled?: boolean;
  command?: string;
  socket?: string;
  direct?: boolean;
  permission_mode?: ComputerUsePermissionMode;
  capability_manifest?: string;
  approve_capability_manifest?: boolean;
  text_only?: boolean | null;
  overlay?: boolean | null;
  native_wayland?: boolean;
  telemetry?: boolean;
  exposure?: ComputerUseExposure;
  startup_timeout_seconds?: number;
  call_timeout_seconds?: number;
  max_screenshots_in_context?: number;
  save_screenshots?: boolean;
}

function parseTriStateSetting(raw: unknown): boolean | null | undefined {
  if (raw === "on") return true;
  if (raw === "off") return false;
  if (raw === "auto") return null;
  return undefined;
}

/**
 * Validates explicitly configured `zycode.computerUse.*` user settings into a partial override
 * payload matching `PI_COMPUTER_USE_CONFIG_JSON` (`"inherit"` entries are omitted so `agent.toml` applies).
 */
export function parseComputerUseOverrides(raw: Record<string, unknown>): ComputerUseOverrides | undefined {
  const out: ComputerUseOverrides = {};

  if (raw.enabled === "on") out.enabled = true;
  else if (raw.enabled === "off") out.enabled = false;

  if (typeof raw.command === "string") out.command = raw.command.trim();
  if (typeof raw.socket === "string") out.socket = raw.socket.trim();
  if (typeof raw.direct === "boolean") out.direct = raw.direct;

  if (raw.permissionMode === "standard" || raw.permissionMode === "bounded") {
    out.permission_mode = raw.permissionMode;
  }
  if (typeof raw.capabilityManifest === "string") {
    out.capability_manifest = raw.capabilityManifest.trim();
  }
  if (typeof raw.approveCapabilityManifest === "boolean") {
    out.approve_capability_manifest = raw.approveCapabilityManifest;
  }

  const textOnly = parseTriStateSetting(raw.textOnly);
  if (textOnly !== undefined) out.text_only = textOnly;

  const overlay = parseTriStateSetting(raw.overlay);
  if (overlay !== undefined) out.overlay = overlay;

  if (typeof raw.nativeWayland === "boolean") out.native_wayland = raw.nativeWayland;
  if (typeof raw.telemetry === "boolean") out.telemetry = raw.telemetry;

  if (raw.exposure === "curated" || raw.exposure === "deferred" || raw.exposure === "all") {
    out.exposure = raw.exposure;
  }

  if (
    typeof raw.startupTimeoutSeconds === "number" &&
    Number.isFinite(raw.startupTimeoutSeconds) &&
    raw.startupTimeoutSeconds >= 1 &&
    raw.startupTimeoutSeconds <= 300
  ) {
    out.startup_timeout_seconds = raw.startupTimeoutSeconds;
  }

  if (
    typeof raw.callTimeoutSeconds === "number" &&
    Number.isFinite(raw.callTimeoutSeconds) &&
    raw.callTimeoutSeconds >= 1 &&
    raw.callTimeoutSeconds <= 600
  ) {
    out.call_timeout_seconds = raw.callTimeoutSeconds;
  }

  if (
    typeof raw.maxScreenshotsInContext === "number" &&
    Number.isInteger(raw.maxScreenshotsInContext) &&
    raw.maxScreenshotsInContext >= 0 &&
    raw.maxScreenshotsInContext <= 50
  ) {
    out.max_screenshots_in_context = raw.maxScreenshotsInContext;
  }

  if (typeof raw.saveScreenshots === "boolean") out.save_screenshots = raw.saveScreenshots;

  return Object.keys(out).length > 0 ? out : undefined;
}

export interface Settings {
  agentPath: string;
  agentArgs: string[];
  /** `zycode.engine`: which bundled agent runs when `agentPath` is empty. Absent means `python`. */
  engine?: EngineName;
  /**
   * The mode of a start. `always-approve` only from the user's own settings (the setting has the
   * scope `application`, so a folder cannot set it), and only where Always approve is offered.
   */
  permissionMode: PermissionModeName;
  showThinking: boolean;
  /** `zycode` (the bundled Inter and OpenMono) or `editor` (the fonts of VS Code). Absent means `zycode`. */
  chatFont?: ChatFontName;
  mcpServers?: McpServerConfig[];
  computerUse?: ComputerUseOverrides;
}

export interface SetupTerminalRequest {
  command: string;
  args: string[];
  env: Record<string, string>;
  /** Absent when no folder is open: the host picks the home folder of the user. */
  cwd?: string;
}

export interface ConfirmRequest {
  message: string;
  detail: string;
  /** The label of the button that confirms. The cancel button is always there. */
  action: string;
}

export interface Host {
  readonly log: Logger;
  /** The folder of the extension (where `bin/` is). */
  readonly extensionPath: string;
  readonly extensionVersion: string;
  /** `zycodeAgentVersion` of package.json. */
  readonly agentVersionPin: string;
  readonly platform: NodeJS.Platform;
  settings(): Settings;
  /** VS Code Workspace Trust. */
  isTrusted(): boolean;
  /** `agent.toml` of the agent (`PI_HOME`, else `~/.pi-python`). The thinking level is read from it and written to it. */
  agentConfigPath(): string;
  /** The folder a session works in, or `undefined` when no folder is open. */
  sessionFolder(): string | undefined;
  /** Paths of open documents under `folder` that have unsaved changes. */
  dirtyFiles(folder: string): string[];
  /**
   * The text of a file, `null` if it does not exist, `undefined` if it cannot be shown (too large,
   * not UTF-8, unreadable). The diff view reads files with it. `path` is absolute.
   */
  readFile(path: string): Promise<string | null | undefined>;
  /** Runs the setup program in a terminal and resolves when the terminal closes. */
  runSetupTerminal(request: SetupTerminalRequest): Promise<{ exitCode: number | undefined }>;
  /** A modal question. `true` only if the user pressed the confirm button. */
  confirm(request: ConfirmRequest): Promise<boolean>;
  /** Shows a notification that has no chat to go to (for example a version warning). */
  notify(level: "info" | "warning" | "error", text: string): void;
  /** Searches files, folders, and active editor context for `@` mentions in `folder`. */
  searchMentions?(folder: string, query: string, limit?: number): Promise<RankedMention[]>;
  /** Saves all dirty files in the workspace. */
  saveAll?(): Promise<boolean>;
  /** Opens a workspace-relative file in the editor, optionally positioning the cursor at `line` (1-based). */
  openFile?(folder: string, relPath: string, line?: number): Promise<void>;
  /** Makes the page of an MCP tool reachable from the chat view. An error text: this window cannot show it. */
  reachPage?(page: AppPage): Promise<string | undefined>;
  /** Opens a web address outside VS Code. `false`: it did not open. */
  openExternal?(url: string): Promise<boolean>;
  /** The language of the user interface (a BCP 47 tag). */
  readonly language?: string;
}

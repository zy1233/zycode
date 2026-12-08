/**
 * Path B (docs/specs/2026-12-05-ahp-host-design.md, sections 6 and 17): the extension finds or
 * starts `zycode-daemon` with its AHP endpoint, and gives VS Code the address and the token so
 * that the Agents window can use zycode. No `vscode` import: `src/ui/agents-window.ts` does the
 * VS Code part.
 *
 * Files in `<home>/daemon` (the daemon's own rules: owner-only):
 * - `daemon.json`: the running daemon (`pid`, `daemon_epoch`, `ahp_port`, `ahp_path`).
 * - `ahp.token`: the AHP token. It stays the same across daemon restarts.
 * - `ahp.json`: the user's opt-in (`{"enabled": true}`). With it, every daemon start serves AHP,
 *   also a start by the desktop app or zypi (decision D10). Only this extension writes it, and
 *   only when the user turns on `zycode.agentsWindow.enabled`.
 * - `ahp-folder.json`: where the Agents window's folder picker for zycode starts
 *   (`{"folder": "<absolute path>"}`): the local folder of the editor window that had the focus
 *   last, or the folder the user chose in the extension's folder dialog. The daemon sends it as
 *   `defaultDirectory` when the Agents window connects, and its folder picker may show it. It is
 *   not a trust decision.
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/** The name of the host in VS Code. */
export const AGENT_HOST_NAME = "zycode";
/** VS Code's user setting for remote agent hosts (the Stable fallback). */
export const REMOTE_AGENT_HOSTS_SETTING = "chat.remoteAgentHosts";
/** Settings Sync does not copy the settings in this list. */
export const SYNC_IGNORED_SETTINGS = "settingsSync.ignoredSettings";

export interface DaemonFiles {
  dir: string;
  discovery: string;
  ahpToken: string;
  ahpSettings: string;
  ahpFolder: string;
}

export function daemonFiles(home: string): DaemonFiles {
  const dir = path.join(home, "daemon");
  return {
    dir,
    discovery: path.join(dir, "daemon.json"),
    ahpToken: path.join(dir, "ahp.token"),
    ahpSettings: path.join(dir, "ahp.json"),
    ahpFolder: path.join(dir, "ahp-folder.json"),
  };
}

export interface AhpEndpoint {
  pid: number;
  epoch: string;
  port: number;
  path: string;
  token: string;
}

/** What `<home>/daemon` says about the daemon. */
export type DaemonProbe =
  | { kind: "none" }
  | { kind: "no-ahp"; pid: number; epoch: string }
  | { kind: "ready"; endpoint: AhpEndpoint };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readText(file: string): string | undefined {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return undefined;
  }
}

/** Whether a process with this id runs (signal 0 checks and sends nothing; also on Windows). */
export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    // EPERM: the process exists, but it belongs to another user.
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

const TOKEN_RE = /^[0-9a-fA-F]{64}$/;

/**
 * Read the daemon's files. A `daemon.json` of a process that does not run is "none" (the daemon
 * removes the file when it stops, but not after a crash).
 */
export function probeDaemon(home: string, alive: (pid: number) => boolean = processAlive): DaemonProbe {
  const files = daemonFiles(home);
  const raw = readText(files.discovery);
  if (raw === undefined) return { kind: "none" };
  let discovery: unknown;
  try {
    discovery = JSON.parse(raw);
  } catch {
    return { kind: "none" };
  }
  if (!isRecord(discovery) || typeof discovery.pid !== "number" || typeof discovery.daemon_epoch !== "string") {
    return { kind: "none" };
  }
  const { pid, daemon_epoch: epoch } = discovery;
  if (!alive(pid)) return { kind: "none" };
  const port = discovery.ahp_port;
  const ahpPath = discovery.ahp_path;
  if (typeof port !== "number" || !Number.isInteger(port) || port <= 0 || port > 65535 || typeof ahpPath !== "string") {
    return { kind: "no-ahp", pid, epoch };
  }
  const token = readText(files.ahpToken)?.trim();
  if (!token || !TOKEN_RE.test(token)) return { kind: "no-ahp", pid, epoch };
  return { kind: "ready", endpoint: { pid, epoch, port, path: ahpPath, token } };
}

/** The address that VS Code keeps for the host, in its own normal form (no `ws://`). */
export function hostAddress(endpoint: Pick<AhpEndpoint, "port" | "path">): string {
  const suffix = endpoint.path.startsWith("/") ? endpoint.path : `/${endpoint.path}`;
  return `127.0.0.1:${endpoint.port}${suffix}`;
}

/** The URL of the endpoint, with the token as VS Code sends it (`tkn`). Never log it. */
export function endpointUrl(endpoint: AhpEndpoint): string {
  return `ws://${hostAddress(endpoint)}?tkn=${encodeURIComponent(endpoint.token)}`;
}

/** Whether `ahp.json` holds the opt-in. */
export function readOptIn(home: string): boolean {
  const raw = readText(daemonFiles(home).ahpSettings);
  if (raw === undefined) return false;
  try {
    const value: unknown = JSON.parse(raw);
    return isRecord(value) && value.enabled === true;
  } catch {
    return false;
  }
}

/**
 * Write the opt-in (`enabled`) to `ahp.json`, owner-only, through a temporary file and a rename.
 * Other keys of the file (`port`, set by hand) stay.
 */
export function writeOptIn(home: string, enabled: boolean): void {
  const files = daemonFiles(home);
  fs.mkdirSync(files.dir, { recursive: true, mode: 0o700 });
  let current: Record<string, unknown> = {};
  const raw = readText(files.ahpSettings);
  if (raw !== undefined) {
    try {
      const value: unknown = JSON.parse(raw);
      if (isRecord(value)) current = value;
    } catch {
      // A file that is not JSON is replaced.
    }
  }
  if (current.enabled === enabled && raw !== undefined) return;
  writeOwnerOnly(files.ahpSettings, { ...current, enabled });
}

/** Write `value` as JSON to `file`, owner-only, through a temporary file and a rename. */
function writeOwnerOnly(file: string, value: unknown): void {
  const tmp = path.join(path.dirname(file), `.${path.basename(file)}.tmp-${process.pid}-${Date.now()}`);
  fs.writeFileSync(tmp, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  try {
    fs.renameSync(tmp, file);
  } catch (error) {
    fs.rmSync(tmp, { force: true });
    throw error;
  }
}

/** The start folder in `ahp-folder.json`, if the file names one. */
export function readStartFolder(home: string): string | undefined {
  const raw = readText(daemonFiles(home).ahpFolder);
  if (raw === undefined) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    return isRecord(value) && typeof value.folder === "string" && value.folder !== "" ? value.folder : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Record `folder` (an absolute local path) as the start folder in `ahp-folder.json`. Returns
 * `false` when the file already names it, so that nothing is written.
 */
export function writeStartFolder(home: string, folder: string): boolean {
  if (!path.isAbsolute(folder)) throw new Error(`not an absolute path: ${folder}`);
  if (readStartFolder(home) === folder) return false;
  const files = daemonFiles(home);
  fs.mkdirSync(files.dir, { recursive: true, mode: 0o700 });
  writeOwnerOnly(files.ahpFolder, { folder });
  return true;
}

export type DaemonCommandResult =
  | { ok: true; command: string; source: "setting" | "bundled" }
  | { ok: false; reason: string };

export function bundledDaemonName(platform: NodeJS.Platform): string {
  return platform === "win32" ? "zycode-daemon.exe" : "zycode-daemon";
}

/**
 * Which daemon program to start: `zycode.daemonPath`, then the bundled one (decision D8). The
 * extension does not search `PATH` for a program the user did not name.
 */
export function resolveDaemonCommand(input: {
  daemonPath: string;
  extensionPath: string;
  platform: NodeJS.Platform;
  exists: (file: string) => boolean;
}): DaemonCommandResult {
  const flavour = input.platform === "win32" ? path.win32 : path.posix;
  const configured = input.daemonPath.trim();
  if (configured !== "") {
    const hasFolderPart = configured.includes("/") || configured.includes("\\");
    if (hasFolderPart && !flavour.isAbsolute(configured)) {
      return {
        ok: false,
        reason: `zycode.daemonPath is a relative path (${configured}). Use an absolute path, or a program name that is found on PATH.`,
      };
    }
    return { ok: true, command: configured, source: "setting" };
  }
  const bundled = flavour.join(input.extensionPath, "bin", bundledDaemonName(input.platform));
  if (input.exists(bundled)) return { ok: true, command: bundled, source: "bundled" };
  return {
    ok: false,
    reason:
      "This copy of zycode has no bundled zycode-daemon for this platform. Set zycode.daemonPath to a zycode-daemon program that serves AHP (a release after 1.3.0).",
  };
}

/**
 * The environment of a daemon that this extension starts: the agent of `zycode.agentPath` when
 * the daemon can take it (a program with no arguments, or `python -m pi_agent_cli`). Returns the
 * extra variables, or a reason why the setting is not used.
 */
export function daemonAgentEnv(agentPath: string, agentArgs: string[]): { env: Record<string, string>; note?: string } {
  const program = agentPath.trim();
  if (program === "") return { env: {} };
  if (agentArgs.length === 0) return { env: { ZYCODE_AGENT_BIN: program } };
  if (agentArgs.length === 2 && agentArgs[0] === "-m" && agentArgs[1] === "pi_agent_cli") {
    return { env: { PI_PYTHON: program } };
  }
  return {
    env: {},
    note: "zycode.agentArgs has arguments that the daemon cannot pass on, so the daemon uses its own agent.",
  };
}

export type Spawner = (command: string, args: string[], env: NodeJS.ProcessEnv) => void;

/**
 * Start the daemon detached from VS Code: it keeps running when the window closes, and stops
 * by itself when no client uses it (its idle timeout). If another daemon runs already, the new
 * one exits at once (single-instance lock).
 */
export const spawnDetached: Spawner = (command, args, env) => {
  const child = spawn(command, args, {
    detached: true,
    stdio: "ignore",
    windowsHide: true,
    env,
  });
  child.on("error", () => {
    // The wait for daemon.json reports the failure.
  });
  child.unref();
};

export interface EnsureOptions {
  home: string;
  daemonCommand: string;
  extraEnv: Record<string, string>;
  timeoutMs?: number;
  spawner?: Spawner;
  alive?: (pid: number) => boolean;
  sleep?: (ms: number) => Promise<void>;
}

export type EnsureResult =
  | { kind: "ready"; endpoint: AhpEndpoint; started: boolean }
  /** A daemon runs without AHP. It serves AHP from its next start (`ahp.json`). */
  | { kind: "no-ahp"; pid: number }
  | { kind: "failed"; reason: string };

const defaultSleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * Find the daemon's AHP endpoint, or start the daemon and wait for it. The caller writes the
 * opt-in first, so that a daemon started here serves AHP.
 */
export async function ensureEndpoint(options: EnsureOptions): Promise<EnsureResult> {
  const alive = options.alive ?? processAlive;
  const sleep = options.sleep ?? defaultSleep;
  const first = probeDaemon(options.home, alive);
  if (first.kind === "ready") return { kind: "ready", endpoint: first.endpoint, started: false };
  if (first.kind === "no-ahp") return { kind: "no-ahp", pid: first.pid };

  const spawner = options.spawner ?? spawnDetached;
  try {
    spawner(options.daemonCommand, ["--home", options.home], { ...process.env, ...options.extraEnv });
  } catch (error) {
    return { kind: "failed", reason: `Could not start ${options.daemonCommand}: ${(error as Error).message}` };
  }
  const deadline = Date.now() + (options.timeoutMs ?? 10_000);
  let delay = 20;
  for (;;) {
    const probe = probeDaemon(options.home, alive);
    if (probe.kind === "ready") return { kind: "ready", endpoint: probe.endpoint, started: true };
    if (probe.kind === "no-ahp") return { kind: "no-ahp", pid: probe.pid };
    if (Date.now() >= deadline) {
      return {
        kind: "failed",
        reason: `${options.daemonCommand} did not start in time (no daemon.json in ${daemonFiles(options.home).dir}).`,
      };
    }
    await sleep(delay);
    delay = Math.min(delay * 2, 200);
  }
}

/** One entry of `chat.remoteAgentHosts`, as VS Code reads it. */
export interface RemoteAgentHostEntry {
  name: string;
  address: string;
  connectionToken?: string;
}

function normalizeAddress(address: string): string {
  return address.startsWith("ws://") ? address.slice("ws://".length) : address;
}

function entryAddress(entry: unknown): string | undefined {
  return isRecord(entry) && typeof entry.address === "string" ? normalizeAddress(entry.address) : undefined;
}

/**
 * The value of `chat.remoteAgentHosts` with zycode's entry added or brought up to date. The entry
 * that zycode wrote before (`previousAddress`) and any entry for the same address are replaced;
 * the other entries stay as they are, in their order.
 */
export function withHostEntry(current: unknown, entry: RemoteAgentHostEntry, previousAddress?: string): unknown[] {
  const list = Array.isArray(current) ? current : [];
  const own = new Set([normalizeAddress(entry.address)]);
  if (previousAddress) own.add(normalizeAddress(previousAddress));
  const index = list.findIndex((item) => {
    const address = entryAddress(item);
    return address !== undefined && own.has(address);
  });
  const kept = list.filter((item) => {
    const address = entryAddress(item);
    return address === undefined || !own.has(address);
  });
  const at = index < 0 ? kept.length : Math.min(index, kept.length);
  return [...kept.slice(0, at), { ...entry }, ...kept.slice(at)];
}

/** The value of `chat.remoteAgentHosts` without the entry for `address`. */
export function withoutHostEntry(current: unknown, address: string): unknown[] {
  const list = Array.isArray(current) ? current : [];
  const own = normalizeAddress(address);
  return list.filter((item) => entryAddress(item) !== own);
}

/** Whether `chat.remoteAgentHosts` has an entry for `address` with this token. */
export function hasHostEntry(current: unknown, entry: RemoteAgentHostEntry): boolean {
  if (!Array.isArray(current)) return false;
  const own = normalizeAddress(entry.address);
  return current.some(
    (item) => entryAddress(item) === own && isRecord(item) && item.connectionToken === entry.connectionToken,
  );
}

/** `settingsSync.ignoredSettings` with `key` added (no change if it is there). Other items stay. */
export function withIgnoredSetting(current: unknown, key: string): unknown[] {
  const list: unknown[] = Array.isArray(current) ? [...current] : [];
  return list.includes(key) ? list : [...list, key];
}

/** `settingsSync.ignoredSettings` without `key`. Other items stay. */
export function withoutIgnoredSetting(current: unknown, key: string): unknown[] {
  const list: unknown[] = Array.isArray(current) ? current : [];
  return list.filter((item) => item !== key);
}

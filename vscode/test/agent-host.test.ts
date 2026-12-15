import { spawn } from "node:child_process";
import { mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

import {
  daemonAgentEnv,
  daemonFiles,
  describeExit,
  endpointUrl,
  ensureEndpoint,
  hasHostEntry,
  hostAddress,
  probeDaemon,
  readOptIn,
  resolveDaemonCommand,
  spawnDetached,
  withHostEntry,
  withIgnoredSetting,
  withoutHostEntry,
  withoutIgnoredSetting,
  writeOptIn,
  writeStartFolder,
} from "../src/core/agent-host.js";
import { AgentsWindow, openSocket } from "../src/core/agents-window.js";
import { RecordingLog, tempDir } from "./helpers.js";

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const TOKEN = "ab".repeat(32);

function writeDaemon(home: string, discovery: Record<string, unknown>, token: string | undefined = TOKEN): void {
  const files = daemonFiles(home);
  mkdirSync(files.dir, { recursive: true });
  writeFileSync(files.discovery, JSON.stringify(discovery));
  if (token !== undefined) writeFileSync(files.ahpToken, `${token}\n`);
}

const alive = () => true;

describe("probeDaemon", () => {
  it("is none without daemon.json, or when its process does not run", () => {
    const home = tempDir(dirs, "probe");
    expect(probeDaemon(home, alive)).toEqual({ kind: "none" });
    writeDaemon(home, { pid: 42, daemon_epoch: "e1", ahp_port: 8000, ahp_path: "/ahp" });
    expect(probeDaemon(home, () => false)).toEqual({ kind: "none" });
    writeFileSync(daemonFiles(home).discovery, "not json");
    expect(probeDaemon(home, alive)).toEqual({ kind: "none" });
  });

  it("tells a daemon without AHP from one with it", () => {
    const home = tempDir(dirs, "probe");
    writeDaemon(home, { pid: 42, daemon_epoch: "e1", ws_port: 1 });
    expect(probeDaemon(home, alive)).toEqual({ kind: "no-ahp", pid: 42, epoch: "e1" });
    writeDaemon(home, { pid: 42, daemon_epoch: "e1", ahp_port: 8000, ahp_path: "/ahp" });
    expect(probeDaemon(home, alive)).toEqual({
      kind: "ready",
      endpoint: { pid: 42, epoch: "e1", port: 8000, path: "/ahp", token: TOKEN },
    });
  });

  it("does not use a token that is not 256 bits of hex", () => {
    const home = tempDir(dirs, "probe");
    writeDaemon(home, { pid: 42, daemon_epoch: "e1", ahp_port: 8000, ahp_path: "/ahp" }, "short");
    expect(probeDaemon(home, alive).kind).toBe("no-ahp");
  });
});

describe("addresses", () => {
  it("uses VS Code's normal form and sends the token as tkn", () => {
    const endpoint = { pid: 1, epoch: "e", port: 8445, path: "/ahp", token: TOKEN };
    expect(hostAddress(endpoint)).toBe("127.0.0.1:8445/ahp");
    expect(endpointUrl(endpoint)).toBe(`ws://127.0.0.1:8445/ahp?tkn=${TOKEN}`);
  });
});

describe("the opt-in file", () => {
  it("is written owner-only and keeps other keys", () => {
    const home = tempDir(dirs, "optin");
    expect(readOptIn(home)).toBe(false);
    writeOptIn(home, true);
    const file = daemonFiles(home).ahpSettings;
    expect(JSON.parse(readFileSync(file, "utf8"))).toEqual({ enabled: true });
    expect(readOptIn(home)).toBe(true);
    if (process.platform !== "win32") expect(statSync(file).mode & 0o777).toBe(0o600);
    writeFileSync(file, JSON.stringify({ enabled: true, port: 9000 }));
    writeOptIn(home, false);
    expect(JSON.parse(readFileSync(file, "utf8"))).toEqual({ enabled: false, port: 9000 });
    expect(readOptIn(home)).toBe(false);
  });

  it("is not a yes unless enabled is true", () => {
    const home = tempDir(dirs, "optin");
    mkdirSync(daemonFiles(home).dir, { recursive: true });
    for (const body of ['{"enabled":"true"}', "[]", "nope", '{"enabled":1}']) {
      writeFileSync(daemonFiles(home).ahpSettings, body);
      expect(readOptIn(home)).toBe(false);
    }
  });
});

describe("resolveDaemonCommand", () => {
  const base = { daemonPath: "", extensionPath: "/ext", platform: "linux" as const, exists: () => false };

  it("uses the setting, then the bundled program, and does not search PATH", () => {
    expect(resolveDaemonCommand({ ...base, daemonPath: " /opt/zycode-daemon " })).toEqual({
      ok: true,
      command: "/opt/zycode-daemon",
      source: "setting",
    });
    expect(resolveDaemonCommand({ ...base, exists: (file) => file === "/ext/bin/zycode-daemon" })).toEqual({
      ok: true,
      command: "/ext/bin/zycode-daemon",
      source: "bundled",
    });
    expect(resolveDaemonCommand(base).ok).toBe(false);
  });

  it("refuses a relative path with a folder part, and knows the Windows name", () => {
    expect(resolveDaemonCommand({ ...base, daemonPath: "bin/zycode-daemon" }).ok).toBe(false);
    const win = resolveDaemonCommand({
      ...base,
      platform: "win32",
      extensionPath: "C:\\ext",
      exists: (file) => file === "C:\\ext\\bin\\zycode-daemon.exe",
    });
    expect(win).toMatchObject({ ok: true, source: "bundled" });
  });
});

describe("daemonAgentEnv", () => {
  it("passes on the agent setting only in a form that the daemon takes", () => {
    expect(daemonAgentEnv("", [])).toEqual({ env: {} });
    expect(daemonAgentEnv("/opt/zycode-agent", [])).toEqual({ env: { ZYCODE_AGENT_BIN: "/opt/zycode-agent" } });
    expect(daemonAgentEnv("python3", ["-m", "pi_agent_cli"])).toEqual({ env: { PI_PYTHON: "python3" } });
    const other = daemonAgentEnv("node", ["agent.js"]);
    expect(other.env).toEqual({});
    expect(other.note).toContain("cannot pass on");
  });
});

describe("chat.remoteAgentHosts entries", () => {
  const entry = { name: "zycode", address: "127.0.0.1:8445/ahp", connectionToken: TOKEN };

  it("adds the entry and leaves the user's own entries alone", () => {
    const mine = { name: "work", address: "10.0.0.2:9000" };
    expect(withHostEntry(undefined, entry)).toEqual([entry]);
    expect(withHostEntry([mine], entry)).toEqual([mine, entry]);
    expect(withHostEntry([mine, "junk"], entry)).toEqual([mine, "junk", entry]);
  });

  it("replaces the entry that zycode wrote before, in its place", () => {
    const mine = { name: "work", address: "10.0.0.2:9000" };
    const old = { name: "zycode", address: "ws://127.0.0.1:7000/ahp", connectionToken: "old" };
    const result = withHostEntry([old, mine], entry, "127.0.0.1:7000/ahp");
    expect(result).toEqual([entry, mine]);
    // The same address with an old token is replaced too.
    expect(withHostEntry([mine, { ...entry, connectionToken: "old" }], entry)).toEqual([mine, entry]);
  });

  it("removes only the entry of its own address", () => {
    const mine = { name: "work", address: "10.0.0.2:9000" };
    expect(withoutHostEntry([mine, entry], "ws://127.0.0.1:8445/ahp")).toEqual([mine]);
    expect(withoutHostEntry(undefined, entry.address)).toEqual([]);
  });

  it("knows when the entry is current", () => {
    expect(hasHostEntry([entry], entry)).toBe(true);
    expect(hasHostEntry([{ ...entry, connectionToken: "old" }], entry)).toBe(false);
    expect(hasHostEntry(undefined, entry)).toBe(false);
  });

  it("adds and removes the sync exclusion without touching other items", () => {
    expect(withIgnoredSetting(undefined, "chat.remoteAgentHosts")).toEqual(["chat.remoteAgentHosts"]);
    expect(withIgnoredSetting(["a"], "chat.remoteAgentHosts")).toEqual(["a", "chat.remoteAgentHosts"]);
    expect(withIgnoredSetting(["chat.remoteAgentHosts"], "chat.remoteAgentHosts")).toEqual(["chat.remoteAgentHosts"]);
    expect(withoutIgnoredSetting(["a", "chat.remoteAgentHosts"], "chat.remoteAgentHosts")).toEqual(["a"]);
  });
});

describe("ensureEndpoint", () => {
  it("uses a running daemon and starts none", async () => {
    const home = tempDir(dirs, "ensure");
    writeDaemon(home, { pid: 42, daemon_epoch: "e1", ahp_port: 8000, ahp_path: "/ahp" });
    const spawned: string[][] = [];
    const result = await ensureEndpoint({
      home,
      daemonCommand: "zycode-daemon",
      extraEnv: {},
      alive,
      spawner: (command, args) => spawned.push([command, ...args]),
    });
    expect(result).toMatchObject({ kind: "ready", started: false });
    expect(spawned).toEqual([]);
  });

  it("reports a running daemon without AHP and starts none", async () => {
    const home = tempDir(dirs, "ensure");
    writeDaemon(home, { pid: 42, daemon_epoch: "e1" });
    const spawned: string[][] = [];
    const result = await ensureEndpoint({
      home,
      daemonCommand: "zycode-daemon",
      extraEnv: {},
      alive,
      spawner: (command, args) => spawned.push([command, ...args]),
    });
    expect(result).toEqual({ kind: "no-ahp", pid: 42 });
    expect(spawned).toEqual([]);
  });

  it("starts the daemon with the home and the agent's variables, and waits for it", async () => {
    const home = tempDir(dirs, "ensure");
    let env: NodeJS.ProcessEnv | undefined;
    const spawned: string[][] = [];
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: { ZYCODE_AGENT_BIN: "/opt/agent" },
      alive,
      sleep: async () => undefined,
      spawner: (command, args, childEnv) => {
        spawned.push([command, ...args]);
        env = childEnv;
        writeDaemon(home, { pid: 7, daemon_epoch: "e2", ahp_port: 8100, ahp_path: "/ahp" });
      },
    });
    expect(spawned).toEqual([["/opt/zycode-daemon", "--home", home]]);
    expect(env?.ZYCODE_AGENT_BIN).toBe("/opt/agent");
    expect(result).toMatchObject({ kind: "ready", started: true, endpoint: { port: 8100 } });
  });

  it("gives up when the daemon writes nothing", async () => {
    const home = tempDir(dirs, "ensure");
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: {},
      alive,
      timeoutMs: 0,
      sleep: async () => undefined,
      spawner: () => undefined,
    });
    expect(result.kind).toBe("failed");
  });

  it("reports a daemon that stops at once, with its exit code and its output, without waiting", async () => {
    const home = tempDir(dirs, "ensure");
    let slept = 0;
    let stderrFile: string | undefined;
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: {},
      alive,
      timeoutMs: 60_000,
      sleep: async () => {
        slept += 1;
      },
      spawner: (_command, _args, _env, options) => {
        stderrFile = options?.stderrFile;
        writeFileSync(options!.stderrFile!, "zycode-daemon failed to start: Access is denied. (os error 5)\n");
        options?.onExit?.({ code: 1, signal: null });
      },
    });
    expect(stderrFile).toBe(daemonFiles(home).stderrLog);
    expect(slept).toBe(0);
    expect(result.kind).toBe("failed");
    if (result.kind !== "failed") return;
    expect(result.reason).toContain("did not start.");
    expect(result.reason).toContain("exit code 1");
    expect(result.reason).toContain("Access is denied");
  });

  it("names a missing DLL on Windows", async () => {
    const home = tempDir(dirs, "ensure");
    const result = await ensureEndpoint({
      home,
      daemonCommand: "zycode-daemon.exe",
      extraEnv: {},
      alive,
      sleep: async () => undefined,
      spawner: (_command, _args, _env, options) => options?.onExit?.({ code: 3221225781, signal: null }),
    });
    expect(result.kind === "failed" && result.reason).toContain("0xC0000135");
    expect(result.kind === "failed" && result.reason).toContain("Visual C++ Redistributable");
  });

  it("reports an error of the start", async () => {
    const home = tempDir(dirs, "ensure");
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: {},
      alive,
      sleep: async () => undefined,
      spawner: (_command, _args, _env, options) =>
        options?.onExit?.({ code: null, signal: null, error: "spawn /opt/zycode-daemon ENOENT" }),
    });
    expect(result.kind === "failed" && result.reason).toContain("could not start: spawn /opt/zycode-daemon ENOENT");
  });

  it("waits after exit code 0 (the lock of another daemon), and uses that daemon when it is ready", async () => {
    const home = tempDir(dirs, "ensure");
    let polls = 0;
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: {},
      alive,
      timeoutMs: 60_000,
      sleep: async () => {
        polls += 1;
        if (polls === 3) writeDaemon(home, { pid: 9, daemon_epoch: "e3", ahp_port: 8200, ahp_path: "/ahp" });
      },
      spawner: (_command, _args, _env, options) => options?.onExit?.({ code: 0, signal: null }),
    });
    expect(result).toMatchObject({ kind: "ready", endpoint: { pid: 9 } });
  });

  it("names the lock when exit code 0 is followed by no daemon.json", async () => {
    const home = tempDir(dirs, "ensure");
    const result = await ensureEndpoint({
      home,
      daemonCommand: "/opt/zycode-daemon",
      extraEnv: {},
      alive,
      timeoutMs: 0,
      sleep: async () => undefined,
      spawner: (_command, _args, _env, options) => options?.onExit?.({ code: 0, signal: null }),
    });
    expect(result.kind === "failed" && result.reason).toContain("did not start in time");
    expect(result.kind === "failed" && result.reason).toContain("daemon.lock");
  });

  it("describes a signal", () => {
    expect(describeExit({ code: null, signal: "SIGKILL" })).toContain("SIGKILL");
  });
});

describe("spawnDetached", () => {
  it("writes the program's standard error to the file and reports its exit code", async () => {
    const dir = tempDir(dirs, "spawn");
    const stderrFile = path.join(dir, "err.log");
    const exit = await new Promise<unknown>((resolve) => {
      spawnDetached(process.execPath, ["-e", "process.stderr.write('boom\\n'); process.exit(3)"], process.env, {
        stderrFile,
        onExit: resolve,
      });
    });
    expect(exit).toEqual({ code: 3, signal: null });
    expect(readFileSync(stderrFile, "utf8")).toBe("boom\n");
  });

  it("reports a program that does not exist", async () => {
    const dir = tempDir(dirs, "spawn");
    const exit = await new Promise<{ error?: string }>((resolve) => {
      spawnDetached(path.join(dir, "no-such-program"), [], process.env, {
        stderrFile: path.join(dir, "err.log"),
        onExit: resolve,
      });
    });
    expect(exit.error).toContain("ENOENT");
  });
});

/**
 * With a built daemon (`ZYCODE_DAEMON_BIN`, for example `crates/target/debug/zycode-daemon`): the
 * opt-in file makes the daemon that the extension starts serve AHP, the endpoint takes the token
 * as `tkn` and refuses a wrong one, and the next daemon has the same address.
 */
const DAEMON_BIN = process.env.ZYCODE_DAEMON_BIN;
describe.skipIf(!DAEMON_BIN)("with the real daemon", () => {
  async function stop(pid: number): Promise<void> {
    process.kill(pid, "SIGTERM");
    for (let i = 0; i < 100; i++) {
      try {
        process.kill(pid, 0);
      } catch {
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }

  async function opens(url: string): Promise<boolean> {
    return await new Promise<boolean>((resolve) => {
      const socket = new WebSocket(url);
      socket.onopen = () => {
        socket.close();
        resolve(true);
      };
      socket.onerror = () => resolve(false);
    });
  }

  it("starts, serves AHP with the token, and keeps its address", async () => {
    const home = tempDir(dirs, "real");
    writeOptIn(home, true);
    const options = { home, daemonCommand: path.resolve(DAEMON_BIN!), extraEnv: {}, timeoutMs: 15_000 };
    // The mock engine keeps the test free of the Python agent.
    const spawner = (command: string, args: string[], env: NodeJS.ProcessEnv) => {
      spawn(command, [...args, "--mock-engine"], { detached: true, stdio: "ignore", env }).unref();
    };
    const first = await ensureEndpoint({ ...options, spawner });
    expect(first.kind).toBe("ready");
    if (first.kind !== "ready") return;
    expect(first.started).toBe(true);
    expect(await opens(endpointUrl(first.endpoint))).toBe(true);
    expect(await opens(endpointUrl({ ...first.endpoint, token: "cd".repeat(32) }))).toBe(false);

    const again = await ensureEndpoint({ ...options, spawner });
    expect(again).toMatchObject({ kind: "ready", started: false });

    await stop(first.endpoint.pid);
    const second = await ensureEndpoint({ ...options, spawner });
    expect(second.kind).toBe("ready");
    if (second.kind !== "ready") return;
    expect(second.started).toBe(true);
    expect(hostAddress(second.endpoint)).toBe(hostAddress(first.endpoint));
    expect(second.endpoint.token).toBe(first.endpoint.token);
    await stop(second.endpoint.pid);
  }, 60_000);

  /** One JSON-RPC exchange after another on one socket: the results (or errors) in order. */
  async function rpc(url: string, calls: { method: string; params: unknown }[]): Promise<unknown[]> {
    return await new Promise<unknown[]>((resolve, reject) => {
      const socket = new WebSocket(url);
      const answers: unknown[] = [];
      const send = () => {
        const call = calls[answers.length];
        socket.send(JSON.stringify({ jsonrpc: "2.0", id: answers.length + 1, method: call?.method, params: call?.params }));
      };
      socket.onopen = send;
      socket.onerror = () => reject(new Error("socket error"));
      socket.onmessage = (event) => {
        const frame = JSON.parse(String(event.data)) as { id?: number; result?: unknown; error?: unknown };
        if (frame.id !== answers.length + 1) return;
        answers.push(frame.error === undefined ? frame.result : { error: frame.error });
        if (answers.length === calls.length) {
          socket.close();
          resolve(answers);
        } else {
          send();
        }
      };
    });
  }

  it("sends the start folder that the extension recorded, and lets the folder picker show it", async () => {
    const home = tempDir(dirs, "real-start");
    const folder = realpathSync(tempDir(dirs, "real-start-folder"));
    mkdirSync(path.join(folder, "sub"));
    writeOptIn(home, true);
    writeStartFolder(home, folder);
    const spawner = (command: string, args: string[], env: NodeJS.ProcessEnv) => {
      spawn(command, [...args, "--mock-engine"], { detached: true, stdio: "ignore", env }).unref();
    };
    const started = await ensureEndpoint({ home, daemonCommand: path.resolve(DAEMON_BIN!), extraEnv: {}, timeoutMs: 15_000, spawner });
    expect(started.kind).toBe("ready");
    if (started.kind !== "ready") return;
    try {
      const uri = pathToFileURL(folder).href;
      const [init, list] = await rpc(endpointUrl(started.endpoint), [
        { method: "initialize", params: { channel: "ahp-root://", protocolVersions: ["1.1.0"], clientId: "t", initialSubscriptions: [] } },
        { method: "resourceList", params: { channel: "ahp-root://", uri } },
      ]);
      expect(decodeURIComponent((init as { defaultDirectory: string }).defaultDirectory).toLowerCase()).toBe(
        decodeURIComponent(uri).toLowerCase(),
      );
      expect(list).toEqual({ entries: [{ name: "sub", type: "directory" }] });
    } finally {
      await stop(started.endpoint.pid);
    }
  }, 60_000);

  it("the Agents window controller starts the daemon, keeps a connection, and starts it again after it stops", async () => {
    const home = tempDir(dirs, "real-window");
    const state = new Map<string, unknown>();
    const registered: string[] = [];
    const disposed: string[] = [];
    const timers: (() => void)[] = [];
    const log = new RecordingLog();
    const window = new AgentsWindow({
      log,
      extensionPath: "/nowhere",
      platform: process.platform,
      settings: () => ({ enabled: true, daemonPath: path.resolve(DAEMON_BIN!), agentPath: "", agentArgs: [] }),
      home: () => home,
      exists: () => false,
      state: { get: <T>(key: string) => state.get(key) as T | undefined, update: async (key, value) => void state.set(key, value) },
      register: (host) => {
        registered.push(host.address);
        return { dispose: () => disposed.push(host.address) };
      },
      readUserSetting: () => undefined,
      writeUserSetting: async () => undefined,
      ask: async () => undefined,
      notify: async () => undefined,
      showLog: () => undefined,
      focused: () => true,
      // A short connect timeout: the daemon is stopped at once, maybe during the handshake.
      openSocket: (url, onOpen, onClose) => openSocket(url, onOpen, onClose, 2_000),
      setTimer: (callback) => {
        timers.push(callback);
        return { dispose: () => undefined };
      },
    });
    try {
      await window.refresh();
      expect(registered).toHaveLength(1);
      const first = probeDaemon(home);
      expect(first.kind).toBe("ready");
      if (first.kind !== "ready") return;

      // The daemon stops: the connection closes and the controller schedules a check.
      await stop(first.endpoint.pid);
      for (let i = 0; i < 100 && timers.length === 0; i++) await new Promise((resolve) => setTimeout(resolve, 50));
      expect(timers).toHaveLength(1);
      timers[0]!();
      await window.refresh();
      const second = probeDaemon(home);
      expect(second.kind).toBe("ready");
      if (second.kind !== "ready") return;
      expect(second.endpoint.pid).not.toBe(first.endpoint.pid);
      // Same address and token, so the registration stays.
      expect(registered).toHaveLength(1);
      expect(disposed).toEqual([]);
    } finally {
      window.dispose();
      const last = probeDaemon(home);
      if (last.kind === "ready") await stop(last.endpoint.pid);
    }
  }, 60_000);
});

import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { afterEach, describe, expect, it } from "vitest";

import { daemonFiles, type EnsureOptions, type EnsureResult, type RemoteAgentHostEntry } from "../src/core/agent-host.js";
import { ADD_ENTRY, AgentsWindow, STATE_KEYS, openSocket, type AgentsWindowDeps, type AgentsWindowSettings } from "../src/core/agents-window.js";
import { RecordingLog, tempDir } from "./helpers.js";

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const TOKEN = "ab".repeat(32);
const ENDPOINT = { pid: process.pid, epoch: "e1", port: 8445, path: "/ahp", token: TOKEN };

class Fake {
  readonly log = new RecordingLog();
  readonly home = tempDir(dirs, "agents-window");
  settings: AgentsWindowSettings = { enabled: true, daemonPath: "/opt/zycode-daemon", agentPath: "", agentArgs: [] };
  readonly state = new Map<string, unknown>();
  readonly user = new Map<string, unknown>();
  readonly registered: RemoteAgentHostEntry[] = [];
  readonly disposedRegistrations: RemoteAgentHostEntry[] = [];
  readonly asked: string[] = [];
  readonly notes: string[] = [];
  readonly ensured: EnsureOptions[] = [];
  readonly sockets: { url: string; open: () => void; close: () => void; closed: boolean }[] = [];
  readonly timers: { callback: () => void; ms: number; disposed: boolean }[] = [];
  api = true;
  hostsSetting = true;
  answer: string | undefined = ADD_ENTRY;
  focused = true;
  remote: string | undefined = undefined;
  ensureResult: EnsureResult = { kind: "ready", endpoint: ENDPOINT, started: true };

  deps(): AgentsWindowDeps {
    return {
      log: this.log,
      extensionPath: "/ext",
      platform: "linux",
      settings: () => this.settings,
      home: () => this.home,
      exists: () => false,
      state: {
        get: <T>(key: string) => this.state.get(key) as T | undefined,
        update: async (key, value) => {
          this.state.set(key, value);
        },
      },
      register: (host) => {
        if (!this.api) return undefined;
        this.registered.push(host);
        return { dispose: () => this.disposedRegistrations.push(host) };
      },
      hostsSettingHere: () => this.hostsSetting,
      readUserSetting: (key) => this.user.get(key),
      writeUserSetting: async (key, value) => {
        if (key === "chat.remoteAgentHosts" && !this.hostsSetting) {
          throw new Error("Unable to write to User Settings because chat.remoteAgentHosts is not a registered configuration.");
        }
        this.user.set(key, value);
      },
      ask: async (message) => {
        this.asked.push(message);
        return this.answer;
      },
      notify: async (_level, text) => {
        this.notes.push(text);
        return undefined;
      },
      showLog: () => undefined,
      focused: () => this.focused,
      remoteName: () => this.remote,
      openSocket: (url, onOpen, onClose) => {
        const socket = { url, open: onOpen, close: onClose, closed: false };
        this.sockets.push(socket);
        return {
          close: () => {
            socket.closed = true;
          },
        };
      },
      ensure: async (options) => {
        this.ensured.push(options);
        return this.ensureResult;
      },
      setTimer: (callback, ms) => {
        const timer = { callback, ms, disposed: false };
        this.timers.push(timer);
        return {
          dispose: () => {
            timer.disposed = true;
          },
        };
      },
    };
  }

  optInFile(): unknown {
    return JSON.parse(readFileSync(daemonFiles(this.home).ahpSettings, "utf8"));
  }

  writeDaemon(discovery: Record<string, unknown>): void {
    const files = daemonFiles(this.home);
    mkdirSync(files.dir, { recursive: true });
    writeFileSync(files.discovery, JSON.stringify(discovery));
    writeFileSync(files.ahpToken, TOKEN);
  }
}

describe("AgentsWindow", () => {
  it("does nothing while the setting is off", async () => {
    const fake = new Fake();
    fake.settings.enabled = false;
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    expect(fake.ensured).toEqual([]);
    expect(fake.registered).toEqual([]);
    expect(() => readFileSync(daemonFiles(fake.home).ahpSettings)).toThrow();
    expect(fake.user.size).toBe(0);
  });

  it("writes the opt-in, starts the daemon, registers the host with the API, and keeps a connection", async () => {
    const fake = new Fake();
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    expect(fake.optInFile()).toEqual({ enabled: true });
    expect(fake.ensured).toHaveLength(1);
    expect(fake.ensured[0]).toMatchObject({ home: fake.home, daemonCommand: "/opt/zycode-daemon" });
    expect(fake.registered).toEqual([{ name: "zycode", address: "127.0.0.1:8445/ahp", connectionToken: TOKEN }]);
    expect(fake.sockets.map((s) => s.url)).toEqual([`ws://127.0.0.1:8445/ahp?tkn=${TOKEN}`]);
    // No settings are written when the API works, and no token goes to the log.
    expect(fake.user.size).toBe(0);
    expect(fake.asked).toEqual([]);
    expect(fake.log.lines.join("\n")).not.toContain(TOKEN);

    // The same daemon again: no new registration, no new connection.
    await window.refresh();
    expect(fake.registered).toHaveLength(1);
    expect(fake.sockets).toHaveLength(1);
  });

  it("uses a running daemon without starting one, even with no daemon program", async () => {
    const fake = new Fake();
    fake.settings.daemonPath = "";
    fake.writeDaemon({ pid: process.pid, daemon_epoch: "e1", ahp_port: 9000, ahp_path: "/ahp" });
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    expect(fake.ensured).toEqual([]);
    expect(fake.registered[0]?.address).toBe("127.0.0.1:9000/ahp");
  });

  it("says once that a running daemon without AHP serves it from its next start, and checks again", async () => {
    const fake = new Fake();
    fake.writeDaemon({ pid: process.pid, daemon_epoch: "e1" });
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    await window.refresh();
    expect(fake.ensured).toEqual([]);
    expect(fake.registered).toEqual([]);
    expect(fake.notes).toHaveLength(1);
    expect(fake.notes[0]).toContain("from its next start");
    expect(fake.timers.at(-1)?.ms).toBe(30_000);
    // The opt-in is written, so that the next start serves AHP.
    expect(fake.optInFile()).toEqual({ enabled: true });
  });

  it("reports a missing daemon program", async () => {
    const fake = new Fake();
    fake.settings.daemonPath = "";
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    expect(fake.ensured).toEqual([]);
    expect(fake.notes[0]).toContain("no bundled zycode-daemon");
  });

  it("starts the daemon again when the connection closes", async () => {
    const fake = new Fake();
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    fake.sockets[0]?.close();
    expect(fake.timers.at(-1)?.ms).toBe(2_000);
    fake.ensureResult = { kind: "ready", endpoint: { ...ENDPOINT, pid: 99, epoch: "e2" }, started: true };
    // The timer's refresh: the same as a call here.
    await window.refresh();
    expect(fake.ensured).toHaveLength(2);
    // Same address and token: the registration stays; a new connection opens.
    expect(fake.registered).toHaveLength(1);
    expect(fake.sockets).toHaveLength(2);
  });

  describe("without the proposed API (Stable)", () => {
    it("asks, then adds the sync exclusion and the entry, and leaves other entries alone", async () => {
      const fake = new Fake();
      fake.api = false;
      const mine = { name: "work", address: "10.0.0.2:9000" };
      fake.user.set("chat.remoteAgentHosts", [mine]);
      fake.user.set("settingsSync.ignoredSettings", ["editor.fontSize"]);
      const window = new AgentsWindow(fake.deps());
      await window.refresh();
      expect(fake.asked).toEqual(["Add zycode to the Agents window?"]);
      expect(fake.user.get("chat.remoteAgentHosts")).toEqual([
        mine,
        { name: "zycode", address: "127.0.0.1:8445/ahp", connectionToken: TOKEN },
      ]);
      expect(fake.user.get("settingsSync.ignoredSettings")).toEqual(["editor.fontSize", "chat.remoteAgentHosts"]);
      expect(fake.state.get(STATE_KEYS.entry)).toBe("127.0.0.1:8445/ahp");
      expect(fake.state.get(STATE_KEYS.syncIgnore)).toBe(true);
      expect(window.host?.address).toBe("127.0.0.1:8445/ahp");

      // Turned off: zycode removes only what it added.
      fake.settings.enabled = false;
      await window.refresh();
      expect(fake.user.get("chat.remoteAgentHosts")).toEqual([mine]);
      expect(fake.user.get("settingsSync.ignoredSettings")).toEqual(["editor.fontSize"]);
      expect(fake.optInFile()).toEqual({ enabled: false });
      expect(fake.sockets[0]?.closed).toBe(true);
    });

    it("writes nothing after a no, and asks no more until the command", async () => {
      const fake = new Fake();
      fake.api = false;
      fake.answer = undefined;
      const window = new AgentsWindow(fake.deps());
      await window.refresh();
      await window.refresh();
      expect(fake.asked).toHaveLength(1);
      expect(fake.user.size).toBe(0);
      fake.answer = ADD_ENTRY;
      await window.refresh(true);
      expect(fake.asked).toHaveLength(2);
      expect(fake.user.get("chat.remoteAgentHosts")).toHaveLength(1);
    });

    it("does not add the exclusion that the user has already", async () => {
      const fake = new Fake();
      fake.api = false;
      fake.user.set("settingsSync.ignoredSettings", ["chat.remoteAgentHosts"]);
      const window = new AgentsWindow(fake.deps());
      await window.refresh();
      expect(fake.state.get(STATE_KEYS.syncIgnore)).toBeUndefined();
      fake.settings.enabled = false;
      await window.refresh();
      expect(fake.user.get("settingsSync.ignoredSettings")).toEqual(["chat.remoteAgentHosts"]);
    });

    it("asks only in the focused window", async () => {
      const fake = new Fake();
      fake.api = false;
      fake.focused = false;
      const window = new AgentsWindow(fake.deps());
      await window.refresh();
      expect(fake.asked).toEqual([]);
      fake.focused = true;
      window.onFocus();
      await window.refresh();
      expect(fake.asked).toHaveLength(1);
    });

    it("asks to update its own entry when the address changes", async () => {
      const fake = new Fake();
      fake.api = false;
      const window = new AgentsWindow(fake.deps());
      await window.refresh();
      fake.sockets[0]?.close();
      fake.ensureResult = { kind: "ready", endpoint: { ...ENDPOINT, port: 8500 }, started: true };
      await window.refresh();
      expect(fake.asked.at(-1)).toContain("changed");
      expect(fake.user.get("chat.remoteAgentHosts")).toEqual([
        { name: "zycode", address: "127.0.0.1:8500/ahp", connectionToken: TOKEN },
      ]);
    });

    it("asks and writes only in the Agents window, where VS Code has chat.remoteAgentHosts", async () => {
      // VS Code 1.149 on macOS (design doc section 18): an editor window refuses the write with
      // "chat.remoteAgentHosts is not a registered configuration"; zycode in the Agents window can.
      const editor = new Fake();
      editor.api = false;
      editor.hostsSetting = false;
      const window = new AgentsWindow(editor.deps());
      await window.refresh();
      expect(editor.asked).toEqual([]);
      expect(editor.user.size).toBe(0);
      expect(editor.notes).toEqual([]);
      expect(editor.sockets).toHaveLength(1);
      expect(window.host).toBeUndefined();
      // The command says where to go; it still writes nothing.
      await window.refresh(true);
      expect(editor.asked).toEqual([]);
      expect(editor.user.size).toBe(0);
      expect(editor.notes.at(-1)).toContain("open the Agents window");
      // Turned off in an editor window: no write that VS Code would refuse.
      editor.state.set(STATE_KEYS.entry, "127.0.0.1:8445/ahp");
      editor.settings.enabled = false;
      await window.refresh();
      expect(editor.notes.filter((note) => note.includes("did not save"))).toEqual([]);
      expect(editor.state.get(STATE_KEYS.entry)).toBe("127.0.0.1:8445/ahp");

      const agents = new Fake();
      agents.api = false;
      await new AgentsWindow(agents.deps()).refresh();
      expect(agents.asked).toEqual(["Add zycode to the Agents window?"]);
      expect(agents.user.get("chat.remoteAgentHosts")).toHaveLength(1);
    });

    it("writes the sync exclusion before the entry with the token", async () => {
      // Review of PR 167, finding 2: the token is never in a synced setting, not even for a
      // moment, so the order of the two writes is the guard.
      const fake = new Fake();
      fake.api = false;
      const deps = fake.deps();
      const order: string[] = [];
      const write = deps.writeUserSetting;
      deps.writeUserSetting = async (key, value) => {
        order.push(key);
        await write(key, value);
      };
      await new AgentsWindow(deps).refresh();
      expect(order).toEqual(["settingsSync.ignoredSettings", "chat.remoteAgentHosts"]);
    });

    it("writes no entry when the sync exclusion is not saved", async () => {
      const fake = new Fake();
      fake.api = false;
      const deps = fake.deps();
      const write = deps.writeUserSetting;
      deps.writeUserSetting = async (key, value) => {
        if (key === "settingsSync.ignoredSettings") throw new Error("settings.json is read-only");
        await write(key, value);
      };
      const window = new AgentsWindow(deps);
      await window.refresh();
      expect(fake.user.has("chat.remoteAgentHosts")).toBe(false);
      expect(fake.notes.at(-1)).toContain("did not save the setting: settings.json is read-only");
      expect(fake.state.get(STATE_KEYS.entry)).toBeUndefined();
      expect(window.host).toBeUndefined();
    });

    it("says so when VS Code does not take the setting", async () => {
      const fake = new Fake();
      fake.api = false;
      const deps = fake.deps();
      deps.writeUserSetting = async () => {
        throw new Error("chat.remoteAgentHosts is not a registered configuration");
      };
      const window = new AgentsWindow(deps);
      await window.refresh();
      expect(fake.notes.at(-1)).toContain("not a registered configuration");
      expect(fake.state.get(STATE_KEYS.entry)).toBeUndefined();
    });
  });

  it("starts nothing and writes nothing in a remote window, and says so once", async () => {
    // Decision of the user (2026-12-07, review finding 22): the extension host of a remote window
    // runs on the remote machine; the Agents window there is not built or tested.
    const fake = new Fake();
    fake.remote = "ssh-remote";
    fake.writeDaemon({ pid: process.pid, daemon_epoch: "e1", ahp_port: 8445, ahp_path: "/ahp" });
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    await window.refresh();
    expect(fake.ensured).toEqual([]);
    expect(fake.registered).toEqual([]);
    expect(fake.sockets).toEqual([]);
    expect(fake.asked).toEqual([]);
    expect(fake.user.size).toBe(0);
    expect(fake.state.size).toBe(0);
    expect(() => readFileSync(daemonFiles(fake.home).ahpSettings)).toThrow();
    expect(fake.notes).toHaveLength(1);
    expect(fake.notes[0]).toMatch(/local window only.*\(ssh-remote\)/);
    // The command says it again.
    await window.refresh(true);
    expect(fake.notes).toHaveLength(2);
  });

  it("does not clean up the local machine's state from a remote window", async () => {
    const fake = new Fake();
    fake.state.set(STATE_KEYS.optIn, true);
    fake.state.set(STATE_KEYS.entry, "127.0.0.1:8445/ahp");
    fake.user.set("chat.remoteAgentHosts", [{ name: "zycode", address: "127.0.0.1:8445/ahp", connectionToken: TOKEN }]);
    fake.settings.enabled = false;
    fake.remote = "wsl";
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    expect(fake.state.get(STATE_KEYS.optIn)).toBe(true);
    expect(fake.state.get(STATE_KEYS.entry)).toBe("127.0.0.1:8445/ahp");
    expect(fake.user.get("chat.remoteAgentHosts")).toHaveLength(1);
    expect(() => readFileSync(daemonFiles(fake.home).ahpSettings)).toThrow();
    expect(fake.notes).toEqual([]);
  });

  it("removes the registration when turned off", async () => {
    const fake = new Fake();
    const window = new AgentsWindow(fake.deps());
    await window.refresh();
    fake.settings.enabled = false;
    await window.refresh();
    expect(fake.disposedRegistrations).toHaveLength(1);
    expect(fake.optInFile()).toEqual({ enabled: false });
    expect(fake.state.get(STATE_KEYS.optIn)).toBe(false);
  });
});

describe("openSocket", () => {
  it("gives up on a handshake that gets no answer, and reports the close once", async () => {
    const server = net.createServer(() => undefined);
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as net.AddressInfo).port;
    let opened = 0;
    let closed = 0;
    try {
      await new Promise<void>((resolve) => {
        openSocket(
          `ws://127.0.0.1:${port}/ahp?tkn=x`,
          () => opened++,
          () => {
            closed++;
            resolve();
          },
          200,
        );
      });
      await new Promise((resolve) => setTimeout(resolve, 300));
      expect(opened).toBe(0);
      expect(closed).toBe(1);
    } finally {
      server.close();
    }
  });
});

/**
 * Path B: zycode in the VS Code Agents window (docs/specs/2026-12-05-ahp-host-design.md,
 * sections 6 and 17). Off until the user turns on `zycode.agentsWindow.enabled` (decision D9).
 *
 * On: write the opt-in `<home>/daemon/ahp.json` (decision D10), find or start `zycode-daemon`
 * (decision D8), then give VS Code the host:
 * - with the proposed API `vscode.chat.registerRemoteAgentHost` when this VS Code lets zycode
 *   use it (Insiders with `--enable-proposed-api zycode.zycode`);
 * - else (Stable) offer, once, to add an entry to the user setting `chat.remoteAgentHosts`, and
 *   with the same yes add that setting to `settingsSync.ignoredSettings` (the entry holds the
 *   token in plain text). Nothing is written without the user's yes. VS Code registers
 *   `chat.remoteAgentHosts` only in the Agents window, so only zycode in the Agents window asks
 *   and writes; that is why `package.json` declares `capabilities.agentsWindow.supported`.
 * A WebSocket to the endpoint keeps the daemon from its idle exit while VS Code runs, and tells
 * when the daemon stops, so that the extension starts it again.
 *
 * Off: remove the registration, write `enabled: false` to `ahp.json`, and remove what zycode
 * added to the user settings. A daemon that runs keeps its endpoint until it stops.
 *
 * The start folder (`ahp-folder.json`): VS Code's Agents window does not carry a local folder over
 * to a remote agent host, and its folder picker for zycode starts in the host's
 * `defaultDirectory`. So an editor window with the focus records its local folder there, and the
 * command "Choose the folder for the Agents window" records a folder from the system's folder
 * dialog. The last one wins. The daemon reads it when the Agents window connects.
 *
 * A remote window (Remote-SSH, WSL, a dev container): the extension runs on the remote machine,
 * where a daemon would listen on that machine's loopback. That case is not built or tested, so
 * there the controller writes nothing and starts nothing (decision of the user, 2026-12-07; the
 * setting has `machine` scope, so a remote window does not take the local value anyway).
 */

import {
  AGENT_HOST_NAME,
  REMOTE_AGENT_HOSTS_SETTING,
  SYNC_IGNORED_SETTINGS,
  type AhpEndpoint,
  type EnsureOptions,
  type EnsureResult,
  type RemoteAgentHostEntry,
  daemonAgentEnv,
  endpointUrl,
  ensureEndpoint,
  hasHostEntry,
  hostAddress,
  probeDaemon,
  readStartFolder,
  resolveDaemonCommand,
  withHostEntry,
  withIgnoredSetting,
  withoutHostEntry,
  withoutIgnoredSetting,
  writeOptIn,
  writeStartFolder,
} from "./agent-host.js";
import type { Logger } from "./host.js";

/** Keys in the extension's global state (shared by all windows). */
export const STATE_KEYS = {
  /** zycode wrote `enabled: true` to `ahp.json`. */
  optIn: "zycode.agentsWindow.optInWritten",
  /** The address of the `chat.remoteAgentHosts` entry that zycode wrote. */
  entry: "zycode.agentsWindow.settingsEntry",
  /** zycode added `chat.remoteAgentHosts` to `settingsSync.ignoredSettings`. */
  syncIgnore: "zycode.agentsWindow.addedSyncIgnore",
  /** The user said no to the settings entry. The command asks again. */
  declined: "zycode.agentsWindow.declined",
} as const;

export const ADD_ENTRY = "Add to settings";
export const SHOW_LOG = "Show log";
export const RELOAD_WINDOW = "Reload window";

export interface AgentsWindowSettings {
  enabled: boolean;
  daemonPath: string;
  agentPath: string;
  agentArgs: string[];
}

export interface KeepAlive {
  close(): void;
}

export interface AgentsWindowDeps {
  log: Logger;
  extensionPath: string;
  platform: NodeJS.Platform;
  settings(): AgentsWindowSettings;
  /** The zycode home (`<home>/daemon` holds the daemon's files). */
  home(): string;
  exists(file: string): boolean;
  state: {
    get<T>(key: string): T | undefined;
    update(key: string, value: unknown): PromiseLike<void>;
  };
  /** The proposed API, or `undefined` when this VS Code does not let zycode use it. */
  register(host: RemoteAgentHostEntry): { dispose(): void } | undefined;
  /**
   * Whether this window has the setting `chat.remoteAgentHosts`. VS Code 1.149 registers it only in
   * the Agents window; an editor window cannot write it ("not a registered configuration").
   * Missing means yes.
   */
  hostsSettingHere?(): boolean;
  /** The user's own value of a setting (user settings, not the folder's). */
  readUserSetting(key: string): unknown;
  writeUserSetting(key: string, value: unknown): Promise<void>;
  /** A modal question. Returns the chosen button. */
  ask(message: string, detail: string, ...buttons: string[]): Promise<string | undefined>;
  notify(level: "info" | "warn" | "error", message: string, ...buttons: string[]): Promise<string | undefined>;
  showLog(): void;
  /** Whether this window has the focus: only the focused window asks. */
  focused(): boolean;
  /** `vscode.env.remoteName`: set in a remote window (`ssh-remote`, `wsl`, ...). Missing means local. */
  remoteName?(): string | undefined;
  /** Open a WebSocket to the endpoint; `onClose` when it closes or cannot open. */
  openSocket?(url: string, onOpen: () => void, onClose: () => void): KeepAlive | undefined;
  ensure?(options: EnsureOptions): Promise<EnsureResult>;
  setTimer?(callback: () => void, ms: number): { dispose(): void };
  /**
   * The local folder of this editor window (the first `file:` workspace folder). `undefined` in
   * the Agents window, whose folders are its sessions', and in a window with no local folder.
   */
  windowFolder?(): string | undefined;
  /** The system's folder dialog, starting in `start`. Returns the chosen local folder. */
  pickFolder?(start: string | undefined): Promise<string | undefined>;
  /** Reload this window (offered in the Agents window, so that it connects to zycode again). */
  reloadWindow?(): void;
}

const FIRST_RETRY_MS = 2_000;
const MAX_RETRY_MS = 60_000;
const NO_AHP_POLL_MS = 30_000;

export class AgentsWindow {
  private registration: { dispose(): void } | undefined;
  private registered: RemoteAgentHostEntry | undefined;
  private socket: KeepAlive | undefined;
  private timer: { dispose(): void } | undefined;
  private retryMs = FIRST_RETRY_MS;
  private lastProblem: string | undefined;
  private pendingOffer = false;
  private notedNoHostsSetting = false;
  private running: Promise<void> | undefined;
  private again = false;
  private fromCommandAgain = false;
  private disposed = false;

  constructor(private readonly deps: AgentsWindowDeps) {}

  /** The entry of the host that this window gave VS Code, if any. */
  get host(): RemoteAgentHostEntry | undefined {
    return this.registered;
  }

  /** Bring everything in line with the setting. Calls do not overlap; a call while one runs runs again after it. */
  refresh(fromCommand = false): Promise<void> {
    if (this.running) {
      this.again = true;
      this.fromCommandAgain ||= fromCommand;
      return this.running;
    }
    this.running = (async () => {
      try {
        let command = fromCommand;
        do {
          this.again = false;
          await this.apply(command);
          command = this.fromCommandAgain;
          this.fromCommandAgain = false;
        } while (this.again && !this.disposed);
      } finally {
        this.running = undefined;
      }
    })();
    return this.running;
  }

  /** The window got the focus: a question that waited for it is asked now. */
  onFocus(): void {
    this.rememberWindowFolder();
    if (this.pendingOffer) void this.refresh();
  }

  /**
   * The local folder of this editor window becomes the start folder of the Agents window's
   * folder picker for zycode. Only while the setting is on, in a local window that has the focus
   * (so the window the user worked in last wins).
   */
  rememberWindowFolder(): void {
    if (this.disposed || this.deps.remoteName?.() || !this.deps.settings().enabled || !this.deps.focused()) return;
    const folder = this.deps.windowFolder?.();
    if (folder) this.recordStartFolder(folder);
  }

  /**
   * The command "Choose the folder for the Agents window": the system's folder dialog, and the
   * chosen folder becomes the start folder. VS Code reads the start folder when it connects to
   * the host, so in the Agents window the command offers to reload it.
   */
  async chooseFolder(): Promise<void> {
    const remote = this.deps.remoteName?.();
    if (remote) {
      void this.deps.notify(
        "info",
        `zycode: the Agents window can use zycode from a local window only. This window runs on a remote machine (${remote}).`,
      );
      return;
    }
    if (!this.deps.settings().enabled) {
      void this.deps.notify("info", 'zycode: zycode is not in the Agents window. Run "zycode: Use zycode in the Agents window" first.');
      return;
    }
    if (!this.deps.pickFolder) return;
    const home = this.deps.home();
    const folder = await this.deps.pickFolder(readStartFolder(home) ?? this.deps.windowFolder?.());
    if (!folder || this.disposed) return;
    if (!this.recordStartFolder(folder)) {
      void this.deps.notify("error", `zycode: could not record the folder in ${home}/daemon.`, SHOW_LOG).then((choice) => {
        if (choice === SHOW_LOG) this.deps.showLog();
      });
      return;
    }
    if (this.hostsSettingHere() && this.deps.reloadWindow) {
      const choice = await this.deps.notify(
        "info",
        `zycode: the Agents window's folder picker for zycode starts in ${folder} after the Agents window connects to zycode again. Reload the Agents window now?`,
        RELOAD_WINDOW,
      );
      if (choice === RELOAD_WINDOW) this.deps.reloadWindow();
      return;
    }
    void this.deps.notify(
      "info",
      `zycode: the Agents window's folder picker for zycode starts in ${folder} the next time the Agents window connects to zycode (open it, or reload it if it is open).`,
    );
  }

  /** Write the start folder. Returns `false` when it could not be written. */
  private recordStartFolder(folder: string): boolean {
    try {
      if (writeStartFolder(this.deps.home(), folder)) this.deps.log.info(`Agents window: the folder picker starts in ${folder}`);
      return true;
    } catch (error) {
      this.deps.log.warn(`Agents window: could not record the start folder: ${message(error)}`);
      return false;
    }
  }

  dispose(): void {
    this.disposed = true;
    this.clearTimer();
    this.drop();
  }

  private async apply(fromCommand: boolean): Promise<void> {
    if (this.disposed) return;
    const settings = this.deps.settings();
    const remote = this.deps.remoteName?.();
    if (remote) {
      // Not even the clean-up of turnOff(): the files and settings of this extension's state
      // belong to the local machine, and this extension host runs on another one.
      if (settings.enabled || fromCommand) {
        if (fromCommand) this.lastProblem = undefined;
        this.problem(
          `zycode: the Agents window can use zycode from a local window only. This window runs on a remote machine (${remote}), so zycode starts no daemon here and changes nothing.`,
          "info",
        );
      }
      return;
    }
    if (!settings.enabled) {
      await this.turnOff();
      return;
    }
    const home = this.deps.home();
    try {
      writeOptIn(home, true);
      await this.deps.state.update(STATE_KEYS.optIn, true);
    } catch (error) {
      this.problem(`zycode: could not write the opt-in file in ${home}/daemon: ${message(error)}`);
      return;
    }
    this.rememberWindowFolder();

    let result: EnsureResult;
    const probe = probeDaemon(home);
    if (probe.kind === "ready") {
      result = { kind: "ready", endpoint: probe.endpoint, started: false };
    } else if (probe.kind === "no-ahp") {
      result = { kind: "no-ahp", pid: probe.pid };
    } else {
      const command = resolveDaemonCommand({
        daemonPath: settings.daemonPath,
        extensionPath: this.deps.extensionPath,
        platform: this.deps.platform,
        exists: this.deps.exists,
      });
      if (!command.ok) {
        this.problem(`zycode: ${command.reason}`);
        return;
      }
      const agent = daemonAgentEnv(settings.agentPath, settings.agentArgs);
      if (agent.note) this.deps.log.warn(`Agents window: ${agent.note}`);
      this.deps.log.info(`Agents window: starting ${command.command} (${command.source})`);
      result = await (this.deps.ensure ?? ensureEndpoint)({ home, daemonCommand: command.command, extraEnv: agent.env });
    }
    if (this.disposed || !this.deps.settings().enabled) return;

    switch (result.kind) {
      case "ready":
        this.clearTimer();
        if (result.started) this.deps.log.info(`Agents window: daemon started (pid ${result.endpoint.pid})`);
        this.lastProblem = undefined;
        await this.connect(result.endpoint, fromCommand);
        return;
      case "no-ahp":
        this.drop();
        this.problem(
          `zycode: the zycode daemon that runs now (process ${result.pid}, started by the zycode app or zypi) does not serve the Agents window. It does from its next start. It stops by itself when no app, zypi or window uses it.`,
          "info",
        );
        this.schedule(NO_AHP_POLL_MS);
        return;
      case "failed":
        this.drop();
        this.problem(`zycode: the Agents window cannot use zycode. ${result.reason}`);
        return;
    }
  }

  private async connect(endpoint: AhpEndpoint, fromCommand: boolean): Promise<void> {
    const entry: RemoteAgentHostEntry = {
      name: AGENT_HOST_NAME,
      address: hostAddress(endpoint),
      connectionToken: endpoint.token,
    };
    const same =
      this.registered?.address === entry.address && this.registered.connectionToken === entry.connectionToken;
    if (!same || !this.registration) {
      this.registration?.dispose();
      this.registration = undefined;
      this.registered = undefined;
      const registration = this.deps.register(entry);
      if (registration) {
        this.registration = registration;
        this.registered = entry;
        this.deps.log.info(`Agents window: registered the host ${entry.address} with VS Code`);
      } else {
        await this.offerSettingsEntry(entry, fromCommand);
      }
    }
    if (!this.socket) this.keepAlive(endpoint);
  }

  /** The Stable fallback: the user setting `chat.remoteAgentHosts`, with the user's yes. */
  private async offerSettingsEntry(entry: RemoteAgentHostEntry, fromCommand: boolean): Promise<void> {
    const current = this.deps.readUserSetting(REMOTE_AGENT_HOSTS_SETTING);
    if (hasHostEntry(current, entry)) {
      this.registered = entry;
      this.pendingOffer = false;
      return;
    }
    if (!fromCommand && this.deps.state.get<boolean>(STATE_KEYS.declined)) return;
    if (!this.hostsSettingHere()) {
      // An editor window: only zycode in the Agents window can ask and write (it runs there too).
      if (!this.notedNoHostsSetting) {
        this.notedNoHostsSetting = true;
        this.deps.log.info("Agents window: this window has no chat.remoteAgentHosts; zycode in the Agents window adds the entry");
      }
      if (fromCommand) {
        void this.deps.notify("info", "zycode: open the Agents window. zycode asks there to add its agent host to chat.remoteAgentHosts.");
      }
      return;
    }
    if (!this.deps.focused()) {
      this.pendingOffer = true;
      return;
    }
    this.pendingOffer = false;
    const previous = this.deps.state.get<string>(STATE_KEYS.entry);
    const answer = await this.deps.ask(
      previous === undefined
        ? "Add zycode to the Agents window?"
        : "The address of zycode's agent host changed. Update its entry in your settings?",
      [
        "This VS Code does not let extensions add an agent host by themselves, so zycode can add an entry named \"zycode\" to your user setting chat.remoteAgentHosts.",
        "The entry holds the token of zycode's agent host in plain text in settings.json. With the same yes, zycode adds chat.remoteAgentHosts to settingsSync.ignoredSettings, so that Settings Sync does not copy the token to other machines.",
        "To remove both, turn off zycode.agentsWindow.enabled or run \"zycode: Stop using zycode in the Agents window\".",
      ].join("\n\n"),
      ADD_ENTRY,
    );
    if (answer !== ADD_ENTRY) {
      await this.deps.state.update(STATE_KEYS.declined, true);
      this.deps.log.info("Agents window: the user did not add the settings entry");
      return;
    }
    try {
      // Sync exclusion first: the token is never in a synced setting, not even for a moment.
      const ignored = this.deps.readUserSetting(SYNC_IGNORED_SETTINGS);
      if (!(Array.isArray(ignored) && ignored.includes(REMOTE_AGENT_HOSTS_SETTING))) {
        await this.deps.writeUserSetting(SYNC_IGNORED_SETTINGS, withIgnoredSetting(ignored, REMOTE_AGENT_HOSTS_SETTING));
        await this.deps.state.update(STATE_KEYS.syncIgnore, true);
      }
      await this.deps.writeUserSetting(
        REMOTE_AGENT_HOSTS_SETTING,
        withHostEntry(this.deps.readUserSetting(REMOTE_AGENT_HOSTS_SETTING), entry, previous),
      );
      await this.deps.state.update(STATE_KEYS.entry, entry.address);
      await this.deps.state.update(STATE_KEYS.declined, false);
      this.registered = entry;
      this.deps.log.info(`Agents window: added the host ${entry.address} to chat.remoteAgentHosts`);
      void this.deps.notify("info", "zycode: added to chat.remoteAgentHosts. Open the Agents window to use it.");
    } catch (error) {
      this.problem(`zycode: VS Code did not save the setting: ${message(error)}`);
    }
  }

  private keepAlive(endpoint: AhpEndpoint): void {
    if (!this.deps.openSocket) return;
    // The callbacks run later than this statement (openSocket never calls them at once).
    const socket: KeepAlive | undefined = this.deps.openSocket(
      endpointUrl(endpoint),
      () => {
        this.retryMs = FIRST_RETRY_MS;
      },
      () => {
        if (this.socket !== socket) return;
        this.socket = undefined;
        if (this.disposed) return;
        this.deps.log.info(`Agents window: the connection to the daemon closed; checking again in ${this.retryMs} ms`);
        this.schedule(this.retryMs);
        this.retryMs = Math.min(this.retryMs * 2, MAX_RETRY_MS);
      },
    );
    this.socket = socket;
  }

  private async turnOff(): Promise<void> {
    this.clearTimer();
    this.drop();
    this.pendingOffer = false;
    this.lastProblem = undefined;
    const state = this.deps.state;
    if (state.get<boolean>(STATE_KEYS.optIn)) {
      try {
        writeOptIn(this.deps.home(), false);
      } catch (error) {
        this.deps.log.warn(`Agents window: could not write the opt-in file: ${message(error)}`);
      }
      await state.update(STATE_KEYS.optIn, false);
    }
    try {
      const entry = state.get<string>(STATE_KEYS.entry);
      if (entry !== undefined && this.hostsSettingHere()) {
        await this.deps.writeUserSetting(
          REMOTE_AGENT_HOSTS_SETTING,
          withoutHostEntry(this.deps.readUserSetting(REMOTE_AGENT_HOSTS_SETTING), entry),
        );
        await state.update(STATE_KEYS.entry, undefined);
        this.deps.log.info("Agents window: removed the host from chat.remoteAgentHosts");
      }
      if (state.get<boolean>(STATE_KEYS.syncIgnore)) {
        await this.deps.writeUserSetting(
          SYNC_IGNORED_SETTINGS,
          withoutIgnoredSetting(this.deps.readUserSetting(SYNC_IGNORED_SETTINGS), REMOTE_AGENT_HOSTS_SETTING),
        );
        await state.update(STATE_KEYS.syncIgnore, false);
      }
    } catch (error) {
      this.problem(`zycode: VS Code did not save the setting: ${message(error)}`);
    }
    await state.update(STATE_KEYS.declined, false);
  }

  private hostsSettingHere(): boolean {
    return this.deps.hostsSettingHere?.() ?? true;
  }

  private drop(): void {
    this.registration?.dispose();
    this.registration = undefined;
    this.registered = undefined;
    const socket = this.socket;
    this.socket = undefined;
    socket?.close();
  }

  private schedule(ms: number): void {
    this.clearTimer();
    const setTimer =
      this.deps.setTimer ??
      ((callback: () => void, delay: number) => {
        const handle = setTimeout(callback, delay);
        return { dispose: () => clearTimeout(handle) };
      });
    this.timer = setTimer(() => {
      this.timer = undefined;
      void this.refresh();
    }, ms);
  }

  private clearTimer(): void {
    this.timer?.dispose();
    this.timer = undefined;
  }

  /** Log every problem; show each one once until something changes. */
  private problem(text: string, level: "info" | "error" = "error"): void {
    if (level === "error") this.deps.log.error(text);
    else this.deps.log.info(text);
    if (this.lastProblem === text) return;
    this.lastProblem = text;
    void this.deps.notify(level, text, ...(level === "error" ? [SHOW_LOG] : [])).then((choice) => {
      if (choice === SHOW_LOG) this.deps.showLog();
    });
  }
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * A WebSocket (Node 22 in VS Code) to the endpoint. The URL holds the token: never log it.
 * `onClose` runs once: when the socket closes, or when it is not open after `connectTimeoutMs`
 * (a socket whose daemon stops during the handshake can stay "connecting" with no event).
 */
export function openSocket(
  url: string,
  onOpen: () => void,
  onClose: () => void,
  connectTimeoutMs = 10_000,
): KeepAlive | undefined {
  if (typeof WebSocket !== "function") return undefined;
  let closed = false;
  const closeOnce = () => {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    onClose();
  };
  let socket: WebSocket;
  try {
    socket = new WebSocket(url);
  } catch {
    queueMicrotask(onClose);
    return undefined;
  }
  const timer = setTimeout(() => {
    if (socket.readyState === WebSocket.OPEN) return;
    try {
      socket.close();
    } catch {
      // Closing a socket that never opened can throw; the close below is what counts.
    }
    closeOnce();
  }, connectTimeoutMs);
  socket.onopen = () => {
    clearTimeout(timer);
    if (!closed) onOpen();
  };
  socket.onerror = () => undefined;
  socket.onclose = () => closeOnce();
  return {
    close: () => {
      closed = true;
      clearTimeout(timer);
      socket.close();
    },
  };
}

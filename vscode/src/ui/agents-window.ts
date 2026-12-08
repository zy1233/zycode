import fs from "node:fs";

import * as vscode from "vscode";

import { REMOTE_AGENT_HOSTS_SETTING, type RemoteAgentHostEntry } from "../core/agent-host.js";
import { AgentsWindow, type AgentsWindowSettings, openSocket } from "../core/agents-window.js";
import { resolveAgentHome } from "../core/first-run.js";
import type { Logger } from "../core/host.js";

export const AGENTS_WINDOW_SETTING = "agentsWindow.enabled";

type RegisterRemoteAgentHost = (host: RemoteAgentHostEntry) => vscode.Disposable;

/**
 * The proposed API `vscode.chat.registerRemoteAgentHost` (`vscode.proposed.remoteAgentHost.d.ts`).
 * VS Code defines the function also where zycode may not use it, and then the call throws, so a
 * throw means "not available" and the caller falls back to the user setting.
 */
function registerWithApi(log: Logger, host: RemoteAgentHostEntry): vscode.Disposable | undefined {
  const chat = (vscode as unknown as { chat?: { registerRemoteAgentHost?: RegisterRemoteAgentHost } }).chat;
  const register = chat?.registerRemoteAgentHost;
  if (typeof register !== "function") return undefined;
  try {
    return register.call(chat, host);
  } catch (error) {
    log.info(`Agents window: registerRemoteAgentHost is not available here (${error instanceof Error ? error.message : String(error)})`);
    return undefined;
  }
}

function settings(): AgentsWindowSettings {
  const config = vscode.workspace.getConfiguration("zycode");
  return {
    enabled: config.get<boolean>(AGENTS_WINDOW_SETTING, false) === true,
    daemonPath: config.get<string>("daemonPath", ""),
    agentPath: config.get<string>("agentPath", ""),
    agentArgs: config.get<string[]>("agentArgs", []).filter((arg) => typeof arg === "string"),
  };
}

/** VS Code 1.149 registers `chat.remoteAgentHosts` only in the Agents window (default `[]`). */
function inAgentsWindow(): boolean {
  return vscode.workspace.getConfiguration().inspect(REMOTE_AGENT_HOSTS_SETTING)?.defaultValue !== undefined;
}

/** Path B with the `vscode` module. */
export function createAgentsWindow(context: vscode.ExtensionContext, log: Logger, showLog: () => void): AgentsWindow {
  const window = new AgentsWindow({
    log,
    extensionPath: context.extensionPath,
    platform: process.platform,
    settings,
    home: () => resolveAgentHome().readPath,
    exists: (file) => {
      try {
        return fs.statSync(file).isFile();
      } catch {
        return false;
      }
    },
    state: context.globalState,
    register: (host) => registerWithApi(log, host),
    // A registered setting has a default (`[]`); in an editor window of VS Code 1.149 it has none.
    hostsSettingHere: inAgentsWindow,
    readUserSetting: (key) => vscode.workspace.getConfiguration().inspect(key)?.globalValue,
    writeUserSetting: async (key, value) => {
      await vscode.workspace.getConfiguration().update(key, value, vscode.ConfigurationTarget.Global);
    },
    ask: async (message, detail, ...buttons) => await vscode.window.showWarningMessage(message, { modal: true, detail }, ...buttons),
    notify: async (level, text, ...buttons) => {
      if (level === "error") return await vscode.window.showErrorMessage(text, ...buttons);
      if (level === "warn") return await vscode.window.showWarningMessage(text, ...buttons);
      return await vscode.window.showInformationMessage(text, ...buttons);
    },
    showLog,
    focused: () => vscode.window.state?.focused !== false,
    remoteName: () => vscode.env.remoteName,
    openSocket,
    windowFolder: () =>
      inAgentsWindow() ? undefined : vscode.workspace.workspaceFolders?.find((folder) => folder.uri.scheme === "file")?.uri.fsPath,
    pickFolder: async (start) => {
      const picked = await vscode.window.showOpenDialog({
        canSelectFiles: false,
        canSelectFolders: true,
        canSelectMany: false,
        title: "Folder for zycode in the Agents window",
        openLabel: "Use this folder",
        ...(start ? { defaultUri: vscode.Uri.file(start) } : {}),
      });
      const uri = picked?.[0];
      return uri?.scheme === "file" ? uri.fsPath : undefined;
    },
    reloadWindow: () => void vscode.commands.executeCommand("workbench.action.reloadWindow"),
  });
  context.subscriptions.push(
    { dispose: () => window.dispose() },
    vscode.window.onDidChangeWindowState((state) => {
      if (state.focused) window.onFocus();
    }),
    vscode.workspace.onDidChangeWorkspaceFolders(() => window.rememberWindowFolder()),
    vscode.commands.registerCommand("zycode.chooseAgentsWindowFolder", async () => {
      await window.chooseFolder();
    }),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (
        event.affectsConfiguration(`zycode.${AGENTS_WINDOW_SETTING}`) ||
        (settings().enabled && event.affectsConfiguration("zycode.daemonPath"))
      ) {
        void window.refresh();
      }
    }),
    vscode.commands.registerCommand("zycode.connectAgentsWindow", async () => {
      // A remote window starts nothing (core/agents-window.ts), and where VS Code writes a
      // machine setting from there is not tested: the command only says why, and writes nothing.
      if (vscode.env.remoteName) {
        await window.refresh(true);
        return;
      }
      const config = vscode.workspace.getConfiguration("zycode");
      if (config.get<boolean>(AGENTS_WINDOW_SETTING, false) !== true) {
        // The configuration event runs the refresh too; refresh() does not overlap itself.
        await config.update(AGENTS_WINDOW_SETTING, true, vscode.ConfigurationTarget.Global);
      }
      await window.refresh(true);
    }),
    vscode.commands.registerCommand("zycode.disconnectAgentsWindow", async () => {
      if (vscode.env.remoteName) {
        await window.refresh(true);
        return;
      }
      await vscode.workspace.getConfiguration("zycode").update(AGENTS_WINDOW_SETTING, false, vscode.ConfigurationTarget.Global);
      await window.refresh();
    }),
  );
  return window;
}

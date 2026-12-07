/**
 * The clean-up that runs when the extension is uninstalled (`vscode:uninstall` in package.json;
 * review finding 21, decision of the user, 2026-12-07). VS Code runs the hook after it restarts
 * following an uninstall, as a plain Node program: no `vscode` module, no settings, no global
 * state. A disable does not run it.
 *
 * For each zycode home that has `<home>/daemon/ahp.json` (only this extension writes that file):
 * - write `enabled: false`: the next daemon start serves no AHP endpoint, also a start by the
 *   zycode app or zypi (decision D10 put the opt-in there);
 * - delete `ahp.token`: the next daemon start makes a new token, so a token that stays in the
 *   user setting `chat.remoteAgentHosts` (the Stable fallback) no longer opens the endpoint.
 * A daemon that runs keeps its endpoint and its token until it stops. The `chat.remoteAgentHosts`
 * entry stays in `settings.json`: the hook cannot change settings (the README says how to remove it).
 */

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { daemonFiles, writeOptIn } from "./agent-host.js";
import { LEGACY_DIR_NAME, ZYCODE_DIR_NAME, resolveAgentHome } from "./first-run.js";

/**
 * The homes to clean: the home of the agent's rule (`ZYCODE_HOME`, `PI_HOME`, then the default
 * folders), and both default folders. The hook's environment can differ from the one of the
 * extension host, so the default folders are always looked at.
 */
export function uninstallHomes(env: NodeJS.ProcessEnv = process.env, homeDir: string = os.homedir()): string[] {
  const homes = [
    resolveAgentHome(env, homeDir).readPath,
    path.join(homeDir, ZYCODE_DIR_NAME),
    path.join(homeDir, LEGACY_DIR_NAME),
  ];
  return [...new Set(homes.map((home) => path.resolve(home)))];
}

export interface UninstallStep {
  home: string;
  optIn: "off" | "failed";
  token: "deleted" | "none" | "failed";
}

/** Clean each home that has `ahp.json`. Never throws: an uninstall must not fail because of zycode. */
export function uninstallCleanUp(homes: string[]): UninstallStep[] {
  const steps: UninstallStep[] = [];
  for (const home of homes) {
    const files = daemonFiles(home);
    if (!fs.existsSync(files.ahpSettings)) continue;
    let optIn: UninstallStep["optIn"] = "off";
    try {
      writeOptIn(home, false);
    } catch {
      optIn = "failed";
    }
    let token: UninstallStep["token"] = "none";
    try {
      if (fs.existsSync(files.ahpToken)) {
        fs.rmSync(files.ahpToken, { force: true });
        token = "deleted";
      }
    } catch {
      token = "failed";
    }
    steps.push({ home, optIn, token });
  }
  return steps;
}

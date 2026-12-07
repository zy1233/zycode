import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";

import { daemonFiles } from "../src/core/agent-host.js";
import { uninstallCleanUp, uninstallHomes } from "../src/core/uninstall.js";
import { tempDir } from "./helpers.js";

// Review finding 21 (decision of the user, 2026-12-07): an uninstall turns the AHP opt-in off and
// makes the token in chat.remoteAgentHosts useless (the daemon makes a new one at its next start).

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const TOKEN = "cd".repeat(32);

function homeWith(files: { optIn?: string; token?: boolean }): string {
  const home = tempDir(dirs, "uninstall-home");
  const daemon = daemonFiles(home);
  mkdirSync(daemon.dir, { recursive: true });
  if (files.optIn !== undefined) writeFileSync(daemon.ahpSettings, files.optIn);
  if (files.token) writeFileSync(daemon.ahpToken, `${TOKEN}\n`);
  return home;
}

describe("uninstall clean-up", () => {
  it("turns the opt-in off, keeps the other keys of ahp.json, and deletes the token", () => {
    const home = homeWith({ optIn: JSON.stringify({ enabled: true, port: 40563 }), token: true });
    expect(uninstallCleanUp([home])).toEqual([{ home, optIn: "off", token: "deleted" }]);
    const files = daemonFiles(home);
    expect(JSON.parse(readFileSync(files.ahpSettings, "utf8"))).toEqual({ enabled: false, port: 40563 });
    expect(existsSync(files.ahpToken)).toBe(false);
  });

  it("also deletes the token when the opt-in is already off", () => {
    // Turning the setting off outside the Agents window can leave the settings entry with its token.
    const home = homeWith({ optIn: JSON.stringify({ enabled: false }), token: true });
    expect(uninstallCleanUp([home])).toEqual([{ home, optIn: "off", token: "deleted" }]);
    expect(existsSync(daemonFiles(home).ahpToken)).toBe(false);
  });

  it("does nothing in a home that has no ahp.json", () => {
    // Only this extension writes ahp.json: a home without it was never served to the Agents window.
    const home = homeWith({ token: true });
    const bare = tempDir(dirs, "uninstall-bare");
    expect(uninstallCleanUp([home, bare])).toEqual([]);
    expect(readFileSync(daemonFiles(home).ahpToken, "utf8")).toBe(`${TOKEN}\n`);
    expect(existsSync(daemonFiles(bare).dir)).toBe(false);
  });

  it("looks at the home of the agent's rule and at both default folders", () => {
    const user = tempDir(dirs, "uninstall-user");
    expect(uninstallHomes({}, user)).toEqual([path.join(user, ".zycode"), path.join(user, ".pi-python")]);
    const custom = path.join(user, "custom");
    expect(uninstallHomes({ ZYCODE_HOME: custom }, user)).toEqual([custom, path.join(user, ".zycode"), path.join(user, ".pi-python")]);
  });

  it("runs as the hook that package.json names, from the built file", () => {
    const manifest = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
    expect(manifest.scripts["vscode:uninstall"]).toBe("node ./dist/uninstall.js");
    expect(readFileSync(path.join(root, ".vscodeignore"), "utf8")).toContain("!dist/uninstall.js");
    // test/global-setup.ts builds dist/. The hook gets no ZYCODE_HOME here: the default folder.
    const user = tempDir(dirs, "uninstall-hook");
    const home = path.join(user, ".zycode");
    const daemon = daemonFiles(home);
    mkdirSync(daemon.dir, { recursive: true });
    writeFileSync(daemon.ahpSettings, JSON.stringify({ enabled: true }));
    writeFileSync(daemon.ahpToken, `${TOKEN}\n`);
    const env: NodeJS.ProcessEnv = { ...process.env, HOME: user, USERPROFILE: user };
    delete env.ZYCODE_HOME;
    delete env.PI_HOME;
    const result = spawnSync(process.execPath, [path.join(root, "dist", "uninstall.js")], { env, encoding: "utf8" });
    expect(result.status).toBe(0);
    expect(JSON.parse(readFileSync(daemon.ahpSettings, "utf8"))).toEqual({ enabled: false });
    expect(existsSync(daemon.ahpToken)).toBe(false);
    expect(result.stdout).toContain("ahp.token deleted");
  });
});

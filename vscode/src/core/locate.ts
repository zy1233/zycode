import { chmod, stat } from "node:fs/promises";
import path from "node:path";

export type AgentSource = "setting" | "bundled";

/** The values of `zycode.engine`: the two agents that a VSIX has. */
export type EngineName = "python" | "rust";

export interface AgentCommand {
  command: string;
  args: string[];
  source: AgentSource;
  /** Set for the bundled `pi-rust`. It has no `--setup`: the setup runs with the Python agent. */
  engine?: "rust";
}

export type ResolveResult = { ok: true; command: AgentCommand } | { ok: false; reason: string };

export function bundledBinaryName(platform: NodeJS.Platform, engine: EngineName = "python"): string {
  const name = engine === "rust" ? "pi-rust" : "zycode-agent";
  return platform === "win32" ? `${name}.exe` : name;
}

function pathFlavour(platform: NodeJS.Platform): path.PlatformPath {
  return platform === "win32" ? path.win32 : path.posix;
}

/**
 * Which program to start: `zycode.agentPath`, then the bundled program of `zycode.engine`. Nothing
 * else: the extension does not search `PATH` for a program the user did not name.
 */
export function resolveAgentCommand(input: {
  agentPath: string;
  agentArgs: string[];
  engine?: EngineName;
  extensionPath: string;
  platform: NodeJS.Platform;
  exists: (file: string) => boolean;
}): ResolveResult {
  const flavour = pathFlavour(input.platform);
  const configured = input.agentPath.trim();
  if (configured !== "") {
    const hasFolderPart = configured.includes("/") || configured.includes("\\");
    if (hasFolderPart && !flavour.isAbsolute(configured)) {
      return {
        ok: false,
        reason: `zycode.agentPath is a relative path (${configured}). Use an absolute path, or a program name that is found on PATH.`,
      };
    }
    return { ok: true, command: { command: configured, args: [...input.agentArgs], source: "setting" } };
  }
  const rust = input.engine === "rust";
  const bundled = flavour.join(input.extensionPath, "bin", bundledBinaryName(input.platform, input.engine));
  if (input.exists(bundled)) {
    return { ok: true, command: { command: bundled, args: [], source: "bundled", ...(rust ? { engine: "rust" } : {}) } };
  }
  if (rust) {
    return {
      ok: false,
      reason: "This copy of zycode has no bundled Rust agent (pi-rust). Set zycode.engine to python, or set zycode.agentPath to a pi-rust program.",
    };
  }
  return {
    ok: false,
    reason:
      "This copy of zycode has no bundled agent for this platform. Set zycode.agentPath to a zycode agent program (for a Python install: path python, arguments -m pi_agent_cli).",
  };
}

/**
 * A VSIX installed by VS Code can lose the exec bit, so the bundled binary gets mode 0755 before
 * it starts. An error here is not fatal: the start then shows the real error.
 * Returns the problem text, or `undefined`.
 */
export async function prepareBundledBinary(file: string, platform: NodeJS.Platform): Promise<string | undefined> {
  if (platform === "win32") return undefined;
  try {
    await chmod(file, 0o755);
  } catch (error) {
    return `Could not set the exec bit on ${file}: ${error instanceof Error ? error.message : String(error)}`;
  }
  const frozenChild = path.posix.join(
    path.posix.dirname(file),
    "_internal",
    "pi_agent_core",
    "sandbox",
    "frozen-child",
    "pi-sandbox-child",
  );
  try {
    await chmod(frozenChild, 0o755);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
      return `Could not set the exec bit on ${frozenChild}: ${error instanceof Error ? error.message : String(error)}`;
    }
  }
  return undefined;
}

export async function fileExists(file: string): Promise<boolean> {
  try {
    return (await stat(file)).isFile();
  } catch {
    return false;
  }
}

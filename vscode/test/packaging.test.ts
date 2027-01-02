import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { describe, expect, it } from "vitest";

import { TARGETS, loadAssets, readSingleTarGzFile, readTarGzEntries, readZip } from "../scripts/lib.mjs";
import { bundledPackages, daemonCrates } from "../scripts/notices.mjs";
import { pinnedAssets } from "../scripts/pin-agent.mjs";

function tarEntry(name: string, type: string, data: Buffer, mode = 0o755): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0, "utf8");
  header.write(mode.toString(8).padStart(7, "0"), 100, "ascii");
  header.write(data.length.toString(8).padStart(11, "0"), 124, "ascii");
  header.write(type, 156, "ascii");
  const padded = Buffer.alloc(Math.ceil(data.length / 512) * 512);
  data.copy(padded);
  return Buffer.concat([header, padded]);
}

function tarGz(...entries: Buffer[]): Buffer {
  return gzipSync(Buffer.concat([...entries, Buffer.alloc(1024)]));
}

function storedZip(name: string, data: Buffer, unixMode: number): Buffer {
  const nameBytes = Buffer.from(name);
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  local.writeUInt32LE(data.length, 18);
  local.writeUInt32LE(data.length, 22);
  local.writeUInt16LE(nameBytes.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  central.writeUInt16LE((3 << 8) | 20, 4);
  central.writeUInt32LE(data.length, 20);
  central.writeUInt32LE(data.length, 24);
  central.writeUInt16LE(nameBytes.length, 28);
  central.writeUInt32LE((unixMode << 16) >>> 0, 38);
  const centralOffset = local.length + nameBytes.length + data.length;
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(1, 8);
  eocd.writeUInt16LE(1, 10);
  eocd.writeUInt32LE(central.length + nameBytes.length, 12);
  eocd.writeUInt32LE(centralOffset, 16);
  return Buffer.concat([local, nameBytes, data, central, nameBytes, eocd]);
}

describe("agent-assets.json", () => {
  const assets = loadAssets();

  it("pins one archive with a sha256 for each of the five targets", () => {
    expect(Object.keys(assets.targets).sort()).toEqual([...TARGETS].sort());
    for (const [target, entry] of Object.entries(assets.targets)) {
      expect(entry.sha256, target).toMatch(/^[0-9a-f]{64}$/);
      expect(entry.size, target).toBeGreaterThan(1_000_000);
      expect(entry.asset, target).toContain(assets.version);
      expect(entry.program, target).toBe(target.startsWith("win32") ? "zycode-agent.exe" : "zycode-agent");
    }
  });

  it("names the same agent version in the Python pin and the tag", () => {
    expect(assets.tag).toBe(`v${assets.version}`);
    expect(assets.pythonPackages).toContain(`pi-agent-cli-lc==${assets.version}`);
  });

  it("is the version that package.json states", () => {
    const manifest = JSON.parse(readFileSync(path.join(__dirname, "..", "package.json"), "utf8"));
    expect(manifest.zycodeAgentVersion).toBe(assets.version);
  });
});

describe("pin-agent (the agent pins of a release)", () => {
  const current = {
    version: "1.2.0",
    tag: "v1.2.0",
    repository: "zy1233/zycode",
    pythonPackages: ["pi-agent-cli-lc==1.2.0", "pi-mcp-py==1.2.0"],
    targets: {
      "linux-x64": { asset: "zycode-agent-linux-x86_64-1.2.0.tar.gz", size: 1, sha256: "a".repeat(64), program: "zycode-agent" },
      "win32-x64": { asset: "zycode-agent-windows-x86_64-1.2.0.zip", size: 2, sha256: "b".repeat(64), program: "zycode-agent.exe" },
    },
  };

  it("takes the names, sizes and sha256 of the release, and moves the tag and the Python pins", () => {
    const next = pinnedAssets(current, "1.3.0", [
      { name: "zycode-agent-linux-x86_64-1.3.0.tar.gz", size: 70_000_000, sha256: "c".repeat(64) },
      { name: "zycode-agent-windows-x86_64-1.3.0.zip", size: 40_000_000, sha256: "d".repeat(64) },
      { name: "zycode-linux-x86_64-1.3.0.tar.gz", size: 5, sha256: "e".repeat(64) },
    ]);
    expect(next.version).toBe("1.3.0");
    expect(next.tag).toBe("v1.3.0");
    expect(next.pythonPackages).toEqual(["pi-agent-cli-lc==1.3.0", "pi-mcp-py==1.3.0"]);
    expect(next.targets["linux-x64"]).toEqual({ asset: "zycode-agent-linux-x86_64-1.3.0.tar.gz", size: 70_000_000, sha256: "c".repeat(64), program: "zycode-agent" });
    expect(next.targets["win32-x64"]?.program).toBe("zycode-agent.exe");
  });

  it("pins no daemon for a release whose daemon serves no AHP (1.3.0 and before)", () => {
    const next = pinnedAssets(current, "1.3.0", [
      { name: "zycode-agent-linux-x86_64-1.3.0.tar.gz", size: 1, sha256: "c".repeat(64) },
      { name: "zycode-agent-windows-x86_64-1.3.0.zip", size: 2, sha256: "d".repeat(64) },
      { name: "zycode-daemon-linux-x86_64", size: 3, sha256: "e".repeat(64) },
    ]);
    expect(next.targets["linux-x64"]?.daemon).toBeUndefined();
  });

  it("pins the daemon of a later release next to the agent (decision D8)", () => {
    const withMac = {
      ...current,
      targets: {
        ...current.targets,
        "darwin-x64": { asset: "zycode-agent-darwin-x86_64-1.2.0.tar.gz", size: 3, sha256: "f".repeat(64), program: "zycode-agent" },
      },
    };
    const release = [
      { name: "zycode-agent-linux-x86_64-1.4.0.tar.gz", size: 1, sha256: "c".repeat(64) },
      { name: "zycode-agent-windows-x86_64-1.4.0.zip", size: 2, sha256: "d".repeat(64) },
      { name: "zycode-agent-darwin-x86_64-1.4.0.tar.gz", size: 3, sha256: "1".repeat(64) },
      { name: "zycode-daemon-linux-x86_64", size: 10, sha256: "e".repeat(64) },
      { name: "zycode-daemon-windows-x86_64.exe", size: 11, sha256: "2".repeat(64) },
      { name: "zycode-daemon-macos-x86_64", size: 12, sha256: "3".repeat(64) },
    ];
    const next = pinnedAssets(withMac, "1.4.0", release);
    expect(next.targets["linux-x64"]?.daemon).toEqual({ asset: "zycode-daemon-linux-x86_64", size: 10, sha256: "e".repeat(64), program: "zycode-daemon" });
    expect(next.targets["win32-x64"]?.daemon?.program).toBe("zycode-daemon.exe");
    // Intel Mac has its daemon too (release.yml builds macos-x86_64).
    expect(next.targets["darwin-x64"]?.daemon).toEqual({ asset: "zycode-daemon-macos-x86_64", size: 12, sha256: "3".repeat(64), program: "zycode-daemon" });
    expect(() => pinnedAssets(withMac, "1.4.0", release.filter((a) => a.name !== "zycode-daemon-macos-x86_64"))).toThrow(/zycode-daemon-macos-x86_64/);
    expect(() => pinnedAssets(withMac, "1.4.0", release.filter((a) => a.name !== "zycode-daemon-linux-x86_64"))).toThrow(/zycode-daemon-linux-x86_64/);
  });

  it("pins pi-rust from the release after 1.10.0 (zycode.engine = rust)", () => {
    const release = (version: string) => [
      { name: `zycode-agent-linux-x86_64-${version}.tar.gz`, size: 1, sha256: "c".repeat(64) },
      { name: `zycode-agent-windows-x86_64-${version}.zip`, size: 2, sha256: "d".repeat(64) },
      { name: "zycode-daemon-linux-x86_64", size: 10, sha256: "e".repeat(64) },
      { name: "zycode-daemon-windows-x86_64.exe", size: 11, sha256: "2".repeat(64) },
      { name: "pi-rust-linux-x86_64", size: 12, sha256: "3".repeat(64) },
      { name: "pi-rust-windows-x86_64.exe", size: 13, sha256: "4".repeat(64) },
    ];
    expect(pinnedAssets(current, "1.10.0", release("1.10.0")).targets["linux-x64"]?.rust).toBeUndefined();
    const next = pinnedAssets(current, "1.11.0", release("1.11.0"));
    expect(next.targets["linux-x64"]?.rust).toEqual({ asset: "pi-rust-linux-x86_64", size: 12, sha256: "3".repeat(64), program: "pi-rust" });
    expect(next.targets["win32-x64"]?.rust?.program).toBe("pi-rust.exe");
    expect(next.targets["win32-x64"]?.daemon?.program).toBe("zycode-daemon.exe");
    expect(() => pinnedAssets(current, "1.11.0", release("1.11.0").filter((a) => a.name !== "pi-rust-linux-x86_64"))).toThrow(/pi-rust-linux-x86_64/);
  });

  it("refuses a release that lacks the archive of a target", () => {
    expect(() => pinnedAssets(current, "1.3.0", [{ name: "zycode-agent-linux-x86_64-1.3.0.tar.gz", size: 1, sha256: "c".repeat(64) }])).toThrow(
      /zycode-agent-windows-x86_64-1\.3\.0\.zip/,
    );
  });
});

describe("archive readers", () => {
  it("reads the one file of a tar.gz and skips PAX headers and folders", () => {
    const archive = tarGz(
      tarEntry("././@PaxHeader", "x", Buffer.from("30 mtime=1\n")),
      tarEntry("bin/", "5", Buffer.alloc(0)),
      tarEntry("zycode-agent", "0", Buffer.from("program"), 0o755),
    );
    const file = readSingleTarGzFile(archive);
    expect(file.name).toBe("zycode-agent");
    expect(file.mode & 0o111).not.toBe(0);
    expect(file.data.toString()).toBe("program");
  });

  it("refuses a tar.gz with a link, or with two files", () => {
    expect(() => readSingleTarGzFile(tarGz(tarEntry("a", "2", Buffer.alloc(0))))).toThrow(/entry type/);
    expect(() =>
      readSingleTarGzFile(tarGz(tarEntry("a", "0", Buffer.from("1")), tarEntry("b", "0", Buffer.from("2")))),
    ).toThrow(/one file/);
  });

  it("reads a stored zip entry with its Unix mode", () => {
    const entries = readZip(storedZip("zycode-agent.exe", Buffer.from("MZ"), 0o100755));
    expect(entries).toHaveLength(1);
    expect(entries[0]?.name).toBe("zycode-agent.exe");
    expect((entries[0]?.mode ?? 0) & 0o111).not.toBe(0);
    expect(entries[0]?.read().toString()).toBe("MZ");
  });

  it("refuses data that is not a zip file", () => {
    expect(() => readZip(Buffer.from("not a zip file at all, just text"))).toThrow(/not a zip/);
  });
});

function paxPathRecord(longPath: string): Buffer {
  const rest = ` path=${longPath}\n`;
  let total = Buffer.byteLength(rest) + 1;
  while (Buffer.byteLength(`${total}${rest}`) !== total) {
    total = Buffer.byteLength(`${total}${rest}`);
  }
  return Buffer.from(`${total}${rest}`, "utf8");
}

function ustarPrefixedEntry(prefix: string, name: string, data: Buffer, mode = 0o644): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0, "utf8");
  header.write(mode.toString(8).padStart(7, "0"), 100, "ascii");
  header.write(data.length.toString(8).padStart(11, "0"), 124, "ascii");
  header.write("0", 156, "ascii");
  header.write(prefix, 345, "utf8");
  const padded = Buffer.alloc(Math.ceil(data.length / 512) * 512);
  data.copy(padded);
  return Buffer.concat([header, padded]);
}

describe("readTarGzEntries", () => {
  it("reads --onedir multi-file archives including USTAR prefixes and PAX long paths", () => {
    const ustarPrefix = "_internal/some/reasonably/deep/package/directory/tree/that/exceeds/normal/short/length";
    const paxLongPath =
      "_internal/pi_agent_core/sandbox/frozen-child/" +
      "nested/very_long_directory_name_to_force_a_pax_extended_header_over_150_chars/" +
      "pi-sandbox-child";
    const archive = tarGz(
      tarEntry("zycode-agent", "0", Buffer.from("agent-bin"), 0o755),
      tarEntry("_internal/", "5", Buffer.alloc(0), 0o755),
      ustarPrefixedEntry(ustarPrefix, "module.dylib", Buffer.from("dylib-bytes"), 0o755),
      tarEntry("PaxHeader", "x", paxPathRecord(paxLongPath), 0o644),
      tarEntry("_internal/truncated", "0", Buffer.from("child-bin"), 0o755),
    );
    const entries = readTarGzEntries(archive);
    expect(entries.map((e) => e.name)).toEqual([
      "zycode-agent",
      `${ustarPrefix}/module.dylib`,
      paxLongPath,
    ]);
    expect(entries[0]?.data.toString()).toBe("agent-bin");
    expect((entries[0]?.mode ?? 0) & 0o111).toBe(0o111);
    expect(entries[2]?.data.toString()).toBe("child-bin");
  });

  it("rejects path traversal and symlinks in tar archives", () => {
    const traversal = tarGz(tarEntry("../escape", "0", Buffer.from("x"), 0o644));
    expect(() => readTarGzEntries(traversal)).toThrow(/unsafe archive path/);

    const symlink = tarGz(tarEntry("_internal/link", "2", Buffer.alloc(0), 0o777));
    expect(() => readTarGzEntries(symlink)).toThrow(/unexpected tar entry type/);
  });
});

describe("daemonCrates (the Rust part of THIRD-PARTY-NOTICES)", () => {
  it("follows the normal dependencies of the daemon and leaves out the workspace, build and dev crates", () => {
    const pkg = (id: string, license?: string) => ({ id, name: id.split("@")[0], version: id.split("@")[1], license, repository: `https://x/${id}`, manifest_path: `/r/${id}/Cargo.toml` });
    const normal = [{ kind: null }];
    const metadata = {
      workspace_members: ["zycode-daemon@1", "zycode-protocol@1", "zycode-tui@1"],
      packages: [pkg("zycode-daemon@1"), pkg("zycode-protocol@1"), pkg("zycode-tui@1"), pkg("serde@1", "MIT OR Apache-2.0"), pkg("cc@1", "MIT"), pkg("tempfile@3", "MIT"), pkg("itoa@1", "MIT"), pkg("ratatui@0", "MIT")],
      resolve: {
        nodes: [
          {
            id: "zycode-daemon@1",
            deps: [
              { pkg: "zycode-protocol@1", dep_kinds: normal },
              { pkg: "cc@1", dep_kinds: [{ kind: "build" }] },
              { pkg: "tempfile@3", dep_kinds: [{ kind: "dev" }] },
            ],
          },
          { id: "zycode-protocol@1", deps: [{ pkg: "serde@1", dep_kinds: normal }] },
          { id: "serde@1", deps: [{ pkg: "itoa@1", dep_kinds: normal }] },
          { id: "zycode-tui@1", deps: [{ pkg: "ratatui@0", dep_kinds: normal }] },
        ],
      },
    };
    expect(daemonCrates(metadata).map((c) => `${c.name} ${c.version} ${c.license}`)).toEqual(["itoa 1 MIT", "serde 1 MIT OR Apache-2.0"]);
  });
});

describe("bundledPackages (the npm part of THIRD-PARTY-NOTICES)", () => {
  const byDir = (inputs: string[]) => Object.fromEntries(bundledPackages(inputs).map((p) => [p.dir, p.name]));

  it("names a package from the folder under the last node_modules, so a nested package is not lost", () => {
    expect(
      byDir([
        "node_modules/mdurl/lib/index.mjs",
        "node_modules/@scope/pkg/dist/a.js",
        "node_modules/markdown-it/lib/index.mjs",
        "node_modules/markdown-it/node_modules/entities/dist/decode.js",
        "src/webview/main.ts",
      ]),
    ).toEqual({
      "node_modules/mdurl": "mdurl",
      "node_modules/@scope/pkg": "@scope/pkg",
      "node_modules/markdown-it": "markdown-it",
      "node_modules/markdown-it/node_modules/entities": "entities",
    });
  });

  it("lists two versions of one name, one entry for each folder, and one entry for a folder that many files name", () => {
    const found = bundledPackages([
      "node_modules/entities/lib/a.js",
      "node_modules/entities/lib/b.js",
      "node_modules/markdown-it/node_modules/entities/dist/a.js",
      "node_modules/markdown-it/node_modules/entities/dist/b.js",
    ]);
    expect(found).toEqual([
      { name: "entities", dir: "node_modules/entities" },
      { name: "entities", dir: "node_modules/markdown-it/node_modules/entities" },
    ]);
  });

  it("finds a package above the project folder, and skips files that are not in a package", () => {
    expect(byDir(["../../node_modules/foo/index.js", "node_modules/loose.js", "dist/x.js"])).toEqual({
      "../../node_modules/foo": "foo",
    });
  });
});

describe("release files", () => {
  const root = path.join(__dirname, "..");
  const manifest = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
  const workflow = readFileSync(path.join(root, "..", ".github", "workflows", "vscode-extension.yml"), "utf8");

  it("is the extension zycode.zycode that the registry entries name", () => {
    expect(manifest.publisher).toBe("zycode");
    expect(manifest.name).toBe("zycode");
  });

  it("has a CHANGELOG entry for the version in package.json", () => {
    const changelog = readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
    expect(changelog).toMatch(new RegExp(`^## ${manifest.version.replace(/\./g, "\\.")}( |$)`, "m"));
  });

  it("publishes with Trusted Publishing from the environment, and stores no token", () => {
    expect(workflow).toContain("environment: vscode-publish");
    expect(workflow.match(/id-token: write/g)).toHaveLength(1);
    expect(workflow).toContain("ovsx publish --trusted-publishing");
    expect(workflow).toContain("vsce publish --oidc");
    expect(workflow).not.toMatch(/secrets\./);
    expect(workflow).not.toMatch(/OVSX_PAT|VSCE_PAT|--pat\b|-p "/);
  });

  it("is a stable release: no pre-release flag in the scripts or the workflow, and an even minor", () => {
    expect(manifest.version).toMatch(/^\d+\.\d+\.\d+$/);
    expect(Number(manifest.version.split(".")[1]) % 2).toBe(0);
    expect(workflow).not.toMatch(/pre-release/i);
    for (const script of ["package.mjs", "check-vsix.mjs"]) {
      const text = readFileSync(path.join(root, "scripts", script), "utf8");
      expect(text).not.toContain('"--pre-release"');
    }
    expect(readFileSync(path.join(root, "scripts", "check-vsix.mjs"), "utf8")).toMatch(/must not have it/);
  });

  it("is above the pre-release 0.1.0 that is published", () => {
    const [major = 0, minor = 0] = manifest.version.split(".").map(Number);
    expect(major * 1000 + minor).toBeGreaterThan(0 * 1000 + 1);
  });

  it("names a CHANGELOG entry without the word pre-release", () => {
    const changelog = readFileSync(path.join(root, "CHANGELOG.md"), "utf8");
    const entry = new RegExp(`^## ${manifest.version.replace(/\./g, "\\.")}.*$`, "m").exec(changelog)?.[0] ?? "";
    expect(entry).not.toMatch(/pre-release/i);
  });

  it("starts a publish by hand only, from main", () => {
    expect(workflow).toContain("workflow_dispatch:");
    expect(workflow).not.toMatch(/^\s*(workflow_run|release|push|schedule):/m);
    expect(workflow).not.toMatch(/tags:/);
    expect(workflow).toContain("github.ref != 'refs/heads/main'");
  });

  it("publishes only after the agent of the VSIX started and its chat view worked in VS Code", () => {
    const publish = workflow.slice(workflow.indexOf("\n  publish:"));
    expect(/^ {4}needs: \[(.*)\]$/m.exec(publish)?.[1]?.split(", ")).toEqual(expect.arrayContaining(["smoke", "window"]));
    expect(workflow).toContain("node scripts/window-vsix.mjs ");
  });

  it("points every path of the workflow at the real layout: the folder, the artifact, and the ../vsix of the steps that start in it", () => {
    const repo = path.resolve(root, "..");
    const folder = path.relative(repo, root).split(path.sep).join("/");
    // A move of the extension must change all of these. A stale value fails here, and not in a release.
    const dirs = [...workflow.matchAll(/^[ \t]*working-directory:[ \t]*(\S+)/gm)].map((m) => m[1] ?? "");
    expect(dirs.length).toBeGreaterThan(0);
    expect(new Set(dirs)).toEqual(new Set([folder]));
    expect(workflow).toContain(`      - "${folder}/**"`);
    expect(workflow).toContain(`path: ${folder}/out/*.vsix`);
    // `vsix/` is a folder at the top of the checkout (download-artifact puts it there). A step that starts in the
    // extension folder reaches it with `../vsix`. The publish job does not run in a pull request, so only this
    // test can see a wrong hop in it.
    const hops = [...workflow.matchAll(/((?:\.\.\/)+)vsix\//g)].map((m) => m[1] ?? "");
    expect(hops.length).toBeGreaterThan(0);
    for (const hop of hops) expect(path.resolve(root, hop, "vsix")).toBe(path.join(repo, "vsix"));
  });
});

describe("manifest contributions", () => {
  const root = path.join(__dirname, "..");
  const manifest = JSON.parse(readFileSync(path.join(root, "package.json"), "utf8"));
  const ignore = readFileSync(path.join(root, ".vscodeignore"), "utf8");

  it("declares every command that a menu or the guide uses", () => {
    const declared = new Set<string>(manifest.contributes.commands.map((c: { command: string }) => c.command));
    const used: string[] = [];
    for (const items of Object.values(manifest.contributes.menus) as { command: string; alt?: string }[][]) {
      for (const item of items) {
        used.push(item.command);
        if (item.alt) used.push(item.alt);
      }
    }
    for (const walkthrough of manifest.contributes.walkthroughs) {
      for (const step of walkthrough.steps) for (const m of step.description.matchAll(/command:(zycode\.[A-Za-z.]+)/g)) used.push(m[1]!);
    }
    for (const command of used) {
      if (command === "zycode.sessions.focus") continue;
      expect(declared.has(command), command).toBe(true);
    }
  });

  it("opens extension settings on gear click and agent.toml on Alt+click, and bundles the default avatar", () => {
    const titleItems = manifest.contributes.menus["view/title"] as { command: string; alt?: string; when: string }[];
    const settingsItem = titleItems.find((item) => item.when === "view == zycode.chat" && item.command === "zycode.openSettings");
    expect(settingsItem?.alt).toBe("zycode.openAgentConfig");
    expect(ignore).toContain("!media/avatars/**");
    for (const preset of ["claude", "gemini", "deepseek", "openai", "grok", "kimi", "qwen"]) {
      expect(existsSync(path.join(root, "media", "avatars", `${preset}.png`)), preset).toBe(true);
    }
    expect(manifest.contributes.configuration.properties["zycode.autoModelAvatar"].default).toBe(true);
    expect(manifest.contributes.configuration.properties["zycode.assistantAvatarPreset"].enum).toEqual([
      "claude",
      "gemini",
      "deepseek",
      "openai",
      "grok",
      "kimi",
      "qwen",
    ]);
    expect(manifest.contributes.configuration.properties["zycode.assistantAvatarPreset"].default).toBe("claude");
    // A file path is valid on one machine only: these settings are not synced, and a folder cannot set them.
    for (const key of ["zycode.userAvatar", "zycode.assistantAvatar", "zycode.accountAvatar"]) {
      expect(manifest.contributes.configuration.properties[key].scope, key).toBe("machine");
    }

    const declared = new Set<string>(manifest.contributes.commands.map((c: { command: string }) => c.command));
    for (const key of ["zycode.userAvatar", "zycode.assistantAvatar", "zycode.accountAvatar"]) {
      const desc = String(manifest.contributes.configuration.properties[key].markdownDescription);
      const links = [...desc.matchAll(/command:(zycode\.[A-Za-z.]+)/g)].map((m) => m[1]!);
      expect(links.length, key).toBeGreaterThanOrEqual(key === "zycode.accountAvatar" ? 1 : 2);
      for (const cmd of links) expect(declared.has(cmd), cmd).toBe(true);
    }
  });

  it("keeps the account picture off by default, and turns it on only through a command that asks", () => {
    const setting = manifest.contributes.configuration.properties["zycode.accountAvatar"];
    expect(setting.default).toBe("off");
    expect(setting.enum).toEqual(["off", "github", "microsoft"]);
    expect(setting.enumDescriptions).toHaveLength(setting.enum.length);
    expect(setting.markdownDescription).toContain("command:zycode.chooseAccountAvatar");
    const command = manifest.contributes.commands.find((c: { command: string }) => c.command === "zycode.chooseAccountAvatar");
    expect(command?.title).toBe("Use account picture as avatar");
    expect(command?.category).toBe("zycode");
  });

  it("says what the Rust agent does not have, and that its code mode is off by default", () => {
    // The same facts as the README's list of the two agents.
    const setting = manifest.contributes.configuration.properties["zycode.engine"];
    const rust: string = setting.enumDescriptions[setting.enum.indexOf("rust")];
    for (const missing of ["no workflows", "no computer use", "no Python extensions"]) expect(rust).toContain(missing);
    expect(rust).not.toMatch(/no code ?mode/i);
    expect(rust).toMatch(/code mode is off by default/);
  });

  it("keeps the settings that name a program, a file, an account or a permission out of folder settings", () => {
    // `machine` and `application` settings come from the user's settings only: a folder (`.vscode/settings.json`)
    // must not choose the program, the MCP servers, the permission mode, Computer Use options, a file to read, or an account to use.
    const properties = manifest.contributes.configuration.properties as Record<
      string,
      { scope?: string; default?: unknown; enum?: unknown[]; enumDescriptions?: unknown[] }
    >;
    const applicationComputerUseKeys = [
      "zycode.computerUse.enabled",
      "zycode.computerUse.permissionMode",
      "zycode.computerUse.exposure",
      "zycode.computerUse.textOnly",
      "zycode.computerUse.overlay",
      "zycode.computerUse.maxScreenshotsInContext",
      "zycode.computerUse.saveScreenshots",
      "zycode.computerUse.telemetry",
      "zycode.computerUse.startupTimeoutSeconds",
      "zycode.computerUse.callTimeoutSeconds",
    ];
    const machineComputerUseKeys = [
      "zycode.computerUse.command",
      "zycode.computerUse.socket",
      "zycode.computerUse.direct",
      "zycode.computerUse.capabilityManifest",
      "zycode.computerUse.approveCapabilityManifest",
      "zycode.computerUse.nativeWayland",
    ];
    for (const key of [
      "zycode.agentPath",
      "zycode.agentArgs",
      "zycode.mcpServers",
      "zycode.permissionMode",
      "zycode.userAvatar",
      "zycode.assistantAvatar",
      "zycode.accountAvatar",
      ...applicationComputerUseKeys,
      ...machineComputerUseKeys,
    ]) {
      expect(["machine", "application"], key).toContain(properties[key]?.scope);
    }
    for (const key of machineComputerUseKeys) {
      expect(properties[key]?.scope, key).toBe("machine");
    }
    expect(properties["zycode.computerUse.enabled"]?.default).toBe("inherit");
    expect(properties["zycode.computerUse.approveCapabilityManifest"]?.default).toBe(false);
    expect(properties["zycode.computerUse.telemetry"]?.default).toBe(false);
    for (const key of [...applicationComputerUseKeys, ...machineComputerUseKeys]) {
      const prop = properties[key];
      if (prop?.enum) {
        expect(prop.enumDescriptions, key).toHaveLength(prop.enum.length);
      }
    }
  });

  it("puts the agent.toml command in the overflow menu of the chat title, where a user can find it", () => {
    const titleItems = manifest.contributes.menus["view/title"] as { command: string; when: string; group?: string }[];
    const item = titleItems.find((i) => i.when === "view == zycode.chat" && i.command === "zycode.openAgentConfig");
    expect(item).toBeDefined();
    // A group other than `navigation` goes to the `…` menu; `navigation` would add a fourth button.
    expect(item?.group?.startsWith("navigation")).toBe(false);
  });

  it("has a walkthrough whose pages are in the package", () => {
    const [walkthrough] = manifest.contributes.walkthroughs;
    expect(walkthrough.id).toBe("zycode.gettingStarted");
    expect(walkthrough.steps.length).toBeGreaterThanOrEqual(5);
    expect(ignore).toContain("!media/walkthrough/**");
    for (const step of walkthrough.steps) {
      const file = path.join(root, step.media.markdown);
      expect(existsSync(file), step.media.markdown).toBe(true);
    }
  });

  it("has the view of past chats in the zycode container", () => {
    expect(manifest.contributes.views.zycode.map((v: { id: string }) => v.id)).toEqual(["zycode.chat", "zycode.sessions"]);
    expect(manifest.activationEvents).toContain("onView:zycode.sessions");
  });

  it("keeps the Agents window off until the user turns it on in user settings", () => {
    // Decision D9 (2026-12-06): opt-in. onStartupFinished activates zycode in every window; with
    // the setting off, activation starts no agent and no daemon (test/agents-window.test.ts).
    // Scope `machine` (user's decision, 2026-12-07, review finding 22): the opt-in writes ahp.json
    // and starts a daemon on this machine, so Settings Sync must not copy it to other machines,
    // and a remote window must not take the local value. A folder cannot set it either.
    const setting = manifest.contributes.configuration.properties["zycode.agentsWindow.enabled"];
    expect(setting.default).toBe(false);
    expect(setting.scope).toBe("machine");
    expect(manifest.contributes.configuration.properties["zycode.daemonPath"].scope).toBe("machine");
    expect(manifest.activationEvents).toContain("onStartupFinished");
    // A published package declares no proposed API (Marketplace); see scripts/package.mjs.
    expect(manifest.enabledApiProposals).toBeUndefined();
  });

  it("runs in the Agents window", () => {
    // VS Code 1.149 runs an extension in the Agents window only when it declares this (or is on
    // the product's list). Without it zycode never runs there, so neither the proposed API nor
    // the settings entry reaches the Agents window (design doc section 18, macOS run).
    expect(manifest.capabilities.agentsWindow).toEqual({ supported: true });
  });

  it("offers ask, auto and always-approve in the setting, with ask as the default", () => {
    // always-approve is in the setting by the user's decision (2026-12-04). The scope test above
    // keeps it out of folder settings, so a repository cannot turn it on.
    const setting = manifest.contributes.configuration.properties["zycode.permissionMode"];
    expect(setting.enum).toEqual(["ask", "auto", "always-approve"]);
    expect(setting.default).toBe("ask");
    expect(setting.scope).toBe("application");
  });

  it("ships the fonts of the chat, with their licenses, and names each file that chat.css loads", () => {
    expect(ignore).toContain("!media/fonts/**");
    const css = readFileSync(path.join(root, "media", "chat.css"), "utf8");
    const files = [...css.matchAll(/url\("fonts\/([^"]+)"\)/g)].map((m) => m[1]!);
    expect(files.length).toBe(10);
    for (const file of files) expect(existsSync(path.join(root, "media", "fonts", file)), file).toBe(true);
    for (const license of ["Inter-OFL.txt", "OpenMono-OFL.txt"]) {
      expect(readFileSync(path.join(root, "media", "fonts", license), "utf8")).toMatch(/SIL Open Font License, Version 1\.1/);
    }
    const setting = manifest.contributes.configuration.properties["zycode.chatFont"];
    expect(setting.enum).toEqual(["zycode", "editor"]);
    expect(setting.default).toBe("zycode");
  });

  it("does not use any walkthrough text that asks for a key in the chat", () => {
    const text = readdirSync(path.join(root, "media", "walkthrough")).map((f) => readFileSync(path.join(root, "media", "walkthrough", f), "utf8")).join("\n");
    expect(text).toMatch(/Never type it in the chat/);
  });
});

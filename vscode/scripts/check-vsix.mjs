// Opens a VSIX and checks what the packaging promises (docs/specs/2026-11-04-vscode-extension-design.md, section 11).
//   node scripts/check-vsix.mjs out/zycode-linux-x64-*.vsix
import { readFileSync } from "node:fs";
import path from "node:path";

import { EXTRA_PROGRAMS, REMOTE_AGENT_HOST_PROPOSAL, loadAssets, loadManifest, readZip, sha256Buffer } from "./lib.mjs";

/**
 * Returns a list of problems. Empty means the file is as promised. `proposedApi`: the VSIX for
 * VS Code Insiders, which declares the proposed API of the Agents window (never published).
 */
export function checkVsix(file, expectedTarget, { proposedApi = false } = {}) {
  const assets = loadAssets();
  const manifest = loadManifest();
  const entries = readZip(readFileSync(file));
  const byName = new Map(entries.map((e) => [e.name, e]));
  const problems = [];
  const need = (name) => {
    const entry = byName.get(name);
    if (!entry) problems.push(`missing: ${name}`);
    return entry;
  };

  const target = assets.targets[expectedTarget];
  if (!target) return [`unknown target ${expectedTarget}`];
  const program = need(`extension/bin/${target.program}`);
  const binEntries = entries.filter((e) => e.name.startsWith("extension/bin/") && !e.name.endsWith("/"));
  const totalBinBytes = binEntries.reduce((sum, e) => sum + e.size, 0);
  if (program) {
    if (!expectedTarget.startsWith("win32") && ((program.mode ?? 0) & 0o111) !== 0o111) {
      problems.push(`extension/bin/${target.program} has no exec bit (mode ${(program.mode ?? 0).toString(8)})`);
    }
    if (totalBinBytes < 10 * 1024 * 1024) {
      problems.push(`extension/bin/ payload is only ${totalBinBytes} bytes`);
    }
  }
  const frozenChild = byName.get("extension/bin/_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child");
  if (frozenChild && !expectedTarget.startsWith("win32") && ((frozenChild.mode ?? 0) & 0o111) !== 0o111) {
    problems.push(`extension/bin/_internal/pi_agent_core/sandbox/frozen-child/pi-sandbox-child has no exec bit (mode ${(frozenChild.mode ?? 0).toString(8)})`);
  }
  for (const other of ["zycode-agent", "zycode-agent.exe"]) {
    if (other !== target.program && byName.has(`extension/bin/${other}`)) problems.push(`extension/bin/${other} is in the wrong platform package`);
  }
  // The daemon of the Agents window (decision D8) and pi-rust: exactly the pinned one, or none.
  for (const { pin, name } of EXTRA_PROGRAMS) {
    const pinned = target[pin];
    const file = pinned && need(`extension/bin/${pinned.program}`);
    if (file) {
      if (!expectedTarget.startsWith("win32") && ((file.mode ?? 0) & 0o111) !== 0o111) {
        problems.push(`extension/bin/${pinned.program} has no exec bit (mode ${(file.mode ?? 0).toString(8)})`);
      }
      if (file.size !== pinned.size) problems.push(`extension/bin/${pinned.program} is ${file.size} bytes, the pin says ${pinned.size}`);
      else if (sha256Buffer(file.read()) !== pinned.sha256) problems.push(`extension/bin/${pinned.program} is not the pinned file`);
    }
    for (const other of [name, `${name}.exe`]) {
      if (other !== pinned?.program && byName.has(`extension/bin/${other}`)) problems.push(`extension/bin/${other} is not pinned for ${expectedTarget}`);
    }
  }
  for (const name of [
    "extension/LICENSE.txt",
    "extension/THIRD-PARTY-NOTICES",
    "extension/readme.md",
    "extension/changelog.md",
    "extension/package.json",
    "extension/dist/extension.js",
    "extension/dist/webview.js",
    "extension/dist/uninstall.js",
    "extension/media/chat.css",
    "extension/media/fonts/Inter-Regular.woff2",
    "extension/media/fonts/Inter-Medium.woff2",
    "extension/media/fonts/Inter-SemiBold.woff2",
    "extension/media/fonts/Inter-Bold.woff2",
    "extension/media/fonts/OpenMono-Regular.woff2",
    "extension/media/fonts/OpenMono-Bold.woff2",
    "extension/media/fonts/Inter-OFL.txt",
    "extension/media/fonts/OpenMono-OFL.txt",
    "extension/media/icon.png",
    "extension/media/zycode.svg",
    "extension/media/avatars/claude.png",
    "extension/media/avatars/gemini.png",
    "extension/media/avatars/deepseek.png",
    "extension/media/avatars/openai.png",
    "extension/media/avatars/grok.png",
    "extension/media/avatars/kimi.png",
    "extension/media/avatars/qwen.png",
  ]) {
    need(name);
  }
  for (const walkthrough of manifest.contributes?.walkthroughs ?? []) {
    for (const step of walkthrough.steps ?? []) {
      const media = step.media?.markdown ?? step.media?.image;
      if (typeof media === "string") need(`extension/${media}`);
    }
  }
  const png = byName.get("extension/media/icon.png");
  if (png) {
    const data = png.read();
    const isPng = data.subarray(1, 4).toString("latin1") === "PNG";
    const width = data.readUInt32BE(16);
    const height = data.readUInt32BE(20);
    if (!isPng || width !== 256 || height !== 256) problems.push(`media/icon.png is ${width}x${height}, expected a 256x256 PNG`);
  }
  for (const entry of entries) {
    const name = entry.name;
    if (/(^|\/)node_modules\//.test(name)) problems.push(`node_modules in the package: ${name}`);
    if (/\.map$/.test(name)) problems.push(`source map in the package: ${name}`);
    if (/(^|\/)\.env/.test(name)) problems.push(`.env file in the package: ${name}`);
    if (/^extension\/(src|test|scripts)\//.test(name)) problems.push(`source in the package: ${name}`);
    if (/\.vsix$/.test(name) || /(^|\/)\.vsix-cache\//.test(name)) problems.push(`cache or package inside the package: ${name}`);
  }

  const vsixManifest = byName.get("extension.vsixmanifest")?.read().toString("utf8") ?? "";
  if (!vsixManifest) problems.push("missing: extension.vsixmanifest");
  if (!new RegExp(`TargetPlatform="${expectedTarget}"`).test(vsixManifest)) problems.push(`the manifest has no TargetPlatform="${expectedTarget}"`);
  if (/Microsoft\.VisualStudio\.Code\.PreRelease"\s+Value="true"/.test(vsixManifest)) problems.push("the manifest has the pre-release flag: a release must not have it");
  if (!new RegExp(`Identity[^>]*Id="${manifest.name}"[^>]*Version="${manifest.version.replace(/\./g, "\\.")}"[^>]*Publisher="${manifest.publisher}"`).test(vsixManifest)) {
    problems.push(`the manifest identity is not ${manifest.publisher}.${manifest.name} ${manifest.version}`);
  }
  const packed = byName.get("extension/package.json");
  if (packed) {
    const inner = JSON.parse(packed.read().toString("utf8"));
    if (inner.zycodeAgentVersion !== assets.version) problems.push(`package.json zycodeAgentVersion ${inner.zycodeAgentVersion} != pin ${assets.version}`);
    const proposals = inner.enabledApiProposals ?? [];
    if (proposedApi) {
      if (JSON.stringify(proposals) !== JSON.stringify([REMOTE_AGENT_HOST_PROPOSAL])) {
        problems.push(`the Insiders package must declare only ${REMOTE_AGENT_HOST_PROPOSAL}, it declares ${JSON.stringify(proposals)}`);
      }
    } else if (proposals.length > 0) {
      problems.push(`a release package declares no proposed API (Marketplace), this one declares ${JSON.stringify(proposals)}`);
    }
  }
  const declared = /Microsoft\.VisualStudio\.Code\.EnabledApiProposals"\s+Value="([^"]*)"/.exec(vsixManifest)?.[1] ?? "";
  if (!proposedApi && declared !== "") problems.push(`the manifest declares proposed APIs: ${declared}`);
  return problems;
}

export function describeVsix(file) {
  const buffer = readFileSync(file);
  return { path: file, bytes: buffer.length, sha256: sha256Buffer(buffer) };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const file = process.argv[2];
  const target = process.argv[3] ?? /zycode-([a-z0-9]+-[a-z0-9]+)-/.exec(path.basename(file ?? ""))?.[1];
  if (!file || !target) {
    console.error("usage: node scripts/check-vsix.mjs <file.vsix> [target]");
    process.exit(2);
  }
  const problems = checkVsix(file, target, { proposedApi: /-proposed\.vsix$/.test(file) });
  if (problems.length > 0) {
    console.error(`${file}:\n  ${problems.join("\n  ")}`);
    process.exit(1);
  }
  console.log(`${file}: ok`);
}

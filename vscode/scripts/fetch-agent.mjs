// Downloads the agent Release asset of one target, checks it against agent-assets.json, and puts
// the program in bin/. The pin is the file in this repository: a different sha256 on the Release is
// a failure, not an update.
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";

import { CACHE_DIR, EXTRA_PROGRAMS, ROOT, loadAssets, readTarGzEntries, readZip, sha256File } from "./lib.mjs";

export function assetUrl(assets, target, entry = assets.targets[target]) {
  return `https://github.com/${assets.repository}/releases/download/${assets.tag}/${entry.asset}`;
}

async function download(url, destination) {
  mkdirSync(path.dirname(destination), { recursive: true });
  const partial = `${destination}.part`;
  for (let attempt = 1; attempt <= 4; attempt++) {
    try {
      const response = await fetch(url, { redirect: "follow" });
      if (!response.ok || !response.body) throw new Error(`HTTP ${response.status}`);
      writeFileSync(partial, Buffer.from(await response.arrayBuffer()));
      renameSync(partial, destination);
      return;
    } catch (error) {
      if (attempt === 4) throw new Error(`download of ${url} failed: ${error}`);
      await new Promise((resolve) => setTimeout(resolve, 2000 * 2 ** (attempt - 1)));
    }
  }
}

/** Returns the path of the verified asset in the cache (the agent's archive, or another program of the target, such as the daemon). */
export async function fetchArchive(target, which = (targets) => targets[target]) {
  const assets = loadAssets();
  const entry = which(assets.targets);
  if (!entry) throw new Error(`no agent asset is pinned for target ${target}`);
  const archive = path.join(CACHE_DIR, assets.tag, entry.asset);
  const verified = async () => existsSync(archive) && statSync(archive).size === entry.size && (await sha256File(archive)) === entry.sha256;
  if (!(await verified())) {
    console.log(`downloading ${assetUrl(assets, target, entry)}`);
    await download(assetUrl(assets, target, entry), archive);
    if (statSync(archive).size !== entry.size) {
      rmSync(archive, { force: true });
      throw new Error(`${entry.asset}: size is not the pinned ${entry.size}`);
    }
    const actual = await sha256File(archive);
    if (actual !== entry.sha256) {
      rmSync(archive, { force: true });
      throw new Error(`${entry.asset}: sha256 ${actual} is not the pinned ${entry.sha256}`);
    }
  }
  return archive;
}

function isSafeAgentEntry(name, program) {
  if (!name || name.startsWith("/") || name.includes("\\") || name.includes("\0")) return false;
  if (name.split("/").some((part) => part === "" || part === "." || part === "..")) return false;
  return name === program || name.startsWith("_internal/");
}

function isExecutableEntry(name, mode, program) {
  if (name === program) return true;
  if ((mode ?? 0) & 0o111) return true;
  const base = path.posix.basename(name);
  return base === "pi-sandbox-child" || base.endsWith(".so") || base.includes(".so.") || base.endsWith(".dylib");
}

/** Puts the program (and optional `_internal/` bundle) of `target` in `<ROOT>/bin`, with mode 0755 on POSIX executables. */
export async function installAgent(target) {
  const assets = loadAssets();
  const entry = assets.targets[target];
  const archive = await fetchArchive(target);
  const buffer = readFileSync(archive);
  let files;
  if (entry.asset.endsWith(".tar.gz")) {
    files = readTarGzEntries(buffer).map((f) => ({ name: f.name, mode: f.mode, data: f.data }));
  } else {
    files = readZip(buffer)
      .filter((e) => !e.name.endsWith("/"))
      .map((e) => ({ name: e.name.replace(/^\.\//, ""), mode: e.mode, data: e.read() }));
  }
  const hasProgram = files.some((f) => f.name === entry.program);
  if (!hasProgram) {
    throw new Error(`missing ${entry.program} in ${entry.asset}`);
  }
  for (const file of files) {
    if (!isSafeAgentEntry(file.name, entry.program)) {
      throw new Error(`unexpected file ${file.name} in ${entry.asset}`);
    }
  }
  const bin = path.join(ROOT, "bin");
  rmSync(bin, { recursive: true, force: true });
  mkdirSync(bin, { recursive: true });
  for (const file of files) {
    const dest = path.join(bin, ...file.name.split("/"));
    mkdirSync(path.dirname(dest), { recursive: true });
    writeFileSync(dest, file.data);
    if (!target.startsWith("win32")) {
      chmodSync(dest, isExecutableEntry(file.name, file.mode, entry.program) ? 0o755 : 0o644);
    }
  }
  const program = path.join(bin, entry.program);
  for (const { pin } of EXTRA_PROGRAMS) {
    if (!entry[pin]) continue;
    // A release asset that is the program itself (no archive).
    const extra = await fetchArchive(target, (targets) => targets[target][pin]);
    const extraProgram = path.join(bin, entry[pin].program);
    writeFileSync(extraProgram, readFileSync(extra));
    if (!target.startsWith("win32")) chmodSync(extraProgram, 0o755);
  }
  return program;
}

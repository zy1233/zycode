// Helpers of the packaging scripts. Node 20+, no dependencies.
import { createHash } from "node:crypto";
import { createReadStream, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { gunzipSync, inflateRawSync } from "node:zlib";

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const REPO_ROOT = path.resolve(ROOT, "..");
export const CACHE_DIR = path.join(ROOT, ".vsix-cache");
export const OUT_DIR = path.join(ROOT, "out");

export const TARGETS = ["linux-x64", "linux-arm64", "darwin-arm64", "darwin-x64", "win32-x64"];

/** The `zycode-daemon` asset of a release for each target (release.yml, job build-rust). */
export const DAEMON_RELEASE_ASSETS = {
  "linux-x64": "zycode-daemon-linux-x86_64",
  "linux-arm64": "zycode-daemon-linux-aarch64",
  "darwin-arm64": "zycode-daemon-macos-arm64",
  "darwin-x64": "zycode-daemon-macos-x86_64",
  "win32-x64": "zycode-daemon-windows-x86_64.exe",
};

/** The daemon of this release and those before it serve no AHP, so a VSIX does not bundle them. */
export const LAST_DAEMON_WITHOUT_AHP = "1.3.0";

/** The `pi-rust` asset of a release for each target: the agent of `zycode.engine = rust`. */
export const RUST_AGENT_RELEASE_ASSETS = {
  "linux-x64": "pi-rust-linux-x86_64",
  "linux-arm64": "pi-rust-linux-aarch64",
  "darwin-arm64": "pi-rust-macos-arm64",
  "darwin-x64": "pi-rust-macos-x86_64",
  "win32-x64": "pi-rust-windows-x86_64.exe",
};

/** A VSIX bundles `pi-rust` from the release after this one (decision of 2026-12-24). */
export const LAST_RELEASE_WITHOUT_RUST_AGENT = "1.10.0";

/**
 * The programs of a target besides the agent, each one a release asset that is the program itself.
 * `pin` is the key in agent-assets.json, `after` the last release that has no such pin.
 */
export const EXTRA_PROGRAMS = [
  { pin: "daemon", name: "zycode-daemon", assets: DAEMON_RELEASE_ASSETS, after: LAST_DAEMON_WITHOUT_AHP },
  { pin: "rust", name: "pi-rust", assets: RUST_AGENT_RELEASE_ASSETS, after: LAST_RELEASE_WITHOUT_RUST_AGENT },
];

/** The proposed API of `vscode.chat.registerRemoteAgentHost` (Agents window, Path B). */
export const REMOTE_AGENT_HOST_PROPOSAL = "remoteAgentHost";

/** Compares `a.b.c` versions: negative, 0 or positive. */
export function compareVersions(a, b) {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

export function readJson(file) {
  return JSON.parse(readFileSync(file, "utf8"));
}

export function loadManifest() {
  return readJson(path.join(ROOT, "package.json"));
}

export function loadAssets() {
  const assets = readJson(path.join(ROOT, "agent-assets.json"));
  const manifest = loadManifest();
  if (assets.version !== manifest.zycodeAgentVersion) {
    throw new Error(
      `agent-assets.json is for agent ${assets.version}, package.json zycodeAgentVersion is ${manifest.zycodeAgentVersion}`,
    );
  }
  return assets;
}

export function sha256Buffer(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

export function sha256File(file) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    createReadStream(file)
      .on("data", (chunk) => hash.update(chunk))
      .on("error", reject)
      .on("end", () => resolve(hash.digest("hex")));
  });
}

function parsePaxHeaders(data) {
  const attrs = {};
  let offset = 0;
  while (offset < data.length) {
    const space = data.indexOf(0x20, offset);
    if (space < 0) break;
    const len = parseInt(data.subarray(offset, space).toString("ascii"), 10);
    if (!Number.isFinite(len) || len <= 0 || offset + len > data.length) break;
    const eq = data.indexOf(0x3d, space + 1);
    if (eq > space && eq < offset + len) {
      const key = data.subarray(space + 1, eq).toString("utf8");
      let valEnd = offset + len;
      if (data[valEnd - 1] === 0x0a) valEnd -= 1;
      const val = data.subarray(eq + 1, valEnd).toString("utf8");
      attrs[key] = val;
    }
    offset += len;
  }
  return attrs;
}

function safeArchivePath(raw) {
  const normalized = raw.replace(/^(?:\.\/)+/, "");
  if (
    !normalized ||
    normalized.startsWith("/") ||
    normalized.includes("\\") ||
    normalized.includes("\0") ||
    normalized.split("/").some((part) => part === "" || part === "." || part === "..")
  ) {
    throw new Error(`unsafe archive path: ${JSON.stringify(raw)}`);
  }
  return normalized;
}

/** All regular files of a `.tar.gz`: `{ name, mode, data }[]`. Rejects symlinks and path traversal. */
export function readTarGzEntries(buffer) {
  const tar = gunzipSync(buffer);
  const files = [];
  let offset = 0;
  let nextPaxPath;
  let nextGnuLongName;
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((byte) => byte === 0)) break;
    const rawName = header.subarray(0, 100).toString("utf8").replace(/\0.*$/, "");
    const prefix = header.subarray(345, 500).toString("utf8").replace(/\0.*$/, "");
    const sizeText = header.subarray(124, 136).toString("utf8").replace(/\0.*$/, "").trim();
    const mode = parseInt(header.subarray(100, 108).toString("utf8").replace(/\0.*$/, "").trim() || "0", 8);
    const type = String.fromCharCode(header[156] || 48);
    const size = parseInt(sizeText || "0", 8);
    offset += 512;
    const payload = tar.subarray(offset, offset + size);
    offset += Math.ceil(size / 512) * 512;
    if (type === "x") {
      const pax = parsePaxHeaders(payload);
      if (typeof pax.path === "string") nextPaxPath = pax.path;
      continue;
    }
    if (type === "L") {
      nextGnuLongName = payload.toString("utf8").replace(/\0+$/, "");
      continue;
    }
    if (type === "g") {
      continue;
    }
    const ustarName = prefix ? `${prefix}/${rawName}` : rawName;
    const effectiveName = nextPaxPath ?? nextGnuLongName ?? ustarName;
    nextPaxPath = undefined;
    nextGnuLongName = undefined;
    if (type === "0" || type === "\0") {
      files.push({ name: safeArchivePath(effectiveName), mode, data: payload });
    } else if (type !== "5") {
      throw new Error(`unexpected tar entry type ${JSON.stringify(type)} for ${effectiveName}`);
    }
  }
  return files;
}

/** The one regular file of a `.tar.gz`: `{ name, mode, data }`. Fails for any other layout. */
export function readSingleTarGzFile(buffer) {
  const files = readTarGzEntries(buffer);
  if (files.length !== 1) throw new Error(`expected one file in the archive, found ${files.length}`);
  return files[0];
}

/** Entries of a zip file: `{ name, mode, method, compressedSize, size, read() }`. */
export function readZip(buffer) {
  let eocd = -1;
  for (let i = buffer.length - 22; i >= Math.max(0, buffer.length - 65557); i--) {
    if (buffer.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error("not a zip file (no end of central directory)");
  const count = buffer.readUInt16LE(eocd + 10);
  let offset = buffer.readUInt32LE(eocd + 16);
  const entries = [];
  for (let n = 0; n < count; n++) {
    if (buffer.readUInt32LE(offset) !== 0x02014b50) throw new Error("bad central directory entry");
    const versionMadeBy = buffer.readUInt16LE(offset + 4);
    const method = buffer.readUInt16LE(offset + 10);
    const compressedSize = buffer.readUInt32LE(offset + 20);
    const size = buffer.readUInt32LE(offset + 24);
    const nameLength = buffer.readUInt16LE(offset + 28);
    const extraLength = buffer.readUInt16LE(offset + 30);
    const commentLength = buffer.readUInt16LE(offset + 32);
    const externalAttrs = buffer.readUInt32LE(offset + 38);
    const localOffset = buffer.readUInt32LE(offset + 42);
    const name = buffer.subarray(offset + 46, offset + 46 + nameLength).toString("utf8");
    const unixMode = versionMadeBy >> 8 === 3 ? externalAttrs >>> 16 : undefined;
    entries.push({
      name,
      mode: unixMode,
      method,
      compressedSize,
      size,
      read() {
        const nameLen = buffer.readUInt16LE(localOffset + 26);
        const extraLen = buffer.readUInt16LE(localOffset + 28);
        const start = localOffset + 30 + nameLen + extraLen;
        const raw = buffer.subarray(start, start + compressedSize);
        if (method === 0) return Buffer.from(raw);
        if (method === 8) return inflateRawSync(raw);
        throw new Error(`zip method ${method} is not supported (${name})`);
      },
    });
    offset += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

export function formatSize(bytes) {
  return bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MiB` : `${(bytes / 1024).toFixed(1)} KiB`;
}

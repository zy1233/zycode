// Pins the agent of a GitHub Release: `node scripts/pin-agent.mjs v1.3.0` (or `npm run pin-agent -- v1.3.0`).
// With `--release-json <file>` it reads the release from a file instead of the API, for example
// `gh api repos/zy1233/zycode/releases/tags/v1.3.0 > release.json`.
//
// The extension bundles the agent program of a release. agent-assets.json names the archive of
// each target with its size and sha256, and package.json names the version (zycodeAgentVersion).
// The archives exist only after the Release and the Agent binaries workflows of the tag have run,
// so this runs after them. It reads the assets of the release from the GitHub API (GH_TOKEN or
// GITHUB_TOKEN is used when set) and takes the sha256 from the `digest` of each asset; for an
// asset without a digest it downloads the file and hashes it. The packaging step checks each
// sha256 again when it downloads an archive.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { EXTRA_PROGRAMS, ROOT, compareVersions, readJson, sha256Buffer } from "./lib.mjs";

/**
 * The new agent-assets.json for `version`, from the current one and the assets of the release:
 * each archive name and each Python pin keeps its form, with the old version replaced.
 */
export function pinnedAssets(current, version, releaseAssets) {
  const byName = new Map(releaseAssets.map((asset) => [asset.name, asset]));
  const targets = {};
  const missing = [];
  for (const [target, entry] of Object.entries(current.targets)) {
    const name = entry.asset.split(current.version).join(version);
    const asset = byName.get(name);
    if (!asset) {
      missing.push(name);
      continue;
    }
    targets[target] = { asset: name, size: asset.size, sha256: asset.sha256, program: entry.program };
    // The other programs of the same release, for the targets that the release builds them for:
    // the daemon for the Agents window (decision D8; only one that serves AHP), and pi-rust for
    // `zycode.engine = rust`.
    for (const program of EXTRA_PROGRAMS) {
      const extraName = program.assets[target];
      if (!extraName || compareVersions(version, program.after) <= 0) continue;
      const extra = byName.get(extraName);
      if (!extra) {
        missing.push(extraName);
        continue;
      }
      targets[target][program.pin] = {
        asset: extraName,
        size: extra.size,
        sha256: extra.sha256,
        program: target.startsWith("win32") ? `${program.name}.exe` : program.name,
      };
    }
  }
  if (missing.length > 0) throw new Error(`the release has no ${missing.join(", ")}`);
  return {
    ...current,
    version,
    tag: `v${version}`,
    pythonPackages: current.pythonPackages.map((pin) => pin.replace(/==.*$/, `==${version}`)),
    targets,
  };
}

async function fetchRelease(repository, tag) {
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
  const headers = { Accept: "application/vnd.github+json", "User-Agent": "zycode-pin-agent" };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetch(`https://api.github.com/repos/${repository}/releases/tags/${tag}`, { headers });
  if (!response.ok) {
    throw new Error(`GitHub API: ${response.status} for the release ${tag}. Or use --release-json with the output of gh api.`);
  }
  return response.json();
}

async function releaseAssets(release, tag) {
  if (release.tag_name !== tag) throw new Error(`the release is ${release.tag_name}, not ${tag}`);
  const out = [];
  for (const asset of release.assets) {
    if (!["zycode-agent-", "zycode-daemon-", "pi-rust-"].some((prefix) => asset.name.startsWith(prefix))) continue;
    let sha256 = typeof asset.digest === "string" && asset.digest.startsWith("sha256:") ? asset.digest.slice(7) : "";
    if (!sha256) {
      const file = await fetch(asset.browser_download_url, { headers: { "User-Agent": "zycode-pin-agent" } });
      if (!file.ok) throw new Error(`download ${asset.name}: ${file.status}`);
      const data = Buffer.from(await file.arrayBuffer());
      if (data.length !== asset.size) throw new Error(`${asset.name}: ${data.length} bytes, the release says ${asset.size}`);
      sha256 = sha256Buffer(data);
    }
    out.push({ name: asset.name, size: asset.size, sha256 });
  }
  return out;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const tag = process.argv[2] ?? "";
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) {
    console.error("usage: node scripts/pin-agent.mjs v<major>.<minor>.<patch>");
    process.exit(2);
  }
  const assetsFile = path.join(ROOT, "agent-assets.json");
  const manifestFile = path.join(ROOT, "package.json");
  const current = readJson(assetsFile);
  const jsonAt = process.argv.indexOf("--release-json");
  const release =
    jsonAt > 0 ? JSON.parse(readFileSync(process.argv[jsonAt + 1], "utf8")) : await fetchRelease(current.repository, tag);
  const next = pinnedAssets(current, tag.slice(1), await releaseAssets(release, tag));
  writeFileSync(assetsFile, `${JSON.stringify(next, null, 2)}\n`);
  const manifest = readJson(manifestFile);
  manifest.zycodeAgentVersion = next.version;
  writeFileSync(manifestFile, `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`agent-assets.json and package.json now pin agent ${next.version} (${tag}):`);
  for (const [target, entry] of Object.entries(next.targets)) console.log(`  ${target}: ${entry.asset} ${entry.size} ${entry.sha256}`);
  console.log("Run npm run check, then npm run package for one target to prove the pins against the files.");
}

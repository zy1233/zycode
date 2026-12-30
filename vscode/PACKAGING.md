# Packaging the zycode extension

One VSIX per platform. Each VSIX holds the programs `zycode-agent`, `pi-rust` and `zycode-daemon` of one release (`agent-assets.json`). Work from the `vscode` folder. Use Linux. The Linux and macOS programs must keep their execute bit in the VSIX, and only Linux is tested for that.

## Make the files

```
npm ci
npm run package linux-x64      # one target
npm run package:all            # all five
```

The script does this for each target:

1. Downloads the agent archive from the GitHub Release named in `agent-assets.json`, and stops if its sha256 is not the pinned one. The download is kept in `.vsix-cache/`.
2. Builds `dist/extension.js` and `dist/webview.js` (minified), and writes `THIRD-PARTY-NOTICES` from the Python packages and the npm packages that are inside.
3. Runs `vsce package --target <target> --no-dependencies` (no `--pre-release`: the package is a stable release).
4. Opens the VSIX and checks it (`scripts/check-vsix.mjs`): the one agent program for the target with the execute bit, `TargetPlatform`, no pre-release flag, the walkthrough pages, the licence, the notices, the icon, and no other file.
5. Writes `out/zycode-<target>-<version>.vsix` and `out/SHA256SUMS`, and prints path, size and sha256.

The files in `out/` are ready for a hand upload. Do not edit them.

## The daemon and the Insiders package (Agents window)

From the first agent release after 1.3.0, `npm run pin-agent` also pins the `zycode-daemon` asset of the release for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64` and `win32-x64` (`targets.<target>.daemon` in `agent-assets.json`; `darwin-x64` takes `zycode-daemon-macos-x86_64`, built from 1.4.0). Releases up to 1.3.0 have a daemon without the AHP endpoint, so no daemon is pinned for them. With a daemon pin, step 1 also downloads the daemon and checks its sha256, step 2 adds part 4 to `THIRD-PARTY-NOTICES` (the Rust crates of the daemon, from `cargo metadata --locked`, so cargo must be installed; package from the release tag), and step 4 checks `extension/bin/zycode-daemon` (exec bit, size, sha256). A VSIX with a daemon that is not pinned fails the check.

`npm run package <target> -- --proposed-api` makes `out/zycode-<target>-<version>-proposed.vsix`. Its `package.json` declares the proposed API `remoteAgentHost`, with which the extension adds its agent host to VS Code by itself. VS Code allows it only when it is started with `--enable-proposed-api zycode.zycode` (Insiders; VS Code 1.149 Stable on macOS allowed it too, see section 18 of `docs/specs/2026-12-05-ahp-host-design.md`). The Marketplace does not take an extension that declares a proposed API (`vsce publish` refuses it), so never publish this file: it is for a hand install in Insiders. The release packages declare no proposed API, and the check refuses one that does.

## The Rust agent

From agent 1.11.0 (extension 1.32.0), `npm run pin-agent` also pins `pi-rust` of the release for all five targets (`targets.<target>.rust` in `agent-assets.json`). A release up to 1.10.0 gets no such pin, because its `pi-rust` has no MCP Apps page for VS Code. A package without it still has the setting `zycode.engine`; `rust` then says that the package has no Rust agent, and the extension does not start the other one instead. With a pin, the steps are the same as for the daemon: the download checks the sha256, part 4 of `THIRD-PARTY-NOTICES` also lists the crates of `pi-rust`, and the check of the VSIX wants `extension/bin/pi-rust` with its exec bit, size and sha256. The file is 17 to 22 MB (1.10.0). A VSIX of 1.32.0 is 8.1 to 8.8 MiB larger than one of 1.30.0, which had no `pi-rust`.

## Test a VSIX

```
node scripts/smoke-vsix.mjs out/zycode-linux-x64-*.vsix
```

It unpacks the agent from the VSIX and starts it with a new home folder for each of three checks:

1. An empty home: ACP `initialize` must return the pinned agent name and version, and `session/new` must fail with `auth_required` (no model).
2. An `agent.toml` that says `permission = "always-approve"` and a model on a closed local port: `session/new` must open, the session must offer the `mode` option with `ask` and `auto`, and the client must be able to change it from `always-approve` to `ask`.
3. An `agent.toml` with a model on a fake OpenAI-format server on `127.0.0.1` (the script starts it): one turn; `session/list` of the folder must show the chat with its first prompt and a time, and `session/list` of another folder must show none; `_pi/yolo_mode_changed` must move the mode to `always-approve` and back, and a new session must start in `ask`; after a restart of the agent, `session/load` must replay the history (`_meta.isReplay`) and report the folder in `_meta["pi/cwd"]`; `_pi/session/delete` must remove the chat from the list.

When the VSIX holds `pi-rust`, checks 2 and 3 run a second time with it.

Checks 2 and 3 are what the extension does for its mode menu and its Past chats view. Use a VSIX of the platform that you run on.

To try a VSIX in VS Code: `code --install-extension out/zycode-linux-x64-*.vsix`.

The smoke test does not open the chat view. On Windows, with Node 22 or later and an unpacked VS Code (the `win32-x64-archive` download):

```
node scripts/window-vsix.mjs C:\path\to\vscode out\zycode-win32-x64-1.34.0.vsix
```

It installs the VSIX in new folders, starts VS Code, opens the chat, waits for "Ready", sends one message and waits for the answer of a fake model. It does this with each engine that the VSIX has. It also takes `zycode.zycode@<version>` and then installs that version from the Marketplace. The workflow runs it on each pull request that touches the extension, and a publish needs it.

## Publish

A release goes out from the workflow `.github/workflows/vscode-extension.yml` (Trusted Publishing, started by hand on `main`). The steps, and what to do if the OIDC publish fails, are in `RELEASING.md`.

Check before you upload a file made on your machine: `sha256sum -c out/SHA256SUMS`. The sha256 of a VSIX is not the same from build to build, so compare only with the `SHA256SUMS` of the same build. Each VSIX is between 56 and 74 MiB with agent, daemon and `pi-rust` 1.12.0 (extension 1.36.0; `darwin-x64` is the largest at 73.4 MiB, `linux-x64` is 58.2 MiB).

## Change the agent version

1. Publish the agent Release first (`agent-binaries.yml`).
2. Change `zycodeAgentVersion` in `package.json`, and `agent-assets.json` (version, tag, `pythonPackages`, and for each target `size` and `sha256` of the asset). `test/packaging.test.ts` fails when these disagree.
3. Check `MAX_LEVEL_SINCE` in `src/core/thinking.ts`. It must be the first agent release that has the thinking level `max` (`ThinkingLevel` in `pi_agent_core/types.py`), or a later one. The Thinking menu offers `max` to every agent of that version or later. A number that is too low shows `max` to an agent that reads it as `off` and says nothing.
4. Check `STREAM_TIMEOUT_KEY_SINCE` in `src/core/first-run.ts`. It must be the first agent release that reads `stream_chunk_timeout_seconds` in `[model]` of `agent.toml` (`ModelChoice` in `packages/pi-agent-cli/pi_agent_cli/config.py`), or a later one. The notice for a stream that sent nothing for a long time names that key to every agent of that version or later, and the variable `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` to an older agent. A number that is too low names a key that an older agent ignores. A number that is too high only hides the key from the notice.
5. Make the files again.

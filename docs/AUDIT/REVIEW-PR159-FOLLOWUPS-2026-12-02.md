# Review & Linux Verification of PR 159: Open Follow-ups (2026-12-02)

PR 159 delivers Phase 0 & Phase 1: `zycode-protocol`, `zycode-daemon`, `zycode-client`, the NSH desktop ADE MVP (`apps/zycode-app`), `~/.zycode` home-directory resolution and `migrate-home`, and cross-platform CI/packaging workflows.

Verification history on `feat/zycode-refactor`:

- **First review** ([comment #7332791546](https://github.com/zy1233/zycode/pull/159#issuecomment-7332791546)): 3 blocking, 6 should-fix, and 4 smaller findings (13 total).
- **Re-review at `62ce0be`** ([comment #7336657786](https://github.com/zy1233/zycode/pull/159#issuecomment-7336657786)): **all 13 findings verified fixed** across commits `e6ae20d`, `c4890fe`, and `ce91540`, with 5 new non-blocking follow-ups (`R1`–`R5`).
- **Linux verification at `62ce0be`** ([comment #7337653690](https://github.com/zy1233/zycode/pull/159#issuecomment-7337653690)): Ubuntu 24.04 x86_64, GTK 4.14.5 under Xvfb — packaged desktop build (`nsh package --target linux` + release `zycode-daemon` tar round-trip), daemon RPC checks, RM-2 reconnect, RM-3 trust gate & fingerprint invalidation, fake OpenAI-format model `RUN-SMOKE` (`workflow` → `codemode` → `bash` approvals + cancel), `nsh test apps/zycode-app -v` (11/11), `cargo test -p zycode-client --test client_daemon_e2e` with `PI_E2E_PYTHON` (6/6), and `python -m pi_agent_cli migrate-home` **all passed**, with 4 new non-blocking UI findings (`U1`–`U4`).

This file records the 9 open non-blocking items so they are not lost after PR 159 is merged. **None of them blocks merging PR 159** once Windows and macOS physical verification completes.

Tick an item when a commit fixes it, and name the commit.

## Daemon, Protocol & Packaging (Re-review at `62ce0be`)

- [x] **R1. Desktop app forces `ask` over the `agent.toml` default.** *(Fixed on `feat/zycode-refactor`: `apps/zycode-app/src/ade/store.ts` `createSession` now defaults `permissionMode` to `null` so `agent.toml` is respected.)*
      `apps/zycode-app/src/ade/store.ts` (`createSession`) defaults `permissionMode = "ask"`, which is now enforced on `session/new`. A user with `permission = "auto"` (or `"always-approve"`) in `agent.toml` therefore gets `"ask"` in the desktop app. Pass `null` unless the user explicitly selects a permission mode.
- [x] **R2. Project trust fingerprint hashing runs on the async Tokio runtime.** *(Fixed: `crates/zycode-daemon/src/workspace.rs` and `transport.rs` now run trust checks and git/worktree operations via `tokio::task::spawn_blocking` through async `is_trusted_async` / `require_trusted_async`.)*
      In `crates/zycode-daemon/src/workspace.rs`, `is_trusted` hashes gated resources (up to 64 MiB) inside `require_trusted` on every git RPC call directly on the async worker thread. Move hashing to `tokio::task::spawn_blocking`, or cache by `(path, mtime, size)`.
- [x] **R3. Bump `PROTOCOL_VERSION` for `SessionEventKind::SessionMetaUpdated`.** *(Fixed: `crates/zycode-protocol/src/rpc.rs` bumped `PROTOCOL_VERSION` to `"0.2.0"` with matching client handshake compatibility enforcement and desktop force-drain recovery banner.)*
      `crates/zycode-protocol/src/rpc.rs` still sets `PROTOCOL_VERSION = "0.1.0"` after adding `SessionEventKind::SessionMetaUpdated`. An older client would treat the daemon as compatible and then fail when deserializing the unknown event variant. Bump the protocol version before shipping a public release.
- [x] **R4. Packaged desktop app bundle does not yet embed `zycode-agent`.** *(Fixed on `feat/zycode-refactor`: `.github/workflows/desktop-app.yml` now fetches SHA-256 verified `zycode-agent(.exe)` via `vscode/scripts/fetch-agent.mjs` and bundles it beside `zycode-daemon(.exe)` on Linux, macOS, and Windows.)*
      The packaged `zycode-daemon` currently falls back to `python3 -m pi_agent_cli on PATH`, so physical testing requires a Python installation of the agent. Co-locating the standalone `zycode-agent` binary inside the desktop bundle remains to be wired up.
- [x] **R5. Crash-orphaned `/tmp/zcd-*` fallback socket directories.** *(Fixed: `crates/zycode-daemon/src/lifecycle.rs` added `reap_stale_socket_dirs` on startup to clean up stale `/tmp/zcd-*` fallback directories owned by the current UID.)*
      In `crates/zycode-daemon/src/lifecycle.rs`, fallback Unix socket directories under `/tmp/zcd-*` (used when the home path exceeds `SUN_LEN`) are removed on clean shutdown only, so repeated hard crashes (`SIGKILL`) can leave stale directories behind. Reap stale `/tmp/zcd-*` directories owned by the current UID on startup or idle cleanup.

## Desktop App UI (Linux Verification at `62ce0be`)

- [x] **U1. Cancelled turn renders as `Error: Operation aborted`.** *(Fixed: `packages/pi-agent-cli/pi_agent_cli/events.py` omits error chunks when `stopReason == "aborted"`, `crates/zycode-daemon/src/{engine,session_bus}.rs` track `last_stop_reason` separately from `last_error`, and `apps/zycode-app/src/ade/ChatWorkspace.tsx` displays a neutral `"Cancelled"` chip.)*
      Cancelling a turn (for example while an approval is pending) displays `Error: Operation aborted`, which reads like a failure rather than a user-initiated cancellation. Distinguish cancelled turns from errors in the daemon event mapping and chat timeline UI.
- [x] **U2. Tool cards stay `(running)` until the entire turn ends.** *(Fixed: `crates/zycode-daemon/src/session_bus.rs` tracks `ToolCallRecord` transitions in `active_tool_calls` immediately on `ToolEnd` mid-turn and attaches completed records onto `CommittedMessage`, and `ChatWorkspace.tsx` renders both live and persisted tool call cards.)*
      Tool cards do not transition out of `(running)` as soon as individual tools finish (for example, `workflow` remains `(running)` while a subsequent `codemode` call waits for approval). Ensure `tool_call_update` completion states update the tool card immediately mid-turn.
- [x] **U3. Default window size under minimal / no window manager.** *(Fixed on `feat/zycode-refactor`: `<Window id="main">` in `apps/zycode-app/App.tsx` now sets `defaultSize={{ width: 1280, height: 820 }}`, `minSize={{ width: 900, height: 600 }}`, `defaultPosition="center"`, `restoreBounds`.)*
      Under headless Xvfb with no window manager, the window opens at `390×844` so only the sidebar is visible. Specify a desktop default window size in `apps/zycode-app/nsh.json`.
- [x] **U4. No first-run setup flow in the GUI.** *(Fixed on `feat/zycode-refactor`: added guided `SetupWizard` writing `agent.toml` + private `local.env`, one-click atomic `~/.pi-python` → `~/.zycode` migration, plus desktop menu bar, status bar, system tray, app icon, and clean daemon exit on quit.)*
      A user with no configured `[model]` currently sees the agent's error message ("No model is set. Run the agent with --setup, or add a [model] table to …/agent.toml") and must edit `agent.toml` manually or run `--setup` in a terminal. Add a guided first-run model setup flow to the desktop UI.

## Verification Coverage Snapshot (`62ce0be` + Windows usability fixes)

| Environment / Area | Status | Notes |
|---|---|---|
| CI (all 7 workflows on `62ce0be`) | ✅ Passed | `Daemon & Protocol Crates CI` (Linux/macOS/Windows), `Desktop App (NSH)` (Linux/macOS/Windows, Run `46798930355`), `CI` (Ruff + Python 3.11–3.13), `TUI CI`, `TUI E2E`, `VS Code extension`, `Agent binaries` |
| Linux packaged app + daemon (`Ubuntu 24.04 x86_64`, GTK 4.14.5, Xvfb) | ✅ Passed | Built identically to `desktop-app.yml`; all interactive, RPC, RM-2/RM-3, tar `+x`, `nsh test` (12/12), `client_daemon_e2e` (6/6), and `migrate-home` checks passed. Not covered locally: real LLM, Wayland |
| Windows packaged app (`zycode-setup.exe`) | ⏳ Re-testing | Initial Windows test caught missing setup wizard / `~/.pi-python` migration, lingering `zycode-daemon.exe` on quit, missing menu/status bar & tray, and missing icon — all fixed; awaiting physical re-test (incl. CJK IME sign-off) |
| macOS packaged app (`zycode-macos.tar.gz`) | ⏳ Pending | Manual physical verification before merge (incl. CJK IME sign-off) |

# zycode App (`apps/zycode-app`)

Cross-platform desktop & mobile Agent Development Environment (ADE) built with [`longbridge/nsh`](https://github.com/longbridge/nsh) (`v0.10.1`, TSX UI + thin Rust `ext/zycode-nshm` bridge over zero-UI `crates/zycode-client` and `crates/zycode-protocol`).

## Architecture & Phase 1 Desktop ADE Views

- **Thin Rust Bridge (`ext/zycode-nshm/src/client_bridge.rs`)**: delegates 100% of Local IPC transport, RM-2 single-instance detached daemon discovery (`discover_or_spawn`), RM-1 `gap: true` `SessionStateSnapshot` projection, RM-3 `TrustedRepoGate` RPCs, and RM-7 home-dir resolution to `crates/zycode-client` and `crates/zycode-protocol`.
- **Multi-Workspace & Worktree Sidebar (`src/ade/Sidebar.tsx`)**: top New Session CTA (`mod+n`), inline search filter, conditional offline/sandbox connect strip, workspace registration with RM-3 trust indicators, git worktree list/create/remove, active/history session switchers, and pinned Settings + daemon status footer.
- **Streaming Chat, Composer Dock + X9 `steer` + X10 `/btw` (`src/ade/ChatWorkspace.tsx`)**: virtualized `<List>` timeline with rAF-coalesced `TextView` streaming, semantic tool activity cards (`+N -M` line diffs and durations), docked scrollable approval/question cards above the composer, IME-safe auto-growing multiline composer (`Enter` sends, `Shift+Enter` inserts a newline) with inline Model / Thinking / Permission Mode popovers, `Shift+Tab` permission mode cycling (`ask` → `auto` → `plan` → `ask`, scoped to composer focus), keyboard-navigable `/` slash and `@file` autocompletes, drag-and-drop files (inserts `@` mentions relative to the session `cwd`, or absolute paths outside it), clipboard image paste (PNG, JPEG, GIF, or WebP up to 10 MiB; skipped when pasting text alongside an image), automatic X9 mid-turn `steer` queueing while busy, and ephemeral X10 `/btw` side drawer.
- **Grouped Command Palette (`src/ade/DesktopChrome.tsx`)**: `mod+k` palette with sectioned groups, prefix-first match ranking, screen-order `Up`/`Down`/`Enter` keyboard navigation with scroll-into-view, and session quick-switching.
- **Swarm Board (`src/ade/SwarmBoard.tsx`, `src/ade/ChatSwarmPanel.tsx`)**: standalone Master-Detail Kanban board and resizable live Chat side panel (`mod+shift+s`) for `swarm` runs aggregating `raw_input`, X14 `progress`, X15 `blocks`, X16 `subagent_events` and approval `origin`, `progress_lines`, and `output` across sessions with task/worker/verifier inspectors, live per-worker transcripts, live token/cost metering, attributed HITL approvals, upstream/downstream dependency chain highlighting, unified chronological Board Feed, Kanban quick filters, live elapsed timer, and `/swarm` launcher.
- **MCP Apps (`src/ade/mcpApps.ts`, `src/ade/McpAppView.tsx`)**: the page of an MCP tool under the message that called it, in a `WebView` (the browser where there is none). The engine serves the page on `127.0.0.1`; the app opens it only on a press, and asks before a page opens a link. Off by default (`[mcp_apps] enabled`), see `docs/MCP-APPS.md`.
- **HITL Approval Center (`src/ade/ApprovalCenter.tsx`)**: centralized authoritative `ApprovalBroker` queue displaying scrollable command/path previews alongside full unclipped JSON payloads with Allow Once / Allow Always / Reject and single-winner `claimed` audit trail.
- **Split Diff Workbench (`src/ade/DiffWorkbench.tsx`)**: RM-3 fail-closed `untrusted_project` guard (0 `git` subprocesses until explicit trust) unlocking a Master-Detail split workbench: a resizable left rail of grouped `Staged` / `Modified` / `Untracked` files (clicking a file jumps to it in `<DiffView>`) with an anchored Commit / Push / PR dock, beside a full-height `<DiffView>` with `Unstaged | Staged` and `Split | Unified` segmented switches, hunk navigation, and inline review notes.
- **Settings, Trust & IDE Handoff (`src/ade/SettingsPanel.tsx`)**: RM-7 home-dir inspection, safe `agent.toml` / skills summary, Project Trust manager, detached external IDE handoff (`code` / `cursor` / `zed`), and RM-2 `drain_and_restart` lifecycle controls.
- **Companion (`src/ade/AvatarStudio.tsx`, `src/ade/AvatarPortrait.tsx`)**: a portrait beside the title of the chat shows what the session does. Off by default. `/avatar` opens Avatar Studio and `/avatar import` its import page: turn the companion on, pick a look, give it a name, import a PNG, JPEG, WebP or GIF (at most 10 MiB) or an MP4, MOV or WebM clip (at most 30 MiB), and set the persona. The system plays the clip, so a format that it does not know shows a still picture (macOS and WebM, for example). The persona is separate: it changes the system prompt of new sessions in every program of zycode. Files: `[avatar]` in `agent.toml`, and `<home>/avatars/`. Design: [`docs/specs/2027-01-01-agent-avatar-phase1.md`](../../docs/specs/2027-01-01-agent-avatar-phase1.md).
- **Companion window (`src/ade/CompanionWindow.tsx`, `src/ade/companionFeed.ts`)**: a small window of its own that shows the most urgent of all sessions, also while the app is in the tray. Off by default; the switch is in Avatar Studio, the tray menu and the command palette. It stays above other windows on Windows and macOS. On Linux, set that in the window manager. A click opens the approvals, the question or the session; the window never answers an approval. The built-in companions move (`src/ade/avatarMotion.ts`), except with "reduce motion" of the system or with **Moves** off in the Studio. Design: [`docs/specs/2027-01-02-agent-avatar-phase2.md`](../../docs/specs/2027-01-02-agent-avatar-phase2.md).
- **Clips of the companion (`src/ade/AvatarClipPanel.tsx`, `crates/zycode-avatar`)**: on the page **Clips** of Avatar Studio (`/avatar clips`), Google makes a loop of 3 seconds from the picture of your own avatar. You need a Gemini API key with billing, and you pay Google for each clip: about $0.07 at 360p and $0.21 at 720p (January 2027). Each request needs a press that shows the price and what goes to Google. The key for clips stays on this computer. Design: [`docs/specs/2027-01-02-agent-avatar-clips.md`](../../docs/specs/2027-01-02-agent-avatar-clips.md).
- **Phase 1.0 Spike Lab (`src/ade/SpikeLab.tsx`)**: preserves all 4 Phase 1.0 Spike Gate benches (`MarkdownSpike`, `DiffSpike`, `ImeSpike`, `BridgeSpike`).

## Fonts and default permission mode

- **Fonts**: Inter (text) and OpenMono (code, the monospace font of [OpenCode](https://openmono.com)) ship in `assets/fonts/`, both under the SIL Open Font License 1.1 (`assets/fonts/*-OFL.txt`; the packaged apps carry them in `licenses/`). `src/ade/fonts.ts` imports them, and `nsh.json`'s theme names them in `font-sans` and `font-mono`. Inter ships in Regular, Medium, SemiBold and Bold, and in Italic and Bold Italic; OpenMono in Regular, Italic, Bold and Bold Italic. Other weights take the nearest face. Characters they lack (CJK) come from the system fonts.
- **Text sizes of Markdown**: `ThemedTextView` takes `typography="reading"` (replies and plans: 15px text, 24px lines, at most 640px wide) or `typography="compact"` (12px cards). `src/ade/textViewTypography.ts` holds the size of each part for both, because a size on the view itself changes only its paragraphs.
- **Engine**: the sessions of the app run on `pi-rust` (owner's decision, 2026-12-24). `ZYCODE_ENGINE=python`, or `engine = "python"` in `[agent]` of `agent.toml`, runs the Python agent, which has `workflow`, `codemode`, computer use and Python extensions; `pi-rust` has none of them, except a `codemode` of its own after 1.12.0 (JavaScript, off by default, `/codemode on`). The app reads the setting for each new or reopened session (`crates/zycode-client/src/engine.rs`). When the daemon finds no `pi-rust` (for example a daemon that the VS Code extension started), the sessions run on the Python agent and the app says so in its log.
- **Default permission mode**: the setup wizard writes `permission` in `agent.toml`: `ask`, `auto` or `always-approve`. Choosing `always-approve` asks once more before it is saved. A new session in a workspace without Project Trust still starts in `ask`.

## Commands

Requires `nsh 0.10.1`, Rust, and platform SDKs (on Ubuntu 24.04+: `libgtk-4-dev clang`).

```bash
# Build standalone zycode-daemon first (required for live ADE E2E tests and desktop connection)
(cd crates && cargo build --bin zycode-daemon)

# Type-check Rust nshm + TSX (regenerates .nsh/types/zycode-nshm.d.ts)
nsh check apps/zycode-app

# Run Rust unit tests + headless TSX ADE E2E & Spike Gate tests
nsh test apps/zycode-app -v

# Run interactively on the local desktop host
nsh run apps/zycode-app --fps

# Package a standalone native app for the current desktop OS
nsh package apps/zycode-app --target linux   # or --target windows / --target macos --sign -
```

See [`docs/specs/2026-11-29-phase1-nsh-spike-report.md`](../../docs/specs/2026-11-29-phase1-nsh-spike-report.md) for Phase 1.0 Spike measurements and platform sign-off status.

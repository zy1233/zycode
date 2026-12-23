# Design: zycode as an AHP host (Path A2)

Date: 2026-12-05. Status: decided (section 9, 2026-12-05); phase H0 implemented and tested on
Linux (section 11); run against the VS Code Agents window on macOS, with the fixes of
section 12 (2026-12-06); phase H1 implemented and tested on Linux (section 13,
2026-12-06) and run in the Agents window on macOS (section 14); phase H2 implemented and
tested on Linux (section 15, 2026-12-06); phase H3 implemented and tested on Linux
(section 16, 2026-12-06); phase H4 (Path B in the VS Code extension) implemented and tested on
Linux, not yet run in VS Code (section 17, 2026-12-06); the folder picker's start folder and
wider boundary implemented and tested on Linux, not yet run in VS Code (section 20, 2026-12-08).

Context: [`2026-12-05-vscode-agents-window-research.md`](2026-12-05-vscode-agents-window-research.md)
(Path A2). The run of Path A1 (gateway) showed that the VS Code Agents window
can drive `zycode-agent` through an AHP host. This document designs our own
host, so that we do not depend on `ahp-acp-gateway`.

## 1. Goal and scope

**Goal.** The VS Code Agents window (and other AHP clients) lists zycode
sessions, starts new ones, sends prompts, shows text, reasoning and tool calls,
and answers permission questions. zycode keeps its own permission model and
project trust.

**In scope.**

- An AHP endpoint (JSON-RPC over WebSocket) served on loopback.
- The root, session and chat channels; the read-only resource commands that
  the Agents window needs for its folder picker and file view.
- Mapping between AHP and the sessions that `zycode-daemon` already runs.
- Later phases: reconnect and replay, terminals, changesets, registration from
  the VS Code extension (Path B).

**Out of scope.**

- Writable resources, multi-chat, automations, canvases, search, TCP channels.
- Remote access (non-loopback listeners, tunnels). The host binds to
  `127.0.0.1` only.
- A new agent. The agent is `zycode-agent` (Python). `pi-rust` can replace it
  later through the daemon's engine layer; the AHP side does not change.

## 2. Facts this design is based on

Checked on 2026-12-05 in this repository, `microsoft/vscode` `main` and
`microsoft/agent-host-protocol` `main`.

- **`zycode-daemon` is already a multi-client session host** (released as
  alpha in 1.3.0). It has: one instance per user with a lock and a discovery
  file (RM-2); a token in `<home>/daemon/daemon.token`; a loopback WebSocket
  with `Authorization: Bearer` (`transport.rs`); a per-session bounded event
  ring with `daemon_epoch`, `event_seq` and `gap: true` snapshots (RM-1,
  `session_bus.rs`); an approval broker with first-answer-wins
  (`APPROVAL_ALREADY_RESOLVED`); the `TrustedRepoGate` (RM-3); and a worker
  pool that drives `zycode-agent` over ACP (`engine.rs`, `PythonAcpWorker`).
  Its clients are the desktop app and `zypi attach`.
- **AHP is the same kind of protocol.** An AHP host holds the authoritative
  state, gives each action a `serverSeq`, replays missed actions on
  reconnect, and sends snapshots when the gap is too large. Only one client
  answers a tool confirmation.
- **Official Rust crates exist**: `ahp-types` (wire types), `ahp` (reducers
  `apply_action_to_root`, `_session`, `_chat`, ..., plus a client), `ahp-ws`
  (WebSocket transport). Version 1.1.0, MIT, implements AHP 1.1.0. The
  reducers are pure functions, so the host can use them to keep its state the
  same as the clients' state.
- **VS Code connects to any conforming AHP host** and sends the connection
  token as `?tkn=` with `Origin: vscode-file://vscode-app` (research,
  section 4). AHP leaves endpoint authentication to the transport.
- **The gateway is a map of what VS Code needs.** Besides `initialize`,
  `subscribe`, `createSession`, `listSessions`, `dispatchAction`, `reconnect`
  and `fetchTurns`, the gateway implements `resolveSessionConfig`,
  `completions`, `resourceList`, `resourceResolve`, `resourceRead`,
  `createResourceWatch`, terminals and changesets, because "remote folder
  pickers, file opening, inline diffs, and live file trees" use them
  (`ahp-acp-gateway` `docs/architecture.md`). Which of these are required for
  a first working session is not yet measured for our host (section 8).

## 3. Where the host lives (decision D1)

**Option 1 (recommended): an AHP front end in `zycode-daemon`.**

```
VS Code Agents window ──AHP/WS (tkn)──┐
desktop app, zypi attach ─zycode/* IPC/WS─┤
                                       zycode-daemon
                          SessionBus (ring, approvals, trust gate)
                                       │ ACP (stdio)
                                   zycode-agent
```

- One daemon, two client protocols. A session that starts in the desktop app
  shows in the Agents window, and the other way round.
- Reuses the lifecycle, the token store, the ring buffer, the approval broker,
  the trust gate and the worker pool. No second copy of these.
- Risk: the daemon grows. Keep the AHP code in its own crate (section 4) so
  the daemon only wires it in.

**Option 2: a separate `zycode-ahp` process** that runs `zycode-agent` over
ACP itself (as the gateway does). Simpler to start, but it repeats the daemon's
ring, approvals, trust gate and lifecycle, and its sessions are not shared with
the desktop app.

**Option 3: an AHP endpoint in the Python agent.** Rejected here: the Python
agent is one ACP session per process; it has no multi-client state, and the
desktop work already put that state in Rust.

## 4. Architecture (Option 1)

### 4.1 Crates

| Crate | Content | Depends on |
|---|---|---|
| `zycode-ahp` (new) | AHP state per connection and per channel; mapping `SessionEventKind` → AHP actions; mapping client actions → daemon operations; no I/O | `ahp-types`, `ahp` (reducers only), `zycode-protocol` |
| `zycode-daemon` | A second listener for AHP (`/ahp` path); calls `zycode-ahp`; owns the sockets | `zycode-ahp`, `ahp-ws` or `tokio-tungstenite` |

`zycode-ahp` has no sockets and no processes, so its tests are plain unit tests
with recorded event lists.

### 4.2 Listener and authentication (decision D2)

- Bind `127.0.0.1`, port from the daemon config (default: an OS-assigned
  port, written to `daemon.json` as `ahp_port` and `ahp_path`).
- Accept the token from `?tkn=` (VS Code), `?token=`, or
  `Authorization: Bearer`. Compare in constant time. Reject with HTTP 401
  before the upgrade. Log each 401 and 403 with the reason and the peer
  address, never with the token.
- `Origin`: accept no `Origin` and `vscode-file://vscode-app`; reject others
  with 403. A config list can add origins.
- **D2: which token.** (a) reuse `daemon.token`; (b) a separate
  `<home>/daemon/ahp.token` with the same file rules (0600 on Unix; on Windows
  the code sets no access list, so the file has what it inherits from its
  folder; by reading the code, not run on Windows).
  Recommended: (b). VS Code keeps the token in plain text in `settings.json`
  (`chat.remoteAgentHosts[].connectionToken`); with a separate token the user
  can rotate it without breaking the desktop app.
  Correction (PR review, 2026-12-06): an earlier text said that a leak of the
  settings file does not give control. That is not true. The AHP token gives
  full control of the agent: its client answers its own trust question, so it
  can make any folder trusted (also the zycode home, and then read
  `daemon.token` with `resourceRead`), start a session in `always-approve`
  there, and answer the permission questions (by reading the code; the review
  ran the trust and read steps). The endpoint is on loopback only, so a user
  of the token needs a process on the same machine: the risk is another local
  user, or a token that leaves the machine with `settings.json` and comes back
  through a local process. The separate file only allows the rotation. Decided
  (section 9, 2026-12-07): D2 stays (b) for that reason, and `resourceRead` and
  the trust prompt get no deny-list (review finding 6).

### 4.3 Identity and state

- One AHP agent: `zycode` (display name "zycode"). Its models come from the
  agent's `model` config option (the standard equivalent of registry X4). The
  model picker and the session config (`zycode.permissionMode`,
  `zycode.thinkingLevel`) map to the agent's model option,
  `zycode/session/set_permission_mode` and `set_thinking_level` (section 13).
- Session URI: `ahp-session:/<daemon session id>`. Chat URI:
  `ahp-chat:/<daemon session id>` (one default chat per session; multi-chat is
  out of scope). Read IDs that the client advertises; do not parse them
  (AHP interoperability rule).
- The host keeps an AHP root, session and chat state per daemon session and
  updates it with the official reducers, so `subscribe` can return a snapshot
  that matches what the reducers make on the client.
- `serverSeq`: one counter per daemon epoch for the AHP endpoint. Each AHP
  action records the daemon `(session_id, event_seq)` that caused it, so
  reconnect can map back to the session ring.

### 4.4 Mapping: daemon events to AHP actions

| Daemon `SessionEventKind` | AHP action(s) |
|---|---|
| prompt accepted (`SessionStatusChanged` to `busy`) | `chat/turnStarted` (if the turn came from another client) |
| `TextDelta` | `chat/responsePart` (first chunk) then `chat/delta` |
| `ThinkingDelta` | `chat/reasoning` |
| `ToolStart` | `chat/toolCallStart` only (status pending). Not `toolCallReady`. A `bash` call carries VS Code's terminal hint in `_meta` (section 16) |
| `ApprovalRequested` | `chat/toolCallReady` with `options` `allow-once`, `reject-once` (zycode's `PERMISSION_OPTIONS`), no `confirmed` |
| tool runs with no approval (auto, always-approve, read-only tool) | `chat/toolCallReady` with `confirmed: "not-needed"` or `"setting"` |
| `ToolUpdate` | `chat/toolCallContentChanged` (bounded output tail) |
| `ToolEnd` | `chat/toolCallComplete`; a changed file adds a `fileEdit` content (section 16) |
| `ApprovalResolved` (from another client) | `chat/toolCallConfirmed` echo |
| `MessageCommitted` (assistant) and status `idle` | `chat/turnComplete` |
| cancel finished | `chat/turnCancelled` |
| engine error | `chat/error` with a short message; details stay in the daemon log |
| `SessionMetaUpdated` | `session/titleChanged`, `session/configChanged`, root summary |
| `TurnUsage` (the agent's `PromptResponse.usage`) | `chat/usage` (section 16) |
| `SteerQueued`, `SteerAnnounced`, `SteerCleared` | pending messages: `chat/pendingMessageRemoved` when the agent used one (section 16) |

The daemon must tell "tool runs with no approval" apart from "approval
pending". Today `ToolStart` comes from the ACP `tool_call` (status `pending`)
before `before_tool_call` decides. The host sends `toolCallReady` only on the
first of: `ApprovalRequested`, the first `ToolUpdate`, or `ToolEnd`. This is
the fix proposed upstream in `formulahendry/ahp-acp-gateway#8`.

**Tool name.** ACP has no tool-name field, and the daemon now takes `title`
as the name. Proposal: the Python agent adds `_meta["pi/toolName"]` (for
example `bash`) to `tool_call`; the daemon reads it and falls back to
`kind`, then `title`. This is a new ACP extension item: add it to
`2026-11-05-acp-extension-registry.md` in the same pull request.

### 4.5 Mapping: client actions and commands to the daemon

| AHP | Daemon |
|---|---|
| `initialize` | protocol negotiation; returns root state (agent `zycode`, models) |
| `listSessions` | `zycode/session/list` |
| `createSession { workingDirectory, ... }` | trust check, then `zycode/session/create`. Untrusted folder: the client's trust prompt, else fail closed (section 5, section 16) |
| `subscribe(ahp-session:/…, ahp-chat:/…)` | `SessionBus::attach` from the snapshot |
| `chat/turnStarted` (client) | `zycode/session/prompt` |
| `chat/turnStarted` while a turn runs | rejected |
| `chat/turnStarted` (client) with the text `/context` or `/context exact` | `zycode/session/context`; the host answers with a markdown part (the usage card) and ends the turn. The message does not go to the agent. An agent command named `context` wins (2026-12-15, [context breakdown](2026-12-12-context-breakdown.md) section 4.1) |
| `chat/pendingMessageSet` (steering) while a turn runs | `zycode/session/steer` (decision D4, section 16) |
| `chat/pendingMessageSet` (queued), or any pending message while the chat is idle | the next turn: the host sends `chat/turnStarted` with `queuedMessageId`, then the prompt (section 16) |
| `chat/turnCancelled` (client) | `zycode/session/cancel` |
| `chat/toolCallConfirmed { approved, confirmed, selectedOptionId }` | `zycode/approval/respond`; a second answer gets the AHP rejection |
| session config change | `set_permission_mode`, `set_thinking_level` (section 13) |
| `chat/turnStarted` with `message.model` | the agent's `model` config option, then the prompt (section 13) |
| `disposeSession` | only for a session with no messages: its agent stops and the daemon forgets it. A session with history is kept (section 13) |
| `fetchTurns` | no older page: the snapshot holds every turn the daemon keeps (section 13) |
| `reconnect { lastSeenServerSeq }` | replay from the AHP log if the seq is in the window, else snapshots (RM-1 `gap: true`); section 15 |

Unknown or unsupported methods return JSON-RPC `Method not found`; never an
empty success.

## 5. Security and the repository invariants

- **Permission by declaration (invariant 8).** The host never answers a
  permission question itself. Only a client `chat/toolCallConfirmed` resolves
  it. Auto mode and always-approve stay agent settings; the host shows their
  result as `confirmed: "setting"`.
- **Project trust (invariant 9).** `createSession` for a folder that is not
  trusted fails with a clear error that says how to trust it (desktop app or
  `zycode` CLI). The host does not read trust from a file inside the project,
  and it does not offer a trust button over AHP in phase 1. Decision D5: from
  H3 the host asks the client to show a trust prompt with VS Code's AHP
  extension method `vscode/requestWorkspaceTrust` (its contract: section 15;
  built in H3: section 16). Only the client's answer for this folder counts.
- **Auto mode wording.** Any text the host sends about Auto says what Auto
  does (it guards what a call writes or runs) and no more.
- **Resource reads.** `resourceList`, `resourceResolve`, `resourceRead` are
  read-only. They follow symlinks before the boundary check. Boundary for
  file reads: the working directories of the daemon's sessions, and the
  folders that the user trusted (the daemon's trust store, with a fingerprint
  that still matches; section 14). Boundary for
  the folder picker (directory listing only): the user's home directory,
  trusted folders and the working directories of sessions (decision D6, as
  changed on 2026-12-08), and the recorded start folder (section 20). No
  write, delete or rename commands.
- **One writer per session file (invariant 10).** The host writes nothing to
  session files; the agent does, through the daemon's one worker per session.
- **Errors.** No provider stderr, keys or internal addresses in AHP payloads;
  a short message and a correlation id, details in the daemon log.

## 6. VS Code extension (Path B, later phase)

Built in H4 (section 17, with decisions D8 to D11). The plan was:

1. The extension starts or finds the daemon (as the desktop app does).
2. It reads `ahp_port`, `ahp_path` and the AHP token.
3. If `vscode.chat.registerRemoteAgentHost` exists (proposed API), it
   registers `{ name: "zycode", address, connectionToken }` and disposes it on
   deactivate.
4. Else it offers, once, to add the entry to the user's
   `chat.remoteAgentHosts`, and offers to remove it later. It never writes the
   setting without the user's yes.

The extension's own webview chat stays. Both can show the same daemon
sessions only if the extension also moves to the daemon; that is not part of
this design.

## 7. Phases

| Phase | Content | Done when |
|---|---|---|
| H0 | `zycode-ahp` crate: types, state, the event mapping of 4.4 with unit tests; AHP listener in the daemon with `tkn`, Origin and logging; `initialize`, `listSessions`, `createSession`, `subscribe`, `dispatchAction` for prompt, cancel, confirm | A scripted client (the official TypeScript client, as in the A1 run) does one full turn with a `bash` call and its permission question against the daemon with `MockWorker`, in CI; and once with the real agent |
| H1 | What VS Code needs for a session started from the UI: the resource commands, `resolveSessionConfig`, model and mode pickers, `fetchTurns`, `completions` for slash commands | A prompt sent from the Agents window shows text, a tool call and its permission question, on macOS (manual, by the user) |
| H2 | `reconnect` and replay, daemon restart (new epoch → snapshots), cancellation races, a second client answering a confirmation | Tests for each, in CI |
| H3 | Steering, terminals, changesets (diff view), usage | Each item has a test or a recorded manual run |
| H4 | Path B in the VS Code extension | Insiders with `--enable-proposed-api`; Stable with the settings fallback |

## 8. Tests

- `zycode-ahp`: unit tests from recorded daemon event lists to AHP action
  lists, including the tool-call order of 4.4 and a confirmation race.
- Daemon: integration tests with `MockWorker`: auth (`tkn`, `token`, Bearer,
  wrong, missing → 401), Origin (403), the flow of H0.
- Conformance: the official TypeScript client `@microsoft/agent-host-protocol`
  in a Node test against the daemon binary, so we test the wire as VS Code's
  client library sees it. Runs on Linux in CI.
- Manual: the Agents window on macOS (the user), each phase from H1. Windows:
  needed for the listener and file boundary code (repository rule for path
  changes); not run in CI.
- To measure in H0/H1: which commands VS Code calls before the first prompt,
  with a logging host. This sets the real H1 list.

## 9. Decisions for the user

The user chose every recommendation on 2026-12-05. Each line below keeps the
question and records the answer.

- **D1.** Where the host lives. 已定，Option 1：in `zycode-daemon`（用户，2026-12-05）。
- **D2.** Token. 已定，a separate `<home>/daemon/ahp.token`（用户，2026-12-05）。
  已定，维持 (b)，理由更正：AHP token 与 `daemon.token` 实际上同样给出 agent 的完全控制权；独立文件的价值是可以单独轮换（删文件，重启 daemon）和单独关闭（`ahp.json`），都不影响桌面 app，卸载清理也靠它（用户，2026-12-07）。
- **D3.** Shared sessions. 已定，the Agents window shows every daemon session（用户，2026-12-05）。
- **D4.** A prompt sent while a turn runs. 已定，reject until H3（用户，2026-12-05）。
  已定，从 H3 起用 steer：一轮运行时收到的 prompt 走 `zycode/session/steer`（用户，2026-12-06）。
- **D5.** Workspace trust over AHP. 已定，fail closed only in H0–H2（用户，2026-12-05）。
  已定，H2 之后提示去信任：在未信任的文件夹里 `createSession` 时，host 请 client 显示信任提示（`vscode/requestWorkspaceTrust`，section 15）（用户，2026-12-06）。
- **D6.** Folder picker boundary. 已定，the home directory, read-only（用户，2026-12-05）。
  已定，改为 home + 已信任的文件夹 + 会话的工作目录，仍只读，以修复 home 之外的真实路径在 VS Code 里显示"不存在"（用户，2026-12-08；section 20）。
  已定，起始文件夹（`ahp-folder.json`）也算进浏览范围（用户，2026-12-08；section 20）。
- **D7.** AHP version. 已定，implement against the Rust crates 1.1.0 (AHP
  1.1.0), then check VS Code 1.149（用户，2026-12-05）。

Decisions for H4 (Path B), asked on 2026-12-06:

- **D8.** Where the extension gets `zycode-daemon`. 已定，每个平台的 VSIX 带上 `bin/zycode-daemon`，新设置 `zycode.daemonPath` 可以替换它；打包 pin 随下一个 release（用户，2026-12-06）。
- **D9.** When the extension serves the Agents window. 已定，opt-in 设置 `zycode.agentsWindow.enabled`，默认关，外加命令 "Use zycode in the Agents window"（用户，2026-12-06）。
- **D10.** A daemon that already runs without AHP. 已定，在 home 中写 opt-in 文件 `<home>/daemon/ahp.json {enabled:true}`，之后每次 daemon 启动（app、zypi、扩展）都提供 AHP；扩展等这个 daemon 下次启动再连接（用户，2026-12-06）。
- **D11.** The Stable fallback writes the token into `settings.json`. 已定，用户同意时同时把 `chat.remoteAgentHosts` 加入 `settingsSync.ignoredSettings`；移除时只撤销 zycode 加的部分（用户，2026-12-06）。

Decisions on the items that the review of the pull request left to the owner (section 19.7),
asked on 2026-12-07. The user took the recommendation for each, except D12, where the user chose
the simple way:

- **D12.** `turn_usage` and `PROTOCOL_VERSION` (review findings 29 and 44). 已定，保持 `PROTOCOL_VERSION` 0.1.0，不为旧版客户端做兼容，只把 CHANGELOG 对旧版桌面 app 的影响写准确：产品目前只有用户自己在用（用户，2026-12-07）。
- **D13.** The glibc floor of the Linux daemon (finding 5). 已定，Release 的 `build-rust` 在 `ubuntu-22.04` 和 `ubuntu-22.04-arm` 上构建 Linux 的 `zycode-daemon` 与 `pi-rust`（与 agent 同一镜像），并检查最高的 `GLIBC_` 版本不超过 2.35（用户，2026-12-07）。
- **D14.** `publish-pypi` and the Rust builds (finding 10). 已定，`publish-pypi` 依赖与 `github-release` 相同的全部构建 job（用户，2026-12-07）。
- **D15.** The scope of `zycode.agentsWindow.enabled` (finding 22). 已定，改为 `machine` scope，并且在 remote 窗口中不启动 host、不改任何东西，只提示一次（用户，2026-12-07）。
- **D16.** What an uninstall removes (finding 21). 已定，`vscode:uninstall` 把 `ahp.json` 写成 `enabled: false` 并删除 `ahp.token`；`chat.remoteAgentHosts` 条目由 README 说明手动删除（用户，2026-12-07）。
- **D17.** A deny-list for `resourceRead` and the trust prompt (finding 6, policy). 已定，本 PR 不加：AHP token 已等于 agent 的完全控制权，黑名单不构成边界，而且 ACP 的信任提示也没有这类规则；以后若做，做成 ACP 与 AHP 共用的信任目标规则，单独 PR（用户，2026-12-07）。

## 10. Not verified

- ~~The Rust reducers were read, not run, in a host role.~~ Run in H0: the host
  keeps its state with them, and the conformance test (section 11) shows that the
  official TypeScript reducers make the same state from the host's actions.
- ~~Which AHP commands VS Code 1.149 calls before the first prompt.~~ Measured
  against our host on macOS (section 12).
- ~~That VS Code 1.149 accepts an AHP 1.1.0 host.~~ It connects, lists, creates
  a session and sends a prompt (section 12).
- Windows and Linux desktop.
- The VS Code Agents window against this host: run by the user on macOS up to the
  first prompt (section 12). A turn with text, a tool call and its question in
  the window itself is not yet seen after the fixes of section 12.
- Windows and macOS for the AHP listener and the `file:` URI parsing: the Rust
  tests run there in CI (crates CI matrix), but no person has run the endpoint
  there. The TypeScript conformance test runs on Linux only.

## 11. Phase H0: what was built (2026-12-05)

**Code.**

- `crates/zycode-ahp` (no I/O): `SessionProjection` turns one daemon session
  into an AHP session channel and one chat channel, with the reducers of the
  `ahp` crate; `client_chat_action` checks and applies `chat/turnStarted`,
  `chat/turnCancelled`, `chat/toolCallConfirmed`, `chat/isReadChanged` and
  `chat/draftChanged`, and returns the daemon call to make; `root_state`.
- `crates/zycode-daemon/src/ahp.rs`: the endpoint. Opt-in with `--ahp`
  (OS-assigned port), `--ahp-port <port>`, `--ahp-origin <origin>`. Methods:
  `initialize`, `reconnect` (snapshots only), `ping`, `subscribe`,
  `unsubscribe`, `listSessions`, `createSession`, `dispatchAction`,
  `fetchTurns` (`{}`); any other method is `-32601`. Notifications: `action`,
  `root/sessionAdded`, `root/sessionSummaryChanged`.
- `daemon.json` has `ahp_port` and `ahp_path` when the endpoint runs.
- `SessionEventKind::ToolStart` has `tool_name`, from the new ACP extension
  X12 (`_meta["pi/toolName"]`), sent by the Python agent and by `pi-rust`.
  Register: `2026-11-05-acp-extension-registry.md`.
- The mock engine's permission question now has the ACP shape that the real
  worker forwards (`toolCall`, `options`).

**Choices made in H0 that this design did not fix.**

- **The AHP token stays across restarts.** A valid `ahp.token` is reused (VS
  Code keeps it in `chat.remoteAgentHosts`); delete the file to rotate it.
  `daemon.token` is still new at each start. Same file rules (owner-only,
  atomic write).
- **The session URI is the client's.** `createSession { channel }` names the
  session; its id (`<scheme>:/<id>`, letters, digits, `-`, `_`) becomes the
  daemon session id. Sessions of other daemon clients get
  `ahp-session:/<id>`. The chat is always `ahp-chat:/<id>`.
- **`createSession` needs `workingDirectories`.** A `file:` URI or VS Code's
  `vscode-agent-host:` wrapper of one; the folder must exist and be trusted
  (`-32009` with a message that says where to trust it, decision D5).
- **Tool output.** The output is kept (64 KiB tail) and sent in
  `chat/toolCallComplete`; there is no `chat/toolCallContentChanged` during
  the run (section 4.4 row `ToolUpdate`). H1 decides whether VS Code needs it.
- **`toolCallReady` without a question** says `confirmed: "not-needed"` in
  `ask` mode and `"setting"` in the other modes.
- **A question that nobody answered** and that ends with its tool is closed as
  `toolCallConfirmed { approved: false, reason: "skipped" }`.
- **A permission question outside a turn** (none is known today) is not shown
  over AHP; it stays with the daemon's other clients.
- **Lagged session events** are logged; the clients are not resynchronised
  until H2.

**Tests (all run on Linux, 2026-12-05).**

- `cargo test -p zycode-ahp`: 20 unit tests. A client mirror applies every
  emitted action with the `ahp` reducers and must equal the host state after
  each step; the tool-call order of 4.4; a confirmation race (another client
  answers first); the trust question's options forwarded and never answered;
  cancel; snapshots with a pending question.
- `crates/zycode-daemon/tests/ahp_endpoint.rs` (mock engine): path (404),
  token by `tkn`, `token` and Bearer, missing or wrong token and
  `daemon.token` (401), Origin (403), `ahp.token` 0600 and kept across a
  restart; a full turn with a `bash` question; `createSession` in an untrusted
  folder (`-32009`); a session from another client appears; a second turn is
  refused with a rejection envelope.
- `crates/zycode-daemon/tests/ahp-conformance` (Node, the official client
  `@microsoft/agent-host-protocol` 1.1.0 and its reducers): one turn with a
  `bash` question; the client's chat and session state equal the host's
  snapshots. In the crates CI on Linux.
- The same test once with the real Python agent (`ZYCODE_AGENT_BIN` set to
  `packages/pi-agent-cli/tests/_tool_agent.py` with a scripted LLM turn that
  calls `bash`, `ask` mode): passed; `toolName` was `bash` (X12). Not in CI.


## 12. Phase H0 against the VS Code Agents window (macOS, 2026-12-06)

VS Code 1.149.0, macOS 27.2.1, the daemon of section 11 with the real Python agent, trust set
through the control port. The user connected, listed sessions and created one from the
window; four things stopped the first prompt. All four are fixed in H0:

| What the window did | Cause | Fix |
|---|---|---|
| Send disabled, "No models available" | the agent had no models | one model, `default` (the agent's own configuration); the picker stays in H1 |
| "Failed to start session: Method not found: resolveSessionConfig" | method missing | an empty schema and no values (mode and thinking level: H1) |
| The folder picker refused a folder that exists | `resourceResolve` / `resourceList` missing | both, read-only metadata and names, inside the home directory (D6; `AhpConfig::browse_root` in tests), symlinks followed before the check |
| "Session state is not hydrated", after "Session already exists" | `subscribe` refused VS Code's `flowControl` offer, so the window fell back to a second `createSession` (`-32003`) | the host declines the offer by leaving `flowControl` out of the result (ordinary delivery, as AHP specifies); `createSession` keeps `-32003` |

A fifth fault showed in the daemon log: `chat/isReadChanged` moved the session's `modifiedAt`
and announced it in `root/sessionSummaryChanged`, and the window answered with another read
mark (about 570 a second). Read marks and drafts now change nothing in the root summary, so
nothing is announced.

**Calls before the first prompt** (daemon log, in order): `initialize` (or `reconnect`);
`dispatchAction root/configChanged` (several); `setClientManagedSettingsPermissions`;
`listSessions`; `resolveSessionConfig`; the folder picker (`createResourceWatch`,
`resourceRead`, `resourceResolve`, `resourceList`); `createSession`; `subscribe` with
`flowControl`; `dispatchAction session/activeClientSet`; `chat/isReadChanged`; `ping` every
5 s.

**Still unsupported** (`-32601` or a rejected action; none stops a prompt now):
`setClientManagedSettingsPermissions`, `createResourceWatch`, `resourceRead` (the window
probes `.mcp.json`, `.vscode/mcp.json` and agent settings files in the working directory),
`disposeSession` (after a reconnect, for a session it created but did not use), and the
session action `session/activeClientSet`. These and the model and mode pickers are the H1 list.

**Tests.** `ahp_endpoint.rs` test 5 (what the window calls before a prompt) and the unit tests
`read_state_and_drafts_do_not_modify_the_session` and `the_agent_offers_one_model`. On macOS:
`cargo test --workspace`, `cargo clippy -D warnings`, the conformance test with the mock engine
and with the real Python agent (scripted LLM). A script that makes the window's calls in its
order (with `flowControl`) ran two turns with the real agent and a live model: `bash` asked,
Allow ran it and the reply came back; Reject did not run it; a folder that is not trusted gave
`-32009`; `resourceList` outside the home gave `-32009`.

**Not verified.** The prompt in the window itself after these fixes (the run stopped at
"Session state is not hydrated"; the fix is verified with the script above, not in the
window). Windows and Linux for the resource commands.

## 13. Phase H1: what the Agents window needs for a session started from the UI (2026-12-06)

Sources: the H1 list of section 12, `ahp-types` 1.1.0, and VS Code's own code for the calls
that are not in AHP 1.1.0 (`src/vs/platform/agentHost/`, commit `89a54bb`). These are
implementation choices inside decisions D1 to D7; none is a new decision for the user.

| Item | What the host does |
|---|---|
| Settings (`resolveSessionConfig`, `createSession.config`, `session/configChanged`) | Two properties with zycode's own ids: `zycode.permissionMode` (`ask`, `auto`, `always-approve`, and `plan` since 2026-12-23) and `zycode.thinkingLevel` (the levels the agent offers; no property when it offers none). Both `sessionMutable`. VS Code gives its own ids (`autoApprove`, `mode`, `permissionMode`) its own meaning and controls, so zycode does not use them. A change goes to `set_permission_mode` / `set_thinking_level`; the daemon checks it again (`always-approve` needs a trusted folder). When the daemon refuses, the host sends the daemon's values back in a `session/configChanged` of its own. `resolveSessionConfig` drops a value that the schema does not have; `createSession` refuses it (`-32602`). AHP has no action that changes a schema, so the schema is fixed when the session state is made |
| Models | The daemon keeps the agent's models (its ACP `model` config option, also grouped options) in `SessionMeta.models`. The root agent lists `default` first, then those models; the host learns them from the first session and sends `root/agentsChanged`. `default` keeps the session's model. Another id on `chat/turnStarted.message.model` must be one the agent offers; the host sets it (`session/set_config_option`, `model`) before the prompt |
| Slash commands (`completions`) | The daemon keeps the agent's commands (`available_commands_update`) in `SessionMeta.commands`. For `kind: userMessage`, when the text before the cursor (UTF-16 offset) is `/` and the start of a name, one item per command: `insertText` `/name `, the range from 0 to the cursor, a `simple` attachment labelled `/name`. The text stays in the message, and the agent reads its command from it |
| `resourceRead` | Read-only, inside the working directory of a daemon session or a trusted folder (section 5; trusted folders since section 14), symlinks followed before the check, at most 8 MiB, UTF-8 text or base64. The byte range is not honoured (AHP allows that). A path outside gets `-32009` whether or not it exists |
| `disposeSession` | Only a session with no messages, no turn and no other daemon client: its agent stops, the daemon forgets it, the host sends `root/sessionRemoved`. Any other session gets `-32009` and stays: zycode does not delete history from the Agents window |
| `fetchTurns` | `{}` without a cursor; a cursor gets `-32602` (the host never sets `turnsNextCursor`) |
| `session/activeClientSet`, `session/activeClientRemoved`, `createSession.activeClient` | Applied with the reducer; a client can set or remove only its own entry. When the last connection of a client closes, the host removes its entry. The host does not run client tools |
| `setClientManagedSettingsPermissions` | VS Code's own notification (its policy-managed permission rules). Accepted and ignored: zycode's permissions come from the agent's configuration and the person's answers, never from a client (invariant 8) |
| `createResourceWatch` | Still `-32601`. VS Code uses it for its remote file system watcher; a watch needs a file watcher in the daemon. Nothing in the window that a prompt needs depends on it |
| `root/sessionSummaryChanged` | Sent only when the title, status or `modifiedAt` changed since the last one. Settings and read marks do not move `modifiedAt` |

**Daemon changes.** `SessionMeta` has three new fields, empty by default and left out of
the JSON when empty: `models`, `thinking_levels`, `commands`. `DaemonState::set_model` and
`close_unused_session`. The mock engine offers two models, all thinking levels and two
commands from its first meta (no extra events). It reports no current model (§19.7: one it
reported made the desktop app's ADE E2E 4 fail now and then).

**Tests (verified on Linux, 2026-12-06).** `zycode-ahp`: `config.rs` (schema, ids, the
Auto description, checks), the projection (config follows the daemon, a refused change
reverts, own `activeClients` entry only, the model of a message), root models. Daemon:
`ahp_endpoint.rs` test 6 (all items of the table with the mock engine, including a refusal
of `always-approve` in a folder that is no longer trusted, and `activeClientRemoved` when
the client disconnects); engine unit tests for grouped model options and commands. The
conformance test with the official TypeScript client covers settings, models, the
`activeClients` entry, completions, and root, session and chat state equal to the host's
snapshots; it passes with the mock engine and with the real Python agent
(`_tool_agent.py`). With the real agent the root listed the agent's model, the session had
both settings, and `completions` returned the agent's commands. Rust workspace: 208 tests,
`fmt` and `clippy -D warnings` clean.

**Not verified.** The Agents window itself (macOS, by the user; the H1 row of section 7):
how it shows the two pickers and the model list, and whether it shows a completion's
attachment as a chip. Windows, for `resourceRead` and its path checks.

## 14. Phase H1 against the VS Code Agents window (macOS, 2026-12-06)

VS Code 1.149.0, macOS 27.2.1 (arm64), the daemon of section 13 (universal2 build of
`459d242`, then a local build with the fixes below) with the real Python agent and one
configured model, trust set through the control port. Checked by the user in the window:

| Item | Result |
|---|---|
| New session: pickers and models | Permissions and Thinking pickers; the model list has Default and the agent's model |
| A prompt in Ask mode that calls `bash` | Text, the tool call, the permission question; after Allow, the result and the end of the turn. The H1 row of section 7 is met |
| Settings in a running session | The window hides both pickers once the session has a turn, and sends no `session/configChanged`, although both properties are `sessionMutable` in the session state. The cause is in the window and not found |
| Slash commands | Fixed (below); `/` lists the agent's commands, and a chosen one shows as a chip in the input |
| `disposeSession` | The window creates a session when the new-session view opens and disposes it when unused; each one was disposed and its agent stopped. Deleting a session with a turn shows the host's refusal |
| An untrusted folder | The window does not send the prompt and calls nothing on the host; the host's own refusal (`-32009`) checked with the TypeScript client |

**Fixed in H1.**

| Fault | Cause | Fix |
|---|---|---|
| `/` showed only VS Code's own commands; no `completions` call | the window sends `completions` only after a character listed in `initialize.completionTriggerCharacters`, and the host listed none | `completionTriggerCharacters: ["/"]` |
| On macOS, a missing file inside the working directory got `-32009`, not `-32008` (two `ahp_endpoint.rs` tests failed there) | the roots are canonical (`/private/var/...`), and a path that cannot be canonicalized was compared as written (`/var/...`) | a missing path is compared through the canonical form of its nearest existing ancestor; a missing path behind a link out of the root is now "outside" too |
| A refused request left no trace in the log | only internal errors were logged | one line per refused request: method and code, and the message except for `resource*` (it names a path); a missing file in `resource*` at info |

**Seen in the log, not changed.** After a reload the window once called `createSession`
without `workingDirectories` (`-32602`) and carried on. Before the first session of a
folder exists, its `resourceRead` calls got `-32009`, because `resourceRead` read only
inside the working directory of a daemon session (section 13); changed below.
`createResourceWatch` is still the only unsupported method.

**Tests (verified on macOS arm64, 2026-12-06).** `cargo test -p zycode-ahp -p
zycode-daemon` (two new unit tests in `resources.rs`; `ahp_endpoint.rs` and the conformance
test check `completionTriggerCharacters`), `fmt` and `clippy -D warnings` clean; the
conformance test with the mock engine and with the real Python agent.

**Linux (2026-12-06, `ff89dd5`).** Rust workspace: 210 tests pass, `fmt` and `clippy -D
warnings` clean; the conformance test with the mock engine and with the real Python agent.

**Leads for the hidden pickers (read in VS Code's source, commit `89a54bb`; not checked in
the window).** In a running session the Agents window reads its settings from a cache
(`_runningSessionConfigs` in `baseAgentHostSessionsProvider.ts`), filled from the draft's
`resolveSessionConfig` result at the first send and from `SessionState.config` when it
subscribes; a picker shows only when that cache has the session and the property is
`sessionMutable` (`agentHostSessionConfigPicker.ts`). The cache entry is deleted when a
`listSessions` refresh does not list the session. The window creates one session when the
new-session view opens and another at Send (the first is disposed), so the entry may be
under the other session's id. Next step: log `subscribe` and `listSessions` in the order
the window calls them around the first turn.

**`resourceRead` in trusted folders.** 已定，resourceRead 的边界放宽到已信任的文件夹（用户，2026-12-06）。
The window reads a folder's `.mcp.json`, `.vscode/mcp.json` and agent settings files
before a session of that folder exists. `resourceRead` now also reads inside a folder that
the user trusted:

- The folder is the nearest one at or above the file's canonical path that is in the
  daemon's trust store and whose saved fingerprint still matches
  (`TrustedRepoGate::trusted_ancestor`). The same check as `createSession` (invariant 9):
  trust comes from the trust store in the daemon's home, never from a file in the project.
- The lookup uses the canonical path (symlinks followed), so a link inside a trusted folder
  that points out of it does not make its target readable.
- Still read-only, at most 8 MiB. A path outside every boundary gets `-32009` whether or
  not it exists.

Tests: `ahp_resource_read_in_a_trusted_folder_without_a_session` in `ahp_endpoint.rs`:
a trusted folder with no session is readable (also a sub-folder; a missing file is
`-32008`); `-32009` for a folder that is not trusted, through a link out of the trusted
folder (Unix), after a gated project file changed the fingerprint, and after trust is
revoked. Verified on Linux: Rust workspace 211 tests, `fmt` and `clippy -D warnings`
clean, the conformance test with the mock engine and with the real Python agent. Not run in
the Agents window.

**Not verified.** Windows for the `resources.rs` changes (path checks, trusted folders).
`resourceRead` of a trusted folder in the Agents window. Why the window hides the settings
pickers of a running session. A second model in the model list.

## 15. Phase H2: reconnect, restart, lag and races (2026-12-06)

**What was built.**

| Item | Choice |
|---|---|
| Replay log | The hub keeps the latest action envelopes (at most 4096 actions and 16 MiB) in send order. `reconnect` with a `lastSeenServerSeq` that the log covers returns `{type: "replay", actions, missing}`: the missed actions of the channels the client asks for, and the channels that no longer exist in `missing`. Otherwise `{type: "snapshot", snapshots}` for the channels that exist. Root notifications (`root/sessionAdded`, `root/sessionSummaryChanged`, ...) are not replayed; AHP says a client calls `listSessions` again |
| `serverSeq` across restarts | AHP has no epoch. The first `serverSeq` of a run is the clock in milliseconds times 1000, so a later run starts above any number an earlier run reached, and a client of the earlier run gets snapshots. The value stays below 2^53 (exact in JavaScript) until about the year 2255. The official TypeScript client keeps the highest `serverSeq` it saw and never lowers it, so a run that started again from 0 would make it replay from a wrong place |
| Reply order | A reply that carries state (`initialize`, `subscribe`, `reconnect`) goes out before any action that follows it: the connection holds later frames until the reply is sent. Before H2 an action could reach a client before the snapshot it follows |
| Lagged session events | When the hub misses events of a session (its bus subscription lags), it rebuilds the session's projection from a daemon snapshot. It keeps what clients own: `activeClients`, the draft, the read and archived flags. AHP has no action that replaces a channel's state, so the hub closes each connection subscribed to that session with WebSocket code 1012 (service restart), and moves the replay floor above every number sent so far: their `reconnect` gets snapshots. Other connections stay open |
| Effects in order | A session's client effects (prompt, cancel, answers, settings) run one after another, in the order of the clients' actions. A prompt's effect ends when its turn has begun, not when it ends |
| Cancel right after a prompt | Before H2 a `chat/turnCancelled` sent right after `chat/turnStarted` could reach the daemon before the turn existed: the daemon found nothing to cancel, and the turn ran to its end while the window showed it cancelled. Now the cancel waits until the turn has begun (`DaemonState::submit_prompt_with` reports it), and a worker that gets a cancel before it sent `session/prompt` to the agent does not send it and ends the turn as cancelled (the Python worker holds one lock for "check for a cancel, send the prompt" and for "record a cancel") |
| A question answered elsewhere | Already in H0 (the projection shows another client's answer, and a late answer gets a rejection); H2 adds endpoint tests for an answer from another daemon client and from a second AHP connection |

The mock engine changed with this: `cancel` no longer sends `turn_finished` by itself (the
turn ends as cancelled at its next step, and only once), and a prompt that starts with
`/hold` starts 100 ms late and then waits for a cancel, for the race tests.

**Tests (verified on Linux, 2026-12-06).**

- `ahp_endpoint.rs`:
  - `ahp_h2_reconnect_replays_missed_actions_or_sends_snapshots`: a client goes away, another runs a turn; the reconnect replays the missed actions in order, `missing` lists a gone channel, and the old snapshots plus the replay equal fresh snapshots (applied with the `ahp` reducers); live actions follow. A gap the log does not cover, and a number above the host's, get snapshots. After a daemon restart the old client gets snapshots, and the new run's `serverSeq` is above the old one.
  - `ahp_h2_lagged_session_events_resync_subscribed_clients`: 5000 events emitted on the bus before the hub's pump runs; the subscribed connection is closed with 1012, a root-only connection stays open, the reconnect gets snapshots, and the next turn works.
  - `ahp_h2_cancellation_races`: a cancel sent right after a `/hold` prompt ends that turn (the test fails when effects run in parallel, as before H2: the cancelled turn ran); a second cancel, a late answer after a cancel, and a cancel without a turn are refused.
  - `ahp_h2_a_question_answered_by_another_client`: an answer through the daemon bus (another daemon client) and an answer from a second AHP connection; one answer only, and the first client's late answer is refused.
- Unit tests: the log drops old actions and raises the replay floor; the first `serverSeq` is below 2^53; `SessionProjection::resync` keeps what clients own; a client cancel that crosses the daemon's normal end of the turn.
- The conformance test: a second official TypeScript client calls `reconnect` with an older `serverSeq`, gets `replay`, and the TypeScript chat reducer brings the old snapshot to the host's current one. It passes with the mock engine and with the real Python agent.
- Rust workspace: 219 tests pass, `fmt` and `clippy -D warnings` clean.

**`vscode/requestWorkspaceTrust` (for D5; read in VS Code's source, commit `3dea94f`, not
yet used).** A request from the host to the client (`src/vs/platform/agentHost/common/agentHostExtensionProtocol.ts`):
params `{ workspace: <file: URI>, trustedParent?: <file: URI> }`, result `{ trusted: boolean }`.
The client (`agentHostProtocolClient.ts`) shows VS Code's own trust dialog with the message
"An agent session will be able to read files, run commands, and make changes in this
folder." and answers `trusted: true` only when the person trusts it. It needs no capability
from the client, and VS Code's own host sets no time limit on it. If VS Code already trusts
the folder (for example a parent folder), it answers `true` without a dialog. Plan for H3:
`createSession` in a folder that is not trusted sends this request to the client that
called it; on `true` the daemon records trust for the folder (as the desktop app does, with
the current fingerprint), then creates the session; on `false`, an error or a closed
connection, `-32009` as now. Trust still never comes from a file in the project
(invariant 9). VS Code also sends its own trusted folders to a host in its root config
(`AgentHostWorkspaceTrustForwarder`); zycode does not take trust from that list.

**Not verified.**

- The Agents window after H2 (macOS): whether it reconnects after a close with 1012, and
  whether its own client handles `replay` as the official TypeScript client does.
- The Python worker's path for a cancel that comes before `session/prompt` is sent: no test
  reaches that window with a real agent (the mock engine has the same logic and is tested).
- Windows.

## 16. Phase H3: steering, terminals, file edits, usage, trust prompt (2026-12-06)

**What was built.**

| Item | Choice |
|---|---|
| Steering (D4) | A client's `chat/pendingMessageSet` of kind `steering` while a turn runs goes to the agent as `zycode/session/steer`, with the pending message's id as the steer id. When the agent takes it into the turn (`SteerAnnounced`), the host sends `chat/pendingMessageRemoved`. The client cannot remove a steering message that the agent has (the action is rejected, as VS Code's own host does). A steering message that the turn did not use (the agent dropped it at the end, or answered `idle`) waits, and starts the next turn. A stopped turn removes all steering messages; so does an agent answer `aborting` |
| Queued messages | A `chat/pendingMessageSet` of kind `queued` waits for the end of the turn. When the chat is idle, the host starts the next turn itself: a waiting steering message first, then the queued messages in order (`chat/turnStarted` with `queuedMessageId`, then the prompt with the message's model). A pending message set while the chat is idle starts a turn at once (AHP: the server SHOULD consume it). The client may remove or reorder queued messages. A plain `chat/turnStarted` while a turn runs is still rejected |
| Terminals | A `bash` call carries VS Code's rendering hint in `chat/toolCallStart._meta`: `toolKind: "terminal"`, `language: "bash"` (the tool runs bash on every platform) and `vscode.terminalWorkingDirectory` (the session's folder). `chat/toolCallReady` carries the call's input (`toolInput`, the ACP `rawInput` as JSON text) for every tool, so VS Code shows the command. While a tool runs, its output so far goes out as `chat/toolCallContentChanged` (text content), at most every 250 ms; the complete output comes with `chat/toolCallComplete`. No terminal channel is offered (no `agenthost-terminal:` resource, no PTY): the output is plain text |
| File edits (diff view) | The daemon reads the ACP `diff` content of a finished tool call (`path`, `oldText`, `newText`; at most 1 MiB for one file). The host adds a `fileEdit` content to `chat/toolCallComplete`: the file's `file:` URI (a relative path is in the session's folder), and both texts as content references with the URI scheme `zycode-content:/<daemon session id>/<n>`, which `resourceRead` serves. The host keeps these texts in memory, at most 32 MiB for each session, the oldest dropped first; a text no longer kept is `-32008`. `diff` has the lines added and removed (left out when the changed part is too large to count). The `edit` tool sends a patch, not the file, for a file over 256 KiB: such a diff is not shown. A `write` has no old text: it shows as a new file, also over an existing file (all its lines added) |
| `write` diff in the agent | Before H3 the ACP `diff` of `write` had the tool's status message ("Successfully wrote ...") as `newText`. It now has the written text (`oldText` absent), up to 256 KiB of UTF-8. A larger write, and a failed `write` or `edit`, has a text content with the tool's message and no `diff` (changed in §19.7; before, a larger write kept the old form). This changes what every ACP client of the agent gets |
| Usage | The Python agent fills the ACP `PromptResponse.usage` (marked UNSTABLE in ACP; a client that does not know it ignores it): the sum over the model calls of the prompt, from the numbers of the provider only (a prompt with none has no usage). `inputTokens` includes the cached tokens, as LangChain counts them; `cachedReadTokens` and `cachedWriteTokens` say how many of them were cached (corrected in section 18: this row first said the opposite, and the total added the cache numbers twice). The daemon sends it as `TurnUsage` before `TurnFinished`; the host sends `chat/usage` with `inputTokens`, `outputTokens`, `cacheReadTokens` and the session's model. The context window (`usage_update`) is not sent: AHP has no field for it, and VS Code reads its context gauge only from a key of another provider |
| Trust prompt (D5) | `createSession` in a folder that zycode does not trust sends `vscode/requestWorkspaceTrust { workspace }` to the client that called it, and waits at most 10 minutes. On `trusted: true` the daemon records trust for the folder as it is now (its fingerprint), as when the person trusts it in the zycode app, and creates the session. Any other answer, an error (a client without the method answers "method not found"), a closed connection or no answer in time: `-32009`, nothing recorded. The list of folders that VS Code trusts and forwards in its settings is not used. Host-to-client requests are new in H3: the hub numbers them, sends them on the caller's connection, and takes the response by its id |

New daemon events: `ToolStart.raw_input`, `ToolEnd.diffs`, `TurnUsage`. They are internal to
the daemon (not ACP wire items). Nothing new on the ACP wire is outside standard ACP, so the
ACP extension registry does not change. The mock engine changed with this: a turn ends by
dropping the steers it did not use (`SteerCleared`), as the agent reports them; `/edit <path>`
reports a file edit; `/usage` reports fixed token numbers.

**Caveat (D5).** VS Code answers `trusted: true` without a dialog when it already trusts the
folder (for example a parent folder that the person trusted in VS Code). So VS Code's trust
of a folder becomes zycode's trust of it when the Agents window creates a session there.
The prompt is VS Code's own; its text says that an agent session can read files, run
commands and make changes in the folder.

**Tests (verified on Linux, 2026-12-06).**

- `ahp_endpoint.rs`:
  - `ahp_h3_steering_and_queued_messages`: a steering message in a `/slow` turn reaches the agent and is removed when used, and the client cannot take it back; queued messages run in order after the turn, a removed one does not run; a steering message the turn did not use starts the next turn; a stopped turn drops its steering message; a pending message in an idle chat starts a turn at once.
  - `ahp_h3_trust_prompt_for_an_untrusted_folder`: `false` is refused and records nothing; `true` creates the session and records trust; a trusted folder is not asked again; a changed project (a new `.pi/SYSTEM.md`) is asked again; a connection that closes while the prompt is open gets no session and no trust. The H0 test now also checks that the host asks a client without trust prompts and still refuses.
  - `ahp_h3_file_edits_show_as_a_diff`: the `fileEdit` content of `/edit`, its file URI in the session's folder, the line counts, and both texts read back with `resourceRead`; an unknown content URI is refused.
  - `ahp_h3_usage_of_a_turn`: `chat/usage` with the numbers, and the turn in the snapshot keeps them.
  - The H0 full-turn test also checks the terminal hint, `toolInput`, and the running output.
- Unit tests: steering answers (`aborting`, `idle`) and the next turn; `resync` keeps pending messages but not a steering message the agent used meanwhile; the terminal hint and `toolInput`; line counts; a patch from `edit` is not shown and a `write` shows as a new file; `TokenUsage` and `FileDiff` read from ACP JSON.
- Python: `prompt_usage` (sum of the calls, none without numbers); the `PromptResponse` of a prompt with a tool loop has the usage of both calls, and the next prompt counts only its own; the `write` diff has the written text. All tests of `packages/pi-agent-cli` pass (4254 passed, 7 skipped); `ruff check` and `ruff format --check` clean.
- The conformance test (official TypeScript client and reducers): the terminal hint and `toolInput` of the `bash` call; a session in an untrusted folder after the client's trust prompt (`setServerRequestHandler`); with the mock engine, a steering message, a file edit read back with `resourceRead`, and `chat/usage`, and the client's state equals the host's snapshot. It passes with the mock engine and with the real Python agent (the H3 mock-only part is skipped there).
- With the real Python agent and the official TypeScript client (a script, not in the repository): a `write` and an `edit` give a `fileEdit` whose texts read back equal the file before and after.
- Rust workspace: 230 tests pass, `fmt` and `clippy -D warnings` clean.

**Not built in H3.** The AHP changeset catalogue (`session/changesetsChanged`,
`chat/changesetsChanged` and a subscribable `changeset` channel, for example all changes of a
session or of a turn): the diff view is for each tool call only. A terminal channel with live
PTY output (`agenthost-terminal:`), and input to a running command. (Section 19: F1 builds
the catalogue, F2 a terminal channel with live output but no input.)

**Not verified.**

- The VS Code Agents window after H3 (macOS): how it shows steering and queued messages, the
  terminal rendering of a `bash` call, the edit pills and diff view (that it reads
  `zycode-content:` URIs through `resourceRead`), the usage, and the trust dialog.
- Steering with the real Python agent: the endpoint and conformance tests use the mock engine.
  The race where a steering message reaches the agent just as its run ends (the agent may
  hold it and the host may also start a turn with it) is not tested. (Section 19, F3.)
- `chat/usage` with a real provider: the test agent's model gives no numbers.
- Windows.

## 17. Phase H4: Path B in the VS Code extension (2026-12-06)

Sources: section 6, decisions D8 to D11, and VS Code's source (`microsoft/vscode` `main`,
2026-12-05): `vscode.proposed.remoteAgentHost.d.ts`, `extensionRemoteAgentHosts.ts`,
`remoteAgentHostService.ts`, `agentHostUri.ts`.

**What was built.**

| Item | Choice |
|---|---|
| Opt-in file (D10) | The daemon reads `<home>/daemon/ahp.json` at start. `{"enabled": true}` turns the AHP endpoint on as `--ahp` does, whichever client starts the daemon; an optional `"port"` asks for a port. Anything else (no file, `false`, not JSON, a bad port) serves no endpoint; a file that is not valid is logged. Only the extension writes the file (owner-only, through a rename), and it keeps other keys |
| Stable address | VS Code keeps the user's name for a host, and whether the user disconnected it, by its address. The daemon writes the port of its endpoint to `<home>/daemon/ahp.port` and tries it at the next start: first the port of `ahp.json` (when it names one), then the remembered port, then one from the OS. A port given with `--ahp-port` must be free, as before. The token in `ahp.token` already stays across restarts |
| Daemon program (D8) | `zycode.daemonPath` (machine scope; an absolute path or a name on `PATH`), else `bin/zycode-daemon` of the package. The extension does not search `PATH` itself. It starts the daemon detached with `--home <home>` and waits at most 10 s for `daemon.json` with `ahp_port`. A daemon started by the extension takes `zycode.agentPath` as `ZYCODE_AGENT_BIN` (no arguments) or `PI_PYTHON` (`-m pi_agent_cli`); other arguments are not passed, and the log says so. A daemon is shared: one that runs already keeps its own agent |
| Opt-in setting (D9) | `zycode.agentsWindow.enabled`, default `false`, scope `machine` (D15, 2026-12-07; it was `application`): a folder cannot set it, Settings Sync does not copy it, and a remote window does not take the local value. In a remote window the controller writes and starts nothing and says so once. Commands **Use zycode in the Agents window** (sets it, and asks again after an earlier no) and **Stop using zycode in the Agents window** |
| Activation | `onStartupFinished` is added, so the host is there before the user opens the Agents window. The chat agent no longer starts at activation: it starts when the chat view is ready (as before) or when Past chats shows. With the setting off, a start of VS Code starts no agent and no daemon and writes nothing |
| Proposed API | `vscode.chat.registerRemoteAgentHost({ name: "zycode", address: "127.0.0.1:<port>/ahp", connectionToken })`. VS Code defines the function also where the extension may not use it, and the call then throws; a throw means "not available". The registration is disposed when the setting is turned off or the extension stops. A published package must not declare a proposed API (`vsce publish` refuses it), so the release VSIX declares none; `package.mjs --proposed-api` makes a `-proposed.vsix` for VS Code Insiders with `--enable-proposed-api zycode.zycode` |
| Stable fallback (D11) | Without the API, the extension asks (a modal, only in the focused window) before it writes. On yes it first adds `chat.remoteAgentHosts` to `settingsSync.ignoredSettings` (unless it is there), then adds or updates the entry `zycode` in the user setting `chat.remoteAgentHosts`, and keeps the other entries and their order. It records in its global state what it added. A no is remembered; only the command asks again. When the address changes it asks again before it updates its own entry. Off removes only the entry and the sync item that it added |
| Keep-alive | The extension keeps a WebSocket to the endpoint (Node's `WebSocket`, token in `tkn`). The daemon counts it as a client, so it does not stop for idleness while VS Code runs. When the socket closes, or is not open after 10 s (a socket whose daemon stops during the handshake can stay "connecting" with no event), the extension checks again after 2 s, then 4 s, up to 60 s, and starts the daemon again |
| Daemon without AHP | A daemon that runs without the endpoint cannot open it. The extension says so once and checks again every 30 s; the daemon's next start serves it (the opt-in file) |
| Packaging (D8) | `agent-assets.json` can pin `targets.<target>.daemon` (the release asset `zycode-daemon-<platform>`, size, sha256). `pin-agent` pins it only for a release after 1.3.0 (1.3.0 has no AHP endpoint) and for the targets the release builds a daemon for (four at H4; §19.5 adds `darwin-x64`). The package script downloads and checks it; `check-vsix` checks the exec bit, size and sha256, and refuses a daemon that is not pinned and a proposed API in a release package. `THIRD-PARTY-NOTICES` gets part 4, the Rust crates of the daemon from `cargo metadata --locked` (122 crates today, among them one MPL-2.0 crate, `option-ext`) |

No ACP or AHP wire item is new; `ahp.json` and `ahp.port` are files of the daemon's home.

**Tests (verified on Linux, 2026-12-06).**

- Rust: `rm2_lifecycle.rs` `ahp_opt_in_file_serves_ahp_and_keeps_the_port`: no file, `false`, a
  string, a bad port, not JSON and an array serve no endpoint; `{"enabled": true}` does, with
  `ahp.port` written; the next start has the same port and token; a home whose remembered port
  is taken gets another one. Rust workspace: 231 tests pass, `fmt` and `clippy -D warnings`
  clean. The AHP conformance test still passes with the mock engine.
- Extension, `test/agent-host.test.ts`: reading `daemon.json` (none, a dead process, without
  AHP, a bad token), the address form, the opt-in file (owner-only, other keys kept), the daemon
  program, the agent variables, the `chat.remoteAgentHosts` and `settingsSync.ignoredSettings`
  edits, and `ensureEndpoint` (use, report, start and wait, give up). With
  `ZYCODE_DAEMON_BIN=crates/target/debug/zycode-daemon` two more tests start the real daemon:
  the endpoint takes the token as `tkn` and refuses another one, the next daemon has the same
  address and token, and the controller starts the daemon again after it stops, with the
  registration kept.
- Extension, `test/agents-window.test.ts`: nothing happens while the setting is off; the API
  path (registration, keep-alive, no token in the log); a running daemon with no daemon program;
  a daemon without AHP; the Stable fallback (question, the sync item before the entry, the
  user's own entries kept, a no remembered, the command asks again, only the focused window
  asks, a changed address, a refused write); off removes only what zycode added;
  `openSocket` gives up on a handshake with no answer.
- Packaging: `test/packaging.test.ts` (the daemon pins, the setting's default and scope,
  `onStartupFinished`, no proposed API in `package.json`, the crate list of part 4). A real run of
  `npm run package linux-x64` with a temporary daemon pin (the local debug build in the
  download cache) and of `--proposed-api`: both VSIX files pass `check-vsix`, each fails the
  other's check, and without the pin the first one fails ("not pinned").
- `npm run check` (typecheck, lint, 615 tests) passes.

**Not verified.**

- Any VS Code: the extension was not run in VS Code Stable or Insiders. Not seen: that
  `registerRemoteAgentHost` works for zycode in Insiders with `--enable-proposed-api`; that the
  Agents window lists a host that an extension in an editor window registered (the
  registrations are per window, and whether the Agents window runs zycode's extension host is
  not known); that `chat.remoteAgentHosts` can be written from an editor window (the setting is
  registered by the Agents window's code; if an editor window does not know it, the write fails
  and the extension shows VS Code's error); the modal text.
- macOS and Windows for the extension's daemon start (detached process, `process.kill(pid, 0)`,
  the owner-only file mode of `ahp.json` on Windows).
- A release VSIX with a daemon: no release after 1.3.0 exists yet, so no daemon is pinned and
  `part 4` of the notices was made only in the run above.


## 18. Phases H2–H4 in VS Code on macOS (2026-12-06)

VS Code 1.149.0 Stable (`fd90a6d`, arm64), macOS 27.2.1 (arm64). The daemon is the debug
build of `f3450fc` (`crates/target/debug/zycode-daemon`, through `zycode.daemonPath`) with the
real Python agent of the checkout's `.venv` and the user's configured model; zycode home
`~/.zycode`. VS Code Insiders is not installed on this Mac, so the proposed API was tried in
Stable with `--enable-proposed-api zycode.zycode`. The H4 runs after the first one used a
second VS Code instance with its own `--user-data-dir` and `--extensions-dir` (no sign-in),
so the user's own VS Code and settings were not changed. `zycode.agentsWindow.enabled` was
set by editing `settings.json` (the same as the command, which sets it): the commands were
not run.

**Mac tests (verified).** `cargo test -p zycode-daemon` passes. `npm ci && npm run check` in
`vscode/` passes. `ZYCODE_DAEMON_BIN=../crates/target/debug/zycode-daemon npx vitest run
test/agent-host.test.ts`: 20 tests pass, none skipped; the two tests that start the real
daemon detached pass, so the extension's daemon start (detached process, `process.kill(pid,
0)`, the owner-only `ahp.json`) works on macOS.

**V1: the proposed API.**

| Check | Result |
|---|---|
| Stable 1.149 with `--enable-proposed-api zycode.zycode` and `enabledApiProposals: ["remoteAgentHost"]` | Allowed. Development mode: the log has "starting …zycode-daemon (setting)", "daemon started", "registered the host 127.0.0.1:65528/ahp with VS Code". `ahp.json` is `{"enabled": true}`; `daemon.json` has `ahp_port` 65528 and `ahp.port` is 65528. No modal; `settings.json` gets no `chat.remoteAgentHosts` |
| Does the Agents window list it? (development mode, as built in H4) | **No.** The Agents window has its own extension host, and the editor window's registration is not seen there (its log: `[RemoteAgentHost] Reconciling: desired=[]`). The Agents window runs only extensions that VS Code allows there: those in `product.json` `sessionsWindowAllowedExtensions`, those that the user allows (`extensions.supportAgentsWindow`), and those that declare `capabilities.agentsWindow.supported: true` in `package.json` (`canExecuteOnSessionsWindow`). zycode declared nothing, so it did not run there; an extension in development mode never runs there |
| With the fix (below), installed package with the proposal, `--enable-proposed-api` | zycode runs in both windows and each registers the host. The Agents window: `Registered agent zycode from 127.0.0.1:65528/ahp`, `Connected`; its remote picker lists **zycode — Connected**. Selecting it gives the host's folder picker ("Select Folder on zycode", read through AHP) |
| Daemon killed | Both windows' extensions start it again 2 s later; one daemon (pid 2913) on the same port 65528. The Agents window: "Transport lost", one failed attempt, "Reconnected" 3 s after the kill |
| Setting turned off | Both windows: `Disconnecting from 127.0.0.1:65528/ahp`; `ahp.json` is `{"enabled": false}` |

**V2: Stable without the proposed API.**

| Check | Result |
|---|---|
| Daemon without AHP runs (started by hand with `ahp.json` false), then the setting is turned on (D10) | Info message: "zycode: the zycode daemon that runs now (process 3147, started by the zycode app or zypi) does not serve the Agents window. It does from its next start. …". No new daemon. After that daemon was stopped, the extension started one with AHP 12 s later (the 30 s check) |
| `registerRemoteAgentHost` | Throws "Extension 'zycode.zycode' CANNOT use API proposal: remoteAgentHost"; the fallback runs |
| The modal | "Add zycode to the Agents window?", with the detail text of `agents-window.ts`, buttons Cancel and **Add to settings** |
| Add to settings, in an editor window (as built in H4) | **Fails**: "zycode: VS Code did not save the setting: Unable to write to User Settings because chat.remoteAgentHosts is not a registered configuration." The sync item was already written. VS Code 1.149 registers `chat.remoteAgentHosts` only in the Agents window's workbench (`sessions.desktop.main.js`), not in the editor's |
| Add to settings, in the Agents window | Works: the entry `zycode` (`127.0.0.1:65528/ahp`, with the token) is added after the user's own entry, `settingsSync.ignoredSettings` gets `chat.remoteAgentHosts`; the Agents window connects at once and lists **zycode — Connected** |
| With the fix: the setting turned on in an editor window | The editor window does not ask and writes nothing (log: "this window has no chat.remoteAgentHosts; zycode in the Agents window adds the entry"); the Agents window asks when it opens, and the yes adds both items |
| Setting turned off | The entry and the sync item that zycode added are removed; the user's own entry (`mine`) and own sync item (`editor.fontSize`) stay. No error in the editor window |

**Faults found and fixed.**

| Fault | Cause | Fix |
|---|---|---|
| zycode never runs in the Agents window, so neither the API registration nor the settings entry reaches it | VS Code runs an extension in the Agents window only when it declares support (or is on the product's list, or the user allows it) | `package.json`: `capabilities.agentsWindow.supported: true`. Test: `packaging.test.ts` "runs in the Agents window" |
| The Stable fallback asks in the editor window and the write fails there | `chat.remoteAgentHosts` is a registered setting only in the Agents window | The extension asks and writes only where the setting is registered (`inspect(...).defaultValue` is defined; its default is `[]`). An editor window logs this once; from the command it says "open the Agents window". Off writes the entry only there too. Test: `agents-window.test.ts` "asks and writes only in the Agents window" (fails on the H4 code) |

Seen and noted: the Agents window uses its own profile (`profiles/builtin/agents`), which
shares settings and extensions with the default profile but has its own global state. So the
"what zycode added" records of the Agents window and of an editor window are separate; with
the fix all writes happen in the Agents window, which removes them. If the setting is turned
off while no Agents window is open, the entry stays until an Agents window opens (not run).

**V3: H2 and H3 in the Agents window.** The second instance with the fixed Stable package
(V2), the host from `chat.remoteAgentHosts`, a session in a new folder. The prompts were typed
by the user (the automation of this run can only click in VS Code); the user reported what the
window showed, and the rest was checked in screenshots, VS Code's logs and an AHP client that
subscribed to the chat (a script, not in the repository).

| Check | Result | Matches section 16? |
|---|---|---|
| Steering and a queued message | Shown as pending; the steering message goes away when the agent takes it; the queued one runs after the turn (user) | Yes |
| Terminal (`ls -la`, `sleep 20; echo done`) | Rendered as a terminal call with the command; the permission question, the running output and the result (user) | Yes (see the note in §19.7: the daemon of that time read no output of the real agent, also not at the end; where the output that showed came from is not known) |
| File edits (an `edit` and a `write`) | The turn shows "Edited 2 files … +2 −1" with a pill for each file (`notes.txt +1 −1`, `todo.txt +1 −0`). The `notes.txt` pill opens a side-by-side diff (`line two` → `line 2`); the `todo.txt` pill opens the new file. VS Code's log has no failed `resourceRead` of a `zycode-content:` URI. The **Changes** panel of the session stays empty: it needs the changeset catalogue, which H3 did not build. The user's "diff does not open" was this panel | Yes (the panel is a known gap) |
| Usage | The window shows no token numbers. The host sends them: the chat's snapshot has `usage` in each of the three turns (`inputTokens`, `outputTokens`, `cacheReadTokens`, `model`). VS Code 1.149 takes `chat/usage` into its own records of model calls; no place in the session view that shows them was found | Host side yes; not shown by the window |
| Trust (D5) | Choosing a folder that VS Code does not trust shows VS Code's own dialog before any session exists. Cancel: no session, no call to the host. **Trust Folder & Continue**: VS Code trusts the folder, then answers the host's `vscode/requestWorkspaceTrust` with yes and no second dialog; the daemon's trust store (`agent/trust.json`) has both test folders afterwards. The `-32009` refusal was not seen in the window, because this path never sends `createSession` for a folder that VS Code does not trust | Yes; the caveat of section 16 applies to every folder chosen this way |
| F4: pickers after a turn | Permissions and Thinking show before the first turn and are hidden after it (user) | Open, as in section 14 |

Usage numbers, fixed after the run. For one model call the session file has `input` 5772 and
`cacheRead` 5632, and the call before it `input` 5642: `input` is the whole prompt input,
with the cached part in it, as LangChain counts it (the Rust adapters count the same way).
VS Code reads `chat/usage` the same way: its total is `inputTokens` plus `outputTokens`, and
`cacheReadTokens` is a part of the input. So the numbers the host sent were right, and section
16 described them wrongly. The fault was in the Python agent's `prompt_usage`: its
`totalTokens` added the cache numbers to the input a second time. Now `totalTokens` is input
plus output (`test_context_usage.py`), and section 16 is corrected. The AHP host does not send
`totalTokens`, so the Agents window was not affected; an ACP client that reads
`PromptResponse.usage.totalTokens` was. Verified with the real agent and the user's model
over ACP (a script, not in the repository): two prompts with a `read` call each (two model
calls each). Each `PromptResponse.usage` equals the sum of the session file's calls
(`inputTokens` 11361 and 11517, `cachedReadTokens` 5632 each), and `totalTokens` is input plus
output (11403 and 11565; the code before the fix gave 5632 more). Not run again in the Agents
window.

**Tests (verified on macOS arm64, 2026-12-06).** `npm run check` in `vscode/` (typecheck,
lint, 545 tests) passes after the fix; `scripts/tests/test_repo_policy.py` passes.

**Not verified.** VS Code Insiders. Windows and Linux in VS Code. The commands **Use zycode in
the Agents window** and **Stop using zycode in the Agents window** (the setting was edited
instead). The user's own VS Code profile with a GitHub sign-in (the second instance had no
sign-in). Turning the setting off with no Agents window open. The `-32009` refusal of an
untrusted folder in the window. Where, if anywhere, VS Code shows the usage of an agent-host
turn. Why the pickers hide after a turn (F4).

## 19. F1–F3, F4 recorded, release preparation (2026-12-06)

The request: do F1, F2 and F3, then prepare the release; only record F4 (user, 2026-12-06).
VS Code source read for this: 1.149 (`changesets.ts`, `agentHostChangesets.ts`,
`agentHostTerminal*.ts`), and AHP 1.1.0 (`ahp-types`, `ahp` reducers, the TypeScript package
`@microsoft/agent-host-protocol` 1.1.0).

### 19.1 F1: the changeset catalogue (the Changes panel)

| Item | Choice |
|---|---|
| Catalogue | Two changesets, on the session state and on the chat state: **Session** (`ahp-changeset:/<daemon session id>/session`, `changeKind: "session"`) and **This Turn** (`ahp-changeset:/<id>/turn/{turnId}`, `changeKind: "turn"`). Both have no `capabilities`: no review, no operations. It is on the chat too because VS Code 1.149 takes no catalogue from the session alone when it has only the `session` kind (`resolveChatChangesetCatalogue`) |
| Channel | A client subscribes to a changeset URI; the snapshot is `ChangesetState` with `status: "ready"` and the files. A turn with no change (also a turn id that the host does not know) is an empty ready state; a URI of a session that does not exist, or of an unknown form, is `-32001` |
| Files | One `ChangesetFile` for each file (`id` is its `file:` URI). `edit` is a `FileEdit` whose sides are content references to the `zycode-content:` texts of H3 (read with `resourceRead`): `before` is the text before the first edit in the session (or turn), `after` the text after the latest edit; a new file has no `before`. `diff` has the line counts. `nonce` is the `after` URI, so a client sees a new version. Limit: a `write` has no old text (§16), so a `write` over an existing file is a new file here too, with all its lines added |
| Updates | Each finished edit sends `changeset/fileSet` on the session changeset and on the turn changeset, after `chat/toolCallComplete`. A file whose text is again equal to its `before` text leaves the changeset (`changeset/fileRemoved`) |
| Summary | `listSessions` and `root/sessionSummaryChanged` carry `changes {files, additions, deletions}` of the session changeset (no `changes` before the first edit; no line counts when a file has none) |
| Limits | The texts are the H3 texts: at most 32 MiB for each session, the oldest dropped first. A `resourceRead` of a dropped text is `-32008`, as for the H3 diff view |
| Resync | A resync (lagged events, section 15) keeps the changesets |
| Client actions | A client action on a changeset channel is rejected ("This changeset has no review or operations") |

### 19.2 F2: the terminal channel of a `bash` call

| Item | Choice |
|---|---|
| Channel | At its first output, a running `bash` call gets the terminal `ahp-terminal:/<daemon session id>/<tool call id>`. `chat/toolCallContentChanged` puts a `terminal` content on the call (`isPty: false`); VS Code then attaches an output terminal to it. The state: `lifecycle {status: "running"}`, `claim {kind: "session", session, chat, turnId, toolCallId}`, `cwd` (the session's folder), `isPty: false` |
| Output | Output goes out as `terminal/data`. The H3 text content of a running call (`chat/toolCallContentChanged` with text) is gone for `bash`; other tools keep it. A terminal keeps at most 1 MiB; then it gets one note, "[zycode: more output is in the tool result]", and the rest is only in the tool result. Limit (§19.7, round 2): the live parts are exact only while the output fits in the `bash` tool's window (the last 2000 lines or 50 KiB). Past it, the agent's parts (X6) are not exact and the live terminal shows a garbled middle; the result is right, because it comes from the final text |
| End | `terminal/exited` with the exit code (the agent's `_meta.terminal_exit.exit_code` when it sends one, §19.7; else 0 for a success, else the code from the tool's "exited with code N" message), then `chat/toolCallComplete`, whose content is the terminal content with `result {preview, truncated, exitCode}` and then the output text. When the agent sends a final text for the call (the `output` of `tool_end`, §19.7 round 2), the preview and the text come from it, not from the live parts. A command that the tool stopped (a timeout, an abort) gets exit code 1 from the agent (registry X6) |
| Limits | At most 32 terminals for each session; the oldest terminal whose command has exited is dropped (its URI is then `-32001`). A running terminal is never dropped, so a session can have more than 32 while more than 32 commands run (§19.7, round 2) |
| Input | **Not built.** The `bash` tool of the agent runs the command without a PTY and with stdin closed (`/dev/null`), as `pi` does (faithful port). So a running command can take no input from any client. A `terminal/input` (and any other client action on the terminal) is rejected: "zycode runs shell commands without a terminal: they take no input". Input needs a PTY in the core tool and an ACP extension item to carry it; not decided |

### 19.3 F3: steering at the end of a run

The agent (`AgentHarness.steer`) refuses a steer when its run has ended (the answer
`queued: false, reason: "idle"`), and at its end it drops the steers it did not use with a
`queue_update` (`clearedSteerIds`). The host projection already handled every order of these
(section 16): a message the agent dropped or refused waits and starts the next turn once; a
late answer changes nothing.

The fault was in the daemon. It sent `SteerQueued` after it read the agent's answer, so
`SteerQueued` could come after the agent's `SteerCleared` or `SteerAnnounced` for the same
steer (the agent writes the notification before its answer). The session then kept a
pending steer for good: other clients and every later snapshot showed it, and a resync gave
it back to the chat.

Fix (`engine.rs`): the worker keeps the steers whose answer it has not read
(`SteersInFlight`). The reader marks a steer there when it sends its `SteerAnnounced` or
`SteerCleared`; `steer_answered` sends `SteerQueued` only for a steer that is not marked,
under the same lock, so the two events cannot cross.

Tests: four unit tests in `engine.rs` (cleared before the answer, announced before the answer,
the usual order, a refused or failed steer); two of them fail without the fix. One projection
test: a steer dropped before its answer, then the end of the turn, then the late answer: the
message starts one turn, and only one. Not tested with the real Python agent: the window of the
race is small and the test agent cannot hold it open.

### 19.4 F4 (recorded only): the pickers hide after the first turn

Seen in sections 14 and 18 (user, macOS, VS Code 1.149): in a session of the zycode host, the
Permissions and Thinking pickers show before the first turn and are hidden after it, and the
window sends no `session/configChanged`, although both properties are `sessionMutable`. The
leads are in section 14 (the window's cache of running-session settings, and the two sessions
the window creates). Not investigated in this round, not fixed.

### 19.5 Release preparation

| Item | Choice |
|---|---|
| R2: Intel Mac daemon | `release.yml` job `build-rust` builds `zycode-daemon-macos-x86_64` and `pi-rust-macos-x86_64` on `macos-15-intel` (the image `agent-binaries.yml` uses for the agent). Its Linux jobs run on `ubuntu-22.04` and `ubuntu-22.04-arm`, also the agent's images, and a step fails when a Linux binary's highest `GLIBC_` symbol version is above 2.35 (D13). `vscode/scripts/lib.mjs` maps `darwin-x64` to it, so `pin-agent` pins a daemon for all five targets of a release after 1.3.0 |
| R1: versions | 1.4.0 (minor: new features, nothing removed): the ten Python packages (with `pi-computer-use-py`, merged from `main`) and their pins and floors, the TUI crates and `tui/Cargo.lock`, the crates of `crates/` and their lock, the desktop app (`nsh.json`, `nsh.lock`, `zycode-nshm` and its lock). `scripts/tests/test_release_versions.py` passes. Not changed: `web/` (it names the published release; change it when 1.4.0 is out), `vscode/package.json` `zycodeAgentVersion` (set by `pin-agent` after the release), the daemon protocol version |
| R3: CHANGELOG | The root `CHANGELOG.md` `[1.4.0] - 2026-12-07` (renamed from `[Unreleased]`) has the AHP host (H0–H4, F1–F3), the Intel Mac daemon, the `write` diff and usage changes of the agent, and the faster start of #168. The release job takes the section under that heading as the GitHub release notes |
| R4: the faster start (#168) | 已定，#168（懒加载、PyInstaller `--onedir`、daemon 预热一个 agent 进程）随 1.4.0 一起发布（用户，2026-12-07）。已定，预热进程保持现状：daemon 一启动就预热一个 agent 进程，不等第一个会话（用户，2026-12-07）。The macOS desktop app puts the one-folder agent in `Contents/Resources/zycode-agent/` and a link in `Contents/MacOS/` (in `Contents/MacOS` the PyInstaller bootloader would read `Contents/Frameworks`). Only a tag runs this path: pull requests and dry runs package the pinned one-file 1.3.0 agent. So the macOS job of the `v1.4.0` release is its first test. Result: it failed, and a run by hand repaired it (section 19.8) |

Steps left for the person who releases (not done here; no tag, nothing published):

1. Rename `## [Unreleased]` in `CHANGELOG.md` to `## [1.4.0] - <date>` (the release job takes
   the notes from that heading). Done: `## [1.4.0] - 2026-12-07`.
2. Run the Release workflow by hand (a dry run) and check that `build-rust` gives five daemons,
   among them `zycode-daemon-macos-x86_64` (the `macos-15-intel` job has not run yet). Done on
   `1b15c36` (Release run 47746734005, Agent binaries run 47746737006): five daemons, the Linux
   daemons need glibc 2.34 at most, and five one-folder agent archives.
3. Tag `v1.4.0` and push the tag. Done: the user pushed `v1.4.0` (`1b15c36`); section 19.8.
4. After the release: `npm run pin-agent -- v1.4.0` in `vscode/` (only there: `web/` has no
   such script), the extension's version and changelog, then its publish workflow. Done: `69eb124`
   pinned `v1.4.0` (with `pi-computer-use-py==1.4.0`) and prepared `1.18.0`, and publish run
   `47790074174` on `main` (`9d5b06c`) published all five targets to Open VSX and Marketplace
   (`vscode/RELEASING.md`).
5. The README "Status" table: a row for the new PyPI package `pi-computer-use-py`, and the macOS
   x86_64 builds of `zycode-daemon` and `pi-rust`. Then `web/src/data/site.ts` to 1.4.0 by hand;
   the `web/` claims must equal that table (AGENTS.md). Done: `9d5b06c` updated the READMEs, docs,
   and `web/`; `Web CI` (`47789536680`) and Cloudflare `Workers Builds: zycode-web` succeeded, and
   `https://zycode.dev/` and `https://zycode.dev/zh/` serve `1.4.0`.

### 19.6 Tests and what is not verified

**Verified on Linux (2026-12-06), before the merge of `main`.** Rust workspace: all tests pass (`zycode-ahp` 43, the
daemon's unit tests 13, `ahp_endpoint.rs` 15), `fmt --check` and `clippy -D warnings` clean.
New endpoint test `ahp_f1_changesets_follow_the_edits` (catalogue, empty snapshots, `-32001`,
`fileSet` on both channels, both sides read back, the snapshot equal to the client's state,
`changes` in `listSessions`); the H0 full-turn test now checks the terminal content, the
terminal snapshot (output, `exited` with code 0) and the rejected `terminal/input`. The
conformance test (official TypeScript client and reducers) checks the session changeset with
`changesetReducer` and the terminal content and snapshot; it passes with the mock engine and
with the real Python agent (`bash` call `echo hello`). `npm run check` in `vscode/` passes
(617 tests). After the version change: all Python tests pass (7202 passed, 22 skipped), `ruff check` and `ruff format --check` clean, `zycode-daemon --version` shows 1.4.0, and `tui/Cargo.lock` resolves with `--locked`. The TUI tests were not run (only its version changed).

**Not verified.**

- The Agents window with F1 and F2 (macOS): that the Changes panel lists the files and opens
  the diffs, and that the output terminal shows the live output.
- F3 with the real Python agent and in the window.
- The `macos-15-intel` build of the daemon (it runs only in the Release workflow).
- Windows; VS Code Insiders.

### 19.7 Fixes from the review of the pull request (2026-12-06)

A review of the pull request found two faults that block the release, and smaller items.

**Blocking 1: the real agent's tool output did not reach the host.** The daemon took the
output of a running call from a string `rawOutput`, and the final text from nothing. Neither
agent sends a string `rawOutput`: the Python and the Rust agent send the output of `bash` as
`_meta.terminal_output.data` (the new part) and the exit code as `_meta.terminal_exit`, and the
text of other tools in the final `content`. So with the real agent the terminal channel of F2
stayed empty, the result had no preview, and the exit code came only from the status. The mock
engine sent the form the daemon read, so every test passed. The F2 rows above, §19.6 ("passes
with the real Python agent") and the CHANGELOG were true for the mock engine only.
Fix (`engine.rs`): a `tool_call_update` gives a `tool_update` from `_meta.terminal_output.data`;
a finished update with no terminal content gives one from the text blocks of its `content`; a
string `rawOutput` is still read for other agents. `tool_end` has the new optional field
`exit_code` (from `_meta.terminal_exit.exit_code`), and the projection takes it before the code
it reads from the text. A failed `write` or `edit` gives no diff.
Tests: two engine unit tests with the agents' real JSON; the conformance test now checks the
terminal text and the result preview (`hello`) with the real Python agent, and fails when the
`_meta` read is removed; a new CI step in `crates-ci.yml` runs the conformance test with the real
Python agent (`tests/_tool_agent.py`, `bash` call `echo hello`) on Linux. Not run again in the
Agents window. The V3 row of section 18 ("the running output and the result") was seen before
this fix. The daemon of that time (`ea9454a`) read only a string `rawOutput`, and the projection
takes no tool output from committed messages, so no output of the call reached the window (by
reading the code). Where the output that the user saw came from is not known (perhaps the agent's
answer quoted it). Check it again in the window.

**Blocking 2: the Stable fallback.** Two tests in `vscode/test/agents-window.test.ts`: the
sync exclusion is written before the entry that holds the token, and no entry is written when the
exclusion cannot be saved.

**Smaller items fixed.**

| Item | Fix |
|---|---|
| `write` diff of the agent | The size limit counts UTF-8 bytes (256 KiB), not characters. Over it, and for a failed `write` or `edit`, the content is a text block with the tool's message, never a `diff` with that message as the file |
| Usage of a prompt | A second `session/prompt` that the agent refuses as busy no longer empties the list of model calls of the running prompt (`agent.py`; test `test_a_refused_second_prompt_keeps_the_usage_of_the_running_one`) |
| `ping` | The endpoint answers `ping` before `initialize` too, as AHP says |
| Mock engine | It no longer reports a current model (`mock-small`). The desktop app's status bar shows the session's model before the configured one, so ADE E2E 4 (it waits for the configured `openai/gpt-4.1` after the setup wizard) failed when the session snapshot came first: once on macOS, once on Linux in this PR's CI. The model list stays |
| Terminals | At most 32 for each session (test); the exit code of the agent wins; the output cut keeps whole UTF-8 characters (test) |
| Tests added | The AHP listener binds `127.0.0.1` only (explicit, remembered and OS ports); `resourceResolve` with `followSymlinks: false` outside the boundary is `-32009` for an existing and a missing path; every Python `pyproject.toml` carries the release version |
| Texts | D2 (the AHP token gives full control; Windows has no access list), the port order (§17), the `write` limit (§16, §19.1), the X12 scope (each tool permission request, not the trust question), `vscode/PACKAGING.md` (five daemon targets), the CHANGELOG (first sentence, `resourceRead`, computer use, the additive daemon events), the `is_trusted` comment, the unused `thiserror` of `zycode-ahp` |

**Verified on Linux (2026-12-06), after the merge of `main`.** Rust workspace: all tests pass
(`zycode-ahp` 45, the daemon's unit tests 16, `ahp_endpoint.rs` 15), `fmt --check` and
`clippy -D warnings` clean; the conformance test passes with the mock engine and with the real
Python agent. Python: 7302 passed, 22 skipped; `ruff check` and `ruff format --check` clean.
`npm run check` in `vscode/`: 623 tests pass. Not verified: Windows, macOS, the Agents window.

**Open for the owner (not changed in round 1).** The glibc floor of the Linux daemon in the VSIX; whether
`resourceRead` refuses `<home>/daemon` and the trust prompt refuses `/` or the home folder (D2
above); a raise of the daemon `PROTOCOL_VERSION` for the additive events; the scope of
`zycode.agentsWindow.enabled` (application or machine); what an uninstall removes; whether
`publish-pypi` waits for `build-rust` in `release.yml`. Decided on 2026-12-07: section 9 (D2, D12
to D17) and "The owner's decisions" below.

**Round 2 of the review (2026-12-06).** The second review found nothing that blocks the release
and nine smaller items (42–50). Each claim was checked before a change.

| Item | Result |
|---|---|
| 42: `bash` output past the tool's window | **Partly fixed, limit recorded.** The `bash` tool sends snapshots of the last 2000 lines or 50 KiB; the agents (Python and Rust) send `text[offset:]` of each snapshot as the new part (X6). Past the window that part is not exact. Fixed: `tool_end` has a new optional field `output`, the final text of a call with terminal content (`engine.rs`), and the projection takes the preview and the result text from it (`on_tool_end`). Checked with the real Python agent, 3000 numbered lines: the preview and the text are lines 1001–3000 in order, with the footer. Not fixed: the live terminal (and the desktop app's running tool card, and the VS Code extension's terminal view) still shows a garbled middle past the window. A fix in the agent needs its own design: a snapshot past the window can drop its last newline, so the agent cannot know the new text to one character. Recorded as a follow-up; registry X6 has the limit |
| 43: `pi-rust` `write` diff | **Fixed.** `result_content` in `crates/zycode-acp/src/projection.rs` has the rules of pi-python: a `write` has a diff with the written text (up to 256 KiB of UTF-8, no `oldText`), a larger one and a failed `edit` or `write` have the tool's message as text. Tests: a unit test and `stdio_tools.rs` (an allowed and a denied `write`) |
| 44: `zycode-client` and `turn_usage` | **Text fixed** (CHANGELOG): an older `zycode-client` does not know `turn_usage`, drops the frame and reports a gap. Whether to raise `PROTOCOL_VERSION` stays open for the owner |
| 45: exit code 1 for a timeout or an abort | **Not changed; recorded.** X6 sends `exit_code` as an integer, and Zed reads it as one; how Zed reads `null` or a missing value was not found in Zed's source. So the agents keep 1 (registry X6). The projection leaves `exitCode` out when an agent sends no code and the text has none (test) |
| 46: a running terminal dropped at the limit | **Fixed** (Limits row above; test `a_running_terminal_is_not_dropped_at_the_limit`) |
| 47: a silent command | **Recorded.** A `bash` call with no approval question and no output stays at `toolCallStart`: `toolCallReady` and the terminal come with its first output or its end. The agents send no `in_progress` update before output, so the daemon has nothing to show. Not changed |
| 48: guards with no test | **Tests added**: the exit-code order (agent, then text, then status), the cut of other tools' output at a character boundary, a string `rawOutput`, no doubled text when the final update has both a part and a text, a failed `edit` and `write` (live and replay, Python), the mock engine with no current model. Not added: (g) the session model in `chat/usage` |
| 49: conformance and CI | **Fixed**: the mock run checks the mock's text (`$ echo hello`); `pi_agent_core/coding_tools/**` starts `crates-ci.yml`. Not added: a real-agent case with exit 3; the daemon unit test `shell_output_and_exit_code_come_from_the_terminal_meta` catches a missing read of the code |
| 50: PR body | Fixed |

**Verified on Linux (2026-12-06), round 2.** Rust workspace: all tests pass (`zycode-ahp` 49,
the daemon's unit tests 17, `ahp_endpoint.rs` 15, `zycode-acp` 11 and `stdio_tools.rs` 21);
`fmt --check` and `clippy -D warnings` clean. The conformance test passes with the mock engine
and with the real Python agent. The 3000-line run of item 42 with the real Python agent, the
daemon and the official client. Python: 7308 passed, 22 skipped; `ruff check` and
`ruff format --check` clean. Not verified: Windows, macOS, the Agents window, Zed.

**The owner's decisions (2026-12-07).** Section 9 has the decisions (D2 again, D12 to D17).
What they changed:

| Item | Change |
|---|---|
| D12: `turn_usage` | No code change; `PROTOCOL_VERSION` stays 0.1.0. A check of the old client found more than finding 44 said: the desktop app 1.3.0 does use `apply_event` (`client_bridge.rs` reports a gap, and `store.ts` attaches again with the last `seq`). The daemon's replay ring holds `turn_usage` too, so the new attach fails to parse, and that session gets no live events until the app restarts. Run (the `zycode-protocol` of `v1.3.0`): a `turn_usage` frame and an `AttachResponse` whose `events` hold one both fail to parse; the same usage as an extra field of `turn_finished` parses. The app part is read, not run. The CHANGELOG now says this and names the 1.4.0 desktop app |
| D13: glibc | `build-rust` runs its Linux jobs on `ubuntu-22.04` and `ubuntu-22.04-arm`; the step "Check the glibc floor (Linux)" reads `objdump -T` of `zycode-daemon` and `pi-rust` and fails above 2.35 (weak references count). Run on a local release build (Ubuntu 24.04, glibc 2.39): the step fails at the floor 2.35 (`pidfd_spawnp` and `pidfd_getpid`, `GLIBC_2.39`, weak) and passes at 2.39. Not run: a build on the 22.04 images (the Release dry run does it). `vscode/README.md` names the daemon with the agent (glibc 2.35) |
| D14: `publish-pypi` | It needs the same build jobs as `github-release` |
| D15: setting scope | `machine`; in a remote window (`vscode.env.remoteName`) the controller writes nothing, starts nothing, does not clean up the local machine's state, and says so once (again for the command). Tests: two in `test/agents-window.test.ts` (both fail without the guard), the scope in `test/packaging.test.ts` |
| D16: uninstall | `vscode:uninstall` runs `dist/uninstall.js` (`src/uninstall.ts`, `src/core/uninstall.ts`; Node built-ins only). For the home of the agent's rule and both default folders, where `ahp.json` exists: `enabled: false` and no `ahp.token`. `check-vsix` needs the file. Tests: `test/uninstall.test.ts` (the clean-up, a home without `ahp.json`, the homes, and the built file run as the hook). Not run: the hook in VS Code |
| D17: deny-list | None; D2 and its correction above |

### 19.8 The release of 1.4.0 (2026-12-07)

All times are UTC.

| Time | Step |
|---|---|
| 06:54 | The user pushed the tag `v1.4.0` (`1b15c36`). `Release` (run 47767577334) started at 06:55. |
| 07:00 | `Pre-release tests` passed (5 minutes). |
| 07:02 to 07:05 | The five `build-rust` jobs passed. |
| 07:26 | `Publish to PyPI` and `GitHub Release` finished, 31 minutes after the tag. The slowest job was the TUI build for macOS arm64 (25 minutes 30 seconds). |
| 07:26 | `Agent binaries` (run 47771826776) started by `workflow_run`. |
| 07:37 | `Attach to the release` uploaded the five one-folder agent archives. |
| 07:48 | `Desktop app / macos-latest` failed (below). Linux (07:58) and Windows (08:21) passed, but `attach` needs all three apps, so it uploaded none. |
| 08:21 | The repair run of `Desktop App (NSH)` (run 47775833341) started: by hand, with the workflow file of `f11ce1d` and the code of `1b15c36`. It waited for the first run (the same concurrency group). |
| 08:58 | The three jobs passed, and `attach` uploaded the three apps. The release has 48 assets. |
| 09:24 | `69eb124` (VS Code `1.18.0`, pinned `v1.4.0` agent + daemon) and `9d5b06c` (README, docs, and `web/` `1.4.0`) pushed to `main`. `Web CI` (`47789536680`) and Cloudflare `Workers Builds: zycode-web` passed and deployed `zycode.dev`. |
| 09:27 to 09:34 | `VS Code extension` publish run `47790074174` on `main` (`9d5b06c`) built all five VSIX files (with `cargo metadata --locked` part 4 notices), passed `smoke-vsix` on `linux-x64`, and published `1.18.0` via OIDC to Open VSX (`09:33:19Z`–`09:33:36Z`) and Marketplace (`lastUpdated` `09:41:19Z`–`09:43:16Z`). |

**What failed.** `codesign --force --sign -` on
`.../frozen-child/_internal/Python.framework/Python` stopped with "bundle format is ambiguous
(could be app or framework)". The agent archive holds no links (`_iter_bundle_files` in
`packaging/agent/build.py` dereferences them). So each `Python.framework` in it has copies where
macOS has links (`Python`, `Resources`, `Versions/Current`). The agent and its frozen child each
have such a framework.

**The repair** (`f11ce1d`, `desktop-app.yml`). In the app copy, the step makes the framework links
again, signs each framework as a bundle, and signs the other binaries one by one. After
`codesign --verify --deep --strict`, it starts `Contents/MacOS/zycode-agent --version`. In the
repair run this printed `pi-agent-cli 1.4.0` on the arm64 runner: macOS accepts the signatures,
and the bootloader finds `_internal/` through the link. A run of `desktop-app.yml` by hand with
`tag`, `ref` and `version` is now the repair path for the desktop apps of a release. It takes the
agent archive of the release and does not build the agent again.

What this shows:

- A pull request and a dry run did not test the one-folder agent in the macOS app, because they
  packaged the pinned one-file 1.3.0 agent. After `pin-agent -- v1.4.0`, `fetch-agent.mjs` puts
  the 1.4.0 program and its `_internal/` in `vscode/bin`, so their macOS job runs this path too.
- PyPI and the release were up 1 hour 32 minutes before the desktop apps.

Not verified:

- A person who opens the macOS app (Gatekeeper and quarantine; the app has an ad-hoc signature
  only), and the Linux app and the Windows installer on a real computer.
- The R2 upload of the repair run: the step ended with success; the objects in R2 were not read.

Open (not decided): links in the macOS agent archive. With the links, the macOS download would be
about 10 to 12 MiB smaller (now about 52 MiB), the unpacked folder 45 MiB smaller, and the
frameworks complete. But `readTarGzEntries` (`vscode/scripts/lib.mjs`, with a test) and
`bundle_from_agent_archive` (`build.py`) refuse links on purpose, and each ACP registry client on
macOS would have to unpack links, which is not known. Recommendation: no change for now.

## 20. The folder picker: start folder and boundary (2026-12-08)

The user reported two faults in the Agents window: after a switch to zycode, the folder that
VS Code has open is not used; and zycode's folder picker takes only a typed path, and a real
path shows as "does not exist". The user also asked for a dialog to choose the folder.

**Causes (read in VS Code 1.149.0, `fd90a6d`; not run in the window).**

- The picker for a remote agent host is VS Code's `SimpleFileDialog` (a quick pick with a path
  box), with `availableFileSystems: [vscode-agent-host]` only, so it has no "Show Local" button
  and no system dialog (`remoteAgentHostSessionsProvider.ts` `_browseForFolder`). Each path goes
  to the host as `resourceResolve` and `resourceList`. Any error, `-32009` included, shows as "The
  path does not exist" or "Please enter a path that exists" (`simpleFileDialog.ts`). With D6 as
  first decided, every folder outside the home directory got `-32009`. VS Code also maps `~` to
  the root of the host's file system, which is outside the home directory too.
- A remote host's provider resolves only its own `vscode-agent-host:` folders
  (`resolveWorkspace`, `_isOnThisHost`), so a local `file:` folder selected for another agent is
  not carried over to zycode, also when the host runs on the same machine. zycode cannot change
  that. What zycode controls is `initialize.defaultDirectory`, where the picker starts. VS Code
  reads it at `initialize` only (`_applyInitializeResult`, `setConnection`); it was the home
  directory.

**What was built.**

| Item | What it does |
|---|---|
| Boundary (D6 changed, user) | `resourceResolve` and `resourceList` show the home directory (or `AhpConfig::browse_root`), the trusted folder at or above the path (`TrustedRepoGate::trusted_ancestor`, the same lookup as `resourceRead`), the working directories of the daemon's sessions, and the start folder. Canonical paths, links followed before the check; a missing path is "not found" only inside the boundary. `resourceRead` is unchanged |
| Start folder | `<home>/daemon/ahp-folder.json` `{"folder": "<absolute path>"}`, owner-only, written by the extension. The daemon uses it when it is an absolute path of an existing folder (at most 64 KiB of JSON); `initialize` sends it as `defaultDirectory`, else the home directory. It is not trust: `createSession` there still needs trust (D5) |
| Extension: the folder of the editor window | While `zycode.agentsWindow.enabled` is on, in a local window that has the focus: at a refresh, at focus, and when the workspace folders change, the first `file:` workspace folder is written to `ahp-folder.json` (no write when it is the same). The Agents window writes nothing (it is told apart by `chat.remoteAgentHosts` being registered, as in section 18). The last window wins |
| Extension: the dialog | Command `zycode.chooseAgentsWindowFolder` ("Choose the folder for the Agents window..."): `vscode.window.showOpenDialog` for one folder, starting in the start folder, and the choice is written to `ahp-folder.json`. In the Agents window it offers **Reload window** (`workbench.action.reloadWindow`), because VS Code reads `defaultDirectory` only when it connects. In a remote window, or with the setting off, it says why and writes nothing |

The start folder in the folder picker's boundary. The user chose home, trusted folders and the
folders of sessions; the start folder was added in this change so that the picker can open a
folder outside the home directory that is not yet trusted. It is a folder that the user opened in
VS Code or chose in the dialog, and only its names and metadata are shown.
已定，起始文件夹也算进文件夹选择器的浏览范围（用户，2026-12-08）。

**Limits.** The user still confirms the folder in the picker once: VS Code gives no way for a
host to select a session folder or to show the system dialog in its picker. A start folder
recorded while the Agents window is connected applies at its next connection. A folder outside
the boundary still shows as "does not exist": that text is VS Code's.

**Tests (verified on Linux, 2026-12-08).** Rust: `ahp_endpoint.rs`
`ahp_folder_picker_shows_trusted_session_and_start_folders` (refused before trust; a trusted
folder and its sub-folder, not its parent; a session's folder after its trust is revoked; the
start folder and `defaultDirectory` on the next connection; a record that names no existing
absolute folder is ignored), and the unit tests
`the_folder_picker_refuses_a_link_out_of_its_boundary` and
`the_start_folder_is_an_existing_absolute_folder` in `resources.rs`. `cargo test -p
zycode-daemon -p zycode-ahp -p zycode-protocol`, `cargo fmt` and `cargo clippy --workspace
--all-targets -D warnings` pass. Extension: `agents-window.test.ts` (the folder of the focused
window, only with the setting on; nothing from an unfocused window, the Agents window or a remote
window; the dialog command, its start folder, cancel, the reload offer in the Agents window, the
setting off; one write per change, owner-only, a relative path refused) and `agent-host.test.ts`
with the real daemon (`ZYCODE_DAEMON_BIN=../crates/target/debug/zycode-daemon`): the folder that
the extension records is the daemon's `defaultDirectory`, and `resourceList` lists it although
it is outside the home directory. `npm run check` passes.

**Not verified.** The Agents window itself (VS Code on macOS or Windows): that the picker opens
in the start folder, that a trusted folder outside the home directory can be picked, the system
dialog of the command, and the reload. Windows and macOS for the Rust changes (paths, links,
drive letters). Which folders VS Code gives the extension in the Agents window: the extension
writes nothing there, so this does not change the result.

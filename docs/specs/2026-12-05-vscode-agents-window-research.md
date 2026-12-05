# Research: zycode in the VS Code Agents window

Date: 2026-12-05. Status: research, plus one run of Path A1 on macOS
(section 4). Nothing in this file is decided.

Question: how can zycode show in the VS Code Agents window and in the Chat
session list, as Claude and Codex do?

Sources read (2026-12-05): the VS Code docs pages under
`code.visualstudio.com/docs/agents/`, the `microsoft/vscode` source on `main`
(`src/vs/platform/agentHost/`, `src/vs/sessions/`, `src/vscode-dts/`,
`product.json`), the `microsoft/agent-host-protocol` repository, and the
READMEs of `formulahendry/ahp-acp-gateway` and `Qusic/pi-ahp`.

## 1. How Claude and Codex get into the Agents window

- The Agents window shows sessions from **agent hosts**. An agent host is a
  separate process that speaks the **Agent Host Protocol (AHP)**: JSON-RPC,
  over IPC locally and over WebSocket for remote hosts.
- The local VS Code agent host registers three harnesses in code
  (`src/vs/platform/agentHost/node/agentHostMain.ts`): `CopilotAgent`,
  `ClaudeAgent` (Claude Agent SDK) and `CodexAgent` (Codex SDK). VS Code
  downloads the SDKs from `product.agentSdks`. Settings
  `chat.agentHost.claudeAgent.enabled` and `chat.agentHost.codexAgent.enabled`
  turn them on and off.
- These harnesses are part of VS Code. They are not extensions. There is no
  API to add a fourth harness inside the local agent host.
- The OpenAI Codex extension (`openai.chatgpt`) uses a different path: the
  proposed API `chatSessionsProvider` (`contributes.chatSessions`,
  `vscode.chat.registerChatSessionItemProvider`,
  `registerChatSessionContentProvider`). Its sessions show in the Chat view of
  the editor window only, not in the Agents window (VS Code docs, "Manage
  agent sessions").

Result: "the same as Claude and Codex" is not possible for a third party.
Microsoft built those two into VS Code. The paths below are the ones open to
zycode.

## 2. Paths open to zycode

### Path A: zycode as a remote agent host (AHP over WebSocket)

The Agents window connects to **any conforming AHP host**, not only to VS
Code's own (`.github/instructions/agent-host-interoperability.instructions.md`
in `microsoft/vscode`). The user adds the host in user settings:

```json
"chat.remoteAgentHosts": [
  { "name": "zycode", "address": "127.0.0.1:8765/ahp", "connectionToken": "..." }
]
```

The setting is `experimental`, `restricted`, application scope. The Agents
window then lists the host in its remotes, lists its sessions, and the editor
windows can use its agents in Chat.

Third-party hosts that do this today: `pi-ahp` (pi itself), `ahpd`,
`hydra-ahp`, `AgentConnect`, and `ahp-acp-gateway`.

Two ways to make the host:

- **A1. Use `ahp-acp-gateway` with no new code.** It is an AHP host that runs
  ACP agents as subprocesses. Its config accepts a custom provider with `id`,
  `displayName` and `command`. `zycode-agent` is a standard ACP agent, so a
  provider entry with `command: "zycode-agent"` can be enough. Limits: it
  needs Node.js 24; the `_pi/...` ACP extensions of zycode do not pass through;
  permission and model mapping is the gateway's, not ours.
- **A2. A zycode AHP host of our own.** For example a crate
  `crates/zycode-ahp` that serves AHP over WebSocket and drives
  `zycode-harness` directly, or bridges to `zycode-acp`. The official Rust
  crates `ahp-types` (wire types), `ahp` (reducers, JSON-RPC plumbing) and
  `ahp-ws` (WebSocket transport) exist; they are client-side SDKs, but the
  types and reducers are the same on the host side. Work: the root, session
  and chat channels, action sequencing (`serverSeq`), reconnect and replay,
  tool-call confirmation, cancellation, the model list. Spec version on
  `main` is `1.2.0`; most channels are still "early development" or "active
  development", so expect changes.

### Path B: the extension registers the host

`vscode.proposed.remoteAgentHost.d.ts` adds
`vscode.chat.registerRemoteAgentHost({ name, address, connectionToken })`. An
extension calls it, and the Agents window and Chat connect to the host as if
the user had added it. The host stays until the disposable is disposed or the
extension is deactivated.

This is a **proposed** API. VS Code Stable enables a proposed API only for
extensions in the product allowlist of Microsoft (`extensionEnabledApiProposals`
in the shipped `product.json`; the OSS `product.json` has no such list, and
its `sessionsWindowAllowedExtensions` is empty). Without the allowlist it works
only in a development run with `--enable-proposed-api zycode.zycode`.

So the zycode extension (`vscode/`) can start the agent host and:

1. call `registerRemoteAgentHost` when the API is there (Insiders, dev runs,
   or after Microsoft allowlists the extension);
2. else offer to write the `chat.remoteAgentHosts` entry to user settings,
   with the user's consent, and show how to remove it.

### Path C: a Chat-view session type (`chatSessionsProvider`)

The same API as the Codex extension. Sessions show in the Chat view of the
editor window only, not in the Agents window. It is a proposed API too
(`isProposedApiEnabled(ext, 'chatSessionsProvider')` in
`chatSessions.contribution.ts`), so the same allowlist limit applies. It
duplicates the zycode webview chat that already ships. Lowest value of the
three.

## 3. Recommendation

1. Prototype A1 first: `ahp-acp-gateway` + a custom provider for
   `zycode-agent`, and connect the Agents window to it. This shows with no
   code what works and what the gateway loses (permission modes, `_pi/`
   items, session list).
2. If the prototype is useful, build A2 as a Rust host in `crates/`, with the
   same permission model (invariants 8 and 9: tools with no annotations are
   asked about; project trust before project-supplied items run).
3. Add Path B to the VS Code extension: start the host, register it with the
   proposed API when available, else offer to write `chat.remoteAgentHosts`.
4. Leave Path C out.

Security points for A2 and B: bind to `127.0.0.1`; always use a connection
token; reject WebSocket requests with an `Origin` header when there is no
token (as `pi-ahp` does). The Agents window asks the user before a remote host
reads or writes local files (`chat.agentHost.localFilePermissions`).

Any AHP item that is not standard ACP or standard AHP goes into
`docs/specs/2026-11-05-acp-extension-registry.md` (or a new AHP section of it).

## 4. Path A1 run (macOS, 2026-12-05)

Setup: macOS, VS Code Stable 1.149.0, Node.js 26, `ahp-acp-gateway` 0.2.2
from npm, `zycode-agent` from this repository's `.venv`
(`python -m pi_agent_cli`), permission mode `ask`. Gateway config: every
built-in provider disabled, one custom provider `zycode`, an auth token,
`allowAnyOrigin: false` with `allowedOrigins: ["vscode-file://vscode-app"]`,
loopback only.

### What was run and seen

- **The host shows in the Agents window.** With a `chat.remoteAgentHosts`
  entry, the host picker of a new session lists the host. Once connected, the
  agent picker shows `zycode` and the window shows "No workspace [<host
  name>]".
- **A full turn through the gateway.** A scripted AHP client (the official
  `@microsoft/agent-host-protocol` 1.1.0 types over WebSocket, protocol
  `1.0.0`) did `initialize`, `createSession` (provider `zycode`, a scratch
  working directory), `subscribe`, and `chat/turnStarted` with "run `echo
  zycode-ahp-ok` with the bash tool". Seen in order: `chat/toolCallStart`,
  `chat/toolCallReady` with the options `allow-once` and `reject-once`, our
  `chat/toolCallConfirmed`, `chat/toolCallComplete` (`success: true`, output
  `zycode-ahp-ok`), the reply text `zycode-ahp-ok`, and `chat/turnComplete`
  (`acpStopReason: end_turn`). `listSessions` lists the session.
- **Permissions still ask.** In `ask` mode zycode sent
  `session/request_permission` for `bash`, and the gateway waited for the
  client. It approves nothing on its own.
- **Config mapping.** The gateway turns zycode's ACP `model` option into the
  native model picker (one model) and `mode` and `thinking_level` into
  session config options.

### Problems found

1. **The connection token does not match (blocker for A1 as is).** VS Code
   1.149.0 opens the WebSocket from the renderer with
   `Origin: vscode-file://vscode-app` and the token as the query parameter
   `tkn` (`/ahp?tkn=...`). `ahp-acp-gateway` 0.2.2 reads only
   `Authorization: Bearer` or the query parameter `token`. With a token set,
   every connection gets 401 and the Agents window shows "Reconnecting". The
   gateway logs nothing on a 401 or 403. For the run, a loopback shim on the
   host's address checked `tkn` and forwarded the request to the gateway with
   a Bearer header. Fix options: ask the gateway to accept `tkn`, or accept
   `tkn` in our own host (A2). Running with no token is not a fix: any local
   process could then drive the agent.
2. **Each tool call is reported twice.** The gateway sends one
   `chat/toolCallReady` with `confirmed: "not-needed"` from zycode's
   `tool_call` update, and right after it a second one with the permission
   options. `toolName` holds the call id (for example `call_00_...`), not
   `bash`. How the Agents window draws this was not seen.
3. **An approval needs a reason.** `chat/toolCallConfirmed` with
   `approved: true` must carry `confirmed: "user-action"` (or `setting`,
   `not-needed`); without it the gateway rejects the action ("Approved
   confirmations require a valid confirmed reason") and the agent waits for
   ever. This matters to any AHP host we write (A2): the same rule is in the
   AHP types (`ToolCallConfirmationReason`).

### Cause of each problem, checked in the sources

Checked on 2026-12-05 against `microsoft/vscode` `main`,
`microsoft/agent-host-protocol` `main` and this repository. Not run.

1. **Token.** The AHP spec does not define the endpoint token: "Access to the
   AHP endpoint itself is a transport-layer concern and is outside the scope
   of the AHP wire protocol" (`docs/specification/transport.md`). `tkn` is the
   VS Code convention: `src/vs/platform/agentHost/LOCAL_ENDPOINT.md` calls it
   "the standard VS Code connection-token query parameter", and
   `vscode.proposed.remoteAgentHost.d.ts` reads a token from `tkn` in the
   address. So the gap is in the gateway, not in VS Code. Any host of ours
   must accept `tkn`; it can accept `Authorization: Bearer` too.
2. **Doubled tool call.** zycode sends the ACP `tool_call` (status `pending`)
   on `tool_execution_start`, before `before_tool_call` asks for permission
   (`pi_agent_core/agent_loop.py`, `_execute_tool_calls_sequential` and
   `_parallel`). This is the order of the TS reference and the usual ACP
   order. A `pending` tool call does not say that no confirmation is needed,
   so mapping it to `chat/toolCallReady` with `confirmed: "not-needed"` is the
   gateway's choice. The ACP `tool_call` has no tool-name field (only
   `toolCallId`, `title`, `kind`, ...); zycode puts the command or path in
   `title` (`tool_title` in `packages/pi-agent-cli/pi_agent_cli/events.py`).
   The gateway puts the call id into `toolName`. A host of ours can read the
   real name from the agent loop.
3. **Approval reason.** `ChatToolCallApprovedAction.confirmed` is a required
   field in the AHP types (`types/channels-chat/actions.ts`), so the gateway
   follows the spec here. A client that leaves it out is wrong.

### What this means for the recommendation

A1 works end to end apart from the token. It is enough to try the Agents
window by hand today, with a shim or with no token on a single-user machine.
It is not a setup to ship. The token mismatch and the doubled tool events are
both reasons to prefer A2 for the product, where the host can read `tkn` and
map zycode's tool events itself.

Next step: Path A2. Design draft:
[`2026-12-05-ahp-host-design.md`](2026-12-05-ahp-host-design.md).

### Reported upstream (2026-12-05)

- Problem 1: pull request
  [formulahendry/ahp-acp-gateway#9](https://github.com/formulahendry/ahp-acp-gateway/pull/9).
  The gateway reads `tkn` when `token` is absent, with an integration test.
  `npm run check` passed on Linux, Node 22; not run against VS Code.
  Branch `fix/accept-vscode-tkn-query` of the fork `zy1233/ahp-acp-gateway`.
- Problem 2: issue
  [formulahendry/ahp-acp-gateway#8](https://github.com/formulahendry/ahp-acp-gateway/issues/8),
  with a suggested fix. No pull request until the maintainer agrees on the
  approach.
- Problem 3: not reported; the gateway follows the AHP types.

## 5. Not verified

- No prompt was sent from the VS Code UI. The run had click-only access to
  VS Code, so the turn above came from the scripted client, not from the
  Agents window. How the window draws text, tool calls, the permission
  question and the session list was not seen. The session list showed two
  rows that matched "zycode", with titles hidden.
- Not run: cancellation, reconnect and replay, changing mode or model,
  `session/load` after a gateway restart, `_pi/...` items (the gateway is
  expected to drop them).
- Windows and Linux desktop: not checked.
- VS Code Insiders, and `registerRemoteAgentHost` (Path B): not run.
- Whether Microsoft accepts allowlist requests for `remoteAgentHost` from
  third parties: not stated in any source read.

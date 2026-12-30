# Changelog

## 1.36.0 (unreleased)

Stable release. It follows 1.34.0 and bundles agent 1.12.0, `zycode-daemon` 1.12.0 and `pi-rust` 1.12.0 (1.34.0 had 1.11.0 of all three). The workflow pins the agent of the release `v1.12.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.34.0 gets it as an update.

### Changed

- **Bundles `zycode-agent` 1.12.0, `zycode-daemon` 1.12.0 and `pi-rust` 1.12.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.11.0). A shell command with no time limit now stops after 10 minutes, and an empty answer of a provider is asked again and then shown as an error, with both engines. The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).
- **The Context card has a wide grid with a tooltip on each cell**: the 100 cells fill the width of the card in 4 rows of 25, or 5 rows of 20 in a view of 300px or less. The tooltip names the part, its tokens, its share of the window and its share of what is used, and it does not cover the grid. The arrow keys move between the cells, and Escape closes the tooltip. **Tests:** `test/context-breakdown.test.ts`, `test/webview.test.ts` (headless Chrome). **Not verified:** VS Code itself.
- **On OpenRouter, a model that thinks gets its earlier thinking back** (both engines): on by default for OpenRouter only, and only with a thinking level other than `off`. A request has more input, so it can cost more. `replay_reasoning = false` on the model in `agent.toml` turns it off. The full text is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.34.0 (2026-12-28)

Stable release. It follows 1.32.0 and repairs the chat view. It bundles the same agent, `zycode-daemon` and `pi-rust` as 1.32.0 (1.11.0). A user of 1.32.0 gets it as an update. If you went back to 1.30.0 by hand, VS Code keeps that version: update the extension by hand.

### Fixed

- **The chat of 1.32.0 stayed at "Stopped" in VS Code (reported on Windows, 2026-12-28)**: the agent ran, but the chat view did not hear the extension, so it showed no state, no answer and no error, with both engines. The view takes messages of the extension only from the page around it. It compared the sender with `window.parent`, and in a webview VS Code sets `window.parent` to the page itself. Now it goes up from the sender: a message is refused only when it comes from a frame inside the view. **Test:** `test/webview.test.ts` runs the view in a frame as VS Code does, with real messages (headless Chrome).
- **The log did not say how a start of the agent ended.** After `agent started`, the log now has `chat ready`, `agent ready` with what the setup needs, or the error that the chat shows. A restart that you ask for is a line too. **Test:** `test/controller.test.ts`.

### Changed

- **A package must chat in a real VS Code before it is published**: the release workflow installs the `win32-x64` package in the newest stable VS Code on Windows, opens the chat view, and waits for "Ready" and for the answer of a mock model, with both engines (`scripts/window-vsix.mjs`). It fails with the package of 1.32.0. **Not verified:** a real model, macOS, Linux windows and remote windows.

## 1.32.0 (2026-12-27)

Stable release. It follows 1.30.0 and bundles agent 1.11.0 and `zycode-daemon` 1.11.0 (1.30.0 had 1.10.0 of both), and for the first time `pi-rust` 1.11.0. The workflow pins the agent of the release `v1.11.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.30.0 gets it as an update.

### New

- **Two engines in the package, and a setting that picks one (`zycode.engine`; owner's decision, 2026-12-24)**: `python` (default) runs `zycode-agent` as before, `rust` runs the Rust agent `pi-rust` (alpha: no `workflow`, `codemode`, computer use or Python extensions). Both use the same settings, keys and chats. A change of the setting asks to restart the agent. When the package has no `pi-rust`, the chat says so and does not start the other engine. **Run setup** always uses the Python agent.
- **The pages of MCP tools in the chat (MCP Apps, off by default)**: with `[mcp_apps] enabled = true` in `agent.toml`, the card of a call has an **Open page** button when its MCP server has a page for the tool. The page shows in the card, in a frame that cannot reach the chat, and a link in it opens only after you agree. It works with both engines. Guide: [`docs/MCP-APPS.md`](https://github.com/zy1233/zycode/blob/main/docs/MCP-APPS.md).
- **Interactive views in assistant messages (Intelligent UI, ACP item X18; off by default)**: with `[intelligent_ui] enabled = true` in `agent.toml`, the extension advertises `{version: 1, components: [...]}` and renders `iui` fenced blocks in assistant messages inside a labelled frame (`Interactive view · changes only this view`) with **Source** and **Copy source** actions, plus **Use these values** (when controls differ from start values) and **Ask for a fix** (on block errors), inserting into the chat input box without sending (§8.4). Views run through a strict JSX-subset parser and safe evaluator with no `eval`, preserve slider DOM nodes and focus across streaming redraws (including inside growing lists and blockquotes), show raw source with a one-line reason on errors or stopped unclosed fences, and substitute plain-text snapshots when copying a message. The bundled `zycode-daemon` now also negotiates X18, with the §8.6 one-line fallback in the Agents window.

### Changed

- **Bundles `zycode-agent` 1.11.0, `zycode-daemon` 1.11.0 and `pi-rust` 1.11.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.10.0, with no `pi-rust`). In a folder without trust, a session of the Agents window does not take `always-approve` from `agent.toml` any more: it asks. The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).
- **Easier to read text in the chat**: (1) small text has two sizes, 12px and 11px at the 13px of VS Code, in place of 11 sizes from 9.75px to 12.35px. Both follow the font size of VS Code, and a small text in a small text does not get smaller again. (2) In a wide view, running text is at most 65 characters of the font wide (about 40 Chinese characters). Code, tables and interactive views use the whole width. (3) A heading breaks into lines of similar length, and a finished paragraph does not end in a line with one word. An answer that still grows does not look ahead in its last two blocks, so its lines do not jump. (4) Inter Medium and Inter SemiBold ship with the extension. Before, medium text looked regular and semibold text looked bold. **Tests:** `test/chat-css.test.ts`, `test/packaging.test.ts` and 3 in `test/webview.test.ts` (headless Chrome). **Not verified:** VS Code itself, macOS and Windows.

### Fixed

- **An open page of an MCP tool stayed in the chat after the agent stopped**: after **Run setup**, or when the agent ended by itself, the page stayed open with no server behind it, and **Open page** did nothing. Now the page closes and can open again. **Test:** `test/mcp-app.test.ts`.

**Tests:** `test/intelligent-ui.test.ts` (shared `tests/conformance/iui/iui-v1.json` suite plus P1–P3 streaming prefix invariants), `test/mcp-app.test.ts`, `test/locate.test.ts`, `test/controller.test.ts`, `test/first-run.test.ts`, `test/packaging.test.ts`, `test/webview.test.ts` (headless Chrome); the session part of `scripts/smoke-vsix.mjs` with a local build of `pi-rust`; the chat view with each real engine in WebKitGTK (Linux), with a page that tried to get out of its frame. **Not verified:** real models, VS Code itself, a VSIX with both engines (the first agent release after 1.10.0 makes it possible), remote windows, macOS and Windows.

## 1.30.0 (2026-12-24)

Stable release. It follows 1.28.0 and bundles agent 1.10.0 and `zycode-daemon` 1.10.0 (1.28.0 had 1.9.0 of both). The workflow pins the agent of the release `v1.10.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.28.0 gets it as an update.

### New

- **Plan mode**: the mode menu and `/mode` take `plan` when the agent lists it. In Plan mode the agent reads and plans, and it writes no code until you approve the plan. The card that asks for the approval shows the whole plan (Markdown source) and the names of its buttons ("Start implementing", "Keep planning"). The setting `zycode.permissionMode` does not end Plan mode of a chat that is open or opened again. **Tests:** `test/always-approve.test.ts`, `test/controller.test.ts`, `test/protocol.test.ts`. **Not verified:** on a screen.
- **Questions with options in the chat (`ask_user_question`)**: the extension announces ACP form questions (`clientCapabilities.elicitation.form`), so the agent can ask 1 to 4 questions with options. The chat view shows them as a card: a button for each option (one or more for a multiple choice), a field for your own answer, **Send answer** and **Skip**. Skip, a cancelled turn and a new chat answer `cancel`, and the agent goes on without an answer. The extension takes the request under both names (`elicitation/create` from the Python agent, `session/elicitation` from `pi-rust`). The Agents window shows the same question as its own input card (`chat/inputRequested`). **Tests:** `test/controller.test.ts` (both names, the answers, Skip, the capability), `test/protocol.test.ts`. **Not verified:** on a screen.

### Changed

- **Bundles `zycode-agent` 1.10.0 and `zycode-daemon` 1.10.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.9.0 of both). In the Agents window, the bundled daemon shows the progress of `task` and `swarm` on the call, and has Plan mode. If you also use `zypi attach` or the desktop app, update them too: a 1.9.0 client can lose a session of a 1.10.0 daemon. The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).
- **A long answer streams with less work (item C of the Intelligent UI research)**: before, each draw of a streaming answer (at most one every 80 ms) parsed the whole answer again and built all of its nodes again. Now the chat view keeps the blocks that can not change any more and builds only the last blocks again (`src/core/markdownStream.ts`). A block is kept when two more top-level blocks follow it and a blank line comes after it. Text with a link reference definition (`[x]: url`, also one in a quote or a list item) is parsed whole at each draw, as before. A text selection in a kept block now stays while the answer streams. Tests: `test/markdown-stream.test.ts` checks at each step that the kept blocks and the rebuilt blocks are equal to a whole parse (13 samples, 300 generated answers, pieces of 1 to 13 characters); `test/webview.test.ts` checks that the first paragraph keeps its node. Not measured on a long real answer.

## 1.28.0 (2026-12-22)

Stable release. It follows 1.26.0 and bundles agent 1.9.0 and `zycode-daemon` 1.9.0 (1.26.0 had 1.8.0 of both). The workflow pins the agent of the release `v1.9.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.26.0 gets it as an update.

### New

- **A progress card for `task` and `swarm`**: while a sub-agent tool runs, its card shows a summary (`2/5 done · 1 doing · 2 todo`, or the number of tool calls) and, for a swarm, the tasks with their status and worker. The Agents window sends the same as text lines. Checked by hand in the chat view on Windows 10. **Not verified:** in the Agents window (the test did not see the task card there).
- **Structured results**: at the end, `task` shows its facts (agent, model, tool calls, tokens, cost, time) and `swarm` its board as a table. `web_search` shows a table of titles and sites, `grep` and `find` show rows of files, and a goal shows its steps as a checklist. A chat that is opened again shows them again; the history of a reopened chat in the Agents window does not. Checked by hand in the chat view on Windows 10, without `web_search`.
- **`/swarm` in the command list**: the bundled agent has swarm mode (`/swarm <job>`, `/swarm on`, `/swarm off`). It uses more tokens and more time than one agent, and it is off until you turn it on. Checked by hand on Windows 10.

### Changed

- **Bundles `zycode-agent` 1.9.0 and `zycode-daemon` 1.9.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.8.0 of both). The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

### Fixed

- **A failed start of the Agents window's daemon shows its reason.** Before, the message was only "did not start in time (no daemon.json ...)" after 10 seconds. Now the extension writes the daemon's standard error to `<home>/daemon/vscode-daemon.log` and shows the end of it in the message. A daemon that stops at once is reported at once, with its exit code. On Windows, a missing DLL (exit code `0xC0000135`) is named. Exit code 0 (another `zycode-daemon` holds `daemon.lock`) still waits for that daemon, and the message names the lock if no `daemon.json` comes. **Not verified:** on Windows (the tests ran on Linux).

## 1.26.0 (2026-12-20)

Stable release. It follows 1.24.0 and bundles agent 1.8.0 and `zycode-daemon` 1.8.0 (1.24.0 had 1.7.0 of both). The workflow pins the agent of the release `v1.8.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.24.0 gets it as an update.

### New

- **The usage card lists the project instruction files (`/context`)**: under the parts, the card shows each project instruction file (such as `AGENTS.md`) with its size in bytes, and the agent's hint when the files are large together (Zycode rule U3). The list is there only when the agent sends it (agent 1.8.0).

### Changed

- **Bundles `zycode-agent` 1.8.0 and `zycode-daemon` 1.8.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.7.0 of both). The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.24.0 (2026-12-18)

Stable release. It follows 1.22.0 and bundles agent 1.7.0 and `zycode-daemon` 1.7.0 (1.22.0 had 1.6.0 of both). The workflow pins the agent of the release `v1.7.0` when it packages (`docs/RELEASING.md`, step 4). A user of 1.22.0 gets it as an update.

### New

- **The detailed usage card (`/context`)**: the status line showed one number for the context. Now `/context`, or a click on the Context row, shows what the next model call carries, part by part: a grid of 100 cells (one cell is 1% of the window) colored by part, a row for each part with its tokens, share and count, the free tokens, the stable prefix, and a line that says how the parts were counted. `/context exact` asks for the provider's count. The command and the click are there only when the agent announces it (ACP X13, `pi/session/context`); an agent command named `context` wins. The same card is in `zypi`, in the desktop app and in the Agents window, where the daemon answers `/context` itself. **Not verified:** the webview tests did not run where the change was written (no Chrome); they run in CI.

### Changed

- **Bundles `zycode-agent` 1.7.0 and `zycode-daemon` 1.7.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.6.0 of both). The daemon answers `zycode/session/context`, which the usage card below needs. The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.22.0 (2026-12-14)

Stable release. It follows 1.20.0 and bundles agent 1.6.0 and `zycode-daemon` 1.6.0 (1.20.0 had 1.5.0 of both). The extension code is the same as in 1.20.0. A user of 1.20.0 gets it as an update.

### Changed

- **Bundles `zycode-agent` 1.6.0 and `zycode-daemon` 1.6.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.5.0 of both). The chat view and the Agents window keep the Python agent: the switch of `zypi` to `pi-rust` in 1.6.0 does not apply to the extension. What the extension gets from them:
  - A request to OpenRouter (a host `openrouter.ai` or `*.openrouter.ai`) names zycode with app headers, so the OpenRouter activity log shows zycode and not an unknown app. A request to another endpoint gets no new headers. **Not verified:** a live request to OpenRouter.
  - Auto mode: when the model that checks a tool call thinks by default and uses all of its output tokens without an answer, the check tries once more with more output tokens. Before, the call got the error `model.unparseable`. **Not verified:** a real thinking model.
  - `zycode-daemon --help`, `-h`, `--version` and `-V` print and exit (before, `--help` started the daemon), and an unknown flag is an error. The extension starts the daemon with `--home` only, which 1.6.0 still takes, so the Agents window is not changed by this.
  - The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.20.0 (2026-12-10)

Stable release. It follows 1.18.0 and bundles agent 1.5.0 and `zycode-daemon` 1.5.0 (1.18.0 had 1.4.0 of both). A user of 1.18.0 gets it as an update.

### New

- **zycode: Choose the folder for the Agents window...**: the system's folder dialog. The chosen folder is where the Agents window's folder picker for zycode ("Select Folder on zycode") starts, and the picker can show it. VS Code reads it when the Agents window connects to zycode, so in the Agents window the command offers to reload it. The bundled `zycode-daemon` 1.5.0 has this change.

### Changed

- **The Agents window starts in the folder that VS Code has open.** While `zycode.agentsWindow.enabled` is on, the editor window that has the focus records its local folder as the start folder of the folder picker for zycode (the last one wins). VS Code does not carry a local folder over to a remote agent host such as zycode, so you still confirm the folder in the picker once.
- **Real folders outside the home directory no longer show as "does not exist" in the folder picker** (with the bundled `zycode-daemon` 1.5.0): it also shows trusted folders, the folders of sessions and the start folder. A folder outside all of these is still refused, and VS Code shows that as "does not exist".
- **Bundles `zycode-agent` 1.5.0 and `zycode-daemon` 1.5.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.4.0 of both). The agent has the key `stream_chunk_timeout_seconds` (see the first item under Fixed), waits longer for a silent stream at the thinking levels `high`, `xhigh` and `max`, and retries a connection error and a timeout of the model server. The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

### Fixed

- **A stream that sends nothing for a long time is no longer reported as "zycode could not reach the model server".** The text of langchain-openai for it (`No streaming chunk received for 120.0s ...`) ends with a hint that has the word `timeout`, and the chat read that as a connection error. The chat now says that the model server sent nothing for that many seconds, and offers **Open agent.toml** and **Show log**. It tells you to lower the thinking level or to raise the limit. For an agent that has the key (agent 1.5.0 or later) the limit is `stream_chunk_timeout_seconds` in `[model]` of `agent.toml`; for an older agent it is the variable `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` in `local.env`. The number 1.5.0 is checked at each change of the agent pin (`PACKAGING.md`). **Not verified:** a real agent that stalls (the tests use the text that langchain-openai makes, in a fake agent), and VS Code on macOS and Linux.
- **The tip "set `context_window` in `agent.toml`" is not shown after a turn that failed.** A failed model call sends no `usage_update`, whatever `context_window` says, so the tip was wrong there: it also showed to a user who had set the key. The tip now waits for a turn that ended well.

## 1.18.0 (2026-12-07)

Stable release. It follows 1.16.0 and bundles agent 1.4.0 and `zycode-daemon` 1.4.0 (1.16.0 had agent 1.3.0 and no daemon). A user of 1.16.0 gets it as an update.

### New

- **zycode in the VS Code Agents window (preview, off by default).** The setting `zycode.agentsWindow.enabled` (a machine setting: Settings Sync does not copy it; a remote window starts nothing for the Agents window) and the commands **zycode: Use zycode in the Agents window** and **zycode: Stop using zycode in the Agents window**. When on, the extension starts `zycode-daemon` with its Agent Host Protocol endpoint (or uses the daemon that runs) and gives VS Code its address and token: with the proposed API `remoteAgentHost` where VS Code allows it, else, after a question, as an entry in `chat.remoteAgentHosts`, with `chat.remoteAgentHosts` added to `settingsSync.ignoredSettings`. Off removes what it added. An uninstall turns the endpoint off in the zycode home and deletes its token, so the daemon makes a new one at its next start; the `chat.remoteAgentHosts` entry stays in `settings.json` (VS Code does not let an uninstall change settings). See the README. The package bundles `zycode-daemon` 1.4.0 for all five targets; `zycode.daemonPath` names another daemon program.
- With the bundled `zycode-daemon` 1.4.0, the Agents window also shows the live output of a `bash` call in an output terminal (the command takes no input) and lists the files the agent changed in the session's **Changes** panel, for the session and for each turn.
- The extension now activates when VS Code starts (`onStartupFinished`), for the Agents window. It starts the chat agent only when a zycode view shows, as before; with the setting off, a start of VS Code starts nothing.
- **Computer use (`zycode.computerUse.*`, optional, off by default).** 16 application/machine-scoped settings configure desktop automation via `cua-driver` (`pi-computer-use-py`, bundled in agent 1.4.0, off by default). Use `/computer-use [status|on|off|reconnect|doctor|exposure <curated|deferred|all>]` to inspect or toggle it live. Read-only observation tools send screenshots to your model service without prompting in `ask` mode unless `zycode.computerUse.textOnly` is on, while session JSONL files and ACP updates store placeholders. Requires `cua-driver` installed on your machine.

### Changed

- **Bundles `zycode-agent` 1.4.0 and `zycode-daemon` 1.4.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was `zycode-agent` 1.3.0 with no daemon). The bundled agent is now a one-folder build (`zycode-agent` + `_internal/`) with lazy imports for faster startup (no unpacking on start), and `write` diffs now carry the written text (up to 256 KiB of UTF-8). The full list of agent and daemon changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.16.0

Stable release. It follows 1.14.0 and bundles agent 1.3.0 (1.14.0 had agent 1.2.0). A user of 1.14.0 gets it as an update. It is published after the Release `v1.3.0`: the pins of the agent archives come from that release (`npm run pin-agent -- v1.3.0`), and the publish job refuses a run whose bundled agent is not the release of the repository.

### New

- **The home directory `~/.zycode` (agent 1.3.0).** A new install keeps the agent's files (`agent.toml`, `local.env`, sessions) in `~/.zycode`. An existing `~/.pi-python` stays in use until you run `zycode migrate-home` (or `zycode-agent migrate-home`) in a terminal: it copies the folder to `~/.zycode` and keeps the old one. `ZYCODE_HOME` (or `PI_HOME`) names another folder. **zycode: Open agent.toml** and the first-run setup use the same rule as the agent. When both folders exist and were not migrated, the chat shows a notice one time.
- **`always-approve` in the setting `zycode.permissionMode`.** With it, each chat starts in **Always approve**, with no modal: the setting is the consent, and the chat says that it is on. The rules of the menu still apply: only in a trusted workspace, not after you refuse the project-trust question of the agent, and only with an agent that has the `mode` option; otherwise the chat starts in Ask and says why. The setting keeps the scope `application`, so a folder cannot set it. A change of the setting applies to the open chat at once.
- **Inter and OpenMono are the fonts of the chat.** The extension ships Inter (text) and OpenMono (code), both under the SIL Open Font License 1.1. The setting `zycode.chatFont` (`zycode`, the default, or `editor`) goes back to the fonts of VS Code.

## 1.14.0 (2026-11-27)

Stable release. It follows 1.12.0 and bundles agent 1.2.0 (1.12.0 had agent 1.1.0). A user of 1.12.0 gets it as an update.

### New

- **Steer.** While the agent works on a turn, the **Send** button says **Steer**. Type one more message and press it. The agent shows the message to the model at the next turn boundary. A tool that runs is not stopped. The queued steers show above the message box, under the title **Queued steer**. If the turn ends before the model has seen a steer (an error, the turn limit or a stop), the text goes back to the message box. It does not reach a later turn. If the agent has already finished when you press **Steer**, the extension sends the text as a normal message. A slash command is never sent as a steer. Steer needs agent 1.2.0 or later. With an older agent (one that you choose with `zycode.agentPath`), the button works as before.
- **`/btw` side chat.** Type `/btw <question>` to ask the agent a question on the side. A panel (**BTW · Side chat**) shows the answer as it comes, also while a turn runs. The panel says that the answer is not saved to the main chat. Ask a follow-up in the panel. **Stop** cancels an answer. **Esc** closes the panel. The agent answers from a read-only copy of the chat, and it calls no tool. `/btw` needs agent 1.2.0 or later.
- **`/btw` sends the whole chat to a model.** It sends the system prompt, the messages, and the tool results (each cut to 4000 characters) to the model that `[btw] model` names in `agent.toml`. That model can belong to another provider and use another key. When `[btw] model` is empty, the model of the chat answers. `[btw]` has two more keys: `thinking` (`off`, the default, or `inherit`) and `timeout_seconds` (5 to 600, default 120).
- **Skills in the `/` menu.** Agent 1.2.0 lists each skill as the command `/skill:<name>`, with the description of the skill, and the `/` menu shows them. The list of past chats, and a chat that you open again, show the line that you typed, not the text of the skill.

### Changed

- **Bundles `zycode-agent` 1.2.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.1.0). The package of `linux-x64` is the largest, about 74 MiB. The full list of agent changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).
- **Auto on Windows with Git Bash.** The model writes the project folder as `/c/work/app`, and Git Bash reads that as `C:\work\app`. Agent 1.1.0 read it as a folder that does not exist, so Auto asked about almost every `bash` call with such a path (84 of 85 decisions in one session). Agent 1.2.0 gives the rules the mount points of the shell of the Bash tool, and the rules decide a command in the project folder as before.
- **`replay_reasoning` in `agent.toml`.** Agent 1.2.0 has a new key for an OpenAI-format gateway. Set `replay_reasoning = true` on a `[model]` or `[[models]]` entry to send the thinking of earlier turns back to the model. It is off by default, because the OpenAI API and some gateways refuse the extra field.
- The repository is now `zy1233/zycode` (it was `zy1233/pi-python`). The links in the package, the README and the notices point there. The old links still work.

## 1.12.0 (2026-11-25)

Stable release. It follows 1.10.0 and bundles the same agent (1.1.0). A user of 1.10.0 gets it as an update.

### New

- **Avatars.** Each message in the chat has an avatar. The `zycode` side shows a mascot that matches the model of the chat (Claude, Gemini, DeepSeek, OpenAI/GPT, Grok, Kimi or Qwen), and a mascot of your choice for another model. Your side shows a plain icon. A click on an avatar opens a menu. There you can choose a built-in mascot, choose an image file from your disk, switch the matching by model on or off, or go back to the default. The Command Palette has the same actions (**Choose user avatar**, **Choose zycode avatar**, **Choose built-in zycode avatar** and two **Reset … avatar** commands). A file that you choose is copied to the storage folder of the extension.
- **Account picture (opt-in).** The command **Use account picture as avatar** shows the picture of your GitHub or Microsoft account as your avatar. It is off until you run it. VS Code then asks you to sign in, or to allow zycode to use the account. If you say no, nothing changes. After that, zycode gets the picture in the background and sends your sign-in token to `api.github.com` or `graph.microsoft.com` only. A value that you write by hand in `settings.json` (`zycode.accountAvatar`) sends nothing when VS Code has no permission for the account. An image of your own (`zycode.userAvatar`) wins over the picture.
- **Settings button.** The gear button in the title of the chat opens the settings of zycode. **Alt+click** (Option+click on macOS) opens `agent.toml`, as the button did in 1.10.0. **Open agent.toml** is also in the `…` menu of the title.
- New settings: `zycode.autoModelAvatar`, `zycode.assistantAvatarPreset`, `zycode.assistantAvatar`, `zycode.userAvatar` and `zycode.accountAvatar`.

### Changed

- A thinking block is open while the model thinks, and it closes when the model is done. It shows how long the model thought.
- The Auto mode notice is folded in the chat by default.
- `zycode.userAvatar`, `zycode.assistantAvatar` and `zycode.accountAvatar` are per machine. VS Code does not sync them and a folder cannot set them, because a file path is valid on one machine only.
- The avatar buttons are not in the Tab order. In a long chat, Tab goes to the message box and does not stop on every avatar.
- The README, the description of the extension and the notices say that zycode is not affiliated with any maker of an AI model. The mascots are not logos. They are community illustrations.

## 1.10.0 (2026-11-25)

Stable release. It follows 1.8.0 and bundles agent 1.1.0 (1.8.0 had 1.0.1). A user of 1.8.0 gets it as an update.

### New

- **The Thinking menu changes the level live.** The bundled agent now has the `thinking_level` option, so a change takes effect at once: no question, no edit of `agent.toml`, no restart, and the chat stays open. The agent saves the level in the chat. A past chat that you open starts at its own level, and a new chat starts at the level of `agent.toml`. With `reasoning = false` the menu stays off. For an agent that you choose with `zycode.agentPath` and that has no such option (1.0.1 or older), the menu still edits one line of `agent.toml` and restarts the agent.
- **Code mode.** Agent 1.1.0 has a `codemode` tool: the model writes one Python script that calls the other tools, and the script runs in a sandbox. It is on by default. In **Ask** and **Auto**, the question card of `codemode` shows the whole script (see "Fixed"). Each tool call that the script makes is asked about on its own card, as an ordinary call. The command `/codemode [status|on|hybrid|only|off]` shows or changes the mode, and appears in the `/` menu by itself. A script has weaker limits on macOS: use a container or a virtual machine for code that you do not trust.
- **`skill-creator` skill.** Agent 1.1.0 has a built-in skill that helps the model install, check and write Agent Skills. It needs no setup.
- **Images in the chat.** Paste or drop up to 4 images into the message box (PNG, JPEG, GIF or WebP). They go to the agent only when it says that it accepts images; if not, the chat says so and sends nothing.
- **MCP servers from VS Code.** The new setting `zycode.mcpServers` lists MCP servers (stdio, and HTTP or SSE when the agent supports them). The extension gives them to the agent when a chat starts. Only your user settings count, and only in a trusted workspace. Values of `env` and `headers` are plain text in `settings.json`.
- **Add to chat.** **Add selection to chat** (editor menu) and **Add to chat context** (file menu in the Explorer) put a reference in the message box. They add to the open chat. If the file is outside the folder of that chat, a notice says so.
- **Buttons in the chat title:** **New chat**, **Restart agent** and **Open agent.toml**.
- **Prompt history.** **Up** and **Down** in the message box bring back your earlier messages, with their `@` references. **Esc** leaves the history, and **Esc** also stops a running answer.
- **Colours in code blocks.** The code blocks in answers have syntax colours.
- A **Save all** button on the notice that says that files have unsaved changes (the agent reads the files on disk).
- A file that may hold secrets (for example `.env`, `.aws/credentials` or a key file) shows a **may hold secrets** badge in the `@` list.
- A one-time tip tells you to set `context_window` in `agent.toml` to show the Context row.

### Changed

- **Bundles `zycode-agent` 1.1.0** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.0.1). The package of `linux-x64` is 73.7 MiB. Besides the items above, agent 1.1.0 shows an `edit` that you open again from a past chat as plain text, with no diff (the diff of a new call is not changed), and its `bash` tool fails a call that went over the output limit also when the command ended first. The full list of agent changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).
- In the `@` list, the header says **References** (was "Context"). The README says that a reference sends the path only.
- When you stop the agent on Windows, the extension ends the whole process tree.
- With more than one folder open, the agent now starts in the folder of the file in the active editor (a file on disk that is inside one of the open folders). With no such editor, it starts in the first open folder, as before. The folder is chosen each time the agent starts: when the chat view first opens, at **Restart agent**, and after a trust or folder change that lets it start; a new chat keeps the folder of the running agent.
- The `@` list keeps the old rows (in italic, with "searching…") while a new search runs, and it ignores Enter, Tab and a click on them. The text box is a plain text box for a screen reader, the list names only its options, and a live region says how many suggestions there are.
- The `@` list also opens for the full-width character `＠`, and the `/` menu for `／` at the start of a line, as an input method types them.

### Fixed

- **The question card of `codemode` and of `workflow` showed no script.** The card now shows what the agent runs: the whole `code` of a `codemode` call, and for a `workflow` call the whole `script`, or, when the call has a `name`, the built-in workflow with its whole `args` as JSON (the agent ignores `script` when `name` is set, and the card says so). The whole command of `bash` is shown the same way. A long script does not get cut: the text scrolls inside the card, and **Allow once** and **Reject** stay below it. The dialog that shows when the chat view is hidden has the whole script too.
- A `.gitignore` or `files.exclude` pattern with many `*` could freeze the `@` file list for seconds, or it was dropped with no message, and a `!` rule that was dropped could leave a file hidden. Such a pattern now works and is fast. A filter uses at most 100 such patterns, and the log has one warning when more are dropped.
- Images: the state that VS Code saves for the chat view holds at most 2,000,000 characters of image data, and a notice says when an image is not saved. The message still sends every image.
- **Down** in the prompt history no longer drops an entry that you edited.
- Picking a file name in the `@` list now replaces the rest of a Chinese or Japanese file name that is after the cursor.
- A quote in a path (`@"a\"b c.txt"`) works.
- `/new` from the **/** button keeps your draft and references. A message that starts with `/` is sent as a command, and a client command also works while references are attached.
- Two messages that the agent sends outside a turn no longer join into one line.

## 1.8.0 (2026-11-20)

Stable release. It follows 1.6.0 and bundles agent 1.0.1 (1.6.0 had 1.0.0). A user of 1.6.0 gets it as an update.

### New

- **`@` context mentions in the chat composer.** Type `@` (or select the **@** button) to reference workspace files, folders, open tabs, the active file, or the active editor selection (`@path:L10-L20`). Supports smart-case fuzzy search, `Tab` drill-down into folders, attachment chips above the input (automatically pruned when you delete the inline `@` token), and workspace indexing that honors `.gitignore`, `files.exclude`, and `search.exclude` (including brace patterns).
- **`/` slash command completion.** Type `/` (or select the **/** button) to pick from agent-advertised commands (via standard ACP `available_commands_update`) and client commands (`/new`, `/mode`, `/thinking`, `/model`, `/restart`, `/setup`, `/config`, `/log`, `/guide`), with option completion for `/mode`, `/thinking`, and `/model`. Local commands (`/log`, `/config`, `/guide`, `/restart`) also work while a turn is running.
- **Model menu in the chat header.** When multiple models are configured in `agent.toml`, a **Model** selector appears in the header so you can switch models in place (also via `/model`). Switching to a model without `context_window` clears the previous model's **Context** row.
- **Hidden-view permission fallback and status bar alert.** When a permission or project-trust request arrives while the chat view is hidden, VS Code shows a warning dialog with the full command or path, exact agent options, and an **Open chat** action, while the status bar highlights `zycode: approval needed`. Dismissing the dialog leaves the request pending rather than auto-answering it.

### Changed

- **Chat state survives sidebar switches.** The chat view retains its context while hidden and persists unsent drafts, `@` attachments, scroll position, and expanded/collapsed thinking and tool sections via VS Code webview state, avoiding Markdown re-parses when switching between sidebar views.
- **Incremental, throttled tool output and thinking rendering.** Streaming `bash` output now uses incremental delta updates and 80 ms throttled in-place DOM updates instead of rebuilding the tool card on every chunk, preserving text selections and manual expand/collapse state.
- **Bundles `zycode-agent` 1.0.1** for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64` (was 1.0.0). Agent 1.0.1 adds `thinking_format = "gemini"` and `<thought>` / OpenRouter `reasoning_details` stream extraction for `provider = "openai"` (verified with local HTTP/mock-transport tests; not verified against live Google Gemini or Vertex AI APIs) and `--version`. The full list of agent changes is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.6.0 (2026-11-19)

Stable release. It follows 1.4.0 and has the same bundled agent (1.0.0). A user of 1.4.0 gets it as an update. The agent was not changed.

### New

- **Copy buttons in the chat.** A code block has a header with its language and a **Copy** button for the whole block. Each line of a code block has its own copy button, which shows when the pointer is on the line or the button has focus. For a shell block (`sh`, `bash`, `zsh`, `powershell`, `cmd` and the like) and for a block with no language, the line copy takes off a leading `$ ` or `PS> `, so you can paste the command into a terminal. The whole-block copy keeps the text as it is. A message has a **Copy message** button. A tool card has a button that copies its command (or its path, or its title when there is neither), and the output of a command has a **Copy output** button. Click an inline `code` span, or the summary line of a question card, to copy it (a click that ends a text selection does not copy). A link is not changed: it still opens through VS Code. When the clipboard is not available, the button shows **Copy failed**. A screen reader hears "Copied" or "Copy failed".
- A **↓ Latest** button shows above the message box when you have scrolled up from the end of the chat. It goes to the newest message. Sending a message also goes to the end.

### Changed

- The chat has a new look: message headers, a card for your messages, tables and quotes with borders and colours that follow the VS Code theme, tool cards with a colour stripe for the state of the call (done, running, failed), and a thinking block that you open and close with an arrow (`…` shows while the model only thinks). Text in a code block, a link and the other old behaviour are unchanged.
- The message box grows with its text, up to 35 % of the height of the view. This needs a VS Code that has Chromium 123 or later. An older VS Code (1.90 and later still work) keeps the fixed height of three lines.
- **Enter** no longer sends a message while an input method (IME) is composing text, also in a browser engine that reports only `keyCode` 229 for the composing key.

## 1.4.0 (2026-11-16)

Stable release. It follows 1.2.0 and bundles agent 1.0.0 (1.2.0 had 0.9.1). A user of 1.2.0 gets it as an update.

### New

- The **Thinking** menu has a new level, `max`, above `xhigh`. The menu offers `max` only for an agent of version 1.0.0 or later, because an older agent reads `max` as `off` and says nothing. The bundled agent is 1.0.0, so its menu has `max`. An older agent that you choose with `zycode.agentPath` keeps the six levels. The extension does not know which model takes `max`. A model that does not take it answers with an error. Then choose a lower level.
- The **Context** row now shows with the bundled agent. Agent 1.0.0 sends the standard ACP message `usage_update` when the model has `context_window` in `agent.toml` (a whole number of tokens). The row has a bar, the percent and the tokens, and the VS Code status bar shows `· context 42%`. A model with no `context_window` gets no row. The agent sends no cost, so there is no **Cost** line (the agent has no price table). Part of the count is an estimate: the tool results of a turn, and the whole count after a compaction. The next model call gives an exact number.

### Changed

- Bundles `zycode-agent` 1.0.0 for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64` and `win32-x64`. Version 1.2.0 had 0.9.1. Two more changes of the agent reach you with it. When the model has a `context_window`, the agent compacts a long chat by itself (`auto_compact = false` at the top of `agent.toml` turns this off). When an answer ends because the agent reached `max_turns`, the stop reason is `max_turn_requests` (it was `end_turn`), and the chat shows "The turn ended: max_turn_requests." The list of all changes of agent 1.0.0 is in the [CHANGELOG of the repository](https://github.com/zy1233/zycode/blob/main/CHANGELOG.md).

## 1.2.0 (2026-11-13)

Stable release. It follows 1.0.0 and has the same bundled agent (0.9.1). A user of 1.0.0 gets it as an update.

### New

- The chat shows Markdown as Markdown. Before, only paragraphs, lists, code and links worked, and a heading, a table or bold text showed its marks (`##`, `|---|`, `**`). Now the chat shows headings, bold, italic, strikethrough, nested lists, quotes, rules and tables (with column alignment, and a scroll bar for a wide table). Bold text next to Chinese, Japanese or Korean characters works (`**重要：**文本`). Raw HTML in an answer stays text, an image is not loaded (it shows as a link), and a link with an address that the extension does not open (for example `javascript:`) shows as plain text with its address. Bold, italic, strikethrough and links nest at most 32 levels deep, and a deeper one shows only its text.

- The status row of the chat is richer. It shows the time of the turn (a clock while the agent works, then `last turn 8.4 s`) and the folder of the chat. When the agent sends the standard ACP message `usage_update`, a **Context** row shows a bar, the percent, the tokens and the cost, and the VS Code status bar shows `· context 42%`. The bar turns to a warning colour from 80 % and to a danger colour from 90 %. **Agent 0.9.1, which is bundled, does not send `usage_update`, so the Context row does not show with it yet.** The extension does not count tokens and does not guess the size of the window. The agent was not changed: [an investigation record](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-11-13-agent-context-usage.md) says what a change of the agent needs.

### Changed

- The chat draws a streamed answer at most once each 80 ms (the first piece at once, the last piece always). A long answer then needs less work while it streams in.
- `THIRD-PARTY-NOTICES` lists the packages of the Markdown parser. It also lists a bundled package that sits inside another one (`entities`, inside `markdown-it`).

## 1.0.0

First stable release. The pre-release 0.1.0 is replaced by this version. The version is above 0.1.0, so a user of the pre-release gets it as an update.

### New

- Getting-started guide (a VS Code walkthrough) for the first run: open a folder, choose a model and save a key, say hello, choose a mode, find past chats, and what to do when something fails. It opens once by itself when nothing is set up. Open it again at any time: **zycode: Open the getting-started guide**.
- First-run help in the chat: the banner shows the steps and a **Run setup** button, and a key that the provider refuses, a wrong model id or a server that cannot be reached gets a short explanation with buttons (**Change the key**, **Open agent.toml**, **Show log**). **zycode: Set up model and API key** also changes the key later.
- **Always approve** in the mode menu, next to **Ask** and **Auto**. A modal warning comes first: every tool call, `bash` included, then runs with no question. A label shows while it is on. A new chat, a restart and a past chat that is opened always start in Ask (or in Auto, if the setting says so). It is not offered in a folder that you did not trust, and not after you refused the project-trust question of the agent.
- **Thinking** menu in the chat header: the thinking level of the model (`xhigh` to `off`). Agent 0.9.1 reads the level from `agent.toml` at its start and cannot change it while it runs, so a change asks first, edits the one line `thinking_level` in `agent.toml`, restarts the agent and opens the same chat again. The level is the same for every chat. The menu is off, with a reason, for a model with `reasoning = false`.
- **Past chats** view under the chat: the chats of the open folder, newest first, with the first message and the time of the last one. Select a chat to open it with its history. The trash button deletes a chat, after a question. The list also has an empty state and an error state.

### Changed

- The setting `zycode.permissionMode` still offers `ask` and `auto` only. **Always approve** is chosen in the chat and is never restored.
- The extension is published as a stable release (no pre-release flag in the package or in the publish workflow).
- Bundles `zycode-agent` 0.9.1 for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64` and `win32-x64`. Version 0.1.0 had 0.9.0.
- Agent 0.9.1 shows the thinking that a gateway streams as `reasoning_content` when `provider = "openai"` (the agent fix #121).

## 0.1.0 (pre-release)

First version. Published as a pre-release (`--pre-release`).

- Chat view in the activity bar, with the status of the agent, its version, the model and the permission mode.
- Permission questions for every tool call that is not read-only, and the project-trust question of the agent.
- **Show diff** for `write` and `edit` calls, before and after the call. The extension never writes your files.
- First-run setup in a VS Code terminal (`--setup`); no key goes through the chat.
- Setting `zycode.permissionMode` (`ask` or `auto`). The extension sets the mode of each session. This version never set `always-approve` (1.0.0 sets it from the mode menu, after a warning).
- No telemetry.
- Bundles `zycode-agent` 0.9.0 for `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64` and `win32-x64`. The binaries are not code-signed. Only the OpenAI-format provider is in them.

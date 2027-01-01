# Structured result blocks: design

Date: 2026-12-21. Status: **decided** (the owner, 2026-12-22, section 8); steps 2 to 4 built. The first block, the progress card of `task` and `swarm`, is ACP extension X14 (`_meta["pi/progress"]`). `facts` and `table` are ACP extension X15 (`_meta["pi/blocks"]`, 2026-12-22), in both engines, the three frontends and the Agents window (`docs/specs/2026-11-05-acp-extension-registry.md`). Replay (step 5) is built too. On the owner's word (2026-12-22, "这三个我感觉挺实用"), `files` (`grep`, `find`), `checklist` (the steps of a goal) and the `web_search` table are built as well.

Research: the Claude Doc "OpenAI Intelligent UI 调研与 zycode 借鉴" (2026-12-21) compares the three frontends with OpenAI's article "How we built Intelligent UI" and recommends this design as item B.

## 0. Why

A tool result reaches the user as text. Each frontend has its own drawing for a few tools (a diff, a shell output) and a generic card for the rest. Some results have a shape that text hides: a board of tasks, a table of matches, a set of facts with numbers. The user must read lines to find the one fact that matters.

OpenAI's Intelligent UI shows a different method: the model writes a small UI language, and a compiler and a sandbox run it. For zycode we keep the part of that method that is cheap and safe:

- a **small set** of components with **good defaults**;
- each frontend draws them with its **own native controls**;
- **text is always there** as the fallback.

We do not take the part that is expensive and has risk: the model does not write UI code, and no frontend runs code from a result.

## 1. Rules

1. **A tool makes a block, not the model.** A block comes from the code of a tool (built-in, or later an MCP tool with a declared schema, section 6). The model's text stays Markdown.
2. **No code runs.** A block is data. A frontend draws it with its own controls and puts its text in place with `textContent` or the equal of it. A link opens only through the frontend's own open action.
3. **Text first.** The `content` of the update keeps the full text. A client that does not know a block, or that cannot draw it, shows the text, and the user loses nothing.
4. **Few kinds, good defaults.** A block has no style fields (no colour, no size, no layout). Each frontend decides how it looks. The set grows only when a real tool needs a new shape.
5. **Bounded.** Each kind has limits (rows, cells, characters). A tool cuts its data to the limits and says how much it cut (`more`).
6. **Tolerant.** A frontend ignores a block of an unknown `kind` and a field that it does not know. A bad value of a known field drops that field, not the whole block (as `readProgress` in the VS Code extension does).
7. **Same summary everywhere.** A block kind has one summary line, defined once in `zycode-protocol`, so the three frontends say the same thing (as `ToolProgress::summary`).

## 2. The set (proposal)

| Kind | Shape | First producers (proposal) | Built |
|---|---|---|---|
| `progress` | a summary line and rows: a board of tasks with status and worker (`swarm`), or a step count and the last step (`task`) | `task`, `swarm` | yes (X14) |
| `table` | columns (name, align) and up to 50 rows of short cells | the final board of `swarm` (task, status, worker, time, tokens); `web_search` results (title, site) | yes (X15) |
| `facts` | up to 12 label/value pairs | the final result of `task` (tool calls, tokens, cost, time); `advisor` (model, tokens) | yes for `task` (X15) |
| `checklist` | items with `todo`, `doing`, `done`, `blocked`, `failed` | `goal_update` and `goal_complete` (the steps of the goal of `/goal`); no new tool. Later also `codemode` of `pi-rust` (the calls of the script, while it runs too) | yes (X15) |
| `files` | paths with an optional line number and a count | `grep` (path, first line, number of matches) and `find` (path). Later also `codemode` of `pi-rust` (the files that the script changed) | yes (X15) |

`progress` already covers a board. `table` and `facts` give the most value next, because two existing tools (`swarm` at its end, `task` at its end) already have the data in `details`.

## 3. Wire

Two forms are possible. The owner decides (question Q1).

- **(a) One key per kind**, as X14: `_meta["pi/progress"]`, `_meta["pi/table"]`, ... Each key is one register item with its own capability. Simple for a client: it looks for the keys it knows. Many items in the register.
- **(b) One key for all**: `_meta["pi/blocks"] = [{"kind": "table", ...}, {"kind": "facts", ...}]`, one register item, one capability `"blocks": ["progress", "table", "facts"]` that lists the kinds the agent can send. X14 stays as it is, as an alias of a `progress` block, until a release removes it.

Decision (Q1, 2026-12-22): **(b)**. A result can then carry two blocks (a table and facts) in order, and a new kind needs no new register item, only a new entry in the list of kinds. The type is one Rust enum in `zycode-protocol` (as `ToolProgress`), with one variant per kind.

In both forms:

- The block is in the `_meta` of a `tool_call_update` (partial or final). A new block of the same kind replaces the last one of the call.
- The engine puts the block in `details` of the tool result (`details["blocks"]`, or `details["progress"]` as now), and the projection copies it to `_meta`. So both engines need no change in the projection for a new kind.

## 4. Frontends

| Frontend | How it draws a block | Where the code goes |
|---|---|---|
| TUI (`zypi`) | lines with marks and muted text under the tool's title; a table with columns cut to the width | `scrollback/blocks/tool/other.rs` (as `set_progress`), a new `blocks.rs` for `table` |
| VS Code | DOM elements built with `textContent`; a `<table>` for `table`; CSS in `media/chat.css` | `src/core/tool-progress.ts` grows into `tool-blocks.ts`; the webview draws |
| Desktop app | nsh `View` and `Text`; a table as rows of `Text` | `src/ade/toolProgress.ts` grows; the daemon keeps the blocks in `ToolCallRecord` (as `progress`) |
| Agents window (`zycode-ahp`) | text content of the tool call (`chat/toolCallContentChanged` while it runs, `chat/toolCallComplete` at its end): the summary line and the rows of each block, before the output text; a `table` as aligned text rows, or as a Markdown table if VS Code renders Markdown in that content (not checked) | `crates/zycode-ahp/src/projection.rs` (`on_tool_output`, `on_tool_end`); the X14 card first, from `SessionEventKind::ToolProgress`. VS Code shows that text only when the user opens the call, and draws `task` as a sub-agent card with no text while it runs, so a running `task` or `swarm` also sends `_meta.progressMessage` (one line) and `task` sends `_meta.subagentDescription` (added after the 1.9.0 test) |

The daemon carries the blocks as data and does not interpret them, except to keep the last one of each kind.

## 5. Session file and replay

Built (2026-12-22): the replay of a stored tool result in both engines copies `details["progress"]` and `details["blocks"]` to the `_meta` of its update. The pager puts them on the block of the replayed call (`apply_replayed_result_meta` in `acp/tracker.rs`), the daemon on the replayed `ToolCallRecord` (so the desktop app shows them), and VS Code merges them as for a live update. The Agents window builds the history of a reopened chat from text and reasoning only, with no tool calls, so it shows no blocks there.

Decision (Q3, 2026-12-22): replay the blocks, after step 4. X14 is live only today: a session that is opened again shows the text, not the card. The final result's `details` are in the session file of both engines, so a replay can send the blocks again. This needs a small change in `project_message_replay` (Python) and `project_replay` (Rust). Question Q3.

## 6. MCP tools (later)

MCP has `structuredContent` and an `outputSchema` for a tool. A later step can map a simple shape (an array of objects with the same keys) to a `table` block. This is not in the first step. MCP Apps (`ui://` resources in a sandboxed iframe) is a different thing: it runs the server's HTML and JavaScript, so it breaks rule 2 and is out of scope here.

## 7. Work, in order

1. Decide Q1 to Q4 (done, 2026-12-22).
2. Add the type of the chosen wire to `zycode-protocol`, with the summary of each kind and tests.
3. `facts` on the final result of `task`, and `table` on the final result of `swarm`, in both engines, with the same values (shared test values, as the swarm texts).
4. Draw `facts` and `table` in the three frontends and in the Agents window (Q4), and map the X14 card in the Agents window too. One PR for the engines and the protocol, one PR for the frontends, if the owner wants smaller PRs.
5. Replay (Q3).

Size: steps 2 to 4 are about the size of X14 (one PR, about 1,000 lines with tests).

## 8. Decisions

The owner decided on 2026-12-22: "前三个按你的建议，agents窗口也要显示" (the first three as recommended; the Agents window shows them too).

- **Q1.** Wire form: **(b)**, one key `_meta["pi/blocks"]` with a list of blocks; X14 stays as an alias of a `progress` block until a release removes it.
- **Q2.** First kinds: **`facts`** on the final result of `task`, and **`table`** on the final board of `swarm`.
- **Q3.** Replay: **yes**, after step 4.
- **Q4.** Agents window: **yes**, it shows the blocks (the recommendation was no). It also shows the X14 card. Section 4 says how.

## 9. Not checked

- Built (X15): when a call has result blocks, every client draws them in place of the X14 card (the final `swarm` card and the `table` show the same board). The capability lists `["facts", "table"]`; `progress` stays on its own key. A new list replaces the whole last list of the call.
- The Agents window shows a `table` as aligned text rows: whether VS Code renders a Markdown table in that content is still not checked, and the rows are aligned only in a fixed-width font.

- No frontend was looked at on a screen with X14: the TUI and the VS Code webview were checked by unit tests, the desktop app only by the type checker and unit tests of the summary (`nsh test` runs in CI).
- No real model run sent X14 or X15 (the tests use fake models).
- In the pager, the replay of a call that came completed had no way to take its result: the update went to `orphan_updates` and was dropped. The replay now takes the card and the blocks of that update; the result text of a replayed call is still not drawn (not changed here).
- How nsh's `Text` wraps a long table row.

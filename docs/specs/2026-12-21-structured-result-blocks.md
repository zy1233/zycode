# Structured result blocks: design

Date: 2026-12-21. Status: **draft, for the owner's decision.** The first block, the progress card of `task` and `swarm`, is built and is ACP extension X14 (`_meta["pi/progress"]`, `docs/specs/2026-11-05-acp-extension-registry.md`). The other blocks in this document are not built.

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
| `table` | columns (name, align) and up to 50 rows of short cells | the final board of `swarm` (task, status, worker, time, tokens); `web_search` results (title, site) | no |
| `facts` | up to 12 label/value pairs | the final result of `task` (tool calls, tokens, cost, time); `advisor` (model, tokens) | no |
| `checklist` | items with `done`, `doing`, `todo`, `failed` | a plan tool, if one is added (the pager already draws a plan view) | no |
| `files` | paths with an optional line number and a count | `grep` and `find` (path, number of matches) | no |

`progress` already covers a board. `table` and `facts` give the most value next, because two existing tools (`swarm` at its end, `task` at its end) already have the data in `details`.

## 3. Wire

Two forms are possible. The owner decides (question Q1).

- **(a) One key per kind**, as X14: `_meta["pi/progress"]`, `_meta["pi/table"]`, ... Each key is one register item with its own capability. Simple for a client: it looks for the keys it knows. Many items in the register.
- **(b) One key for all**: `_meta["pi/blocks"] = [{"kind": "table", ...}, {"kind": "facts", ...}]`, one register item, one capability `"blocks": ["progress", "table", "facts"]` that lists the kinds the agent can send. X14 stays as it is, as an alias of a `progress` block, until a release removes it.

Recommendation: **(b)**. A result can then carry two blocks (a table and facts) in order, and a new kind needs no new register item, only a new entry in the list of kinds. The type is one Rust enum in `zycode-protocol` (as `ToolProgress`), with one variant per kind.

In both forms:

- The block is in the `_meta` of a `tool_call_update` (partial or final). A new block of the same kind replaces the last one of the call.
- The engine puts the block in `details` of the tool result (`details["blocks"]`, or `details["progress"]` as now), and the projection copies it to `_meta`. So both engines need no change in the projection for a new kind.

## 4. Frontends

| Frontend | How it draws a block | Where the code goes |
|---|---|---|
| TUI (`zypi`) | lines with marks and muted text under the tool's title; a table with columns cut to the width | `scrollback/blocks/tool/other.rs` (as `set_progress`), a new `blocks.rs` for `table` |
| VS Code | DOM elements built with `textContent`; a `<table>` for `table`; CSS in `media/chat.css` | `src/core/tool-progress.ts` grows into `tool-blocks.ts`; the webview draws |
| Desktop app | nsh `View` and `Text`; a table as rows of `Text` | `src/ade/toolProgress.ts` grows; the daemon keeps the blocks in `ToolCallRecord` (as `progress`) |
| Agents window (`zycode-ahp`) | not mapped; it shows the text | — |

The daemon carries the blocks as data and does not interpret them, except to keep the last one of each kind.

## 5. Session file and replay

X14 is live only: a session that is opened again shows the text, not the card. The final result's `details` are in the session file of both engines, so a replay can send the blocks again. This needs a small change in `project_message_replay` (Python) and `project_replay` (Rust). Question Q3.

## 6. MCP tools (later)

MCP has `structuredContent` and an `outputSchema` for a tool. A later step can map a simple shape (an array of objects with the same keys) to a `table` block. This is not in the first step. MCP Apps (`ui://` resources in a sandboxed iframe) is a different thing: it runs the server's HTML and JavaScript, so it breaks rule 2 and is out of scope here.

## 7. Work, in order

1. Decide Q1 to Q4.
2. Add the type of the chosen wire to `zycode-protocol`, with the summary of each kind and tests.
3. `facts` on the final result of `task`, and `table` on the final result of `swarm`, in both engines, with the same values (shared test values, as the swarm texts).
4. Draw `facts` and `table` in the three frontends. One PR for the engines and the protocol, one PR for the frontends, if the owner wants smaller PRs.
5. Replay (if Q3 is yes).

Size: steps 2 to 4 are about the size of X14 (one PR, about 1,000 lines with tests).

## 8. Questions for the owner

- **Q1.** Wire form (a) or (b)? Recommendation: (b).
- **Q2.** Which kinds first? Recommendation: `facts` and `table`, on the final results of `task` and `swarm`.
- **Q3.** Replay the blocks when a session is opened again? Recommendation: yes, after step 4.
- **Q4.** Should the Agents window (`zycode-ahp`) map the blocks? Recommendation: no, until VS Code's own chat view has them and the owner has looked at them.

## 9. Not checked

- No frontend was looked at on a screen with X14: the TUI and the VS Code webview were checked by unit tests, the desktop app only by the type checker and unit tests of the summary (`nsh test` runs in CI).
- No real model run sent X14 (the tests use fake models).
- How nsh's `Text` wraps a long table row.

# The context, part by part (`pi/session/context`)

> Date: 2026-12-12.
> Status: **built** in the Python agent, `pi-rust` and `zypi`. VS Code and the desktop app do not use it yet.
> Reason: the owner asked for more than one number for the context: a click on it shows, in the style of a heatmap, how much of the context each part takes.
> Related: `docs/specs/2026-11-13-agent-context-usage.md` (the total, `usage_update`); `docs/specs/2026-11-05-acp-extension-registry.md` X13 (the wire item); the inference observability plan (branch `docs/inference-observability-plan`, `docs/specs/2026-12-12-inference-observability-plan.md`), tasks 4.4 and 4.5.

## 1. What was there

Every client showed one number: `usage_update` gives `used` and `size`, and nothing else. `zypi` shows it as a chip in the status bar (a click did nothing), VS Code as a meter in the status row, the desktop app as a line. `zypi` also has an upstream `/context` view (`ContextInfoBlock`), but no agent of this repository sends its data, so it was never shown.

## 2. The request

`pi/session/context` asks the agent for what its next model call carries, part by part. It changes nothing. The schema is in the registry, X13. In short:

| Field | Meaning |
|-------|---------|
| `parts` | Ten kinds, always in this order: `system_prompt`, `context_files`, `skills`, `tool_definitions`, `user_messages`, `assistant_text`, `reasoning`, `tool_calls`, `tool_results`, `summaries`. Each has `tokens`; seven have `count`. |
| `estimatedTokens` | The sum of the parts. |
| `prefixTokens` | The sum of the first four: the system prompt, the project files, the skills and the tool definitions. These stay the same from one request to the next, so a provider cache can reuse them. |
| `used` | The provider's count from the last `usage_update`. Absent before the first reply. |
| `size` | The declared context window. Absent when the model has none. |
| `estimator` | `chars/4`. |

How the parts are found:

- **The system prompt** is cut at the markers that the agents write: the `<project_context>` block is `context_files` (one per `<project_instructions>` file), the skills preamble through `</available_skills>` is `skills` (one per `<skill>`), and the rest is `system_prompt`.
- **A tool definition** is its name, its description and its JSON schema with sorted keys.
- **Messages**: user, bash and custom messages are `user_messages`; the text of an assistant message is `assistant_text`, its thinking `reasoning`, and its tool calls (name and arguments) `tool_calls`; tool results are `tool_results`; compaction and branch summaries are `summaries`. An image counts as 1,200 tokens.

Both agents count with the function that compaction uses (4 characters for 1 token; Python counts code points, Rust `chars()`), so the two agents give the same numbers for the same context. A Python test and a Rust test check the same case (277 tokens, prefix 30).

## 3. Honesty of the numbers

The parts are estimates. 4 characters for 1 token is too low for Chinese, Japanese and Korean text, and the provider's tokenizer, its own framing of tools and its cache are not visible to the agent. So a client must not present a part as a measurement:

- the total that a client shows is `used` when it is there (the provider's count), and the estimate only before the first reply, marked as such;
- the parts split that total by their estimated shares;
- the view says that the parts are estimates.

## 4. `zypi`

`/context` (a builtin command) and a click on the context chip in the status bar send the request. The answer is a block in scrollback (`scrollback/blocks/context_breakdown.rs`):

- a grid of 100 cells (5 rows of 20, or 10 of 10 on a terminal narrower than 50 columns); one cell is 1% of the window;
- the filled cells are `used` (or the estimate) as a share of the window, colored by part in proportion to the estimated shares (largest remainder, so the cells add up); the rest is free;
- without a window the whole grid is the estimate, and the header says that the model declares no window;
- a legend line for each part that has tokens: the tokens, the share of the estimate and the count; then the free tokens;
- the stable prefix as a share of the estimate, and a line that says the parts are estimates.

An agent that does not announce `contextBreakdown` gets one line: this agent does not report its context part by part.

## 5. Use by the inference observability plan

The plan has two tasks that read the same data:

- **4.5, prefix reuse.** `prefixTokens` and the parts in a fixed order are the input: a stable prefix that is a large share of the request is what a provider cache can reuse. The task can compare `prefixTokens` with the `cacheRead` of the provider's usage.
- **4.4, model presets and the context of a session.** `used` (or `estimatedTokens`) and `size` are the current length of a session's context, the number that a KV-cache estimate needs for each session.

Neither task is built here.

## 6. Not done

- VS Code and the desktop app (through `zycode-daemon`) do not send the request yet.
- MCP tools in the Python agent are counted with the other active tools; the request does not show them as a separate part.
- **Not verified:** `zypi` in a real terminal; the pager tests ran in CI only (`protoc` was missing where the change was written).

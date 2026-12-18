# The context, part by part (`pi/session/context`)

> Date: 2026-12-12.
> Status: **built** in the Python agent, `pi-rust` and `zypi`. Real token counts (section 7) added on 2026-12-12. VS Code, `zycode-daemon`, the desktop app and the VS Code Agents window added on 2026-12-15 (section 4.1).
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
| `estimator` | `chars/4`: how an estimate is made. |
| `method` (each part) | `estimate`, `tokenizer` or `provider`: how the agent counted that part (section 7). |
| `counter` | What counted the parts: `{"method", "tokenizer"?, "note"?, "detail"?}` (section 7). |
| `contextFiles` | The project instruction files (`AGENTS.md`, `CLAUDE.md`), each with the bytes of the text that the model gets. Absent when there are none. Added 2026-12-18 (rule U3). |
| `contextFilesHint` | A line for the user when the files together are larger than `[prompt] context_files_hint_bytes` (8192 by default; `0`: never): rules that a tool can check work better as a lint rule or a test. Only a hint; nothing is blocked. |

The request takes `count`: `"local"` (the default) or `"provider"` (section 7). Another value is the error `-32602`.

How the parts are found:

- **The system prompt** is cut at the markers that the agents write: the `<project_context>` block is `context_files` (one per `<project_instructions>` file), the skills preamble through `</available_skills>` is `skills` (one per `<skill>`), and the rest is `system_prompt`.
- **A tool definition** is its name, its description and its JSON schema with sorted keys.
- **Messages**: user, bash and custom messages are `user_messages`; the text of an assistant message is `assistant_text`, its thinking `reasoning`, and its tool calls (name and arguments) `tool_calls`; tool results are `tool_results`; compaction and branch summaries are `summaries`. An image counts as 1,200 tokens.

Both agents count with the function that compaction uses (4 characters for 1 token; Python counts code points, Rust `chars()`), so the two agents give the same numbers for the same context. A Python test and a Rust test check the same case (277 tokens, prefix 30).

## 3. Honesty of the numbers

Without a tokenizer the parts are estimates. 4 characters for 1 token is too low for Chinese, Japanese and Korean text, and the provider's tokenizer, its own framing of tools and its cache are not visible to the agent. With a tokenizer (section 7) the text of each part is counted exactly, but the provider still adds tokens for roles, message framing and tool use that the agent does not see. So a client must not present a part as more than it is:

- the total that a client shows is `used` when it is there (the provider's count), and the sum of the parts only before the first reply, marked as such;
- the parts split that total by their shares;
- the view says how the parts were counted (`counter`), and marks a part that is still an estimate when the others are counted.

## 4. `zypi`

`/context` (a builtin command) and a click on the context chip in the status bar send the request. The answer is a block in scrollback (`scrollback/blocks/context_breakdown.rs`):

- a grid of 100 cells (5 rows of 20, or 10 of 10 on a terminal narrower than 50 columns); one cell is 1% of the window;
- the filled cells are `used` (or the estimate) as a share of the window, colored by part in proportion to the estimated shares (largest remainder, so the cells add up); the rest is free;
- without a window the whole grid is the estimate, and the header says that the model declares no window;
- a legend line for each part that has tokens: the tokens, the share of the estimate and the count; then the free tokens;
- the stable prefix as a share of the parts, and a line that says how the parts were counted: the estimate, the tokenizer by name, or the provider; with the reason from `counter.note` when the count is less exact than it could be (for example "No tokenizer is known for this model; /context exact asks the provider where it can count");
- when the parts are counted, a part that is still an estimate (one with an image) shows `~` before its tokens.

`/context exact` sends `count: "provider"`. Another argument is refused with a line, and nothing is sent. A click on the chip sends the default (`local`).

An agent that does not announce `contextBreakdown` gets one line: this agent does not report its context part by part.

### 4.1 VS Code, the daemon, the desktop app and the Agents window (2026-12-15)

The other clients show the same card as `zypi`: the same grid of 100 cells, legend, stable prefix and counting line, with the same texts. The logic is in `vscode/src/core/context-breakdown.ts`, with a copy in `apps/zycode-app/src/ade/contextBreakdown.ts`, and a markdown form in `crates/zycode-ahp/src/context_card.rs`. Keep the three in step with `scrollback/blocks/context_breakdown.rs`.

- **VS Code chat.** `/context`, `/context exact` and a click on the Context row of the status line send the request (`AcpConnection.contextBreakdown`, `ChatController.showContext`). The card is a transcript item; the webview draws the grid in the colors of the VS Code theme. The command and the click are there only when the agent announces `contextBreakdown`; an agent command named `context` wins.
- **`zycode-daemon`.** The daemon method `zycode/session/context` (`{"session_id", "count"?}`) forwards the request to the session's agent, with either engine, and returns the agent's result unchanged. A `count` other than `local` or `provider` is refused with `-32602`. An agent without the request gives `-32601` (`METHOD_NOT_FOUND`). The mock engine answers with fixed numbers. Remote clients (the chat gateway) may not call it. `zycode-client`: `ZycodeClient::session_context`.
- **Desktop app.** `/context`, `/context exact` and a press on the context meter in the chat header show the card in a panel under the header (`store.showContext`, `ContextCardPanel`). The request goes through the daemon.
- **VS Code Agents window (AHP).** The window draws only chat parts, so the daemon answers a user message `/context` or `/context exact` itself, in the turn that the client started: one markdown part with a grid of colored squares and a table, then the turn ends. The message does not go to the agent. Slash completions offer `/context`. An agent command named `context` wins.

## 5. Use by the inference observability plan

The plan has two tasks that read the same data:

- **4.5, prefix reuse.** `prefixTokens` and the parts in a fixed order are the input: a stable prefix that is a large share of the request is what a provider cache can reuse. The task can compare `prefixTokens` with the `cacheRead` of the provider's usage.
- **4.4, model presets and the context of a session.** `used` (or `estimatedTokens`) and `size` are the current length of a session's context, the number that a KV-cache estimate needs for each session.

Neither task is built here.

## 6. Not done

- The card in the Agents window is not kept: the window shows it again after a reconnect only while the host still has the turn, because the agent's history does not hold it. The desktop panel shows the latest card only.
- **Not verified (section 4.1):** the desktop app and the VS Code webview were not run where the change was written (no `nsh`, no Chrome); their tests run in CI. A real VS Code Agents window was not tried; the AHP endpoint tests drive the host as the window does. The daemon on Windows and macOS (named pipe) was not tried.
- MCP tools in the Python agent are counted with the other active tools; the request does not show them as a separate part.
- **Not verified:** `zypi` in a real terminal.
- **Not verified (section 7):** a download from Hugging Face (the place where the change was written cannot reach it), so the real tokenizer files were not loaded; a live Anthropic `count_tokens` call. The tests use a small tokenizer of the repository and fake servers.

## 7. Real token counts

The owner asked how to show real token counts and not only estimates (2026-12-12). The answer has three parts: keep the provider's total (`used`), count the parts with the tokenizer of the model where one is published, and ask the provider when the client asks for it.

### 7.1 The request and the answer

- `count: "local"` (the default): the agent counts the text of each part with the tokenizer of the model. With no tokenizer, the parts stay estimates.
- `count: "provider"`: the agent asks the provider. Only Anthropic has a count endpoint today (`POST /v1/messages/count_tokens`). For another provider, or when the call fails, the agent counts as for `local` and says why in `counter.note`.
- Each part has `method`: `estimate`, `tokenizer` or `provider`. A part with an image says `estimate`, because an image is still 1,200 estimated tokens.
- `counter.method` is what counted the text: `estimate`, `tokenizer` or `provider`. `counter.tokenizer` is the name of the tokenizer when there is one. `counter.note` says why the count is less exact than asked:

| Note | Meaning |
|------|---------|
| `no_tokenizer` | No tokenizer is known for the model. |
| `downloading` | The tokenizer file is downloading (section 7.3). The download goes on; ask again later. |
| `download_off` | `ZYCODE_TOKENIZER_DOWNLOAD=0` and the file is not in the cache. |
| `download_failed` | The download or the check of the file failed; `detail` says why. |
| `library_missing` | Python agent only: the `tokenizers` package is not installed (section 7.4). |
| `provider_unsupported` | `count: "provider"` for a provider with no count endpoint. |
| `provider_failed` | The provider's count failed; `detail` has the error (never the key). |

- `estimator` stays `chars/4`, and `estimatedTokens` is the sum of the parts whatever counted them (the name is older than real counts). A client that is older than this change reads the answer as before.

### 7.2 The tokenizer of a model

`data/tokenizers.json` (the manifest) has two lists. Two copies ship, one in each agent (`packages/pi-agent-cli/pi_agent_cli/data/` and `crates/zycode-acp/data/`); `scripts/tests/test_repo_policy.py` and a Rust test keep them the same.

- **Tokenizers**: a name, the Hugging Face repository, a pinned revision (40 hex characters), the file (`tokenizer.json`) and its SHA-256 when it is known. Today: `o200k` and `cl100k` (the encodings of OpenAI models, as `tokenizer.json` files: the file of `openai/gpt-oss-20b` for `o200k`, the community port `Xenova/gpt-4` for `cl100k`), `deepseek-v3` (`deepseek-ai/DeepSeek-V3`), `qwen3` (`Qwen/Qwen3-8B`) and `qwen3.5` (`Qwen/Qwen3.5-9B`). The SHA-256 of the `cl100k` and `deepseek-v3` files is not in the manifest yet (the place where the change was written could not reach Hugging Face to compute it).
- **Models**: prefixes, in order. The agent takes the last part of the model id after `/`, in lower case, and uses the first prefix that matches: `gpt-5`, `gpt-4.1`, `gpt-4.5`, `gpt-4o`, `chatgpt-4o`, `gpt-oss`, `codex-`, `o1`, `o3`, `o4` use `o200k`; `gpt-4` and `gpt-3.5` use `cl100k`; `deepseek-v3` and `deepseek-r1` use `deepseek-v3`; `qwen3.5` uses `qwen3.5`; `qwen3`, `qwen2` and `qwq` use `qwen3`. The tokenizer is chosen by the model, not by the API format: a Qwen model behind an OpenAI-format gateway still uses `qwen3`.

An id that does not say its version (`deepseek-chat`, `qwen-max`) and Anthropic and Gemini models (no published tokenizer) get none. The key `tokenizer` of `[model]` or of a `[[models]]` entry in `agent.toml` sets it: a name of the manifest, or `"none"` to turn it off. It is never inherited from another entry. Another value is a note in the config notes, and the model id decides.

### 7.3 The files: package size and offline use

The tokenizer files are 3 to 30 MB each, so they do not ship in the packages. The agent downloads a file the first time a model needs it, from `HF_ENDPOINT` (default `https://huggingface.co`, so a user in China can set a mirror) at the pinned revision, to `<home>/cache/tokenizers/<name>-<first 12 characters of the revision>.json`. It checks the SHA-256 when the manifest has one, checks that the library can read the file, and then moves it into place, so a broken file is never kept. A file is at most 64 MiB. The request waits up to 15 seconds for a download; a longer one goes on in the background, the answer says `downloading`, and the next request uses the file. Two requests share one download. `ZYCODE_TOKENIZER_DOWNLOAD=0` turns the downloads off. A user with no network can put the file in the cache under that name.

### 7.4 The library

- `pi-rust`: the `tokenizers` crate, built in (`default-features = false`, `onig`), and `reqwest` for the download.
- Python agent: the `tokenizers` package, in the new extra `pi-agent-cli-lc[tokens]`. It is an extra because it pulls in `huggingface-hub` and its packages. Without it the parts stay estimates with the note `library_missing`. The CI test jobs install the extra. The frozen `zycode-agent` binary does not have it yet (its pins in `packaging/agent/constraints.txt` would have to be made again).

The count of a text is the length of its encoding with no special tokens (`encode_batch(texts, add_special_tokens=False)`). Both agents count the same texts the same way: a Python test and a Rust test count one case with a small tokenizer of the repository (`crates/zycode-acp/tests/data/tiny_tokenizer.json`, a byte-level BPE of 400 tokens made for the tests) and get the same numbers for each part.

### 7.5 The provider's count

For Anthropic models with `count: "provider"`, the agent counts by difference. The base request is one user message `.`. A part's count is the count of the base request with the part's text as `system`, less the count of the base request. The tool definitions go in `tools` the same way, so the tokens that the provider adds for tool use are in that part. The calls go one by one, and each answer is kept by the hash of the request body (256 at most, for each agent), so a second `/context exact` with nothing new asks nothing. The agent never asks the provider by itself: only a client's `count: "provider"` does, so a client should not send it on every turn (rate limits).

### 7.6 Tests

`packages/pi-agent-cli/tests/test_token_count.py` and `crates/zycode-acp/tests/token_count.rs` (the same cases: the manifest, the choice by model id, the override, the same numbers for the parity case, the download from a local server, a bad SHA-256, downloads off, a slow download, the provider by difference and its cache, a failed provider call, a provider with no endpoint), the agent and config tests of each engine, two new tests on the wire in `stdio_tools.rs` (the tokenizer from the cache; Anthropic `count_tokens` against a local fake server), the contract test in `tests/conformance/acp` (both engines), `pi-acp-lib` unit tests, and in `pi-pager` the block's unit tests and a dispatch test for `/context exact`.


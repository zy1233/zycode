# A stream that sends nothing for a long time: investigation record

Date: 2026-12-10. Status: built and tested, in a pull request (nothing is released). The agent change needs a release of the agent (1.5.0 is assumed, see section 7). The extension change needs a release of the extension.

## 1. Question

A user of the VS Code extension ran a chat with a model at a high thinking level. The turn ended with this agent message:

`Error: No streaming chunk received for 120.0s (model=<id>, chunks_received=11). The connection may be alive at the TCP layer but is not producing content. Tune or disable via the stream_chunk_timeout constructor kwarg ...`

The chat then said "zycode could not reach the model server", and a tip said "set context_window in agent.toml", although the user had set it. The log of the extension had the line `langchain_openai.stream_chunk_timeout fired`. The user asked what happened. Then the user chose four changes (section 3).

## 2. What was checked

| # | Question | Answer |
|---|----------|--------|
| 1 | What ended the turn? | The limit of LangChain for one chunk (`stream_chunk_timeout`, 120 seconds). Eleven chunks came, then nothing for 120 seconds. The numbers are in the message of the chat. |
| 2 | Why did the agent not try again? | `langchain_stream.py` tries again only before the first chunk (`got_chunk`) and only for the errors in `_RETRYABLE_STATUS` and `_RETRYABLE_EXC_NAMES`. The error here came after 11 chunks, and its class names (`StreamChunkTimeoutError`, `TimeoutError`) are not in the set. So the stream ended as an `error` event, the chat got the agent message `Error: ...`, and the ACP stop reason stayed `end_turn` (`_stop_reason` in `agent.py`: only `max_turns` and a refusal have another word). A turn that failed has no token count from the model server (`stored_context_tokens` gives `None`), so the agent sends no `usage_update` for it. |
| 3 | How does LangChain take the value? | Run with langchain-openai 1.4.3 and 1.8.8 (the same results): an argument `stream_chunk_timeout=N` is kept as it is, and `0` stays `0` (no limit). With no argument, the variable `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` is read when the chat model is made: `600` gives 600 seconds, and `0` gives no limit. A blank, a text and a negative value of the variable give 120 seconds and a warning. The argument wins over the variable. The text of the error is in `_client_utils.py`. `ChatOpenAI` and `ChatDeepSeek` (1.1.0) both have the field. In 1.8.8 the same limit also bounds the wait until the stream opens (`_await_stream_open`, `chunks_received=0`): a gateway that sends no response header before its first token has the limit too, and the longer limits help there as well. |
| 4 | Why did the chat say "could not reach the model server"? | The extension picks the notice from the last `Error: ` of the turn (`classifyTurnFailure`). The pattern for a connection error reads `timed? ?out`, and the hint at the end of the LangChain text has the words `stream_chunk_timeout` and `TCP timeout`, so the text matched it. The screenshot of the user shows the connection notice. |
| 5 | Why did the tip show? | The tip shows when a turn ended and the extension never got a `usage_update`. The first turn of this chat failed, and a failed turn gives none (`context_window` does not change that), so the tip showed. |
| 6 | What are the `registerRemoteAgentHost` lines? | The extension writes them itself (`vscode/src/ui/agents-window.ts`). It tries a proposed API of VS Code, VS Code refuses because the extension does not declare the API, the extension logs the refusal as information, and it uses the other way (the user setting `chat.remoteAgentHosts`, see `vscode/src/core/agents-window.ts`). They are not an error, and they have nothing to do with this chat. |
| 7 | Why did the model server send nothing? | **Not verified.** A model that thinks for a long time, a gateway that does not stream a long argument of a tool call, and a stalled upstream all give this picture. The data that the extension keeps does not say which. |

## 3. Decisions

The user chose all four changes (2026-12-10):

1. The extension says what happened for a stream that went silent, with the way out, and it does not call it a connection error.
2. The extension does not show the tip "set context_window" after a turn that failed.
3. A key `stream_chunk_timeout_seconds` in `[model]` of `agent.toml`, so that no variable is needed.
4. A longer default limit for the high thinking levels.

已定，改这四项（用户，2026-12-10）。

已定，默认每块超时：`high` 900 秒，`xhigh` 1800 秒，`max` 7200 秒；其余等级不变，仍是 LangChain 的 120 秒（用户，2026-12-10）。

The user did not decide the points below. They are choices of the author of the change, and the user can change them:

- **The order of the sources.** The key of `agent.toml` (`Model.stream_chunk_timeout`) first, then the variable `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S` (when it has a value), then the limit of the level, then the 120 seconds of LangChain. A user who set the variable (the way out that the first answer gave) keeps what they set, so for them the level changes nothing.
- **The gates.** The limit of a level needs both gates of the thinking parameters (invariant 5): `Model.reasoning` and a level. A request with no level, or a model that cannot think, keeps the 120 seconds. This keeps the model step of Auto (`reasoning=False` in `auto_classifier.py` and `auto_mode.py`) and the workflow subagents (their model has `reasoning = false`) at 120 seconds. Not checked: what the `/btw` side question gets (`run_btw` passes the thinking level of the session as `reasoning`).
- **The value.** A number from 0 to 86,400. `0` is no limit. Another value (a text, a boolean, a negative number, `inf`, `nan`, above 86,400) is dropped with a note in `auto.notes`, and the default applies. The agent never guesses a number.
- **The place.** `[model]` and `[[models]]` only (a key of this release has no older place at the top of the file). Never inherited across `[[models]]`: it is the pause of one model. A workflow subagent that runs the same model as its parent keeps it, as it keeps `thinking_format` and `replay_reasoning`.
- **The providers.** `openai` and `deepseek` only (the two that use the chat classes of the OpenAI format). The chat class gets the argument only when it has the field, so an old langchain-openai does not move it into the body of the request (`model_kwargs`).
- **The notice.** It names the key to an agent of `STREAM_TIMEOUT_KEY_SINCE` (1.5.0) or later, and the variable to an older one. It says "sent nothing for N seconds" and not "answered", because the text also comes with `chunks_received=0`.
- **The tip.** It is not shown after a failed turn, and the one-time flag is not used up: the next turn that ends well can show it.

## 4. What was built

- `Model.stream_chunk_timeout` (`pi_agent_core/types.py`).
- `_STREAM_CHUNK_TIMEOUT_BY_LEVEL`, `_stream_chunk_timeout` and `_with_stream_chunk_timeout` in `pi_agent_core/adapters/langchain_stream.py`. `resolve_chat_model` calls the last one for the providers `openai` and `deepseek`.
- `stream_chunk_timeout_seconds` in `ModelChoice` and `CliConfig`, read by `_from_toml` (`config.py`), given to the model by `model_for_choice` (`factory.py`) and by the workflow subagent (`pi_dynamic_workflows/subagent.py`). `agent.example.toml`, `packages/pi-agent-cli/AGENTS.md` and `docs/benchmarks/PELICAN-COMPLEX.md` say it.
- The extension (`vscode/`): the kind `stalled` in `first-run.ts` (tested before the others), `turnFailed`, the notice with `FailureContext`, the tip rule in `chat-controller.ts`, a row in the table of the README, and a step in `PACKAGING.md`.

Tests:

- `pi_agent_core/tests/test_stream_chunk_timeout.py` (new): the 120 seconds of LangChain, the three levels, the gates, the key, the variable, a blank variable, an old chat class, the `deepseek` provider, the `anthropic` provider. `test_langchain_stream.py`: a provider with no such field gets no argument.
- `packages/pi-agent-cli/tests/test_config.py` (the key, `0`, no inheritance, no top-level key, the values that are dropped, the entry that is named in the note), `test_model_reasoning.py` (the harness model, the model of a choice), and `packages/pi-dynamic-workflows/tests/test_dynamic_workflows.py` (the subagent).
- `vscode/test/first-run.test.ts` (the kind, the order, the model id that decides nothing, the text, the seconds, the version), `first-run-flow.test.ts` (a fake agent that sends the real text) and `usage.test.ts` (the tip). Two of the changes were taken out one at a time (the first check of `classifyTurnFailure`, and the rule of the tip): each made tests fail.

## 5. Risks and side effects

- **A dead stream waits longer.** At `high`, `xhigh` and `max`, a stream that really is dead now waits 900, 1800 or 7200 seconds before the error. With LangChain 1.8.8 this is also true for a stream that never opens (item 3 of section 2). The user can stop the turn at any time. A user who wants a short limit sets the key (a number of seconds), or the variable.
- **The earlier way out can lower a limit.** A user who put `LANGCHAIN_OPENAI_STREAM_CHUNK_TIMEOUT_S=600` in `local.env` gets 600 seconds at `max`, not 7200 (the variable wins over the level). The key `stream_chunk_timeout_seconds` wins over both.
- **A benchmark run waits longer too.** The runner of `pelican_complex` builds its model with `model_for_choice`, so at `high` and above its limit is the new one. Its own run timeout is not changed.
- **A new key in a shared `agent.toml`.** The Rust parts read `agent.toml` too. No code of `crates/` rejects an unknown key (`deny_unknown_fields` is not used), so the key is ignored there. **Not run** with the Rust agent or `zypi`; this machine has no Rust toolchain.
- **The desktop app can drop the key in `[[models]]`.** Its settings call `save_agent_config_update` (`crates/zycode-protocol/src/home.rs`). That function edits the table `[model]` in place, so the key stays there. When the user adds or removes an extra model, it writes the whole array `[[models]]` again from `ModelEntryConfig`, which has nine keys and not this one, so the key of each entry is lost. Found by reading the code; **not run**. The example file says it. Section 7 has the follow-up.
- **An older agent.** It ignores the key and gets the notice with the variable. The text of the notice depends on `STREAM_TIMEOUT_KEY_SINCE`, which is a statement about a release that is not made yet (section 7).

## 6. Not verified

- A real model that stalls at a high level, with the new limits. The tests use the real text of LangChain and a fake agent. Nothing was sent to a live server.
- The bundled agent program itself (the one that PyInstaller makes) was not run. It pins langchain-openai 1.8.5 (`packaging/agent/constraints.txt`). The new tests pass with 1.4.3, 1.6.6, 1.8.5 and 1.8.8. With 1.8.5, `test_langchain_private_api.py` fails for a reason that this change does not touch: that version has no `_await_stream_open`, so the native path of `openai_native.py` is off and the requests go through LangChain (`_langchain_parts` is made for this case). With 1.8.8 the whole suite passes.
- The notice in a real VS Code window, and VS Code on macOS and Linux.
- macOS, and Python 3.11 and 3.13 (the CI runs them). The whole Python suite was run on Windows (Python 3.12.7) and in WSL (Linux, Python 3.12.3), both with langchain-openai 1.8.8: all tests passed (8,448 and 8,523). The tests with a real LLM or a real desktop driver are not in these runs. `npm run check` of `vscode/` passed on Windows (654 tests passed, 22 skipped).
- The whole suite was **not** run again after the branch was rebased on the pi-rust v1 pull request (#178), which changes `docker_runner.py`, `compaction.py`, `tests/conformance` and the Rust parts. Run again after the rebase: the tests of this change, the tests of the Python files that #178 changed, `tests/conformance` and `scripts/tests`. Windows (the dev venv, langchain-openai 1.4.3): 1,646 passed, 15 skipped. WSL (langchain-openai 1.8.8): 1,653 passed, 8 skipped. `npm run check` of `vscode/` was run again: 654 tests passed, 22 skipped.
- Why the model server went silent (section 2, item 7).
- The Rust port (`pi-rust`, `zypi`): not investigated. It may have the same stall, and it has no such key.

## 7. Open

1. Before the release of the extension that bundles the agent with this change: check `STREAM_TIMEOUT_KEY_SINCE` in `vscode/src/core/first-run.ts` (`vscode/PACKAGING.md`, "Change the agent version", step 4). It is 1.5.0 now, which is a guess about the next agent release.
2. Dead peers. LangChain mentions `http_socket_options` for the TCP timeout of the kernel. Whether the agent should set it, so that a stream with a dead peer ends sooner than the new limits, is not investigated.
3. The Rust port: the same key, or not.
4. The desktop app: add the key to `ModelEntryConfig` and to the type in `apps/zycode-app/src/ade/types.ts`, or make `save_agent_config_update` keep the keys of an entry that it does not know. Each needs a Rust build and a test, which this machine cannot run. Until then the key is safe in `[model]` only.

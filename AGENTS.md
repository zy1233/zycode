# AGENTS.md

## Project overview

zycode (`pi-python`): a faithful Python port of [`@earendil-works/pi-agent-core`](https://github.com/earendil-works/pi). LangChain is only the `StreamFn` boundary adapter. Unofficial; not affiliated with the official `pi` project.

- **Faithful port.** The TS sources (`packages/agent/src/agent-loop.ts`, `agent.ts`) are the reference. When behaviour is in doubt, match them.
- **LangChain is boundary-only.** Tool execution, turn management and the event protocol live in `agent_loop.py`.

Design records: `docs/DESIGN.md` (architecture), `docs/specs/` (phase designs), `docs/AUDIT/`, `docs/benchmarks/`.

### Architecture

```
AgentMessage[] → transform_context() → convert_to_llm() → LangChain BaseMessage[]
                                                              ↓
                                                    stream_fn (LangChain astream)
                                                              ↓
                                                    AssistantMessageEvent → AgentEvent
```

### Module map

| Module | Role | TS counterpart |
|---|---|---|
| `pi_agent_core/messages.py`, `types.py` | Messages, content blocks, `Usage`; `Model`, `AgentTool`, `ToolAnnotations`, events, `AgentLoopConfig` | `pi-ai` messages, `types.ts` |
| `pi_agent_core/event_stream.py` | `EventStream`, `AssistantMessageEventStream` | `pi-ai` EventStream |
| `pi_agent_core/agent_loop.py` | Core loop: turns, tool execution, hooks, events | `agent-loop.ts` |
| `pi_agent_core/agent.py` | Stateful `Agent`: prompt, steer and follow-up queues, abort | `agent.ts` |
| `pi_agent_core/adapters/` | pi ⇄ LangChain conversion; `StreamFn` over `astream()` or `openai_native` | `stream.ts` |
| `pi_agent_core/transform.py` | Cross-provider replay (ids, thinking downgrade, images) | `pi-ai` transforms |
| `pi_agent_core/coding_tools/` | Built-in tools `read`, `bash`, `edit`, `write`, `grep`, `find`, `ls` | pi coding tools |
| `pi_agent_core/sandbox/` | Process sandbox (`host.py` ⇄ stdlib-only `child.py`) for `workflow` and `codemode` | — |
| `packages/pi-agent-harness/` | Sessions, `AgentHarness`, compaction, skills, `LocalExecutionEnv` | `harness/` |
| `packages/pi-agent-cli/` | Standard-ACP agent (`python -m pi_agent_cli`, `zycode-agent`); modes `ask`, `auto`, `always-approve`, and Plan mode (`plan`) on top of them; config `agent.example.toml`, home `~/.zycode` or `~/.pi-python`. See [`packages/pi-agent-cli/AGENTS.md`](packages/pi-agent-cli/AGENTS.md) | — |
| `packages/pi-dynamic-workflows/` | `workflow` tool and runtime | `@quintinshaw/pi-dynamic-workflows` |
| `packages/pi-codemode/` | `codemode` and `tool_search` extension | `@earendil-works/pi-codemode` |
| `packages/pi-mcp/` | Optional MCP client extension (core, harness and CLI have none) | — |
| `packages/pi-chat-gateway/` | Use the agent from Feishu, Slack or WeCom (alpha) | — |
| `packaging/agent/` | One-folder agent programs and their smoke test | — |
| `crates/zycode-{core,llm,tools,harness,acp,safety,mcp,web,codemode}` | `pi-rust`: the Rust port of the agent (plan `docs/specs/2026-12-03-pi-rust-v1-plan.md`) | `pi-python` |
| `crates/zycode-avatar` | Clips of the companion that Google makes from a picture, with the key of the user. Only the desktop app (`apps/zycode-app`) uses it | — |
| `relay/` | Relay for paired devices: a Cloudflare Worker (TypeScript) that passes encrypted bytes on; its other side is `crates/zycode-remote/src/relay/` | — |
| `apps/zycode-mobile/` | Android app for a trial (NSH: TSX and `ext/zycode-mobile-nshm`); its logic and tests are `crates/zycode-client/src/phone/` | — |
| `tui/` | Rust TUI `zypi` | — |
| `vscode/` | VS Code extension `zycode.zycode` (an ACP client) | — |
| `web/` | Product site `zycode.dev` (Astro) | — |

ACP items beyond standard ACP: `docs/specs/2026-11-05-acp-extension-registry.md`.

### Invariants (each one has tests)

1. Event contract: the order of `agent_start` … `agent_end`; tool events come after `message_end(assistant)`.
2. Parallel tools: `tool_execution_end` in completion order; `toolResult` messages in source order.
3. The next LLM turn is skipped only when **all** tool results have `terminate=True`.
4. A `StreamFn` never raises; a failure is an `error` event.
5. Thinking parameters only when `Model.reasoning` and the level is not `off`.
6. Usage: per-field max, not sum.
7. Structured output: prompt injection + `response_format`, not `with_structured_output`.
8. Permission by declaration: a tool with no `annotations` is asked about.
9. Project trust: what the project supplies, and anything that lets its `.git/config` run a program, waits for trust.
9b–9d. Auto fails closed (an error is an ASK); it is not a sandbox; it judges each call when it runs.
10. One writer per session file: every write of `Session` goes through `writing`.

## Commands

- Install: the `pip install -e ...` line of the `test` job in `.github/workflows/ci.yml`, into `.venv` (`uv pip install --python .venv ...` works).
- Test: `.venv/bin/python -m pytest` (Windows: `.venv\Scripts\python.exe`). Live-API tests: `-m real_llm` (the Python agent) and `scripts/pi_rust_real_check.py` (`pi-rust`, the default engine of `zypi` and the desktop app). A plain run also runs Ruff and mypy (`test_repo_policy.py`) and takes about 7 minutes. While you work, run the test files of the area you change. Run the full suite before you push.
- Claude Code hooks (`.claude/settings.json`, `scripts/claude_hooks.py`): an edit of a contract test asks the user first. Before the agent stops, Ruff runs on the changed Python files and pytest on the changed test files. The hooks do not see shell edits; CI still decides.
- Lint: `ruff check .`, `ruff format --check .`, `mypy`. `git config core.hooksPath .githooks` runs Ruff before a push.
- Rust TUI (`tui/`): `python scripts/tui_baseline.py test`. Do not run its test binaries or `zypi` by hand while `ZYCODE_HOME`/`PI_HOME` is set: they write to the real home.
- `apps/zycode-mobile/`: `nsh check` and `nsh test` with that folder; see its README.
- `vscode/`, `web/`: `npm run check` in that folder. `relay/`: `npm run check` and `npm test`.

## Tests

A test is the check that tells an agent when its work is done. Write tests that an agent can trust.

- **Fix a bug with a test first.** Write a test that shows the bug. Run it and see it fail. Then fix the code and see the test pass.
- **A new test must fail once.** A test that never failed can check nothing. Run it against the old code, or break the code on purpose, and see it fail.
- **Take the expected values from the specification, not from your code.** When you write the code and the test, both can have the same error. Use concrete input and output pairs from the TS reference, the design record, or the user. Example: "cumulative chunks with `output_tokens` 1, 2, 3 give 3, not 6", not "usage is right".
- **When a test fails, find out which is wrong: the code or the test.** Do not change a test only to get a pass. If the test is wrong, say why in the commit.
- **One step, a clear result.** A test needs no login, no running service, no network and no file of the developer's home. It passes or fails; nobody reads output to decide.
- **Deterministic.** Do not wait with a fixed `sleep`. Wait for the condition, with a time limit. Give each test its own data (`tmp_path`, its own session). Do not depend on the order of tests or on the clock. A flaky test is a bug: fix it, and do not run it again until it passes.
- **Useful failure messages.** An assertion shows the expected and the actual value. A policy test also says the rule and why it exists.
- **Real parts before mocks.** Use real files, real subprocesses and a real `git` in a temporary folder. Fake only what you cannot control: the LLM (a fake `StreamFn` or mock model) and remote services.
- **Property tests for functions with rules** (parsing, truncation, paths, ids, usage): use Hypothesis (`*_properties.py`). Pair a limit ("the output is small") with a property that says what the output is ("it is a prefix of the input"). Test the exact boundary too: random inputs seldom hit it. A plain run is deterministic; `HYPOTHESIS_PROFILE=explore` searches more. Put an input that failed into the test as `@example`.
- **Turn unwritten knowledge into a test.** When you find something that you would check by hand ("date handling breaks billing"), write the test. An agent cannot know a rule that is not written.
- **Tests do not judge everything.** They do not say if a feature is worth building, if the UI is right, if the code is easy to maintain, or if it is secure. Review those separately.

## Rules that no check catches

- A design contract is a test (`scripts/tests/test_repo_policy.py` holds the repository rules). Change a contract only on purpose, with its test, and say why. Never weaken a test to make it pass.
- A new item on the ACP wire that is not standard ACP goes into `docs/specs/2026-11-05-acp-extension-registry.md` in the same pull request.
- Wording about Auto mode: it guards what a call writes or runs, not what it reads or sends. It is not a sandbox. No doc or agent message may claim more.
- Never read a project-trust decision from a file inside the project.
- Write "verified" only for what you ran. Say what is not verified (Windows, macOS, a live tenant or API).
- Sandbox, path or process changes: run the tests on Linux and on Windows. CI runs Linux only.
- `docs/PLAN`: the plan holds the state; what a round did goes to the execution log. Write a user's decision as "已定，…（用户，日期）"; never mark an item decided that the user did not decide.
- `web/` claims must equal the README "Status" table and the benchmark report.
- No keys, internal gateway addresses, or the user's provider and model names in committed text.

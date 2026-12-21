# Multi-agent work: research and design

Date: 2026-12-18. Status: proposal. The user did not decide any item yet; section 11 lists the decisions.

Built so far (2026-12-18), on one branch, not merged: M1 and M2 in `pi-python` and in `pi-rust`. They take the choices that change the least and are easy to change, and they do not decide D1, D2, D4 or D5.

- M1: the `task` tool in `packages/pi-dynamic-workflows/pi_dynamic_workflows/task_tool.py`, with sub-agent definitions (5.3) in `agents.py` and progress lines (5.5). `task` is in `pi-dynamic-workflows` (the second option of D1; the executor did not move, and it got the parameters `tools`, `system_prompt` and `on_tool_start`), it declares no annotations (option (b) of D2), and it cuts the answer to the limits of `bash` output (the proposal of D5). A `model` in a definition may name only the session's provider (R3). The sub-agent executor now adds up the usage of all the assistant messages of a run; before, it reported only the last one, so the token budget of `workflow` counted too few tokens.
- M2: the `advisor` tool in `packages/pi-agent-cli/pi_agent_cli/advisor.py`, off unless `[advisor] model` names a configured model. It is not an extension: the CLI builds it with the harness, which already has `snapshot_context_for_btw`, so the bridge and the extension API (6.3, step 1) did not change. It declares no annotations (not the proposal of D4). The snapshot is made tool-free as for `/btw` (tool results cut to 4,000 characters), so the advisor does not see the whole text of long results. The limit per turn counts from a prompt of the user to the answer. Not built: `/advisor <model>` and `/advisor off` (6.4), the measure of section 10.
- The `pi-rust` port (section 9): `crates/zycode-acp/src/task.rs`, `agents.rs` and `advisor.rs`, with the same parameters, texts, definitions, limits and `details` as the Python tools. They are in `zycode-acp`, next to the `/goal` tools, because there is no `zycode-extensions` crate yet. A call of a `task` sub-agent goes through the session's permission check, with the title note `workflow sub-agent in <folder>`; Auto judges its relative paths in the sub-agent's folder (`origin_cwd`) and does not apply the parallel-batch guard to it, as in Python. Both runtimes write the same session file, so a chat with these tools can move between them. Not built in `pi-rust` either: `/advisor <model>`, `/advisor off`, and the measure of section 10.

## 0. Summary

zycode has one multi-agent feature today: the `workflow` tool (`packages/pi-dynamic-workflows`). The model writes a script, and the script starts sub-agents with `agent()`, `parallel()`, `pipeline()` and `phase()`. This is the deterministic end of the design space.

This spec proposes four phases, in this order:

| Phase | What | Why | Runtime |
|---|---|---|---|
| M1 | A `task` tool: the model gives one job to one sub-agent and gets one answer back | The most frequent kind of delegation. Today it needs a script and a `workflow` call | Python first, then `pi-rust` |
| M2 | An `advisor` tool: the session model asks a stronger model for advice, with the same context | Good results for a low cost, with any provider | Python first, then `pi-rust` |
| M3 | Planner and executor models: a different model for some turns | Only if M2 data shows a need | Python |
| M4 | Teams (peers with a shared task board) | Version 1 (the swarm) for a comparison: `docs/specs/2026-12-21-swarm-v1-design.md` (user, 2026-12-21) | Python, then `pi-rust` |

The core loop (`agent_loop.py`) does not change in M1 and M2. The new tools are extensions.

## 1. Question and scope

The user asked (2026-12-18): Claude Code has an advisor (a weak model asks a strong model for help). Google Antigravity has an orchestrator and a swarm (a strong model directs weak models). What do these designs give, and what must zycode plan for multi-agent work?

In scope: the patterns, the gaps in zycode, the phases, the contracts that the phases must keep.

Not in scope: an implementation, a release, prices of models.

## 2. Terms

| Term | Meaning in this spec |
|---|---|
| Session model | The model of the chat, set in `agent.toml` or with the `model` config option |
| Sub-agent | A second agent with its own context. It does a job and gives one result to the agent that started it |
| Parent | The agent that starts a sub-agent |
| Advisor | A second model that reads the context of the session and gives advice. It has no tools and does no work |
| Planner, executor | Two models in one chat: the planner makes the plan, the executor does the tool calls |
| Team, swarm | Agents that talk to each other directly, or through a shared board, and not only through one parent |

## 3. Facts

### 3.1 Other products (from their documents, 2026-12-18)

| Product | Feature | What it does |
|---|---|---|
| Claude Code | Advisor (`/advisor`) | The main model asks a stronger model at decision points: before it starts an approach, when an error comes back again and again, and before it says that a task is complete. The advisor runs on the server as a server tool. Claude Code and the API refuse an advisor that ranks below the main model. Sub-agents can also use the advisor |
| Claude Code | Subagents | The main agent starts sub-agents with a tool. Each has its own context and reports only to the main agent. Users can define sub-agent types in files |
| Claude Code | Agent teams (experimental, off by default) | Each teammate is a separate instance. Teammates share findings and coordinate. The documents say that teams use more tokens, and that for sequential work, edits to one file or dependent tasks, one session or subagents are better |
| Antigravity | Orchestrator mode | One agent in one conversation, with a planner model and a faster executor model. It does not start a team |
| Antigravity | Subagents | The main agent gives scoped jobs (research, browser checks) to isolated child sessions |
| Antigravity | `/swarm` | A coordinator splits the work among named workers and a verifier on a shared live board. Idle workers use no tokens. One source says that a swarm uses quota much faster than one conversation |
| Antigravity | Dynamic Workflows (`/run-workflow`) | The agent writes a Python script that runs sub-agents with `parallel()` and `pipeline()` |

So the "advisor against orchestrator" contrast is about **two models on one task** (who has control, which model is called how often). It is a different axis from **multi-agent** work (separate contexts, work in parallel).

### 3.2 zycode today (from the code, 2026-12-18)

| # | Fact | Where |
|---|---|---|
| 1 | `workflow` runs scripts in a child process with limits. Each `agent()` is a request over a pipe that the host does | `packages/pi-dynamic-workflows/README.md`, `docs/specs/2026-10-01-workflow-sandbox-design.md` |
| 2 | `HarnessSubagentExecutor.run_agent()` makes a new `AgentHarness` on an in-memory session. It takes `tier`, `model`, `label`, `phase`, `timeout_ms`, `schema`, `cwd`. It can run the sub-agent in a git worktree | `pi_dynamic_workflows/subagent.py` |
| 3 | Each tool call of a sub-agent goes through the gate of the parent (`tool_call_gate`) with `origin={"kind": "subagent", "cwd": ...}`. With a gate, a sub-agent runs its tool calls one after the other | `subagent.py`, `pi_agent_cli/permissions.py`, `pi_agent_cli/auto_mode.py` |
| 4 | Tier routing never moves a sub-agent to a provider that the user did not configure. The built-in tier defaults name 2025 models and only one provider | `pi_dynamic_workflows/model_routing.py` (`DEFAULT_MODEL_TIERS_BY_PROVIDER`) |
| 5 | The `workflow` tool declares no annotations, so in `ask` mode the agent asks before each call | `packages/pi-dynamic-workflows/README.md` |
| 6 | `isolation` (worktrees) is refused for a project that the user did not trust | `pi_dynamic_workflows/__init__.py` (`_project_trusted`), PR #97 |
| 7 | The harness can make a read-only snapshot of the context of the next model call (`snapshot_context_for_btw`). `/btw` uses it, and it writes nothing | `pi_agent_harness/agent_harness.py` |
| 8 | The bridge for extensions gives `stream_fn`, `model`, `get_api_key_fn`, `tool_call_gate`, `bash_limits_for_call`. It does not give the context snapshot | `pi_agent_core/extensions/_harness_bridge.py` |
| 9 | `pi-rust` has no sub-agents and no `workflow`. The roadmap puts a built-in `subagent` extension in `zycode-extensions`, and keeps `workflow` in `pi-python` (RM-4) | `docs/specs/2026-12-03-pi-rust-v1-plan.md` (item 3), `docs/specs/2026-11-25-zycode-refactor-and-roadmap.md` |
| 10 | The ACP register has no item for sub-agent progress | `docs/specs/2026-11-05-acp-extension-registry.md` |

### 3.3 The gaps

1. No small way to delegate. A one-line job ("find where X is defined") needs a script and a `workflow` call, and in `ask` mode a question to the user.
2. No two-model patterns (advisor, planner and executor).
3. No sub-agents in `pi-rust`.

## 4. Rules for all phases

These rules come from the invariants in `AGENTS.md`. Each phase must keep them, and each needs a test.

- **R1. The core loop does not change.** The new tools are extensions. The event contract (invariants 1 to 4) stays as it is. A sub-agent's events do not go into the event stream of the parent as parent events.
- **R2. Each tool call of a sub-agent goes through the gate of the parent**, with `origin.kind = "subagent"`, as in the `workflow` executor today. A missing gate is an error for the new tools, not "run without a policy".
- **R3. No new provider without the user.** A sub-agent or an advisor uses only a provider that the user configured (the rule of `model_routing.py`).
- **R4. Project trust (invariant 9).** Sub-agent or advisor definitions that the project supplies load only for a trusted project. Worktree isolation stays refused for a project that is not trusted.
- **R5. One writer per session file (invariant 10).** A sub-agent writes no session file of the parent. Its transcript is in memory, or in a file of its own.
- **R6. Usage stays separate.** The usage of a sub-agent or an advisor is not merged into the `usage` of a parent message (invariant 6 is per message). It is reported in the tool result details and in the session totals.
- **R7. Wording about Auto.** Auto judges what a call writes or runs. It does not judge what an advisor call sends to a model. No document or message may say more.
- **R8. Standard ACP first.** Progress goes in standard `tool_call_update` content where it can. A new item on the wire goes into the ACP register in the same pull request.

## 5. M1: the `task` tool

### 5.1 What the model sees

```
task(description: str, prompt: str, agent?: str, tier?: "small"|"medium"|"big", isolation?: bool)
```

- `description`: three to eight words, for the user interface.
- `prompt`: the complete job. The sub-agent does not see the chat.
- `agent`: the name of a sub-agent definition (5.3). Without it, the general definition.
- `tier`: the cost tier, resolved as in `workflow` (fact 4).
- `isolation`: run in a git worktree (fact 6 applies).

The result is the final text of the sub-agent, cut to a limit (decision D5), with `details`: model, usage, duration, and the error if there is one.

### 5.2 How it runs

- It uses `HarnessSubagentExecutor` (fact 2). Proposal: move the executor from `pi_dynamic_workflows` to `pi_agent_harness` (a new module), so `workflow` and `task` share one executor. The layer table in `scripts/tests/test_repo_policy.py` changes in the same pull request (decision D1).
- Several `task` calls in one assistant message run in parallel, as other tools do (invariant 2). Each sub-agent runs its own tool calls one after the other (fact 3).
- Depth is one: a sub-agent has no `task` and no `workflow` tool.
- A cancel of the parent turn cancels each sub-agent that runs, and removes each worktree, as `workflow` does now.

### 5.3 Sub-agent definitions

Markdown files with frontmatter: `name`, `description`, `tools` (a list of tool names), `tier` or `model`, then the system prompt.

- The user's own: `<home>/agents/*.md`. They always load.
- The project's: `<project>/.pi-python/agents/*.md`. They load only for a trusted project (R4).
- Built-in: `general` (all coding tools) and `explore` (only `read`, `grep`, `find`, `ls`).

The `tools` list can only remove tools. It cannot add a tool that the session does not have.

### 5.4 Permission

Two options (decision D2):

- (a) `task` declares read-only annotations. The `task` call itself writes and runs nothing; each tool call inside it goes through the gate (R2). In `ask` mode the user gets a question for each write or command of the sub-agent, and none for the `task` call.
- (b) `task` declares no annotations, as `workflow` does. In `ask` mode the user gets one more question for each `task` call.

The author proposes (a): with (b), a small delegation costs a question, and that is gap 1 again.

### 5.5 What the user sees

The first version uses standard ACP only: the `tool_call` of `task` has the `description` as its title, and `tool_call_update` content gives a short line for each tool call of the sub-agent. A tree of sub-agents in VS Code or `zypi` may need a key in `_meta` later; if so, it goes into the ACP register first (R8).

### 5.6 Tests

- The gate gets each tool call of a sub-agent with `origin.kind == "subagent"`. With no gate, `task` gives an error.
- Two `task` calls in one message: `tool_execution_end` in completion order, results in source order.
- A sub-agent has no `task` and no `workflow` tool.
- A project definition does not load for a project that is not trusted. `isolation` is refused there.
- A cancel stops the sub-agents and removes their worktrees.
- Usage of a sub-agent is in `details`, not in the parent message `usage`.

## 6. M2: the `advisor` tool

### 6.1 Why on the client

The advisor of Claude Code is a server tool of one provider. zycode supports many providers, so the advisor here is one more model call that the harness makes through `stream_fn`. It works for any pair of configured providers.

### 6.2 What the model sees

```
advisor(question: str)
```

The system prompt tells the session model when to call it: before it starts an approach, when the same error comes back, and before it says that a task is complete. The user can also say "ask the advisor".

### 6.3 How it runs

1. The bridge gets a new read-only method that gives the context snapshot (fact 7). This changes the extension API (`docs/specs/2026-09-22-phase7-extension-api-design.md`), so the change goes into that spec too.
2. The harness converts the snapshot for the advisor model with `transform.py` (ids, thinking, images), adds a short advisor system prompt and the question, and calls `stream_fn` with no tools.
3. The tool result is the text of the advisor. `details` has the model and the usage (R6).
4. The thinking level of the advisor comes from its own configuration; thinking parameters only when the model supports them (invariant 5).

### 6.4 Configuration

```toml
[advisor]
model = "<provider>/<model id>"   # must be a provider that is configured (R3)
max_calls_per_turn = 3
```

A `/advisor <model>` command sets it for the session, and `/advisor off` removes the tool. zycode cannot know if one model of one provider is "stronger" than a model of another, so it does not check the rank, unlike Claude Code. The user chooses.

### 6.5 Cost and risk

- Each call sends the whole context again. The usage report must show this, and the document must say how prompt caching changes it.
- The call sends the context to a second model, maybe of a second provider that the user configured. Auto does not judge this (R7). Proposal: the advisor declares read-only annotations, and its provider must be in `agent.toml` (decision D4).
- The session model can call the advisor too often, or never. The limit per turn stops the first. The second needs a measurement (section 10).

### 6.6 Tests

- The advisor call has no tools and sends the converted snapshot plus the question.
- A provider that is not configured is refused, with a clear message.
- The limit per turn works.
- Thinking parameters only when the advisor model has `reasoning` and the level is not `off`.
- The advisor writes nothing to the session file except its tool result.

## 7. M3: planner and executor (only with data)

A setting gives a second model for some turns, for example the first turn or plan mode on the planner, and the tool turns on the executor. The harness changes the `Model` between turns; the loop does not change (R1). Before it starts, check how the TS harness selects the model for a turn, so the port stays faithful.

Start M3 only if M2 data (section 10) shows that the session model does not call the advisor when it should.

## 8. M4: teams (deferred)

Changed on 2026-12-21: the user decided to build a first version of the swarm now, "even if the results are weak", so that a formal comparison shows what it gives (D7). The design is `docs/specs/2026-12-21-swarm-v1-design.md`. The reasons below stay as the risks that the comparison measures.

Not planned now, for these reasons:

- Cost: each teammate is a full context. The Claude Code documents say so too.
- Determinism: messages between peers are hard to replay or test. `workflow` already gives fan-out, and `/adversarial-review` is a deterministic form of "agents that check each other".
- Storage: a shared board with many writers does not fit invariant 10 as it is.

Conditions to start: M1 is in use, and users show tasks that `task` plus `workflow` cannot do. If teams come, the first place to look is the ACP client (VS Code or desktop) that runs several sessions and a shared board, not one agent process. See `docs/specs/2026-12-05-vscode-agents-window-research.md`.

## 9. `pi-rust`

- M1 and M2 go into `zycode-extensions` with the same tool schemas and the same result shapes, so a chat can move between the two runtimes. (Built in `zycode-acp` for now: see the top of this document.)
- `workflow` stays in `pi-python` (RM-4). Item 3 of the `pi-rust` plan changes when `task` is ported.

## 10. How to know it works

| Phase | Measure |
|---|---|
| M1 | Count of `task` calls against `workflow` calls; share of `task` calls that end with an error or a timeout; tokens of the parent context saved (from `pi/session/context`, X13) |
| M2 | Calls per turn; share of turns where the advisor was called before "task complete"; cost against the same task with the advisor model as the session model (benchmark in `docs/benchmarks/`) |

## 11. Decisions for the user

None of these is decided.

| # | Question | Proposal of the author |
|---|---|---|
| D1 | Move `HarnessSubagentExecutor` into `pi_agent_harness`, and put `task` in a new package (layer: core and harness)? Or put `task` into `pi-dynamic-workflows`? | Move the executor; new package `pi-subagents` |
| D2 | Permission of `task` (5.4): (a) read-only annotations plus the gate, or (b) no annotations | (a) |
| D3 | Order of M1 and M2 | M1, then M2 |
| D4 | Advisor: read-only annotations, and only providers in `agent.toml` | Yes |
| D5 | Limit for the text that `task` gives back | Same limit as the output of `bash` |
| D6 | Update or remove the built-in tier defaults (fact 4) | Remove them; tiers come only from the user's configuration |
| D7 | Keep M4 deferred with the conditions in section 8 | Yes. **Decided by the user on 2026-12-21: no; build a first version of the swarm (Python first) and compare it with one agent and with `task`** |

## 12. Not verified

- The release date of Antigravity `/swarm`: the sources do not agree. The name "agy" for its CLI comes from one third-party source.
- How the TS harness selects the model for a turn (needed for M3).
- Whether upstream pi chose to have no built-in sub-agents. Not checked.
- No code of this spec was run. Nothing here was tested on Windows or macOS.

## Sources

- Claude Code, advisor: https://code.claude.com/docs/en/advisor
- Claude Platform, advisor tool: https://platform.claude.com/docs/en/agents-and-tools/tool-use/advisor-tool
- Claude Code, agent teams: https://code.claude.com/docs/en/agent-teams
- Antigravity, choose a model: https://antigravity.google/docs/models/
- Antigravity, how AI agents work: https://antigravity.google/docs/learn/how-agents-work/
- Agent swarm development with Antigravity, part 1: https://medium.com/google-cloud/agent-swarm-development-with-antigravity-part-1-why-swarms-and-what-swarm-offers-966c7c860777

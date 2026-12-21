# Swarm (M4) version 1: design

Date: 2026-12-21. Status: version 1 built in `pi-python` (`packages/pi-dynamic-workflows/pi_dynamic_workflows/swarm.py`, PR #240) and in `pi-rust` (`crates/zycode-acp/src/swarm.rs`); the comparison of section 6 has not run (no model key in the environment where it was built).

## 0. Why now

The user decided (2026-12-21): "swarm的多agent 蜂群功能还是要先实现一版，即使效果不好，也要经过正式的对比才知道". This replaces decision D7 of `docs/specs/2026-12-18-multi-agent-design.md` ("keep M4 deferred"). The purpose of version 1 is a formal comparison, not a finished product. So version 1 is:

- off by default;
- small, with the fewest new parts;
- easy to measure: each run reports all its tokens, its time and what each agent did.

## 1. What a swarm is here

One coordinator, several workers and one verifier share one task board (the Antigravity `/swarm` pattern, multi-agent spec section 2).

| Role | Who | Context |
|---|---|---|
| Coordinator | The session agent itself. It already has the conversation, so it writes the plan | The session |
| Worker | A sub-agent of `HarnessSubagentExecutor`, one task at a time, a new context for each task | The task, the goal, a short view of the board |
| Verifier | One sub-agent after the workers | The goal, the board, the coordinator's check instructions |

The difference from `task` and `workflow`: workers run in parallel on a shared board. A worker can read the board, leave notes for the other workers, and add a follow-up task. A verifier checks the result, and its findings go back on the board as new tasks.

## 2. What the model sees

```
swarm(goal: str, tasks: [{id, title, prompt, depends_on?}], verify: str, workers?: int)
```

- `goal`: the whole job, with every fact the workers need. Workers do not see the chat.
- `tasks`: the first board. 1 to 12 tasks. `id` is a short name, `depends_on` lists ids that must be `done` first.
- `verify`: what the verifier must check, and how (for example: the commands of the tests).
- `workers`: workers at the same time, 1 to 6. Default: `[swarm] workers` (3).

The result is the board as a table (id, status, worker, first line of the result) and the verifier's verdict (`PASS` or `FAIL` with findings), cut to the limits of `bash` output. `details` has the usage of each agent and the sum, the time, the number of tasks and rounds.

## 3. How it runs

1. The tool makes the board in memory (one board for each call; nothing is written to disk, R5).
2. A scheduler starts a worker for each ready task (status `todo`, all `depends_on` are `done`), up to `workers` at the same time. A worker that ends frees its place; an idle place uses no tokens.
3. A worker gets: the goal, its task, the titles and the first lines of the results of the other tasks, the notes, and the `board` tool:
   - `board(action="read")`: the board now.
   - `board(action="note", text)`: a short note to the other workers (for example "I changed `src/parser.py`; do not edit it").
   - `board(action="add", title, prompt, depends_on?)`: a follow-up task. The board has at most 20 tasks.
   A worker's final text is the result of its task. An error or a timeout makes the task `failed`; the tasks that depend on it become `skipped`.
4. When no task can start and none runs, the verifier runs. It has the coding tools (it must run tests) and a fixed answer format: the first line is `PASS` or `FAIL`, then one finding per line.
5. On `FAIL`, each finding becomes a new task, and steps 2 to 4 run again, up to `[swarm] rounds` (2) times. Then the tool gives the board and the last verdict to the coordinator. The coordinator can fix things itself or call `swarm` again.

All workers work in the same folder. Version 1 has no worktrees: a merge of parallel worktrees is a new feature, and in the benchmark the tools reach a container where only the workspace is mounted, so a worktree path outside it may not exist there (not checked). The coordinator is told to split the work by file, and the workers use notes.

## 4. Rules (multi-agent spec section 4)

- R1: an extension tool; the core loop does not change.
- R2: each tool call of each worker and of the verifier goes through the session's gate with `origin.kind = "subagent"`, except `board`: it changes only the board in memory, so there is nothing on the machine to judge (the executor's new `local_tools`). With no gate, `swarm` refuses, as `task` does.
- R3: workers and the verifier use the session's model. Version 1 has no `tier` and no `model` parameter, so the comparison uses one model.
- R5: the board is in memory; no sub-agent writes the session file.
- R6: usage of each sub-agent goes into `details.usage`, not into the parent message.
- R8: progress goes in standard `tool_call_update` content, one line for each tool call, with the worker's name (`w2 bash pytest -q`).
- Depth is one: a worker and the verifier have no `task`, `workflow` or `swarm` tool.
- Cancel: a cancel of the parent turn stops every worker and the verifier.
- No annotations (as `task`): in `ask` mode the user is asked before each `swarm` call.

## 5. Configuration

```toml
[swarm]
enabled = false   # true registers the swarm tool
workers = 3       # default parallel workers (1 to 6)
rounds = 2        # verifier fix rounds (0 to 3)
prefer = false    # true: the system prompt tells the model to use swarm for a job of two or more parts

[task]
enabled = true    # false removes the task tool (for the single-agent row of the comparison)
```

`prefer` is for the comparison: without it, the model may not call `swarm` at all, and the run then measures one agent. The report counts the `swarm` calls of each trial.

## 6. The comparison

Script: `scripts/frontier_acp_eval.py` (FrontierHarness 30, Docker, ACP, as RM-5), with `--agents pi-python:single,pi-python:task,pi-python:swarm`. Each mode is the same model, the same tools and the same turn cap; only these lines, added to `--agent-toml`, differ (`MODES` in the script):

| Mode | agent.toml lines |
|---|---|
| `single` | `[task] enabled = false` |
| `task` | (none; `task` is on by default) |
| `swarm` | `[task] enabled = false`, `[swarm] enabled = true`, `[swarm] prefer = true` |

Measures for each mode, over paired trials (a task counts only when all modes have a scored trial of it):

- pass rate;
- tokens: the parent's messages plus `details.usage` of `task`, `swarm` and `advisor` results (before this change the script counted only the parent's messages, so it counted too few for `task`);
- cost, from those tokens;
- wall time;
- `task` and `swarm` calls per trial, and for swarm: tasks, rounds, verifier verdicts.

The turn cap counts the parent's turns only. Workers have the executor's own limits. The report says so. `workflow` stays in all three modes (no setting removes it); its results carry no usage, so the summary lists its calls but not its tokens.

The cloud environment of this work has no model key. The user runs the comparison on their own machine.

### 6.1 How to run it

Linux, as root, with Docker running, from the repository root. Install only the core packages and `pi-dynamic-workflows`, so the three modes offer the same tools (no `codemode`, web or `goal` tools):

```bash
python3 -m venv .venv-swarm
.venv-swarm/bin/pip install -e . -e ./packages/pi-agent-harness -e ./packages/pi-agent-cli \
    -e ./packages/pi-dynamic-workflows
```

A model with `provider = "deepseek"` needs `langchain-deepseek`. Install the extra of this repository: `.venv-swarm/bin/pip install -e '.[deepseek]'` (the first command, with `.[deepseek]` in the place of `.`). Do not install `pi-agent-core[deepseek]` from PyPI: that name is another package. On Ubuntu, install `python3-venv` first.

`agent.toml` for the run holds the model only (no `max_turns`, no `permission`, no `[task]`, no `[swarm]`):

```toml
[model]
provider = "<provider>"
id = "<model id>"
# base_url, thinking and the API key as for any run
```

A pilot on a few tasks first, then all 30:

```bash
sudo -E .venv-swarm/bin/python scripts/frontier_acp_eval.py --agent-toml /path/agent.toml \
    --python .venv-swarm/bin/python \
    --agents pi-python:single,pi-python:task,pi-python:swarm \
    --tasks regex-log,log-summary-date-ranges,sqlite-db-truncate,openssl-selfsigned-cert,polyglot-c-py \
    --out .pi-eval/swarm-v1/pilot --parallel 1

sudo -E .venv-swarm/bin/python scripts/frontier_acp_eval.py --agent-toml /path/agent.toml \
    --python .venv-swarm/bin/python \
    --agents pi-python:single,pi-python:task,pi-python:swarm \
    --out .pi-eval/swarm-v1/full --parallel 1 --runs 2
```

The results are `summary.md` and `summary.json` in `--out`. `--summarize-only` writes them again. The swarm mode uses more tokens than the others: check the pilot's "mean cost USD (all)" before the full run.

For `pi-rust`, build it (`cargo build --release -p zycode-pi --bin pi-rust` in `crates/`) and use `--agents pi-rust:single,pi-rust:task,pi-rust:swarm` (with `--rust` if the binary is not at `crates/target/release/pi-rust`). `pi-rust` has another tool set than this Python install (it has web and `goal` tools, and no `workflow` or `codemode`), so compare the modes within one engine.

### 6.2 What the first pilots showed (2026-12-21)

Three pilots ran on Linux with one model through a gateway, one trial for each mode and task (the build-cython task: three trials): five Terminal-Bench tasks, one DeepSWE task (it reached the turn cap in all three modes), and `build-cython-ext` (all trials reached the turn cap). The model did not call `swarm` once, and `task` neither. So the `swarm` column measured one agent, and the pass rates cannot tell the modes apart.

What the sessions show:

- The tool was in the request (the tool list, its schema and the `prefer` line), with no error. No `tool_choice` is set.
- On the small tasks the model never thought of `swarm`. On the DeepSWE task it did think of it (about the 30th turn), and it decided against it for two reasons: the work was in a few files ("split by file" gave it no way to split), and the rule of `workflow` ("call it only when the user asks") made it careful.
- The unit tests of `swarm` pass in both engines. A real model has not run a swarm yet.

Change after the pilots: the texts of section 5 and the tool description (see the changelog). The next pilot uses a task whose work is in many files.

## 7. Not in version 1

- Worktree isolation for workers.
- Other models or tiers for workers or the verifier.
- A board that lives longer than one tool call, or that the ACP client shows.
- Workers that talk to each other directly (only through the board).

## 8. Risks

- Parallel writes to the same file. Notes and the plan reduce this; they do not stop it.
- Cost: each worker is a new context. The comparison measures this.
- The model can split the work badly. Version 1 does not try to correct the plan.

## 9. Decisions for the user

| # | Question | Answer |
|---|---|---|
| S1 | Python first, or Python and `pi-rust` together | **Python first** (the user, 2026-12-21). After the merge of PR #240 the user asked for the `pi-rust` version too (2026-12-21) |

Choices that the author made and the user did not (easy to change): the defaults (3 workers, 2 rounds, 900 s per run, 12 tasks in the first board, 20 on the board, 6 findings per round), the verifier's tools, and that `board` calls skip the permission check.

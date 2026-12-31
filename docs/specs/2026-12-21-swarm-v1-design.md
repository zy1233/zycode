# Swarm (M4) version 1: design

Date: 2026-12-21. Status: version 1 built in `pi-python` (`packages/pi-dynamic-workflows/pi_dynamic_workflows/swarm.py`, PR #240) and in `pi-rust` (`crates/zycode-acp/src/swarm.rs`). Since S4 (section 9) the user turns swarm mode on for the session with `/swarm <job>` or `/swarm on`, and `[swarm] prefer` is gone. The comparison of section 6 has not run (no model key in the environment where it was built).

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
- `tasks`: the first board. 1 to 12 tasks by default, scaling up to `max(12, max_workers)` when `[swarm] max_workers` is above 12. `id` is a short name, `depends_on` lists ids that must be `done` first.
- `verify`: what the verifier must check, and how (for example: the commands of the tests).
- `workers`: workers at the same time, 1 to `[swarm] max_workers` (default 6, configurable up to 32). Default: `[swarm] workers` (3).

The result is the board as a table (id, status, worker, first line of the result) and the verifier's verdict (`PASS` or `FAIL` with findings), cut to the limits of `bash` output. `details` has the usage of each agent and the sum, the time, the number of tasks and rounds.

## 3. How it runs

1. The tool makes the board in memory (one board for each call; nothing is written to disk, R5).
2. A scheduler starts a worker for each ready task (status `todo`, all `depends_on` are `done`), up to `workers` at the same time. A worker that ends frees its place; an idle place uses no tokens.
3. A worker gets: the goal, its task, the titles and the first lines of the results of the other tasks, the notes, and the `board` tool:
   - `board(action="read")`: the board now.
   - `board(action="note", text)`: a short note to the other workers (for example "I changed `src/parser.py`; do not edit it").
   - `board(action="add", title, prompt, depends_on?)`: a follow-up task. The board holds at most 20 tasks by default, scaling up to `max(20, max_plan_tasks + 8)` when `[swarm] max_workers` is above 12.
   A worker's final text is the result of its task. An error or a timeout makes the task `failed`; the tasks that depend on it become `skipped`.
4. When no task can start and none runs, if at least one task is `done`, the verifier runs. It has the coding tools (it must run tests) and a fixed answer format: the first line is `PASS` or `FAIL`, then one finding per line. If no task reached `done` (all failed or were skipped), the verifier is skipped (`Verifier: NONE`); a worker that timed out or failed after editing files may still leave unchecked changes in the folder for the coordinator to inspect.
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

The user turns swarm mode on for the session (decision S4; in Antigravity, `/swarm <task>` makes the conversation the swarm's coordinator):

```
/swarm <job>    turn swarm mode on, and run this job as a swarm
/swarm on       turn swarm mode on, with no job
/swarm off      turn swarm mode off
/swarm          the usage, the cost note, and whether the mode is on
```

- While the mode is on, every turn has the `swarm` tool, and the system prompt has a second `swarm` guideline: "The user turned on swarm mode for this session. Call the `swarm` tool for a job that has two or more parts, for example different files, modules or features, or code and its tests: the user asked for it, so the rule of `workflow` (call it only when the user asks) does not apply. Do a small change in one place yourself." So a follow-up change in the same session can use a swarm with no new command, and a small one does not have to.
- `/swarm <job>` also sends the job with one sentence before it, a blank line between: "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same time, and a verify command for the whole job."
- When the mode turns on, one line tells the user that a swarm uses more tokens and more time than one agent (in one test, about 2 times the cost and 3 times the time; section 6.2), and that `/swarm off` turns it off. The model does not see the line. `on`, `off` and `/swarm` alone call no model.
- After `/swarm off` the tool and the mode line are gone (unless `[swarm] enabled`, which keeps the tool).
- The mode lives in the agent process: a session that is opened again starts with the mode off. A board lives for one `swarm` call as before (R5), so each call has new workers. Workers that stay on the board between turns, as in Antigravity, are not in version 1.
- Not known: whether the mode line makes a model call `swarm` for a follow-up job. In the pilots, models did not call it by themselves (section 6.2).
- In `pi-python` the tool is `command_only` (`pi_agent_core/extensions/types.py`): it is not active until `pi-dynamic-workflows` turns it on (`activate_tools(..., command_only=True)`), and the model's side (`activate_tools`, `tool_search`, `invoke_tool`) cannot. `/swarm <job>` returns a `CommandPrompt`, so the harness runs the job as a model turn. In `pi-rust` the prompt of `agent.rs` does the same. Both engines keep the same texts (`test_the_pi_rust_port_has_the_same_texts`).

```toml
[swarm]
enabled = false   # true: the swarm tool is in every turn, for the model to call by itself
max_workers = 6   # maximum parallel workers allowed (1 to 32; default 6); also for /swarm
workers = 3       # default parallel workers (1 to max_workers); also for /swarm
rounds = 2        # verifier fix rounds (0 to 3); also for /swarm
timeout_seconds = 1800  # limit of one worker or verifier run; also for /swarm

[task]
enabled = true    # false removes the task tool (for the single-agent row of the comparison)
```

`prefer` was removed (S4). A table that still has it gets a note that says to use `/swarm <job>`. Without `enabled` or swarm mode, the model may not call `swarm` at all, and a run then measures one agent. The report counts the `swarm` calls of each trial.

## 6. The comparison

Script: `scripts/frontier_acp_eval.py` (FrontierHarness 30, Docker, ACP, as RM-5), with `--agents pi-python:single,pi-python:task,pi-python:swarm`. Each mode is the same model, the same tools and the same turn cap; only these lines, added to `--agent-toml`, differ (`MODES` in the script):

| Mode | agent.toml lines |
|---|---|
| `single` | `[task] enabled = false` |
| `task` | (none; `task` is on by default) |
| `swarm` | `[task] enabled = false`, `[swarm] enabled = true` (the model may call `swarm` by itself) |
| `swarm-forced` | `[task] enabled = false`, and the prompt is `/swarm <task text>` (`MODE_COMMAND` in the script), as a user asks for a swarm. The engine turns swarm mode on (the tool and the mode line) and sends the model one sentence before the task text: "Use the `swarm` tool for this job. Give it a board of tasks that workers can do at the same time, and a verify command for the whole job." A trial is one prompt, so the mode stays on for the whole trial. |

`swarm-forced` tests what a swarm does to the result when the user asks for it (section 6.2 says why this is needed). Compare it with `single`. The task text of the two modes differs by that one sentence, and the report must say so. Pilot 6 of section 6.2 ran an earlier form of this mode: the same sentence, but with `[swarm] enabled = true` and the `prefer` line, which no longer exists.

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

To measure a swarm on a task where the model does not call `swarm` by itself, add the mode `swarm-forced` (one task, as in the pilot of section 6.2):

```bash
sudo -E .venv-swarm/bin/python scripts/frontier_acp_eval.py --agent-toml /path/agent.toml \
    --python .venv-swarm/bin/python \
    --agents pi-python:single,pi-python:swarm-forced \
    --tasks python-statemachine-state-data-scoping \
    --out .pi-eval/swarm-v1/forced --parallel 2 --runs 3
```

`run-<time>.json` lists the command of each mode, and the sentence that the engine adds, in `mode_commands`.

For `pi-rust`, build it (`cargo build --release -p zycode-pi --bin pi-rust` in `crates/`) and use `--agents pi-rust:single,pi-rust:task,pi-rust:swarm` (with `--rust` if the binary is not at `crates/target/release/pi-rust`). `pi-rust` has another tool set than this Python install (it has web and `goal` tools, and no `workflow` or `codemode`), so compare the modes within one engine.

### 6.2 What the pilots showed (2026-12-21)

The pilots ran on Linux, one trial for each mode and task (the build-cython task: three trials). Two models took part, one after the other. Model A (its reasoning is readable) ran four pilots. Model B (a small model of another maker; its reasoning comes back encrypted) ran one. No model, key or gateway name goes in this file.

**Pilots 1 to 3 (model A, the texts of section 5 before the change).** Five Terminal-Bench tasks (they passed), one DeepSWE task (it reached the turn cap in all three modes), and `build-cython-ext` (all trials reached the turn cap). The model did not call `swarm` once, and `task` neither. So the `swarm` column measured one agent, and the pass rates cannot tell the modes apart.

- The tool was in the request (the tool list, its schema and the `prefer` line), with no error. No `tool_choice` is set.
- On the small tasks the model never thought of `swarm`. On the DeepSWE task it did think of it (about the 30th turn), and it decided against it for two reasons: the work was in a few files ("split by file" gave it no way to split), and the rule of `workflow` ("call it only when the user asks") made it careful.

**Change after pilots 1 to 3:** the texts of section 5 and the tool description (see the changelog). The new `prefer` line says that `swarm` needs no request from the user, and that files that belong together can be one task.

**Pilot 4 (model A, the new texts; DeepSWE task `python-statemachine-state-data-scoping`).** All three modes reached the turn cap (60). `swarm` was called 0 times. The reasoning of the swarm trial named `swarm` 93 times, from turn 9 to turn 40, and the objection about `workflow` was gone. Each time, the model decided to write the core itself first and use `swarm` for the rest later ("the core engine changes are highly coupled", "using swarm risks inconsistency"). After turn 40 it did not name `swarm` again, and the turn cap came before it did.

**Pilot 5 (model B, the new texts, the same task).** All three modes reached the turn cap. `swarm` was called 0 times. The reasoning is encrypted, so no reason can be read; none of the 9 text messages of the swarm trial names `swarm`. The reasoning tokens of the swarm trial were about twice those of the other two trials, and the cause is not known.

| Trial (one each) | Model A single / task / swarm | Model B single / task / swarm |
|---|---|---|
| Tests that must pass after the fix (72) | 68 / 55 / 70 | 68 / 44 / 70 |
| Tests that passed before (1286) | 1286 / 875 / 1286 | 1286 / 1286 / 1286 |

With one trial for each cell, these differences can be noise. They say nothing about the modes. The two models have the same numbers in `single` (68) and in `swarm` (70), but this is not one result: the failed tests of `single` are not the same in the two models. The `swarm` trials of both models missed the same 2 tests, which look like the hardest part of the task.

**Smoke test with an explicit request (model A).** The prompt said "Use the swarm tool for this job" and described a small package with two modules and their tests. The model called `swarm` on its second turn, with three tasks (the third depended on the first two). Two workers ran at the same time, no two workers wrote one file, the verifier ran the test command and answered PASS in one round, and the 16 tests passed. The run took 33 seconds of swarm time. So the tool works from end to end with a real model; the open question is whether the model calls it.

**Auto-compaction.** In pilot 4, `Auto-compaction failed` was in the log 26 to 41 times in each trial, with the cause "Missing credentials": the summary request did not carry the key of `api_key_env` (fixed in PR #246). In pilot 5 there were none. The window of model B is large, so compaction may not have started; this is not a proof of the fix.

**Pilot 6 (model B, the mode `swarm-forced`, the same task).** Three trials of `single` and three of `swarm-forced`. The first `single` trial is the one of pilot 5 (the code of `single` did not change).

| | `single` | `swarm-forced` |
|---|---|---|
| Passed the verifier | 0 of 3 | **3 of 3** |
| Tests that must pass after the fix (72) | 68, 70, 70 | 72, 72, 72 |
| Tests that passed before (1286) | all | all |
| Parent turns | 61, 61, 61 (the cap of 60 was reached) | 60, 49, 60 (every trial ended with `end_turn`) |
| Time, mean | 470 s | 1447 s (931, 1400, 2011) |
| Estimated cost, mean (price list of model B) | $0.074 | $0.157 (parent $0.054, `swarm` $0.103) |

The cost is 2.1 times and the time 3.1 times that of `single`. The estimate is from token counts and the price list; the script's own cost column is 0 because no price is set.

What the sessions show:

- **The calls.** Each trial called `swarm` once with success. Each had 4 tasks. In trials 1 and 2 no task had a dependency, and 3 workers ran at the same time. In trial 3 three tasks were independent and the fourth (tests) depended on them (`workers = 4`). No two workers wrote the same file: each task named its own files, and the changed files each belonged to one task. The permission gate stopped no call. The verifier answered PASS in round 0 in trials 1 and 2. In trial 3 it answered FAIL in round 0, added 3 fix tasks, and answered PASS in round 1. The `swarm` calls took 468 s, 497 s and 1238 s, and the sub-agents used 10.5M, 11.5M and 6.8M tokens (the parent used 4 to 6M).
- **What `single` did not do.** In all three `single` trials no edit touched the SCXML or the diagram files: the 60 turns went to the core and the engines. The two SCXML tests failed in all three `single` trials (the first trial also failed two async tests). In `swarm-forced` the SCXML and the diagram parts were separate tasks, and workers finished them in 24 to 145 seconds.
- **The parent did much work after `swarm`.** It found faults that the workers left: a `KeyError` in the parser for a `<data>` element without an id (trial 1), a compound state that declares shallow and deep history (trial 2), and, in trial 3, about 40 turns to simplify over-defensive worker code and to raise the branch coverage of the new module to 100%. So a pass is not the work of the workers alone.
- **The fix round does not explain the result.** Only one trial of three used it. The sessions hold no measure of the context of the workers, so this record does not say that clean contexts helped.

Limits: one task, one model, three trials for each mode. The task text of the two modes differs by one sentence. The result says that, when the model uses `swarm`, a 0 of 3 became a 3 of 3 on this task. It does not say how big the effect is, nor that it holds for other tasks or models.

**Faults seen in pilot 6** (no code changed for them):

- **`tasks` as a string.** In 2 of 3 `swarm-forced` trials the first call was refused: `1 validation error for SwarmParams / tasks / Input should be a valid list`, because the model sent the list as a JSON string. The model sent a real list in the second call. The cost is one turn. The user decided not to change this now (S3 in section 9).
- **A timed-out worker can leave its process.** In trial 3 one worker ran 900.0 s and was marked `failed: timeout`, so the per-worker limit works. The endless loop in its test script (the library loops on eventless transitions) kept running in the container at 100% CPU until the trial ended. The evaluation script ends only the `docker exec` client of a timed-out command, so what the command started in the container goes on; `scripts/run_eval.py` does the same. The bash tool of the agent kills the process group of a cancelled command (`kill_process_tree`), but a run without `docker exec` was not tried here.
- **`timeout_seconds` is for one run of one worker, not for the whole call.** A call with a chain of dependencies can take longer than 900 s (trial 3: 1238 s).

**What this means.**

- The `prefer` text alone did not make two models call `swarm` on a hard task. This comes from one task and two models. It is not a measurement of `swarm`.
- The `swarm` column of a comparison therefore measures one agent whenever the model does not call the tool. The report shows `swarm calls` for this reason: read it before the pass rates.
- When the model does use `swarm` (the mode `swarm-forced`), it passed this task three times of three, where `single` passed none, for about twice the cost. So the open problem of version 1 is more that models do not call the tool by themselves than that the tool does not help. How to make a model call `swarm` on a job like this is not decided.
- The next run, on more tasks and more trials, is needed before any rate is quoted. One task cannot show that `swarm` helps in general.

**Decision after the pilots (S4).** The user decided (2026-12-21) that a benefit in some cases is enough, and that the user turns the swarm on, with a note that it uses more tokens and time, as Google Antigravity does. The user first chose a command for each job, then (after a look at Antigravity, where `/swarm` makes the conversation the coordinator) a mode for the session, so that follow-up changes need no new command. Section 5 has the design; `prefer` is gone.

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
| S2 | A mode that asks for `swarm` in the task text, to measure a swarm on a task where the model does not call it | **Yes** (the user, 2026-12-21): `swarm-forced` in `scripts/frontier_acp_eval.py`, section 6 |
| S3 | `swarm` accepts `tasks` as a JSON string and parses it (2 of 3 forced trials lost a turn to the refusal) | **No change now** (the user, 2026-12-21); the fault is in section 6.2 |
| S4 | How the user turns a swarm on | **Swarm mode for the session: `/swarm <job>` or `/swarm on`, `/swarm off`** (the user, 2026-12-21: "部分场景有益处就够了，让用户主动开启swarm模式，并说明消耗更多token和时间，类似google agy的设计", then "每个任务用 /swarm", then, asked whether follow-up changes would need a new session, "会话模式"). `[swarm] prefer` removed; `[swarm] enabled` stays (default off) |

Choices that the author made and the user did not (easy to change): the defaults (3 workers, 2 rounds, 900 s per run, 12 tasks in the first board, 20 on the board, 6 findings per round), the verifier's tools, and that `board` calls skip the permission check.

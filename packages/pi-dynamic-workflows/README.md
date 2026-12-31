# pi-dynamic-workflows-py

Dynamic workflow orchestration extension for [zycode](https://github.com/zy1233/zycode).

Python port of [@quintinshaw/pi-dynamic-workflows](https://github.com/QuintinShaw/pi-dynamic-workflows).

## Install

```bash
pip install pi-dynamic-workflows-py
```

## Overview

The `workflow` tool lets the LLM write a Python orchestration script that
fans work out across isolated subagents via `agent()`, `parallel()`,
`pipeline()`, and `phase()`.

## The `task` tool

`task(description, prompt, agent?, tier?, isolation?)` gives one job to one sub-agent and
returns its final answer. It is phase M1 of
[`docs/specs/2026-12-18-multi-agent-design.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-18-multi-agent-design.md).
It uses the same sub-agent executor as `workflow`:

- Each tool call of the sub-agent goes through the session's permission check, with
  `origin.kind = "subagent"` and the `description` as the label. A session without that
  check gets a refusal: `task` never runs a sub-agent without it (`workflow` only warns).
- The sub-agent has the coding tools only, so it has no `task` and no `workflow` (depth one).
  It does not see the chat: the `prompt` must hold the whole job.
- `agent` names a sub-agent definition (below). Without it, `general`.
- `tier` resolves as in `workflow`, and it wins over the definition's `tier` or `model`.
  `isolation` needs a git repository and a trusted project.
- While the sub-agent runs, each of its tool calls gives one line (the tool and its main
  argument; the last 20 lines) as a partial result, which ACP clients get as standard
  `tool_call_update` content.
- A cancel of the turn stops the sub-agent.
- The answer is cut to the limits of `bash` output (2,000 lines or 50 KB), from the start.
  `details` has `model`, `usage` (the sum over all the sub-agent's assistant messages),
  `tokensUsed`, `durationMs`, `toolCalls`, `agent` and `error`. The usage is not added to
  the parent message.
- `task` declares no annotations, as `workflow`: in `ask` mode, and in Auto, the user is
  asked before each `task` call. This is option (b) of decision D2 of the spec, which is
  not decided.

### Sub-agent definitions

A definition is a Markdown file: frontmatter, then the system prompt of the sub-agent.

```markdown
---
name: reviewer
description: Reads a change and lists the bugs it finds.
tools: [read, grep, find, ls]
tier: medium        # or model: "<model id>" of the session's provider
---
You review code. List each bug with its file and line. Change nothing.
```

- Built-in: `general` (all the coding tools, the default prompt) and `explore` (only `read`,
  `grep`, `find`, `ls`, and a prompt that says it can only read).
- The user's own: `<pi home>/agents/*.md`. They always load.
- The project's: `.pi-python/agents/*.md`. They load only for a trusted project.
- On the same name, the project's replaces the user's, which replaces a built-in one.
- `tools` can only remove tools: a name that is not a coding tool is ignored, so a
  definition cannot give `task` or `workflow`.
- `model` may name only the session's provider (`provider/id` or a bare id); another
  provider is refused, so that a file cannot send the session's key to another vendor.
- Definitions load when the session starts. A file that cannot be read, or a field of the
  wrong type, is skipped with a warning in the log.

`pi-rust` has the same `task` tool (`crates/zycode-acp/src/task.rs`). `[task] enabled = false`
in `agent.toml` removes it in both engines.

## The `swarm` tool and swarm mode (`/swarm`)

`swarm(goal, tasks, verify, workers?)` runs a job as a team: version 1 of phase M4,
[`docs/specs/2026-12-21-swarm-v1-design.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-21-swarm-v1-design.md).
The user turns swarm mode on for the session with `/swarm <job>` (the job runs at once, with one
sentence before it that asks for the tool) or `/swarm on`, and off with `/swarm off`. While it
is on, every turn has the tool and a guideline that says the user asked for swarms (use one for
a job with several parts, do a small change alone). When the mode turns on, one line tells the
user that a swarm uses more tokens and more time than one agent. `/swarm` alone shows the usage
and whether the mode is on. The mode lives in the agent process: a session that is opened again
has it off. With `[swarm] enabled = true` in `agent.toml` the tool is in every turn, for the
model to call by itself. `pi-rust` has the same tool and command
(`crates/zycode-acp/src/swarm.rs`).

- The session agent is the coordinator: it gives the goal, a first board of 1 to 12 tasks
  (scaling up to `max(12, max_workers)` when `[swarm] max_workers` is above 12; each task has
  `id`, `title`, `prompt`, `depends_on`), and what the verifier must check.
- Workers are sub-agents of the same executor as `task`. Up to `workers` (default
  `[swarm] workers`, 3; up to `[swarm] max_workers`, default 6 and configurable up to 32) run at
  the same time, one task each, a new context for each task, all in the same folder (no
  worktrees). A task starts when its `depends_on` are done; a failed task makes the tasks that
  wait for it `skipped`.
- A worker has the coding tools and `board`: read the board, leave a short note for the other
  workers, or add a follow-up task (at most 20 tasks on the board, scaling up to
  `max(20, max_plan_tasks + 8)` when `[swarm] max_workers` is above 12). `board` changes only
  the board in memory, so its calls do not go through the permission check; every other tool call
  of a worker does, with `origin.kind = "subagent"` and the label `swarm wN: <title>`. With no
  check, `swarm` refuses.
- When no task can start, if at least one task finished (`done`), the verifier (only `read`,
  `grep`, `find`, `ls`, `bash`) checks the work and answers `PASS` or `FAIL` with findings. Each
  finding becomes a task, up to `[swarm] rounds` (2) times. If no task reached `done` (all failed
  or were skipped), the verifier is skipped (`Verifier: NONE`); a worker that timed out or failed
  after editing files may leave unchecked changes in the folder for the coordinator to inspect.
- Progress lines name the worker (`w2 bash pytest -q`). A cancel stops every worker.
- The result is the board, each task's answer and the last verdict, cut to the limits of
  `bash` output. `details` has the tasks, the verdicts and the usage of all the agents (not
  added to the parent message).
- No annotations, as `task`: `ask` mode and Auto ask before each call.
- `[swarm] timeout_seconds` (1800) limits one worker or verifier run. `[swarm] prefer` was
  removed: use swarm mode (`/swarm <job>` or `/swarm on`).

## How a script runs

A script does not run in the host's interpreter. Each `WorkflowRuntime.execute()` starts a
child process (standard library only, empty environment, empty scratch directory) and the
script computes there. Anything with an effect — running a sub-agent, logging, asking the
budget — is a request over a pipe that the host answers; the host treats whatever arrives on
that pipe as untrusted.

- **Limits** (`SandboxLimits`, passed as `WorkflowRuntime(sandbox_limits=...)`): memory, CPU
  time, open files, an optional wall-clock deadline, and caps on calls in flight, log output and
  phases. The kernel enforces the first ones (rlimits and `NO_NEW_PRIVS` on Linux; a Job Object
  and a lowered integrity level on Windows), so a script that spins or allocates is stopped and
  the host's event loop keeps running.
- **Values** cross as JSON: `args`, `result(...)` and what `agent()` returns. `budget` is a
  read-only view of the host's books.
- **Errors**: a script that raises makes `execute()` raise `WorkflowScriptError` (its `str()` is
  the script's own message); a script that is stopped or cannot be run raises a `SandboxError`.
- **`agent(..., cwd=)`** must stay inside the project directory.

This is a process boundary with resource limits, **not a security boundary against a script
written to break out**: the in-process audit hook that refuses `open`, `os.*`, `socket.*`,
`subprocess.*` and `ctypes.*` is Python and can be undone by Python. What a script can still do
then, per platform, is in
[`docs/specs/2026-10-01-workflow-sandbox-design.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-10-01-workflow-sandbox-design.md)
(section 9); run the agent in a container if scripts cannot be trusted. Sub-agents' tool calls
still go through the session's permission policy.

### macOS: weaker limits

On macOS the sandbox has **no kernel limit on memory and none on the number of processes**
(measured in CI on `macos-15` and `macos-15-intel`). The system does not enforce `RLIMIT_AS`, and
there is no process-count limit. CPU time, open files, core size and file size are limited. A
script can use as much memory as the machine has, and it can start child processes. Only the
audit hook stands in the way, and a script written to break out can undo the hook (see above).
Linux and Windows have kernel limits for memory and for processes; the tests check them there.
The macOS tests that need them are skipped, with the reason in the test.

What you can do about it:

- The `workflow` tool declares no "harmless" annotations. In the default permission mode
  (`permission = "ask"` in `agent.toml`), the agent asks you before every `workflow` call, and a
  sub-agent's tool call is judged by the session's tool of the same name. Keep `ask` on macOS.
  The modes `auto` and `always-approve` never ask, and headless runs (`-p`) use `auto`.
- Do not start a workflow from a prompt or a project that you do not trust. Saved workflows of a
  project (`<project>/.pi-python/workflows`) load only for a trusted project.
- If scripts cannot be trusted, run the agent in a container or a virtual machine.
- There is no setting that turns the tool off for an installed extension. With the Python
  packages, do not install `pi-dynamic-workflows-py` (or uninstall it). The prebuilt `zycode-agent`
  program contains it.

## Built-in Patterns

- `/deep-research` — Research a question across the web with cross-checked sources
- `/adversarial-review` — Investigate then cross-check findings with skeptical reviewers
- `/code-review` — Multi-angle parallel code review
- `/multi-perspective` — Analyze a topic from several perspectives, then synthesize
- `/codebase-audit` — Run parallel checks against a codebase scope

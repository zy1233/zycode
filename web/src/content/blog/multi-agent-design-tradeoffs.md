---
title: "Multi-Agent Design Trade-offs: Advisors, Orchestrators, Subagents and Swarms"
description: "Claude Code has an advisor, Antigravity has an orchestrator and a swarm. These are answers to different questions. We compare the patterns on two axes and explain the plan for zycode: a task tool first, a provider-neutral advisor second, teams later."
date: 2026-12-18
lang: en
tags:
  - multi-agent
  - architecture
  - design
---

Two products made two choices that look opposite. Claude Code has an **advisor**: a fast main model asks a stronger model for advice at decision points. Google Antigravity has an **Orchestrator** mode: a planner model makes the plan, and a faster executor model does the work. One design lets the weak model call the strong model. The other lets the strong model direct the weak model.

We started from this contrast when we planned multi-agent work for `zycode`. Our main finding is that these two features answer a different question from "multi-agent". This post explains the patterns, the trade-offs, and the plan. The full proposal is in [`docs/specs/2026-12-18-multi-agent-design.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-18-multi-agent-design.md).

**Status:** this post describes a proposal. The `task` and `advisor` tools below are not built. The `workflow` tool is in `zycode` today.

---

## 1. Two axes, not one

The word "multi-agent" covers two separate ideas.

1. **Two models on one task.** One context, one conversation, but two models with different costs. The question is: which model has control, and how often do you pay for the strong one?
2. **Many agents with separate contexts.** Each agent has its own context window. The question is: how do agents split work, run in parallel, and give results back?

Claude Code's advisor and Antigravity's Orchestrator are both on axis 1. Antigravity's own documents say that Orchestrator mode keeps one agent in one conversation and does not start a team. Parallel work in Antigravity comes from other features: subagents, `/swarm`, and Dynamic Workflows. Claude Code also has axis-2 features: subagents, and agent teams (experimental, off by default).

When you put each pattern on the two axes, the trade-offs become clear.

| Pattern | Who has control | Separate context | Parallel | Deterministic | Main value |
|---|---|---|---|---|---|
| Advisor | The fast model; it asks the strong model when it decides to (pull) | No | No | — | Strong judgement at near the fast model's cost |
| Planner and executor | The strong model plans; the fast model executes (push) | No | No | — | Plan quality separate from execution cost |
| Subagent | The parent agent | Yes | Yes | Low | Keep the main context small; parallel research and checks |
| Team or swarm | Shared: peers talk, or use a shared board | Yes | Yes | Very low | Agents that challenge each other over a long task |
| Workflow script | A script that the model writes | Yes | Yes | High (can replay) | Repeatable multi-stage jobs |

## 2. Axis 1: pull or push

**Advisor (pull).** The fast model does all the turns. At a few points it calls the advisor: before it starts an approach, when the same error comes back, and before it says that the task is complete. The strong model reads the same context and gives advice. It has no tools.

- Good: you pay for the strong model only a few times per task. Claude Code's documents say that a fast main model with a strong advisor usually costs less than the strong model on every turn.
- Bad: the fast model decides when to ask. A model that does not see its own mistake does not ask. Each call also sends the whole context again.

**Planner and executor (push).** The strong model makes the plan for each task. The fast model does the tool calls.

- Good: plan quality does not depend on the fast model's judgement.
- Bad: you pay for the strong model on every task, also on easy ones. The plan is fixed before the executor finds the facts in the code.

Our view: for a coding agent that many people run on low-cost models, **pull is the better first step**. It costs less, and it adds one tool, not a new loop. Push is worth it only if data shows that the fast model does not ask when it should.

## 3. Axis 2: hub, peers or script

**Subagents (hub and spoke).** The parent gives a job to a child with a clean context. The child gives back one result. Communication goes only through the parent. This is cheap to reason about: the parent stays in control, and the child's tool output does not fill the parent's context.

**Teams and swarms (peers).** Agents send messages to each other or use a shared board. This is the only pattern where agents can really argue. But the cost grows with each teammate, the order of messages is hard to test or replay, and coordination can fail in new ways. Claude Code's documents say that for sequential work, edits to one file, or dependent tasks, one session or subagents are better than a team.

**Workflow scripts.** The model writes a small program that starts subagents with `parallel()` and `pipeline()`. The control flow is code, so it is deterministic and can be replayed. Antigravity's Dynamic Workflows and `zycode`'s `workflow` tool are both in this group.

## 4. What zycode has today

`zycode` already has the deterministic end of axis 2. The `workflow` tool (`pi-dynamic-workflows`) lets the model write a Python script with `agent()`, `parallel()`, `pipeline()` and `phase()`:

- The script runs in a child process with limits. Each `agent()` call is a request to the host.
- Each sub-agent is a new harness with its own in-memory session. It can run in a git worktree.
- Each tool call of a sub-agent goes through the session's permission policy, with the origin marked as `subagent`.
- Built-in patterns: `/deep-research`, `/adversarial-review`, `/code-review`, `/multi-perspective`, `/codebase-audit`.

We found three gaps:

1. **No small delegation.** A one-line job, such as "find where this function is defined", needs a script and a `workflow` call. In `ask` mode, that is also one more question to the user.
2. **No two-model patterns.** There is no advisor, and no planner and executor.
3. **No sub-agents in the Rust agent.** `pi-rust` has no sub-agents, and `workflow` stays in the Python agent.

## 5. The plan

| Phase | What | Why |
|---|---|---|
| M1 | A `task` tool: one job to one sub-agent, one answer back | The most frequent kind of delegation. It closes gap 1 and is small enough to port to `pi-rust` |
| M2 | An `advisor` tool that works with any configured provider | Pull on axis 1, at a low cost |
| M3 | Planner and executor models | Only if M2 data shows a need |
| M4 | Teams | Deferred, with clear conditions to start |

### M1: `task`

`task(description, prompt, agent?, tier?, isolation?)` reuses the sub-agent executor of `workflow`. Several `task` calls in one message run in parallel, like other tools. A sub-agent cannot start another sub-agent. Users can define sub-agent types in Markdown files with a tool list and a model tier. Definitions that a project supplies load only after the user trusts the project.

The open question is permission. The `task` call itself writes and runs nothing; each tool call inside it goes through the permission gate. So `task` can declare itself read-only and still keep every write or command under the policy. If it asks for approval on each call (as `workflow` does), small delegation is expensive again.

### M2: a provider-neutral advisor

Claude Code's advisor runs on the server of one provider. `zycode` supports many providers, so the advisor here is one more model call on the client:

1. The harness takes a read-only snapshot of the context (the same snapshot that `/btw` side chats use).
2. It converts the snapshot for the advisor's provider (tool ids, thinking blocks, images).
3. It calls the advisor model with no tools and gives back its text.

```toml
[advisor]
model = "<provider>/<model id>"   # must be a provider you configured
max_calls_per_turn = 3
```

Two rules matter here. First, the advisor can use only a provider that you already configured; `zycode` never moves your context to a new vendor by itself. Second, Auto mode judges what a call writes or runs. It does not judge what an advisor call sends to a model, and we do not claim that it does.

`zycode` also cannot know if a model of one provider is "stronger" than a model of another. Claude Code checks the rank of the pair; we let the user choose.

### M4: why teams wait

Teams are the most interesting pattern and the most expensive one. We wait for three reasons:

- **Cost**: each teammate is a full context.
- **Determinism**: messages between peers are hard to replay. `/adversarial-review` already gives a deterministic form of "agents that check each other".
- **Storage**: `zycode` has one writer per session file. A shared board with many writers needs a new storage design.

If teams come, we will first look at the client side: an editor or desktop app that runs several normal sessions and a shared board, not one agent process with many agents inside.

## 6. Rules that every phase keeps

- The core agent loop does not change. New tools are extensions.
- Each tool call of a sub-agent goes through the parent's permission gate. No gate means an error, not "run without a policy".
- No new provider without the user.
- Project-supplied definitions wait for project trust.
- Sub-agent and advisor usage is reported separately, not merged into the parent's messages.
- Progress uses standard ACP `tool_call_update` first. Any new wire item goes into the ACP extension register.

---

## Closing notes

The advisor and the orchestrator are not two answers to one question. They are two ways to spend money on a strong model inside one conversation. Subagents, swarms and workflow scripts are a separate choice: how to split work across contexts. For `zycode`, we will build the cheap and controlled options first — `task`, then a provider-neutral `advisor` — keep `workflow` for repeatable jobs, and wait for real tasks before we build teams.

References:

- Design proposal: [`docs/specs/2026-12-18-multi-agent-design.md`](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-18-multi-agent-design.md)
- Workflow extension: [`packages/pi-dynamic-workflows/`](https://github.com/zy1233/zycode/tree/main/packages/pi-dynamic-workflows)
- Claude Code, advisor: <https://code.claude.com/docs/en/advisor>
- Claude Code, agent teams: <https://code.claude.com/docs/en/agent-teams>
- Antigravity, how AI agents work: <https://antigravity.google/docs/learn/how-agents-work/>
- Antigravity, choose a model: <https://antigravity.google/docs/models/>

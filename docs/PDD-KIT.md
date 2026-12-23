# PDD Kit with zycode

[PDD Kit](https://github.com/githubnext/pdd-kit) helps an agent plan code, write the code, and then prove it correct with a verifier (for Rust, Verus). zycode can load PDD Kit's skills, its tool environment, and its MCP server in both engines (`pi-rust` and `pi-python`). This page tells you how to set it up and what to expect.

All the parts on this page are off until you turn them on. None of them changes a session that does not use PDD Kit.

## Before you start

- PDD Kit runs on macOS and Linux. On Windows, zycode does not load the environment and does not start the MCP server.
- The Verus backend needs glibc 2.38 or later on Linux.
- This page was written for PDD Kit 0.0.18. A later release can rename or add skills.
- See [Limits](#limits) for what was not tested with a real `pdd-kit` or a real model.

## 1. Install PDD Kit

Use the installer from the [PDD Kit README](https://github.com/githubnext/pdd-kit#install). Give it `--minimal`: then it installs PDD Kit and the `pdd-kit` command, and it does not change the settings of other agents.

When it is done, these are true (paths of a default install):

- The command is `~/.local/bin/pdd-kit`.
- The skills are in `~/.pdd-kit/app/apps/skills/core`.

## 2. Configure zycode

Add these tables to your home `agent.toml` (`~/.zycode/agent.toml`). TOML does not allow a table two times: if the file already has `[skills]`, `[extensions]` or `[auto]`, put the keys in the table that is there.

```toml
[skills]
paths = [
  "~/.pdd-kit/app/apps/skills/core",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-status",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-graph",
]
# Only Rust with Verus: leave out the skills of the other backends (PDD Kit 0.0.18).
disabled = [
  "fstar-coder", "fstarverifier", "gobra", "krmlextraction", "lean-mwe", "lean-proof",
  "lean4", "lemmascript-typescript", "pal-proving", "proofdebugging", "pulse-c",
  "pulse-csharp", "smtprofiling", "tla",
]

[pdd_kit]
enabled = true
# command = "~/.local/bin/pdd-kit"   # an absolute path or a ~/ path
# timeout_seconds = 30               # for `pdd-kit tool env`, 1 to 120
# mcp = true                         # start `pdd-kit mcp` (the `ast_grep` tool)
# pldb = false                       # add PDD Kit's remote paper search

[extensions]
# Your project, as an absolute path. In a project that you do not trust, Auto asks before
# `cargo verus`, because the build can run the crate's build scripts.
trusted_projects = ["/home/you/my-crate"]

[auto]
# Auto stops a `bash` command that it let through after this time (default 300 seconds).
# A proof can take longer.
bash_timeout_seconds = 1200
```

About these keys:

- **`[skills] paths`:** folders of skills. An absolute path or a `~/` path always loads. A relative path loads only in a project that you trust.
- **`[skills] disabled`:** names of skills that the session leaves out, from any folder. A disabled skill is not in the model's skill list, and `/skill:<name>` does not open it. With the list above, the model sees 10 skills and not 24. The skill files stay on disk, so a link from one skill to another still works.
- **`[pdd_kit]`:** zycode reads it only from the home `agent.toml`. A project's file cannot turn it on.
- **`pldb = true`:** the `pl-research` skill can then search papers at `https://pldb.kirancodes.me/mcp`. Each search sends its words to that server.

To use the Python engine, set `ZYCODE_ENGINE=python` or `[agent] engine = "python"`. The keys above are the same in both engines.

### Check the setup

Start `zypi` in your project and type `/skill:pdd`. The completion list shows `skill:pdd-kit-manual`, `skill:pdd-plan`, `skill:pdd-prove` and others. If it does not, check the paths with `ls`, and make sure that `agent.toml` has only one `[skills]` table. `zypi` reads the configuration when a session starts.

## 3. What a session does

When a session opens with `[pdd_kit] enabled = true`:

1. It runs `pdd-kit tool env --shell sh` in the session's folder. It adds the result to every `bash` command of the session, also the commands of sub-agents and post-edit checks. The process environment of zycode does not change.
2. It starts `pdd-kit mcp` in the session's folder. The model gets `mcp__pdd-kit__ast_grep` and `mcp__pdd-kit__pdd_status`. Both tools only read, so `ask` mode and Auto do not ask before them. A server named `pdd-kit` that your client gives (for example in the desktop app's MCP settings) replaces this one.
3. The system prompt gets a short block. It says whether the pinned Verus is ready, tells the model to run `cargo-verus` by name, tells it to use the `pdd-kit-manual` skill first, and names `mcp__pdd-kit__ast_grep` as the tool that the skills call `ast_grep`.

If `pdd-kit tool env` fails or takes longer than `timeout_seconds`, the session shows one line and runs without the environment.

After a successful `pdd-kit tool <backend> install`, `pdd-kit tool <backend> ready` or `pdd-kit update`, the session loads the environment again. Auto asks before `pdd-kit update` and `pdd-kit tool <backend> install`, because they download programs.

## 4. Plan mode

PDD Kit works in two steps: first a plan with contracts, then the code and the proof. zycode's Plan mode fits the first step.

Turn Plan mode on in one of these ways:

- Press `Shift+Tab` in `zypi` or `zypi attach` (Normal, Plan, Auto, Always-Approve).
- Pick it in the mode menu of VS Code or the desktop app, or in the permission mode of a session in the Agents window.
- Type `/plan <task>`, `/plan on` or `/plan off`.
- The model can also turn it on itself with the tool `enter_plan`.

In Plan mode, `edit`, `write` and `swarm` are refused, and a `bash` command that the Auto rules do not show to be read-only asks. When the session has loaded the PDD Kit environment, these rules change:

- The plan is a file in `plans/`. The model can write in `plans/`, `research/` and `.pdd-kit/` with no question.
- The model asks one time for each source file in which it wants to write contracts, specs or stubs.
- A check with PDD Kit (`pdd-kit tool ...` other than install or update, `cargo verus ...`) follows the mode under Plan.

The model ends the plan with `submit_plan`. You see the plan, the changed files, the open questions, and whether the plan is ready to prove or only to implement. A plan that is not ready to prove can be approved to implement, but not to prove. Your yes ends Plan mode.

Plan mode is not a sandbox: a shell command that you allow can write files. The chat gateway, `-p` and sub-agents do not have Plan mode.

## 5. Reviewers

PDD Kit's `pdd-plan` and `pdd-prove` skills ask for two reviewers (plan step) and two adversaries (prove step). Each one runs in a sub-agent, on a model of a family that is not the author's family, and the two are of different families. If the model cannot get two independent reviewers, the skills tell it to say that the plan was not reviewed.

zycode's `task` tool runs a sub-agent. You choose its model with a definition file. Make two files in `~/.zycode/agents/`, one for each family. This is the first one, `pdd-reviewer-a.md`:

```markdown
---
name: pdd-reviewer-a
description: PDD Kit reviewer or adversary on model family A. Give it the plan, the code and the formal files, not your conclusions.
model: <provider>/<family-a>/<model>
tools: [read, grep, find, ls, bash]
---
You review work of another agent for PDD Kit. Read the plan, the code and the formal files
that the task names. Run the checks yourself. Do not edit files. Report each problem with
the file and line, and say what you could not check.
```

Make `pdd-reviewer-b.md` the same way, with `name: pdd-reviewer-b` and a model of another family. The model of the session sees both names and descriptions, and calls `task` with `agent: pdd-reviewer-a` or `agent: pdd-reviewer-b`.

The `model` line:

- A sub-agent can use only the provider of the session. zycode splits the id at the first `/`: the part before it must be the session's provider.
- With a gateway provider that serves models of many families, write `<provider>/<family>/<model>`, for example the gateway's provider name, then the model id as the gateway writes it. The sub-agent then uses the session's endpoint and key.
- With a provider that serves only one family, you cannot get two other families. Then the skills report that the plan was not reviewed.

A reviewer has `bash`, so it can run the verifier. `bash` can also write files: "do not edit" is a rule in the prompt, not a limit. A reviewer does not have `mcp__pdd-kit__ast_grep`; it uses `grep`. The definitions in a project's `.pi-python/agents/` load only in a project that you trust.

In `ask` mode and in Auto, zycode asks before each `task` call. One plan can have up to five review rounds of two reviewers each. To ask less, allow `task` for the session when it asks.

## Limits

- **Tested:** each part has tests in CI with fake programs and a fake model, in both engines. The configuration on this page and the two reviewer files are checked by `crates/zycode-acp/tests/multi_agent.rs` (`the_reviewer_sample_of_the_pdd_kit_page_runs_on_the_gateway_model`).
- **Not tested with a real `pdd-kit`:** the MCP server (`ast_grep`, `pdd_status`), the environment that 0.0.18 writes, pldb, and the PDD rules of Plan mode. The environment bridge was designed after two trials on macOS with PDD Kit 0.0.14 that loaded the environment by hand.
- **Not tested with a real model:** whether a model maps the skills' `ast_grep` to `mcp__pdd-kit__ast_grep`, whether it uses the reviewer definitions, and the PDD plan flow from start to end.
- **Not tested with a real gateway:** the `<provider>/<family>/<model>` id of a reviewer. It follows from the code and the fake-model test.
- The cards of Plan mode were not looked at on a real screen in VS Code or the Agents window.

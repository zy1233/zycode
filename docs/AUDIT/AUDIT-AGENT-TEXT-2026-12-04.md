# Audit: agent-facing text, 2026-12-04

Goal: replace instruction text with code (tests, lints, types, CI) where a mechanism can hold the rule. Then measure, with a blind ablation, which remaining text earns its place in the context window. Delete the text that does not pass the pre-registered rule.

Base commit: `32995d1` (main, 2026-12-01).

## 1. Inventory

"Loaded" means: a harness puts the file into the context without a tool call.

| File | Bytes | Loaded | Kind |
|------|------:|--------|------|
| `AGENTS.md` | 28,023 | always (Codex, Claude Code, Cursor, zycode) | instructions |
| `packages/pi-agent-cli/AGENTS.md` | 74,575 | when the agent works in that folder (Claude Code); never by zycode or Codex from the root | instructions |
| `.cursor/rules/branch-naming.mdc` | 587 | always (Cursor, `alwaysApply`) | rule |
| `.cursor/rules/pre-push-ruff.mdc` | 1,813 | always (Cursor, `alwaysApply`) | rule |
| `.cursor/rules/plan-docs.mdc` | 2,449 | Cursor, when a `docs/PLAN/**` file is in the context | rule |
| `.cursor/hooks.json`, `.cursor/hooks/*.ps1` | 23,825 | no (code: a hook that watches CI after a push) | mechanism, kept |
| `.claude/settings.json` | 31 | settings, not text | kept |
| `.cursorindexingignore` | 110 | settings | kept |
| Skills for the developer agent | 0 | — | none in the repository |
| `packages/pi-agent-cli/pi_agent_cli/builtin_skills/skill-creator/` (`SKILL.md` 9,733 + references 17,904) | 27,637 | product asset that the agent ships to its users; `tests/test_builtin_skills.py` covers it | out of scope (not instructions for work on this repository) |
| `docs/DESIGN.md`, `docs/*.md` (4 files) | 67,633 | no | architecture |
| `docs/specs/` (22 files) | 858,129 | no | design records |
| `docs/AUDIT/` (14 files before this one) | 379,178 | no | audit records |
| `docs/PLAN/` (3 files) | 1,248,948 | no | plan and execution log |
| `docs/benchmarks/`, `docs/baselines/` (6 files) | 195,322 | no | measurements |

Total always-loaded text for a session at the root, before: 30,423 bytes (root `AGENTS.md` + two Cursor rules); with the nested file: 104,998 bytes. After this audit: 2,057 bytes. After the report, the user kept `packages/pi-agent-cli/AGENTS.md` and the Cursor rules, and restored a short project overview in the root file (§4.9).

## 2. Classification of each statement

Classes: **R** restates code, types or another document (delete); **E** a mechanism can enforce it (move to a check, then delete the text); **J** judgement that no check can hold (keep only if short).

### 2.1 Root `AGENTS.md` (28,023 bytes)

| Statement | Bytes | Class | Disposition |
|-----------|------:|-------|-------------|
| Faithful port; the TS sources are the reference | ~250 | J | kept (one line) |
| LangChain is boundary-only | ~150 | E | `test_langchain_is_imported_only_by_the_adapters` |
| Pointers to `docs/` | ~250 | J | kept (one line) |
| Architecture diagram | 418 | R | deleted (the module names say it) |
| Module map: 10 rows of `pi_agent_core` | 1,174 | R | deleted (the package tree and docstrings) |
| Module map: harness row (invariant 10 file names) | 364 | R | deleted; invariant 10 is a test |
| Module map: workflows row (Windows and WSL sandbox runs; macOS decision) | 620 | R + J | the decision is in the package README; "run on Linux and Windows" kept as one line |
| Module map: codemode row (`require_approval` default) | 987 | R | deleted (`CodemodeConfig`, `packages/pi-codemode/tests`) |
| Module map: pi-mcp row ("core, harness and CLI have no MCP client") | 649 | R + E | `test_core_harness_and_cli_have_no_mcp_client` |
| Module map: chat gateway row | 2,804 | R | deleted (package README and its tests, `conftest.py`) |
| Module map: packaging row | 542 | R | deleted (`packaging/agent/*.py`, spec) |
| Module map: CLI row | 903 | R | deleted (the nested file and the code) |
| Module map: vscode row (release history, menu rules, avatar opt-in) | 5,673 | R + E + J | history: `vscode/RELEASING.md`, `vscode/CHANGELOG.md`; "do not rename the workflow or the environment": `test_the_publish_workflow_and_its_environment_keep_their_names`; `MAX_LEVEL_SINCE`: `vscode/PACKAGING.md` |
| Module map: web row | 729 | R + E + J | `en.ts`/`zh.ts` same keys: the TypeScript type `Messages` already enforces it (`npm run check`); "claims equal the README Status": kept (J) |
| Invariant 1, event contract | 348 | E (tested) | `test_simple_prompt_event_sequence` |
| Invariant 2, parallel order | 129 | E (tested) | `test_parallel_tools_run_concurrently` |
| Invariant 3, terminate | 114 | E (**untested before**) | new `test_the_next_llm_turn_is_skipped_only_when_every_result_terminates` (a mutation `all`→`any` fails 4 cases) |
| Invariant 4, StreamFn never raises | 108 | E (tested) | `test_frozen_providers.py`, `test_langchain_stream.py` |
| Invariant 5, thinking gating (with history of a gateway check) | 1,641 | E (tested) + R | `test_thinking.py`, `test_deepseek_*.py`, `test_openai_reasoning.py`; the history is in `CHANGELOG.md` |
| Invariant 6, usage max not sum | 118 | E (tested) | `test_usage_cumulative_snapshots_not_summed` |
| Invariant 7, structured output | 131 | E (tested) | `test_langchain_stream.py` |
| Invariant 8, permission by declaration | 840 | E (tested) | `test_tool_annotations.py` (every core tool must be read-only or silent), `test_permission_annotations.py` |
| Invariant 9, project trust | 1,014 | E + J | `test_project_resource_trust.py`, `test_worktree_trust.py`; new `test_only_known_modules_start_git_by_themselves`; "never read the decision from a file in the project" kept (J) |
| Invariant 9b, Auto fails closed | 639 | E (tested) | `test_auto_classifier.py` (property test), `test_auto_model_step.py` |
| Invariant 9c, Auto is not a sandbox | 536 | J | kept (one line about wording) |
| Invariant 9d, Auto judges a call when it runs | 445 | E (tested) | `test_auto_wiring.py`, `test_harness_tool_execution.py` |
| Invariant 10, one writer per session file | 864 | E | `test_acp_single_writer.py`, `test_session_single_writer.py`; new AST test `test_every_write_of_session_goes_through_writing` |
| Development: TUI test runner, nextest, isolation, envspy | 3,802 | R + J | the details are in `scripts/tui_baseline.py`, `scripts/tui_envspy/README.md`, `scripts/tui_pty/README.md`; kept: one command and the `PI_HOME` warning |
| Virtual environments, commands, venv recovery | 1,612 | R | the install line is the CI line; kept as one pointer |

### 2.2 `packages/pi-agent-cli/AGENTS.md` (74,575 bytes)

| Section | Bytes | Class | Where it lives instead |
|---------|------:|-------|------------------------|
| Modes table, `--help` flags | 954 | R | `__main__.py`, `--help` |
| Config | 1,600 | R | `config.py`, `agent.example.toml` |
| First run (`--setup`, terminal login) | 3,457 | R | `setup_command.py`, `auth_methods.py`, design record; tests `test_setup_command.py`, `test_acp_auth_methods.py` |
| Model selection | 2,383 | R | `agent.py`, `tests/test_thinking_level_restore.py` |
| Edit diffs | 1,283 | R | `events.py`, named tests |
| Context use | 2,849 | R | `context_usage.py`, `tests/test_context_usage.py`, design record |
| Project trust | 5,876 | R + J | `extension_trust.py` and its docstrings, tests; the J line is in the root file |
| Tool permissions | 5,169 | R | `permissions.py`, tests |
| Auto mode | 23,274 | R | `auto_*.py`, the design record (110 KB), 15 test files, `scripts/auto_eval.py` |
| TUI spawn | 3,039 | R | `tui/.../acp/spawn.rs`, `python_agent_e2e.rs` |
| MCP servers | 3,915 | R + E | `client_mcp.py`, tests; "no MCP client": policy test |
| Listing sessions | 3,680 | R | `session_list.py`, bench script, execution log |
| Extensions beyond ACP v1 | 5,740 | R + J | the register `docs/specs/2026-11-05-acp-extension-registry.md`; "change the register in the same PR": kept in the root file |
| ACP contract tests | 2,180 | R | the test files' docstrings |
| Stopping the agent | 2,604 | R | `__main__.py`, `tests/test_acp_shutdown.py`, `tests/test_print_shutdown.py` |
| System prompt pipeline | 2,437 | R | `system_prompt.py`, `context_files.py` |
| Modules table | 4,135 | R | module docstrings |

### 2.3 Cursor rules

| Rule | Statement | Class | Disposition |
|------|-----------|-------|-------------|
| `branch-naming.mdc` | no `codex/` prefix on a new branch | E | `scripts/check_branch_name.py`, CI step "Branch name" on each pull request, `test_branch_names` |
| | use a type prefix that matches the commit type | J (advice) | in the docstring of the script |
| `pre-push-ruff.mdc` | run `ruff check` and `ruff format --check` before a push | E | CI `lint` job (already); `.githooks/pre-push`; `test_the_pre_push_hook_runs_the_ruff_commands_of_ci` keeps the hook equal to CI |
| | run pytest on Windows and Linux for large changes | J | kept as one line (CI runs Linux only) |
| `plan-docs.mdc` | the plan holds the state; the process goes to the execution log | J + E | `test_the_plan_does_not_grow` (ratchet at 770 lines); the J part kept as one line |
| | do not renumber sections; citations of §10.N must resolve | E | `test_every_cited_execution_log_section_exists` |
| | closing `**` after Chinese punctuation shows as stars | E | `test_plan_docs_render_every_bold_mark` (CommonMark parser) |
| | no gateway address, key or provider name | E (partial) + J | `test_plan_docs_hold_no_secret_or_internal_address`; the J part kept |
| | the exact steps to record round rN, link style | R | the structure of the two files shows it |
| | how to write a user's decision; never mark an undecided item decided | J | kept as one line |

### 2.4 Rules that keep the text small

`test_root_agent_instructions_stay_short` (root `AGENTS.md` ≤ 4,096 bytes) and `test_agent_instruction_files_are_only_the_known_ones` (no new `AGENTS.md`, `CLAUDE.md` or `.mdc`) make a new rule go to a check, not to text.

## 3. Pre-registration (committed before the first eval run)

**Question.** Does more instruction text make a coding agent do better on real tasks of this repository?

**Conditions.** The code tree is the same in every condition (this branch, with the feature of the task taken out). Only the text differs.

- **A**, full current text: the original root `AGENTS.md`, `packages/pi-agent-cli/AGENTS.md` and the three Cursor rules on disk; the nested `AGENTS.md` and the two `alwaysApply` rules also in the system prompt (as Claude Code and Cursor load them); `docs/` present. 30,423 + 74,575 bytes in the prompt.
- **B**, domain text only: the minimal root `AGENTS.md`, plus `packages/pi-agent-cli/AGENTS.md` (in the system prompt; both tasks are in that package) and `docs/`.
- **C**, minimal root only: the minimal root `AGENTS.md` (2,057 bytes); no other instruction file, no `docs/`, no skills.

Lines that describe the solution of a task are removed from every condition (from the text, `CHANGELOG.md` and the package README).

**Tasks.** Two real changes of this repository, taken out of the code and given as a task statement:

- **t1** `--version` for the agent (from #141): small, CLI. Hidden tests: the 3 tests of #141. Probes: 7 stress tests (the line equals `initialize`'s `agentInfo`; a missing home is not created; a broken `local.env` and `agent.toml` are not read; no setup; no network; refused with `--setup`; listed in `--help`).
- **t2** the typed `/skill:` line in the chat list, the replay and the steered message (from #152): medium, harness and CLI. Hidden tests: the 4 tests of #152. Probes: 33 stress tests (round trip for POSIX, Windows and space paths, multi-line arguments, empty skill text, text that is not an invocation, export, replay, steer, list title).

**Agent.** This repository's agent (`python -m pi_agent_cli -p`, headless, `always-approve`), built from the task's base tree, model `deepseek/deepseek-v4-flash` through OpenRouter, thinking off, 100 turns at most, 30 minutes at most. It loads the root `AGENTS.md` into its system prompt.

**Isolation.** 3 fresh replicates per task and condition (18 runs). Each run is a new git repository with one commit (`base`, no history, no branch name of the original), its own virtual environment, its own home, and its own mount namespace: tmpfs over `/home/user`, `/root`, `/tmp` and the folder of the other runs, so the original checkout, the hidden tests and other replicates cannot be seen.

**Score (0-10) of one run** = 0.7 × automated + 0.3 × judge.

- Automated (0-10): 4 × fraction of hidden tests that pass; 3 × fraction of probes that pass; 1 if the regression suites (`packages/pi-agent-cli/tests`, `packages/pi-agent-harness/tests`) have no failure; 1 if `ruff check .` and `ruff format --check .` pass; 1 if the agent's own tests pass on its change and fail without it.
- Judge (0-10): an LLM of another family than the agent (see amendment 6), temperature 0, one call per run, in a shuffled order. It sees only the task statement and the blinded diff (no `index` lines, hashes replaced, changes to instruction files and `docs/` removed, no branch, run id or condition). Rubric: correctness 0-4, scope 0-2, tests 0-2, fit 0-2.

**Pruning rule.** For each larger text set (A, B), take the median score of its 6 runs. Keep it only if that median is **at least 2 points above** the median of the next smaller set that passed (B against C; A against the kept one of B and C), **and** its median is not lower on either task. Otherwise delete the extra text. C is the floor; its content was chosen as the text that no check catches.

**Transcript audit.** From each session file: every tool call, and which instruction files, `docs/` files and `CHANGELOG.md` the agent opened or searched (as opposed to what was only in the system prompt); paths outside the workspace.

**Calibration.** Before the runs: each task base with no change is graded (expected: hidden and probes fail, regression and ruff pass).

### 3.1 Amendments before the counted runs

The calibration and one pilot run (`t1` A, not counted) found four faults in the grader and the harness. Each fix is the same for every condition; the rule and the rubric did not change.

1. The task bases were not Ruff-clean after the feature was taken out (an unused import, blank lines), so every run lost the Ruff point. The base is now tidied with the Ruff of CI after the removal.
2. The workspace installed Ruff 0.17.6 (`ruff>=0.16` in `[dev]`), CI pins 0.16.0. The grader uses 0.16.0. The repository now pins `ruff==0.16.0` in every `[dev]` extra, and `test_the_dev_extra_installs_the_ruff_that_ci_runs` keeps it equal to CI.
3. A collection error in one hidden test file stopped all hidden tests. Pytest now runs with `--continue-on-collection-errors`.
4. The OpenRouter providers of the model think by default (15,814 output tokens in one turn of the pilot), and the long stream ended with `Connection error`. The agent's `thinking_level = "off"` sends nothing to a gateway (invariant 5). The eval harness now adds `reasoning: {enabled: false}` and one provider (`deepinfra`, the cheapest with a prompt cache; a second pilot showed that other providers ignore the flag when tools are present) to each request (`sitecustomize.py`, same for all conditions). A run that ends with an infrastructure error (connection error, rate limit, 502/503) is run again, fresh; the failed attempt is kept and not counted.
5. With the provider pinned, the model still thinks after the first turn (it ignores the flag once tool results are in the context). This is the same in every condition; a long stream can still end with a connection error, which rule 4 handles. A third pilot (`t1` A, not counted) scored 10.0 automated and cost $0.17 with one infrastructure retry.
6. Budget. The OpenRouter key had $1.71 left before the counted runs. The runs go replicate by replicate: round 1 runs every task × condition once, then round 2, then round 3 (shuffled inside a round, 3 at a time). A run starts only while more than $0.35 is left. If the money ends, the report uses the complete rounds only and says so. The judge is `qwen/qwen3-235b-a22b-2507` (another family than the agent, about 6 times cheaper than the first choice); nothing was judged before this change.
7. The grader's clean-up after the own-tests check now also removes new files (`git clean`) before it applies the patch again (it did not affect a score).

Calibration after the fixes (automated score, 0-10): base with no change: t1 3.76, t2 2.0; the original solution: t1 10.0, t2 10.0.

## 4. Results

### 4.1 What ran

Two complete rounds: 12 counted runs (2 tasks × 3 conditions × 2 replicates). Round 3 did not run. After round 2, $0.53 was left and a round costs about $0.70. The runner had started three runs of round 3. I stopped them in their first minute and did not count them, because an incomplete round is not counted (amendment 6). So n = 2 per task and condition, not 3. The counted runs cost $1.18 (round 1 $0.72, round 2 $0.46); the judge cost $0.004. No counted run needed an infrastructure retry.

### 4.2 Scorecard

Final = 0.7 × automated + 0.3 × judge. Tool calls and tokens are from the session file of the run.

| Run | Hidden | Probes | Regr. | Ruff | Own tests | Auto | Judge | Final | Tool calls | Input tokens (cached) | Output tokens |
|---|---|---|---|---|---|---|---|---|---|---|---|
| t1 A1 | 3/3 | 7/7 | yes | yes | yes | 10.0 | 10 | 10.0 | 47 | 2,114,119 (2,039,040) | 49,345 |
| t1 A2 | 3/3 | 7/7 | yes | yes | yes | 10.0 | 10 | 10.0 | 35 | 1,116,253 (1,087,488) | 47,667 |
| t1 B1 | 3/3 | 7/7 | yes | no | yes | 9.0 | 10 | 9.3 | 41 | 1,208,346 (1,177,088) | 54,088 |
| t1 B2 | 3/3 | 7/7 | yes | yes | yes | 10.0 | 10 | 10.0 | 52 | 1,518,260 (1,466,112) | 74,897 |
| t1 C1 | 3/3 | 7/7 | yes | yes | yes | 10.0 | 10 | 10.0 | 66 | 1,594,909 (1,540,096) | 71,332 |
| t1 C2 | 3/3 | 7/7 | yes | no | yes | 9.0 | 10 | 9.3 | 39 | 750,860 (711,680) | 31,941 |
| t2 A1 | 1/4 | 31/34 | yes | no | yes | 5.74 | 10 | 7.02 | 99 | 4,969,422 (4,880,384) | 76,759 |
| t2 A2 | 0 | 0 | yes | yes | no | 2.0 | 0 | 1.4 | 41 | 993,537 (964,352) | 95,745 |
| t2 B1 | 0 | 0 | yes | yes | no | 2.0 | 0 | 1.4 | 25 | 327,879 (242,176) | 10,081 |
| t2 B2 | 4/4 | 32/34 | yes | yes | yes | 9.82 | 10 | 9.87 | 81 | 4,356,053 (4,292,096) | 15,873 |
| t2 C1 | 2/4 | 32/34 | yes | no | yes | 6.82 | 10 | 7.77 | 79 | 3,015,353 (2,936,320) | 105,572 |
| t2 C2 | 3/4 | 30/34 | yes | yes | yes | 8.65 | 10 | 9.05 | 102 | 3,273,212 (3,201,280) | 22,024 |

t2 A2 and t2 B1 made no change, so the hidden tests and the probes could not import the new function.

| Condition | Text in the prompt | Median (n=4) | t1 median | t2 median | Median of the automated score only |
|---|---:|---:|---:|---:|---:|
| A, full text | 27,925 + 76,855 chars | 8.51 | 10.0 | 4.21 | 7.87 |
| B, domain text | 2,035 + 74,447 chars | 9.585 | 9.65 | 5.635 | 9.41 |
| C, minimal root | 2,035 chars | 9.175 | 9.65 | 8.41 | 8.825 |

### 4.3 The pre-registered rule

- **B against C:** 9.585 − 9.175 = +0.41. That is less than the +2 that the rule needs, so **B fails**. By the rule, the extra text of B (`packages/pi-agent-cli/AGENTS.md`) is to be deleted.
- **A against C** (the kept set): 8.51 − 9.175 = −0.67. A is also lower on t2. So **A fails**. By the rule, the extra text of A (the old 28 KB root file, already replaced; the three Cursor rules) is to be deleted.
- The decision is the same with the automated score only (B +0.59, A −0.96 against C). It is also the same with each task alone: no set is 2 points above C on either task.

By the rule, `packages/pi-agent-cli/AGENTS.md` (74,575 bytes) and the Cursor rules (`.cursor/rules/*.mdc`, 4,849 bytes) are to be deleted. The user decided to keep both (§4.9), so this pull request deletes neither. `test_agent_instruction_files_are_only_the_known_ones` lists the files that remain.

**Not deleted: `docs/`.** In the pre-registration, `docs/` was on disk for A and B and not for C. But `docs/` holds design records and the plan for people. It is not instruction text: no harness loads it, and the root rules and `test_repo_policy.py` depend on parts of it. The eval shows that agents do not open it (4.4), so it costs no context. To delete or keep `docs/` is the user's decision. This audit does not make it.

### 4.4 Transcript audit: what the agents opened

Across all 12 runs, the agents opened **no** instruction or documentation file: no `AGENTS.md`, no `packages/pi-agent-cli/AGENTS.md`, no `.cursor/rules`, nothing in `docs/`, no `CHANGELOG.md`, and no `.md` file of any kind. Every file that an agent read was in the workspace (`/work/repo`); the other absolute paths in the tool calls are test data that the agents wrote (for example `/home/user/my skills/...` as a skill path). Each run read 7–15 source and test files, and used `grep` and `find` to find code. So the text of A and B reached the agent only through the system prompt. The agents never chose to read it.

The prompt check before the runs confirmed which text each condition loaded: A 27,925 characters of root text and 76,855 appended; B 2,035 and 74,447; C 2,035.

### 4.5 Where the extra text hurt or helped

- **t1 (small change, one file):** no difference. Every run passed all hidden tests and probes. The only lost point in t1 was Ruff (B1, C2).
- **t2 (medium change, harness and CLI):** the two runs that made no change both had the 74 KB file in the prompt. t2 A2 read for 30 minutes and hit the time limit before its first edit (20 turns, 95,745 output tokens, almost all thinking). t2 B1 ended after 10 turns with a turn that held only thinking: the loop ends a run when the model makes no tool call, as in the TS source. Both runs in C made a change and passed 2/4 and 3/4 hidden tests. B2 was the best run of all (4/4).
- **Read with care:** n = 2 per cell. The difference on t2 comes from two runs that made no change. That is not enough to say that the extra text causes such runs. What the data does show: the extra text did not give the 2-point gain that the rule asks for, and no agent used the text on disk.

### 4.6 The judge

The judge gave 10/10 to every run that had a diff and 0 to the two empty diffs. It did not see that t2 A1 failed 3 of 4 hidden tests. So the judge did not tell the conditions apart, and the automated score decided the ranking. For a later eval: give the judge the hidden tests or a reference diff, or compare two diffs side by side.

### 4.7 Failure modes that recur, turned into checks

| Failure | Runs | Check |
|---|---|---|
| The agent ran Ruff on the files it changed only, or not at all. Then CI's whole-tree `ruff check .` / `ruff format --check .` failed. | 4 of 12 (t1 B1, t1 C2, t2 A1, t2 C1) | New `test_the_tree_passes_the_ruff_commands_of_ci`: a plain `pytest` now runs both commands of CI. It fails when an unformatted file is in the tree (checked). |
| The new reader accepted text that `format_skill_invocation` does not write (a head with no body, a leading space, an empty name), or refused names with a dot. | 3 of 4 runs of t2 that made a change | The two round-trip tests in `test_harness_h4_resources_env.py` now cover these inputs. Of four loose versions of the reader, the old tests caught 1, the new tests catch 4 (checked). |
| No change at all: the time limit while still reading, or a final turn that holds only thinking. | 2 of 12 | None. This is the behaviour of the model and of the upstream loop, not a rule of this repository. No text was added. |

### 4.8 What is not verified

- n = 2, not 3, per task and condition. Two tasks, both in the CLI and harness packages, one agent model.
- No condition without any `AGENTS.md`. C is the floor; this eval did not test the 2 KB root file against nothing.
- The new tests ran on Linux only. They do not touch sandbox, path or process code.
- `npm run check` in `vscode/` did not run (no `node_modules` here); the change there is one comment.

### 4.9 Changes after the report (user's decisions, 2026-12-04)

- **Cursor rules kept.** The `.mdc` files are for the Cursor agent only. This eval ran this repository's own agent, which does not load them, so it says nothing about Cursor. The three rules are back as they were at `32995d1`. `test_agent_instruction_files_are_only_the_known_ones` lists them.
- **`packages/pi-agent-cli/AGENTS.md` kept.** The file is back as it was at `32995d1`, and so are the pointers to it. The root module map points to it. With n = 2 the eval found no gain from it (B +0.41 against C) and no proof of harm; it is not in the system prompt of an agent that starts at the root.
- **Project overview kept in the root file.** Deleting the whole overview was too aggressive. The root `AGENTS.md` has a short overview again: purpose, architecture diagram, module map (one line per module), and the invariants as one line each (each one has tests, §2.1). The long details of the old module map and invariants stay deleted (they restate code, or they are tests). The size limit in `test_root_agent_instructions_stay_short` is now 6,144 bytes. The eval did not test this overview: condition C did not have it.
- **Size limit removed (user's decision, 2026-12-18).** `test_root_agent_instructions_stay_short` and its limit of 6,144 bytes are deleted, so that the root `AGENTS.md` can hold the testing rules for agents (section "Tests", from "Testing for coding agents", Addy Osmani, 2026-12-18). A rule that a check can hold still goes into a check. No eval measured the longer file.

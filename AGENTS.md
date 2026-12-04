# AGENTS.md

zycode (`pi-python`): a faithful Python port of `@earendil-works/pi-agent-core`. When behaviour is in doubt, match the TS source (`packages/agent/src/agent-loop.ts`, `agent.ts`). LangChain is only the `StreamFn` adapter. Design records: `docs/DESIGN.md`, `docs/specs/`.

## Commands

- Install: the `pip install -e ...` line of the `test` job in `.github/workflows/ci.yml`, into `.venv` (`uv pip install --python .venv ...` works).
- Test: `.venv/bin/python -m pytest` (Windows: `.venv\Scripts\python.exe`). Live-API tests: `-m real_llm`.
- Lint: `ruff check .` and `ruff format --check .`. `git config core.hooksPath .githooks` runs both before a push.
- Rust TUI (`tui/`): `python scripts/tui_baseline.py test`. Do not run its test binaries or `zypi` by hand while `PI_HOME` is set: they write to the real home.
- `vscode/`, `web/`: `npm run check` in that folder.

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

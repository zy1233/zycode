# Trial with a real model: interactive views, notes, search in earlier sessions

55 questions for the tests that two design records ask for: `docs/specs/2026-12-24-intelligent-ui-design.md` (section 13) and `docs/specs/2026-12-25-memory-and-session-search.md` (section 6). The project `depot` and all its sessions are made up.

| File | What it does |
|---|---|
| `questions.json` | the questions, with the expected numbers and facts |
| `make_fixture.py` | the project, 46 earlier sessions, two notes |
| `run.py` | asks the questions through both engines (ACP), with a limit of the cost |
| `score.py`, `iui_read.mjs` | scores the replies with no model; the views go through the parser of the VS Code extension; it also finds TeX formulas in the text |
| `moves.mjs` | moves the sliders of a view and compares the numbers with the right ones |
| `selftest.py` | checks the sessions and the scores, with no network |
| `measure_request.py`, `count_tokens.mjs` | the tokens of the fixed part of a request |

```bash
uv venv --python 3.12 /tmp/venv
uv pip install --python /tmp/venv/bin/python pytest -e . -e packages/pi-agent-harness -e packages/pi-agent-cli \
    -e packages/pi-web-access -e packages/pi-goal-x -e packages/pi-dynamic-workflows -e packages/pi-mcp -e packages/pi-codemode
cargo build --release --manifest-path crates/Cargo.toml -p zycode-pi

/tmp/venv/bin/python benchmarks/real_model_trial/run.py --self-test --out /tmp/try     # a scripted model
/tmp/venv/bin/python benchmarks/real_model_trial/score.py /tmp/try/replies --repo . --out /tmp/try
```

`run.py --help` has the options for a real model; `--runs 2` asks each question two times, and `--only V,R,O` asks only the questions about views and notes. The replies stay outside the repository.

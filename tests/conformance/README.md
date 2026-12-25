# zycode Cross-Language Conformance Suite (`tests/conformance/`)

Shared golden fixtures, contract vectors, and benchmark harness for Phase 0–2 of [`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md`](../../docs/specs/2026-11-25-zycode-refactor-and-roadmap.md).

## Scope & Parity Boundary (RM-4)

This suite defines the **shared contract surface** that both `pi-python` and future `pi-rust` (plus Rust TUI and VS Code where applicable) must pass 100%:

| Directory / File | Contract Covered | Consumers |
|---|---|---|
| [`home-dir-vectors.json`](home-dir-vectors.json) | **RM-7** single source of truth home-dir resolution (`override > ZYCODE_HOME > PI_HOME > ~/.zycode` + sticky `~/.pi-python` fallback + dual-home notice) | Python (`test_home_dir_conformance.py`), Rust (`tui/crates/codegen/pi-home/tests/home_dir_conformance.rs`), TypeScript (`vscode/test/home-dir-conformance.test.ts`) |
| [`jsonl_v3/`](jsonl_v3/) | **JSONL v3** bidirectional byte compatibility, tree branching, compaction, extra-field preservation | Python (`pi-agent-harness`), future `zycode-harness` |
| [`auto_mode/`](auto_mode/) | **Auto Mode** floor rules & red-team corpus (Invariants 8, 9b–9d; references `packages/pi-agent-cli/tests/data/auto_corpus`) | Python (`pi-agent-cli`), future `zycode-safety` |
| [`acp/`](acp/) | **Standard ACP** + `X9` `steer` + `X10` `/btw` over real stdio (`PI_ACP_CONTRACT_COMMAND`) | Python (`pi-agent-cli`), frozen `zycode-agent`, future `zycode-acp` |
| [`coding_tools/`](coding_tools/) | **7 built-in coding tools** (`read`/`write`/`edit`/`bash`/`grep`/`find`/`ls`) boundaries & Invariant 8 `ToolAnnotations` | Python (`test_coding_tools_conformance.py`), Rust (`crates/zycode-tools/tests/conformance.rs`) |
| [`providers/`](providers/) | **Provider adapters**: Invariants 4–7, thinking gating, `reasoning_content` 400 downgrade cache, cross-provider `transform_messages` | Python (`test_provider_conformance.py`), Rust (`crates/zycode-llm/tests/conformance.rs`; known gaps listed in its `GAPS`) |
| [`web_access/`](web_access/) | **`web_search` and `fetch_url`** (`packages/pi-web-access`): HTML to text, which addresses are public, what `fetch_url` refuses before any request, where a redirect leads, the text of search results | Python (`test_web_access_conformance.py`), Rust (`crates/zycode-web/tests/conformance.rs`); the expected values come from `pi-python` (`scripts/gen_web_access_vectors.py`; `--check` says whether the file is current) |
| [`tool_arguments/`](tool_arguments/) | **Tool arguments** as `pi-python` checks them (`validate_tool_arguments`: the tool's pydantic model, lax mode): the converted arguments that the hooks and the tool get, or the text of the error, for the built-in, goal and web tools | Python (`test_tool_arguments_conformance.py`), Rust (`crates/zycode-acp/tests/tool_arguments_conformance.rs`); the expected values come from `pi-python` (`scripts/gen_tool_argument_vectors.py`; `--check` says whether the file is current) |
| [`plan_mode/`](plan_mode/) | **Plan mode** (`docs/specs/2026-12-23-plan-mode.md`): the answer of the rules for each kind of call, base mode and PDD state; plan status, open questions, the text and the options of the approval question | Python (`packages/pi-agent-cli/tests/test_plan_mode.py`), Rust (unit tests of `crates/zycode-acp/src/plan.rs`) |
| [`memory/`](memory/) | **Notes and the search in old sessions** (`docs/specs/2026-12-25-memory-and-session-search.md`): what a change makes of `AGENTS.md`, which texts are saved, which look like a secret, and the exact results of `search_sessions` and `read_session` | Python (`packages/pi-agent-cli/tests/test_memory.py`, `test_session_search.py`), Rust (unit tests of `memory.rs`, `secret_text.rs` and `session_search.rs` in `crates/zycode-acp`) |
| [`mcp/`](mcp/) | **MCP** `ClientMcpServer` hand-over, `mcp__<server>__<tool>` naming, deferred exposure | Python (`pi-agent-cli` / `pi-mcp`), future `zycode-mcp` |
| [`daemon/`](daemon/) | **RM-1** `daemon_epoch` + `event_seq` + `gap: true` `SessionStateSnapshot` overflow & **RM-3** `zycode/workspace/*` Project Trust gate (0 `git` subprocesses on untrusted repos) | Python trust gates today; Phase 1 `zycode-daemon` & `zycode-client` |
| [`benchmarks/bench_agent.py`](benchmarks/bench_agent.py) | **RM-5** cold vs warm startup (5-run median) & session listing benchmark harness aligned with §4.1 Route A thresholds | `pi-python`, frozen `zycode-agent`, future `pi-rust` |

> **Explicit exclusion (RM-4)**: `pi-dynamic-workflows` (`workflow`) and Python `codemode` are **not** part of the shared `pi-rust` v1 contract and are evaluated separately in the Phase 2 comparison report.

## Running

```bash
# Python conformance suite (also part of root pytest / ci.yml)
.venv/bin/pytest tests/conformance -v

# Rust consumers of providers/ and coding_tools/ (also part of crates-ci.yml)
(cd crates && cargo test -p zycode-pi-llm --test conformance && cargo test -p zycode-pi-tools --test conformance && cargo test -p zycode-pi-web --test conformance)

# Rust RM-7 home-dir conformance vectors (also part of tui-ci.yml / tui_baseline.toml)
(cd tui && cargo test -p pi-home)

# TypeScript RM-7 home-dir conformance vectors (also part of vscode-extension.yml)
cd vscode && npx vitest run test/home-dir-conformance.test.ts

# RM-5 startup & session-list benchmark (against Python agent or any stdio ACP binary)
.venv/bin/python tests/conformance/benchmarks/bench_agent.py --runs 5 --session-counts 100,1000
```

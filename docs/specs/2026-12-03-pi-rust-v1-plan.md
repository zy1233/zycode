# `pi-rust` v1 开发计划（Phase 2）

- 分支：`feat/pi-rust-v1`，从 PR #159 的 head（`feat/zycode-refactor`，`03913fd`）切出。PR #159 合并后，本分支变基到 `main`。
- 上位规划：`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md` §4、§5.2 Phase 2。
- 审计依据：`docs/AUDIT/AUDIT-ROADMAP-2026-11-28.md`（RM-4、RM-5、RM-9）。

## 1. 目标

`pi-rust` v1 是 `pi-python` 的忠实 Rust 移植。参考实现是 `pi_agent_core/agent_loop.py`、`pi-agent-harness` 与 `pi-agent-cli`。行为以 Python 为准；Python 与 TS 上游不一致时，以 Python 为准，并在本文 §6 记一条。

v1 的交付形态：一个独立的 stdio ACP agent，二进制名 `pi-rust`（暂定）。

理由：

1. 现有契约测试 `packages/pi-agent-cli/tests/test_acp_stdio_contract.py` 只测线协议。设 `PI_ACP_CONTRACT_COMMAND` 就能对 `pi-rust` 跑同一组断言。
2. `zycode-daemon` 的 `PythonAcpWorker` 用 ACP 驱动 agent。`pi-rust` 作为 ACP agent，daemon 的双引擎开关（M2.4）不用改协议。
3. 审计 RM-9 建议 D6 保留 ACP 作为唯一接缝。D6 还没有定。独立 ACP agent 与两种结果都相容：将来若选进程内直连，TUI 直接调用 `zycode-harness`，不影响本计划的 crate 分层。

## 2. Crate 分层（`crates/`，MIT）

| Crate | 职责 | 对应 Python |
|---|---|---|
| `zycode-core` | 规范消息、`AssistantMessageEvent`、`AgentEvent`、`Model`、`Tool` trait、双层 agent loop（steer / follow-up、顺序与并行工具执行、terminate、`max_turns`、`tool_timeout`、取消） | `messages.py`、`types.py`、`agent_loop.py` |
| `zycode-llm` | `StreamFn` 的实现：`mock`（固定回复 `Hello from mock`）、OpenAI 格式流式（`reqwest` + SSE）。之后加 Anthropic、DeepSeek 官方、Gemini | `adapters/`、`transform.py` |
| `zycode-tools` | 7 个编码工具 `read` / `write` / `edit` / `bash` / `grep` / `find` / `ls`，带 `ToolAnnotations` | `coding_tools/` |
| `zycode-harness` | JSONL v3 会话（与 pi v3 互读）、会话仓库（`<home>/sessions/<时间>-<id>.jsonl`）、延迟写（首条消息才建文件）、标题 | `pi-agent-harness` |
| `zycode-acp` | stdio JSON-RPC、ACP 1.0 方法、`session/update` 投影、二进制 `pi-rust` | `pi-agent-cli` |

依赖方向：`zycode-protocol` ← `zycode-core` ← `zycode-llm` / `zycode-tools` ← `zycode-harness` ← `zycode-acp`。`zycode-core` 不依赖 HTTP 库。

ACP 层手写 JSON-RPC（`serde_json`），不用 `agent-client-protocol` crate。原因：`_meta` 字段、`pi/*` 扩展方法（X1–X11）与错误的 `data` 要逐字节对齐 Python 的输出，手写更容易控制。以后若要换，只改 `zycode-acp`。

## 3. 里程碑

每一步都要：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过。

### M2.0 第一个纵切（本分支第一批提交）

- [x] `zycode-core`：消息、事件、agent loop。单测覆盖 Invariant 1（事件顺序）、2（并行工具的完成顺序与结果顺序）、3（全部 `terminate` 才停）、4（流出错不抛，记为 `error` / `aborted`）、6（usage 按字段取最大）。
- [x] `zycode-llm`：`mock` 与 OpenAI 格式流式（文本、思考 `reasoning_content`、工具调用分片）。用本地假服务器测。
- [x] `zycode-tools`：`read` / `write` / `edit` / `ls` / `bash` / `grep` / `find` 的基本行为。
- [x] `zycode-harness`：JSONL v3 写入与读取，过 `tests/conformance/jsonl_v3/` 两个夹具的解析。
- [x] `zycode-acp`：`initialize`、`session/new`（含 `_meta.sessionId`，X2）、`session/prompt`、`session/list`（标题、分页游标）、`session/load`（回放，`_meta.isReplay`）、`session/resume`、`session/close`、`session/cancel`、`session/set_config_option`（`model`）、未知方法报错、stdin EOF 退出码 0。
- [x] 验收：`PI_ACP_CONTRACT_COMMAND=<pi-rust>` 跑 `test_acp_stdio_contract.py`，13/13 通过。

### M2.1 配置与真实模型

- `agent.toml` 的 `[model]`、`[[models]]`、`local.env`（不覆盖已有环境变量）。
- Provider：OpenAI 格式（含 `thinking_format`、`replay_reasoning` 与 400/422 降级，Invariant 5）、DeepSeek 官方 API、Anthropic（`budget_tokens`、`signature` 往返）、Gemini。
- `transform_messages`（跨 provider 回放：id 规范化、思考降级、去图片）。
- 验收：`tests/conformance/providers/` 的向量全过。

### M2.2 权限与工具契约

- `ask` / `always-approve`：按 `ToolAnnotations` 决定是否发 `session/request_permission`（Invariant 8）。
- `tool_call` / `tool_call_update` 投影，`edit` 的 `diff` 块（`oldText` / `newText`）。
- 验收：`test_acp_stdio_tools.py` 的 `ask` 与 `always-approve` 部分；`tests/conformance/coding_tools/`。

### M2.3 Harness 其余部分

- Compaction、`thinking_level_change` / `model_change` 的保存与恢复、X9 steer、X10 `/btw`、X11 单写者锁（Invariant 10）、Project Trust（Invariant 9）、Skills、系统提示词（`AGENTS.md` / `CLAUDE.md`）。

### M2.4 Auto 与 MCP

- `zycode-safety`：Auto 规则与 fail-closed 模型步骤（Invariants 9b–9d），过 `tests/conformance/auto_mode/` 的语料。
- `zycode-mcp`：stdio / HTTP / SSE 客户端，延迟暴露。

### M2.5 Daemon 接入与对比门禁

- `zycode-daemon` 加 `engine = "python" | "rust"`。
- 按 §4.1 预锁定阈值产出对比报告（RM-5）。`workflow` 与 Python `codemode` 不在 v1 范围，在报告里单列（RM-4）。

## 4. 不在 v1 的范围

- `workflow`（`pi-dynamic-workflows`）：留在 `pi-python`（RM-4）。
- `codemode`：D4 没有定（QuickJS / Starlark / Python Sidecar），M2.4 之前不做。
- TUI 进程内直连：等 D6。

## 5. 运行

```bash
cd crates && cargo build -p zycode-acp --release
PI_ACP_CONTRACT_COMMAND="$PWD/target/release/pi-rust" \
  ../.venv/bin/python -m pytest ../packages/pi-agent-cli/tests/test_acp_stdio_contract.py -q
```

`pi-rust` 读 `PI_USE_MOCK=1`：此时所有模型都用 `mock`，不联网。

## 6. 与 Python 的差异记录

| # | 位置 | 差异 | 状态 |
|---|---|---|---|
| — | — | 暂无 | — |

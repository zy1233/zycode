# Handoff：用真实模型检查 `pi-rust`（2026-12-03）

本文给一个 **Claude Code（Code 模式）新会话**用。你在那个会话里的任务是：用真实模型跑 `scripts/pi_rust_real_check.py`，按结果修 `pi-rust` 的错误，并把结果写进计划文档。

## 1. 背景

- 分支：`feat/pi-rust-v1`（从 PR #159 的 head 切出；PR #159 还没合并）。
- `pi-rust` 是 `pi-python` 的 Rust 移植，以 stdio ACP agent 的形式交付（二进制 `pi-rust`，crate `crates/zycode-{core,llm,tools,harness,acp}`）。
- 计划与差异记录：`docs/specs/2026-12-03-pi-rust-v1-plan.md`（§3 里程碑，§6 与 Python 的差异）。先读它和根目录的 `AGENTS.md`。
- 已经验证过的：`cargo fmt`、`clippy -D warnings`、workspace 全部测试；ACP 契约测试 13/13；JSONL v3 夹具；与 Python agent 互读会话；每种 provider 格式都用假服务器测过。
- **还没有验证的：真实模型。** 上一个会话（claude.ai 项目会话）的网络白名单不放行 `openrouter.ai`，用户也改不了那个会话的环境，所以交给你。

## 2. 用户要先做的环境设置

在 claude.ai/code 新建会话前，选用户自己的云环境，并做以下两项之一：

- **推荐：网络密钥。** 环境设置 → **Network secrets** → **Add secret**：
  - Allowed websites：`openrouter.ai`
  - Custom headers：Header name `Authorization`，Prefix `Bearer`，Value 填 OpenRouter key。

  key 不会进入会话；代理只在发往 `openrouter.ai` 的请求上加这个头。此时会话里的 `OPENROUTER_API_KEY` 为空。
- **或者：环境变量。** Network access 设为 Full（或在 Limited 的 Allowed domains 加 `openrouter.ai`），并在 Environment variables 加 `OPENROUTER_API_KEY=...`。脚本允许每一个工具调用，所以模型可以用 `bash`（例如 `printenv`）读出这个变量，并把它写进对话、ACP 日志与会话文件。用这个方式时，用额度小的 key，并在运行后作废它。

建议在 OpenRouter 后台给这个 key 设一个额度上限。一次完整运行（两个 agent，5 个任务）大约发 15 到 25 次请求；用 mini 级别的模型，花费在几美分以内。

## 3. 会话里的步骤

### 3.1 准备

```bash
git fetch origin feat/pi-rust-v1 && git checkout feat/pi-rust-v1
uv venv --python 3.12 .venv
uv pip install --python .venv -e . -e ./packages/pi-agent-harness -e ./packages/pi-agent-cli
cargo build --manifest-path crates/Cargo.toml -p zycode-acp
```

### 3.2 先跑自检（不用 key，不连网）

```bash
.venv/bin/python scripts/pi_rust_real_check.py --self-test
```

它用脚本内置的假模型跑完全部任务。10 行都必须是 `PASS`。如果这里失败，问题在环境或脚本，不在模型；先修好再往下走。

### 3.3 确认网络和 key

```bash
curl -sS -o /dev/null -w "%{http_code}\n" https://openrouter.ai/api/v1/models
```

- `200`：网络通。
- 代理返回 403：环境没有放行 `openrouter.ai`。停下，告诉用户检查第 2 节的设置。

用网络密钥时，`OPENROUTER_API_KEY` 是空的：

- `pi-rust` 不发 `Authorization` 头，由代理加上。
- Python agent（LangChain）必须有一个值才能启动，所以脚本给它一个占位值 `key-added-by-proxy`。代理会不会替换已有的 `Authorization` 头，没有验证过。如果只有 Python 一侧报 401，就是这个原因。这时用 `--agent pi-rust` 只测 `pi-rust`，或改用环境变量的方式。把观察到的结果记下来。

### 3.4 正式运行

每次运行会输出一个报告文件夹（在系统临时目录下，不在仓库里），里面有 `report.md`、`report.json` 和每次运行的 ACP 原始流量。

1. **基础运行**（思考关闭，两个 agent，全部任务）：

   ```bash
   .venv/bin/python scripts/pi_rust_real_check.py --model openai/gpt-4.1-mini
   ```

2. **思考打开**：选一个支持推理和工具调用的模型，`--thinking high`。先用 `GET https://openrouter.ai/api/v1/models` 确认模型 id 现在还存在。可选的例子：`deepseek/deepseek-r1`、`anthropic/claude-sonnet-4.5`、`google/gemini-2.5-flash`。

   ```bash
   .venv/bin/python scripts/pi_rust_real_check.py --model <id> --thinking high
   ```

   报告的 `thought chars` 一栏显示有没有收到思考内容。`pi-rust` 对 OpenAI 格式发 `reasoning_effort`，读响应里的 `reasoning_content` 或 `reasoning` 字段。OpenRouter 对这两点的处理没有验证过，所以这一栏是要记录的观察结果，不是通过条件。

3. **重复一次**：真实模型的回答每次不同。某个任务失败时，用同一模型再跑一次这个任务（`--tasks tools` 等），再下结论。

任务说明见脚本开头的 docstring（`tools`、`edit`、`resume`、`cancel`、`cross`）。

### 3.5 怎样判断失败

| 情况 | 结论 | 做法 |
|---|---|---|
| 两个 agent 在同一项检查上都失败 | 模型行为或任务措辞的问题，不是移植问题 | 换模型重跑；若仍失败，在报告里写明，不改代码 |
| 只有 `pi-rust` 失败 | `pi-rust` 的错误 | 修（见 3.6） |
| 只有 Python 失败 | Python agent 或 LangChain 的问题 | 记录；不在本分支修 Python |
| `cross` 失败 | 会话格式不兼容 | 对比两边写的 JSONL 行；修 `pi-rust`，除非错在 Python 一侧 |

ACP 原始流量在报告文件夹的 `*.acp.log` 里；对比同一任务的 `pi-rust-*` 与 `python-*` 两份日志，通常能直接看出差别。

### 3.6 修 `pi-rust` 的错误

- 先用假服务器写一个能复现的测试（`crates/zycode-llm/tests/` 或 `crates/zycode-acp/tests/stdio_tools.rs` 里已有现成的假服务器写法），看它失败，再修。
- 行为以 Python 为准（根目录 `AGENTS.md`：faithful port）。有意的差异写进计划 §6。
- 修完后必须全部通过：

  ```bash
  cd crates && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
  cd .. && PI_ACP_CONTRACT_COMMAND="$PWD/crates/target/debug/pi-rust" .venv/bin/python -m pytest packages/pi-agent-cli/tests/test_acp_stdio_contract.py -q
  .venv/bin/python scripts/pi_rust_real_check.py --self-test
  ```

### 3.7 记录结果

在 `docs/specs/2026-12-03-pi-rust-v1-plan.md` 的 M2.1 下加一张"真实模型检查"表：日期、commit、模型 id、思考级别、每个 agent 每个任务的 PASS/FAIL、`thought chars`，以及观察结果（例如 OpenRouter 是否流式返回思考内容、网络密钥对 Python 占位 key 是否有效）。勾掉 M2.1 的"真实模型的端到端检查"一项。

不要提交：报告文件夹、ACP 日志、任何 key 或 key 的片段。报告里的 key 指纹（sha256 前 8 位）也不要写进仓库。

### 3.8 提交

- 只提交到 `feat/pi-rust-v1`，不合并到 `main`。开不开 PR，先问用户。
- commit message 末尾保留会话给出的署名行。
- 推送：`git -c push.negotiate=true push`。

## 4. 不在本次范围

- 原生 Anthropic API 与原生 Gemini API：需要各自厂商的 key。脚本支持 `--provider anthropic|google_genai --key-env ...`（见脚本 docstring）。用户如果给了这些 key，可以用同样的方法跑；Python 一侧还要装 `langchain-anthropic` 或 `langchain-google-genai`。
- M2.1 其余项目（DeepSeek 官方 API 的思考开关与 `reasoning_content` 回放、结构化输出）：等真实模型检查有结果后再做。
- Windows 和 macOS：靠 CI（`crates-ci.yml` 在 PR 上运行）。

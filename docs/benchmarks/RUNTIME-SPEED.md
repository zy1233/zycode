# 运行速度调查：能否把运行速度也提高 100 倍

日期：2026-12-08。基线：`9d5b06c`（1.4.0，含 PR #168）。对象：ACP agent（`python -m pi_agent_cli`）及其下层（harness、loop、LangChain adapter）。

PR #168 使启动更快（lazy import、`--onedir`、daemon warm standby）。本文回答一个问题：运行阶段（`session/prompt`）能否也快 100 倍？

## 1. 结论

1. 端到端不能快 100 倍。在一个真实的编码任务中，LLM 阶段占 wall time 的 97.8–99.2%。
2. agent 自己的时间很少。第一个 prompt：agent CPU 加工具时间占 10–12%，主要是约 1 s 的延迟 import。后面的 prompt：约 5%。
3. 所以，即使 agent 和工具的时间都变为零，第一个 prompt 最多快 1.11–1.14 倍，后面的 prompt 最多快约 1.05 倍（Amdahl 定律）。
4. agent 内部的一些部分可以快很多。本分支的 3 个改动使长会话中每次 LLM 调用的 agent 开销降低约一半（adapter 层 55–57%，harness 层 48%），使 tool schema 的时间降为 1/13。用假 LLM 测量，每个 prompt 有 20 次 LLM 调用时，ACP prompt 时间降低约 55%。
5. 要使真实任务明显变快，必须减少 LLM 的时间：更少的 LLM 调用、更短的上下文、稳定的请求前缀（provider 的 prompt cache）、更快的模型。见第 7 节。

## 2. 测量方法

环境：Linux 容器，4 个 vCPU（Xeon 2.1 GHz），Python 3.13.18，openai 3.66.0，langchain-openai 1.8.8，langchain-core 1.9.2，pydantic 2.14.4。所有数字都是在这个环境中测得的。

使用 4 种测量：

1. **真实任务。** ACP agent 进程连接一个托管的 OpenAI 格式 endpoint（一个小而快的模型），模式为 `always-approve`。任务：一个小项目有一个 bug，agent 找到它，修复它，再运行测试（prompt 1）；然后加一个测试，再运行测试（prompt 2）。脚本用 `session/update` 的时间戳把 wall time 分为 LLM 阶段和工具阶段，并从 `/proc/<pid>/stat` 读取 agent 进程自己的 CPU 时间。
2. **假 LLM。** 本地 SSE 服务器以最快速度发送 token 和 tool call。分 4 层测量：core（loop + 脚本化的 `StreamFn`）、adapter（+ LangChain + OpenAI SDK + HTTP）、harness（+ JSONL session）、ACP 端到端。
3. **每次 LLM 调用的步骤耗时**，作为历史长度的函数（历史中有文本、tool call 和工具结果；在 session 文件中平均每条约 1.4 KB）。
4. **编码工具与原生命令的对比。**

所有脚本在 [`runtime-speed/`](runtime-speed/) 中，见第 9 节。

## 3. 真实任务：时间去了哪里

LLM 阶段从 prompt（或上一批工具的结束）开始，到下一个 `tool_call` 或 turn 结束为止。它也包括 agent 在每次请求前后的工作。所以 agent CPU 与 LLM 阶段重叠。

| 基线代码 | prompt 1（新进程，3 次） | prompt 2（2 次） |
|---|---|---|
| wall time | 10.28–12.08 s | 3.50–3.65 s |
| LLM 阶段占比 | 98.6–99.2% | 97.8–98.0% |
| 工具阶段 | 0.09–0.15 s | 0.07–0.09 s |
| agent CPU | 1.09–1.19 s（9.3–10.7%） | 0.10 s（2.7–2.9%） |
| LLM 调用 / 工具调用 | 6 / 7–8 | 3 / 2 |
| agent CPU + 工具阶段 | 10.1–12.1% | 4.9–5.2% |
| 去掉这些后的加速上限 | 1.11–1.14 倍 | 1.05 倍 |

一次 LLM 调用约 1.1–2 s。所有工具调用合计 0.07–0.15 s。agent 的 CPU 时间约为每次 LLM 调用 30 ms（prompt 2）。

## 4. agent 自己的开销（假 LLM，基线代码）

### 4.1 每次 LLM 调用

agent 在每次 LLM 调用前，把整个历史转换一次。每一步的耗时（ms，取最好值）：

| 历史消息数 | session context | transform | 转为 LangChain | LangChain payload | OpenAI SDK 遍历 | JSON 编码 | 合计 |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 0.00 | 0.00 | 0.01 | 0.02 | 0.46 | 0.02 | 0.50 |
| 100 | 0.38 | 0.18 | 0.68 | 4.20 | 12.29 | 0.32 | 18.04 |
| 300 | 1.48 | 0.47 | 2.07 | 15.99 | 34.23 | 0.61 | 54.84 |
| 1,000 | 3.70 | 1.89 | 5.88 | 40.87 | 162.20 | 2.77 | 217.31 |
| 3,000 | 15.27 | 12.46 | 33.20 | 147.70 | 444.39 | 10.95 | 663.97 |

最大的一步是 OpenAI SDK 的请求遍历（`openai._utils._transform`），占 62–75%。SDK 在每次请求前，按 API 的 TypedDict 类型遍历整个请求体。对每条消息，它尝试 message union 的每个成员。chat completions 的 messages 和 tools 中没有需要改名或格式化的 key，所以这次遍历不改变任何值。JSON 编码只占 1.3–1.8%。

另外，adapter 在每次调用时为每个工具重新生成 pydantic JSON schema：7 个内置工具约 1.2 ms。

### 4.2 每个 token

| 层 | 2,000 个 token | 每个 token |
|---|---:|---:|
| core（无 LangChain） | 56 ms | 28 µs |
| adapter | 375 ms | 187 µs |
| ACP 端到端（第 2–4 个 prompt） | 0.49–0.58 s | 243–290 µs |

adapter 中最大的部分：SDK 为每个 chunk 构造 pydantic 对象，LangChain 再用 `model_dump()` 把它转回 dict（profile 中约 42%）。另一部分是每个 delta 的两次 deep copy（adapter 一次，loop 一次）。

这个开销不改变 wall time。187 µs/token 等于每秒约 5,000 个 token。真实 LLM 输出 token 的速度低很多。agent 处理一个 chunk 的时间短于下一个 chunk 到达的时间。这个开销只增加 CPU 用量。

### 4.3 第一个 prompt

PR #168 把 LLM SDK 的 import 推迟到第一次 LLM 调用。在 `initialize` 和 `session/new` 之后，第一个 prompt 还要付出：

- import adapter：70–96 ms；
- 第一个 chat model（import `langchain_openai` 和 `openai`，构造 client）：767–973 ms；
- 合计 0.84–1.07 s（3 次测量）。

用假 LLM 时（每个 prompt 2,000 个 token），ACP 第一个 prompt 用 1.28–1.52 s，后面的 prompt 用 0.37–0.58 s。

`test_startup_imports.py` 把这个行为定为设计契约：`initialize` 和 `session/new` 之后，这些模块不能在 `sys.modules` 中。

### 4.4 编码工具

| 操作（本仓库） | 工具 | 原生命令 |
|---|---:|---:|
| grep `def main` | 9.5 ms | 19.2 ms（`rg -n`） |
| find `**/*.py` | 10.8 ms | 10.1 ms（`rg --files`） |
| ls `.` | 0.4 ms | — |
| read `README.md` | 0.2 ms | — |
| bash `echo hi` | 22.1 ms | 2.0 ms |

bash 工具有一个约 20 ms 的下限。原因：`wait_exit` 每 20 ms 查询一次 `proc.returncode`。

## 5. 本分支的改动

1. **SDK pass-through**（`pi_agent_core/adapters/sdk_passthrough.py`，新文件）。在调用 SDK 前，把 messages 和 tools 移入 `extra_body`，原位置留一个空列表。SDK 把 `extra_body` 原样合并到请求体，并在原位置替换同名 key 的值。所以请求体的字节相同，SDK 的遍历只看到空列表。`resolve_chat_model` 对 `openai` 和 `deepseek` 两个 provider 分支使用它。只包装 `create` 和 `with_raw_response.create`。structured output 的 beta 路径不变。
2. **tool schema 缓存**（`langchain_convert.agent_tool_to_lc_schema`）。每个 pydantic 类只生成一次 schema。每次调用得到一份 deep copy，所以调用者改变它不影响下一次请求。
3. **shallow snapshot**（`agent_loop.py`、`langchain_stream.py`）。每个 delta 的事件使用 shallow copy。loop 的做法与 `agent-loop.ts` 的 `{ ...partialMessage }` 相同。adapter 从不原地改变 content block、列表或 usage：每个 delta 放入一个新的 block 列表。所以 shallow copy 不会被后面的 delta 改变。done 和 error 事件以及 `on_response` hook 仍使用 deep copy。

新测试：

- `test_sdk_passthrough.py`：经过与不经过 pass-through 的请求体逐字节相同（openai 和 deepseek，`create` 和 `with_raw_response`）；SDK 遍历只看到空列表；`extra_body` 的规则；`resolve_chat_model` 包装两个 client 且只包装一次。
- `test_convert.py`：schema 每个类只生成一次，每次调用得到自己的副本。
- `test_langchain_stream.py`：adapter 和 loop 的每个事件都保持它当时的文本。

变异检查（已运行）：把 `tools` key 移到请求体末尾，字节测试失败；把 snapshot 改为发送 live object，snapshot 测试失败。

完整测试（Linux，Python 3.13）：7,334 passed，22 skipped，35 deselected（`real_llm` 等标记）。`ruff check .` 和 `ruff format --check .` 通过。

## 6. 测量结果

基线 `9d5b06c` 与本分支对比，假 LLM，取最好值：

| 测量 | 基线 | 本分支 | 倍数 |
|---|---:|---:|---:|
| adapter：一次调用，1,000 条历史 | 216 ms | 93 ms | 2.3 |
| adapter：一次调用，3,000 条历史 | 711 ms | 316 ms | 2.25 |
| adapter：流式 2,000 个 token | 375 ms | 313 ms | 1.2 |
| harness：20 个工具 turn | 477 ms | 226 ms | 2.1 |
| harness：一次调用，1,000 条历史 | 227 ms | 118 ms | 1.9 |
| ACP：第 2–4 个 prompt，每个 20 个工具 turn | 0.85–1.07 s | 0.39–0.48 s | 约 2.2 |
| ACP：第 2–4 个 prompt，每个 2,000 个 token | 0.49–0.58 s | 0.37–0.41 s | 约 1.3 |
| tool schema：7 个工具，每次调用 | 1.155 ms | 0.088 ms | 13 |

真实任务（同一个 endpoint，本分支，2 次）：两次都修好了 bug，prompt 2 的测试都通过。prompt 1：wall 10.17–12.32 s，agent CPU 9.5–10.5%。prompt 2：wall 4.58–5.47 s，agent CPU 1.8%。wall time 的差别小于 LLM 自身的波动（prompt 2 的 LLM 调用数为 3–4 次）。所以本文不声称真实任务的 wall time 有改善。

实验，未提交：bash `wait_exit` 的轮询从 1 ms 开始，每次加倍，最多 20 ms：

| 命令 | 原生 | 工具（现在） | 工具（退避轮询） |
|---|---:|---:|---:|
| `echo hi` | 1.5 ms | 21.6 ms | 1.8 ms |
| `git --version` | 2.6 ms | 21.6 ms | 4.2 ms |
| `python3 -c pass` | 11.7 ms | 21.4 ms | 16.9 ms |

## 7. 建议，按对 wall time 的影响排序

### 7.1 LLM 侧（影响最大）

1. **减少 LLM 调用。** prompt 1 用了 6–7 次 LLM 调用，每次 1.1–2 s。去掉一次调用，就省去一次首 token 延迟和一次输出时间。方法：让模型在一个 turn 中发出多个相互独立的 tool call（harness 已能并行执行它们；Auto 模式按设计逐个执行），在 system prompt 中要求批量读取。未测量。
2. **使请求前缀稳定**（provider 的 prompt cache）。`transform.normalize_tool_call_ids` 给一些 tool call id（例如 `chatcmpl-tool-…`、`functions.read:0`、`tool_0`）加一个随机后缀，每次调用的后缀都不同。所以同一段历史在每次请求中可以有不同的前缀。在测试的一条路由上，cache 命中和首 token 延迟没有变化。其他 provider 未验证。建议：用原 id 的 hash 作为后缀，使它稳定。风险低。
3. **缩短上下文。** 更早压缩，截短大的工具输出。这减少 prefill 时间。未测量。
4. **更快的模型或 provider。** 这不在 agent 的范围内。

### 7.2 agent 侧（对 wall time 影响小，对 CPU 和长会话影响大）

5. **第一个 prompt 的约 1 s import。** 只在 daemon 的 warm standby 子进程中，于空闲时在后台 import LLM SDK（例如用 daemon 设置的一个环境变量开启）。普通 ACP 客户端的启动不变，`test_startup_imports` 的契约不变。需要决定，也需要在 Windows 和 macOS 的打包 agent 上测试。
6. **bash 退避轮询。** 每个短命令约省 20 ms。这是进程相关的改动：AGENTS.md 要求在 Linux 和 Windows 上都运行测试。所以本分支没有提交它。
7. **原生 OpenAI 格式的 `StreamFn`**（对 openai 和 deepseek 不经过 LangChain）。它去掉 LangChain 的消息转换和每个 chunk 的 SDK pydantic 对象。可去掉的部分在 3,000 条历史时约 180 ms（转为 LangChain 33 ms + LangChain payload 148 ms，见 4.1）。新转换自己的耗时未测量。这与"LangChain 是 `StreamFn` 边界"的设计有关，需要决定。
8. **增量构造请求。** 按消息对象缓存转换结果，使每次调用的开销与新消息数成正比，而不与历史长度成正比。transform 依赖目标模型，hook 可以替换上下文，所以实现复杂。未测量。
9. **ACP delta 合并。** 把一个短时间窗（例如 16 ms）内的文本 delta 合并为一个 `session/update`。这减少 JSON-RPC 通知数，但改变线上时序（仍是标准 ACP）。需要决定。未测量。
10. **session context 缓存。** `build_session_context` 每个 turn 重新验证每条消息（1,000 条时 3.7 ms，3,000 条时 15 ms）。影响小。

## 8. 风险与未验证的内容

风险：

- pass-through 依赖两个私有细节：LangChain 调用 `async_client.create`（或 `with_raw_response.create`）；SDK 用 `{**body, **extra_body}` 合并请求体。`test_sdk_passthrough.py` 固定这两点。如果以后的 SDK 版本给 message 的某个 key 加上改名或格式化，pass-through 会跳过它；字节测试会发现这个差别（前提是测试输入包含这个 key）。
- shallow copy：如果第三方 `StreamFn` 原地改变 content block，较早的 `message_update.message` 会显示后来的文本（与 TS 相同）。本仓库的 `StreamFn` 都发送副本。
- schema 缓存：如果一个 pydantic 类的 schema 在运行时改变，缓存保留第一次的 schema（按类缓存，最多 512 个类）。

未验证：

- Windows、macOS、打包的 agent（PyInstaller one-folder）。
- 3.13 以外的 Python 版本（CI 的矩阵会运行它们）。
- 其他 provider 和其他 endpoint 的 prompt cache 行为。
- 第 7 节中标为"未测量"的建议。

## 9. 复现

先安装开发环境（见 `AGENTS.md` 的 Commands 一节）。然后：

```bash
python docs/benchmarks/runtime-speed/bench_percall.py history=0,100,300,1000,3000
python docs/benchmarks/runtime-speed/bench_inproc.py adapter history history=1000
python docs/benchmarks/runtime-speed/bench_acp.py tools tool_turns=20 prompts=4
python docs/benchmarks/runtime-speed/bench_tools.py .
python docs/benchmarks/runtime-speed/bench_bash_poll.py
```

对比基线与本分支：

```bash
git worktree add --detach /tmp/pi-base 9d5b06c
PYTHON=.venv/bin/python docs/benchmarks/runtime-speed/compare.sh /tmp/pi-base /tmp/compare.jsonl
```

真实 endpoint（需要你自己的 endpoint 和 key；key 放在 `BENCH_LLM_KEY` 中）：

```bash
python docs/benchmarks/runtime-speed/bench_real.py model=<id> base_url=<url> runs=2 prompts=2
python docs/benchmarks/runtime-speed/bench_cache.py model=<id> base_url=<url> trials=3
```

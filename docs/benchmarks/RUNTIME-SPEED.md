# 运行速度调查：能否把运行速度也提高 100 倍

日期：2026-12-08。基线：`9d5b06c`（1.4.0，含 PR #168）。对象：ACP agent（`python -m pi_agent_cli`）及其下层（harness、loop、LangChain adapter）。

PR #168 使启动更快（lazy import、`--onedir`、daemon warm standby）。本文回答一个问题：运行阶段（`session/prompt`）能否也快 100 倍？

## 1. 结论

1. 端到端不能快 100 倍。在一个真实的编码任务中，LLM 阶段占 wall time 的 97.8–99.2%。
2. agent 自己的时间很少。第一个 prompt：agent CPU 加工具时间占 10–12%，主要是约 1 s 的延迟 import。后面的 prompt：约 5%。
3. 所以，即使 agent 和工具的时间都变为零，第一个 prompt 最多快 1.11–1.14 倍，后面的 prompt 最多快约 1.05 倍（Amdahl 定律）。
4. agent 内部的一些部分可以快很多。本分支的 3 个改动使长会话中每次 LLM 调用的 agent 开销降低约一半（adapter 层 55–57%，harness 层 48%），使 tool schema 的时间降为 1/13。用假 LLM 测量，每个 prompt 有 20 次 LLM 调用时，ACP prompt 时间降低约 55%。
5. 要使真实任务明显变快，必须减少 LLM 的时间：更少的 LLM 调用、更短的上下文、稳定的请求前缀（provider 的 prompt cache）、更快的模型。见第 7 节。
6. 第二轮（第 10 节）做了第 7 节的 7.1.1–7.1.3 和 7.2.5–7.2.7。最大的一项：openai 和 deepseek 的请求不再经过 LangChain 消息（7.2.7）。用假 LLM 与基线比较，1,000 条历史时每次 LLM 调用的 agent 时间（adapter 层）从 271 ms 降到 21 ms（13 倍），2,000 个 token 的流从 477 ms 降到 112 ms（4.3 倍）。第 1–3 条不变：真实任务的 wall time 主要是 LLM 的时间。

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

实验（第一轮未提交；第二轮已提交，见 10.6）：bash `wait_exit` 的轮询从 1 ms 开始，每次加倍，最多 20 ms：

| 命令 | 原生 | 工具（现在） | 工具（退避轮询） |
|---|---:|---:|---:|
| `echo hi` | 1.5 ms | 21.6 ms | 1.8 ms |
| `git --version` | 2.6 ms | 21.6 ms | 4.2 ms |
| `python3 -c pass` | 11.7 ms | 21.4 ms | 16.9 ms |

## 7. 建议，按对 wall time 的影响排序

### 7.1 LLM 侧（影响最大）

1. **减少 LLM 调用。** prompt 1 用了 6–7 次 LLM 调用，每次 1.1–2 s。去掉一次调用，就省去一次首 token 延迟和一次输出时间。方法：让模型在一个 turn 中发出多个相互独立的 tool call（harness 已能并行执行它们；Auto 模式按设计逐个执行），在 system prompt 中要求批量读取。未测量。**第二轮：** 已做，测量看不出差别，见 10.2。
2. **使请求前缀稳定**（provider 的 prompt cache）。`transform.normalize_tool_call_ids` 给一些 tool call id（例如 `chatcmpl-tool-…`、`functions.read:0`、`tool_0`）加一个随机后缀，每次调用的后缀都不同。所以同一段历史在每次请求中可以有不同的前缀。在测试的一条路由上，cache 命中和首 token 延迟没有变化。其他 provider 未验证。建议：用原 id 的 hash 作为后缀，使它稳定。风险低。**第二轮：** 已做，见 10.3。
3. **缩短上下文。** 更早压缩，截短大的工具输出。这减少 prefill 时间。未测量。**第二轮：** 更早压缩已做（Claude Code 的默认阈值），见 10.4；截短工具输出未做（用户决定）。
4. **更快的模型或 provider。** 这不在 agent 的范围内。

### 7.2 agent 侧（对 wall time 影响小，对 CPU 和长会话影响大）

5. **第一个 prompt 的约 1 s import。** 只在 daemon 的 warm standby 子进程中，于空闲时在后台 import LLM SDK（例如用 daemon 设置的一个环境变量开启）。普通 ACP 客户端的启动不变，`test_startup_imports` 的契约不变。需要决定，也需要在 Windows 和 macOS 的打包 agent 上测试。**第二轮：** 已做，见 10.5。
6. **bash 退避轮询。** 每个短命令约省 20 ms。这是进程相关的改动：AGENTS.md 要求在 Linux 和 Windows 上都运行测试。所以本分支没有提交它。**第二轮：** 已做，只在 Linux 上验证，见 10.6。
7. **原生 OpenAI 格式的 `StreamFn`**（对 openai 和 deepseek 不经过 LangChain）。它去掉 LangChain 的消息转换和每个 chunk 的 SDK pydantic 对象。可去掉的部分在 3,000 条历史时约 180 ms（转为 LangChain 33 ms + LangChain payload 148 ms，见 4.1）。新转换自己的耗时未测量。这与"LangChain 是 `StreamFn` 边界"的设计有关，需要决定。**第二轮：** 已做，见 10.7。
8. **增量构造请求。** 按消息对象缓存转换结果，使每次调用的开销与新消息数成正比，而不与历史长度成正比。transform 依赖目标模型，hook 可以替换上下文，所以实现复杂。未测量。**第二轮：** 以后再定。
9. **ACP delta 合并。** 把一个短时间窗（例如 16 ms）内的文本 delta 合并为一个 `session/update`。这减少 JSON-RPC 通知数，但改变线上时序（仍是标准 ACP）。需要决定。未测量。**第二轮：** 以后再定。
10. **session context 缓存。** `build_session_context` 每个 turn 重新验证每条消息（1,000 条时 3.7 ms，3,000 条时 15 ms）。影响小。**第二轮：** 以后再定。

## 8. 风险与未验证的内容

风险：

- pass-through 依赖两个私有细节：LangChain 调用 `async_client.create`（或 `with_raw_response.create`）；SDK 用 `{**body, **extra_body}` 合并请求体。`test_sdk_passthrough.py` 固定这两点。如果以后的 SDK 版本给 message 的某个 key 加上改名或格式化，pass-through 会跳过它；字节测试会发现这个差别（前提是测试输入包含这个 key）。
- shallow copy：如果第三方 `StreamFn` 原地改变 content block，较早的 `message_update.message` 会显示后来的文本（与 TS 相同）。本仓库的 `StreamFn` 都发送副本。
- schema 缓存：如果一个 pydantic 类的 schema 在运行时改变，缓存保留第一次的 schema（按类缓存，最多 512 个类）。
- 原生路径（10.7）用 LangChain 的私有函数和方法：`_get_request_payload`、`_use_responses_api`、`_should_stream_usage`、`_create_usage_metadata`、`_handle_openai_bad_request`、`_handle_openai_api_error`，以及 `_client_utils` 的两个超时函数。`test_langchain_private_api.py` 固定它们。如果 import 失败，请求走 LangChain 路径。如果它们的行为改变，字节测试和事件测试会发现差别（前提是测试输入包含这个情况）。
- 原生路径不调用 LangChain 的 callback。LangSmith tracing 打开时，请求走 LangChain 路径；其他 callback 收不到这两个 provider 的请求。本仓库不使用其他 callback。

未验证：

- Windows、macOS、打包的 agent（PyInstaller one-folder）。
- 3.13 以外的 Python 版本（CI 的矩阵会运行它们）。
- 其他 provider 和其他 endpoint 的 prompt cache 行为。
- 第 7 节中标为"未测量"的建议。
- 第二轮的改动：Windows、macOS 和打包的 agent。原生路径只在一个 OpenAI 格式 endpoint 上用真实 API 测试过。

## 9. 复现

先安装开发环境（见 `AGENTS.md` 的 Commands 一节）。然后：

```bash
python docs/benchmarks/runtime-speed/bench_percall.py history=0,100,300,1000,3000
python docs/benchmarks/runtime-speed/bench_inproc.py adapter history history=1000
python docs/benchmarks/runtime-speed/bench_acp.py tools tool_turns=20 prompts=4
python docs/benchmarks/runtime-speed/bench_tools.py .
python docs/benchmarks/runtime-speed/bench_bash_poll.py
```

对比原生路径与 LangChain 路径（同一 checkout；`bench_acp.py` 的 `langchain=1` 给 agent 设置 `PI_LANGCHAIN_STREAM=1`）：

```bash
PI_LANGCHAIN_STREAM=1 python docs/benchmarks/runtime-speed/bench_inproc.py adapter history history=1000
python docs/benchmarks/runtime-speed/bench_inproc.py adapter history history=1000
python docs/benchmarks/runtime-speed/bench_acp.py stream tokens=2000 prompts=4 langchain=1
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

## 10. 第二轮（2026-12-08）

决定：

- 已定，做 7.1.1、7.1.2 和 7.1.3；7.1.3 用 Claude Code 的默认压缩阈值（用户，2026-12-08）。
- 已定，先不截短工具输出（用户，2026-12-08）。
- 已定，7.2 先做第 5、6、7 项；第 8、9、10 项以后再定（用户，2026-12-08）。

### 10.1 结果

假 LLM，取最好值。两组运行，在同一个环境中先后运行。第一组：基线 `9d5b06c` 与本轮交替运行（左边三列）。第二组：第一轮的路径（本 checkout 加 `PI_LANGCHAIN_STREAM=1`）与本轮交替运行（右边三列）。每个倍数只比较同一组中的两个值。这个环境的绝对值与第 6 节的不同（例如基线在 1,000 条历史时为 271 ms，第 6 节为 216 ms），所以只在同一组中比较。

| 测量 | 基线 `9d5b06c` | 本轮 | 倍数 | 第一轮的路径 | 本轮 | 倍数 |
|---|---:|---:|---:|---:|---:|---:|
| adapter：一次调用，1,000 条历史 | 271 ms | 21 ms | 13.0 | 117 ms | 22 ms | 5.4 |
| adapter：一次调用，3,000 条历史 | 781 ms | 50 ms | 15.5 | 275 ms | 53 ms | 5.2 |
| adapter：流式 2,000 个 token | 477 ms | 112 ms | 4.3 | 369 ms | 119 ms | 3.1 |
| harness：20 个工具 turn | 393 ms | 164 ms | 2.4 | 344 ms | 177 ms | 1.9 |
| harness：一次调用，1,000 条历史 | 306 ms | 39 ms | 7.9 | 121 ms | 44 ms | 2.7 |
| ACP：第 2–4 个 prompt，每个 2,000 个 token | 0.59–0.69 s | 0.24–0.27 s | 约 2.5 | 0.49–0.63 s | 0.25–0.26 s | 约 2.2 |
| ACP：第 2–4 个 prompt，每个 20 个工具 turn | 0.72–1.18 s | 0.27–0.33 s | 约 3.2 | 0.44–0.61 s | 0.27–0.32 s | 约 1.8 |

两条路径的事件数、`message_update` 数和 session 文件的字节数相同。

真实任务的结论（第 1 节）不变：LLM 阶段占 wall time 的 97.8–99.2%。本轮主要降低长会话和长输出中 agent 的 CPU 时间。

### 10.2 7.1.1：在一个响应中发出多个独立的 tool call

改动（`3a9bfa8`）：agent 有工具时，system prompt 有一条新的指引（`pi-agent-cli` 和 `pi-rust`）：相互独立的 tool call 放在同一个响应中。Claude Code 对它的模型有同样的要求。

结果：用 `bench_real.py` 的任务，一个 OpenAI 格式 endpoint 上的一个模型，有指引和没有指引各运行 8 次。第一个 prompt 的 LLM 调用数平均为 6.5 次（有指引）和 6.9 次（没有指引），差别在波动范围内；有工具的响应平均有 1.4 个 tool call，两组相同。测量看不出差别。这个模型本来就把独立的读取放在一个响应中，它的其他调用需要前一个调用的结果。其他模型未测量。

### 10.3 7.1.2：稳定的 tool-call id

改动（`ea6c19b`）：对另一种格式的 tool-call id（例如 `chatcmpl-tool-…`、`functions.read:0`、`tool_0`），新后缀由原 id 得出（SHA-256 的 24 个十六进制字符），不再是随机的。所以同一段历史在每个请求中有相同的前缀，provider 的 prompt cache 可以使用它。

结果：未测量 cache 命中的变化。第 7.1 节的测量中，测试的那条路由在随机后缀和稳定后缀之间没有差别。其他 provider 未验证。

### 10.4 7.1.3：在 Claude Code 开始压缩的位置压缩

改动（`ea6c19b`，`pi-agent-cli`）：`auto_compact` 打开时，上下文大于"压缩窗口 − 33,000 token"时压缩（为回答留 20,000 token，加 13,000 token 的缓冲）。压缩窗口是模型的窗口，但最多 400,000 token；`agent.toml` 的新 key `auto_compact_window` 改变这个上限（Claude Code：`CLAUDE_CODE_AUTO_COMPACT_WINDOW`）。

| 模型窗口 | 以前 | 现在 |
|---:|---:|---:|
| 200,000 | 183,616 | 167,000 |
| 1,000,000 | 983,616 | 367,000 |
| 无 `context_window`（占位值 128,000） | 111,616 | 96,000 |

小窗口仍保留四分之一空闲，与以前相同。harness 的默认值仍是 pi 的默认值。

来源（公开资料）：Claude Code 文档 [env-vars](https://code.claude.com/docs/en/env-vars) 和 [model-config](https://code.claude.com/docs/en/model-config)；[anthropics/claude-code#31806](https://github.com/anthropics/claude-code/issues/31806)；[agentsroom.dev 的文章](https://agentsroom.dev/blog/claude-code-auto-compact-threshold)。

结果：这一项改变压缩的位置，不改变每次调用的速度。更早压缩使后面每次调用的上下文更短，所以 prefill 更快、更便宜。真实任务的效果未测量。截短工具输出未做（见上面的决定）。

### 10.5 7.2.5：warm standby 在等待时 import LLM SDK

改动（`d959ecc`）：daemon 只给它的 warm standby agent 设置 `ZYCODE_WARM_STANDBY=1`。这个 agent 在 `initialize` 之后，在后台线程中 import LangChain adapter 和它的 provider 的 chat model 类。用其他方式启动的 agent 不变，`test_startup_imports` 的契约不变。

结果（假 LLM）：standby 启动 3 秒后打开的 session，第一个 prompt 用 0.11 s，以前用 0.82 s。立即打开的 session 在第一个 prompt 时等 import 的剩余部分，与以前相同。Windows、macOS 和打包的 agent 未验证。

### 10.6 7.2.6：bash 退避轮询

改动（`591a8ca`）：bash 工具在 1 ms 后检查命令是否结束，然后在 2、4、8、16 ms 后检查，以后每 20 ms 检查一次。以前每 20 ms 检查一次。

结果（Linux）：`echo hi` 2.3 ms（以前 21.8 ms），`git --version` 4.5 ms（以前 21.7 ms）。长命令仍每 20 ms 检查一次。`bench_bash_poll.py` 现在比较当前的工具与旧的固定 20 ms 轮询，所以它的输出列与第 6 节的表不同。Windows 和 macOS 未验证。

### 10.7 7.2.7：openai 和 deepseek 不经过 LangChain 消息

改动（`pi_agent_core/adapters/openai_native.py`，新文件）：

- pi 消息直接转成 OpenAI 格式的 dict。然后按 LangChain 的顺序做最后的修改：o 系列模型的 `developer` 角色，`ChatDeepSeek` 的内容展平，`reasoning_content` 的回放。
- SDK 返回的每个 chunk 直接从 dict 转成 delta。以前它先变成 pydantic 对象，再 dump 为 dict，再变成 `AIMessageChunk`。
- LangChain 仍然建 SDK client，给出请求参数（对空消息列表调用 `_get_request_payload`）和工具格式（`bind_tools`），提供开流超时和 chunk 超时，映射错误，计算 usage。
- 以下情况仍走 LangChain：`PI_LANGCHAIN_STREAM=1`；LangSmith tracing 打开；没有工具的结构化输出；LangChain 会改用 Responses API 的模型；chat model 不是 `BaseChatOpenAI`，或它的 client 不是 `sdk_passthrough` 包好的 client（例如测试替身）；`on_payload` 返回的消息不是 dict。
- 契约的改变：对这两个 provider，`on_payload`（harness：`before_provider_payload`）收到的 `messages` 是 OpenAI 格式的 dict，与 pi 的 `onPayload` 相同。以前是 LangChain 消息。
- `scripts/probe_reasoning_replay.py` 的记录器以前会使请求退回 LangChain 路径。现在它记录两条路径的请求，所以它仍运行 agent 的路径。

测试（已运行）：

- `test_openai_native.py`：9 种模型设置 × 5 种回复，两条路径的请求体逐字节相同，事件和最终消息相同。参数、错误（401、404、先 503 后成功、一直 503、流中的 error 事件、坏 JSON）、连接错误、chunk 超时、abort、被拒绝的 thinking 回放：两条路径相同。消息转换的结果与 `convert_to_langchain` 加 `_get_request_payload` 的结果逐字节相同。每个 chunk 的转换与 LangChain 在 SDK 往返之后的转换相同。
- `test_langchain_private_api.py`：原生路径用的 LangChain 私有函数和方法都存在。
- 变异检查：14 种破坏（例如不做 o 系列的 `developer` 角色、不回放、忽略 hook 的替换、去掉 chunk 超时），每一种都有测试失败。
- 真实 API：`real_llm` 测试（`test_real_llm.py`、`test_real_llm_replay.py`）在一个 OpenAI 格式 endpoint 上，`openai` provider 12 passed，`deepseek` provider 10 passed。计数确认这些请求走原生路径（结构化输出的 1 个请求除外）。thinking 回放被 endpoint 接受，模型用到了它以前的 thinking。

发现的已有问题（未修改，两条路径的行为相同）：

1. langchain-openai 把 SDK 的连接错误和超时换成改名的类（`OpenAIConnectionError`、`OpenAITimeoutError`）。agent 的流级重试按类名匹配（`_RETRYABLE_EXC_NAMES`），所以不重试这两种错误。OpenAI SDK 自己的重试（默认 2 次）仍然有效。一个测试确认两条路径在这种情况下的结果相同。
2. 没有 `index` 的 tool call chunk 使 LangChain 路径出错（`None + 1`）。原生路径有同样的行为，一个测试确认两条路径的结果相同。
3. `on_payload` 返回的 `system_prompt` 不生效：hook 运行时，system prompt 已经在消息中。返回的 `messages` 生效。

这三个问题在本轮之后的改动中已修（见 CHANGELOG 的 `### Fixed`）。第 2 项同时修了 `pi-rust`：它以前把没有 `index` 的 tool call 都合并成一个。

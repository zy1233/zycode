# muse-ember-1.1 评测暴露的问题

这一份只写证据支持的结论。数据来自 4 轮（各 24 题 × 1 次，共 288 次运行，全部有效）。
四轮的总体数字见 `muse-ember-25-summary.md`。原始记录在运行机器的 `~/harness-trial/jobs/`，没有提交。

**模型和设置**：`meta/muse-ember-1.1`，只用 Meta，`--parallel 1`，zycode 1.10.0、pi 1.12.0、mcode 0.9.2。
推测的地方都写了"推测"。

**被测的 zycode 是 pi-rust**（Harbor 跑的是 `/opt/zycode/pi-rust` 的 Linux 二进制），不是 Python 版。
所以下面引用的都是 `v1.10.0` 的 `crates/` 代码。Python 版在这几处的行为相同，但不是这次跑的东西。

## 一、zycode 的优化点

### 1. 模型返回空回答时，运行悄悄结束

- 题目和轮次：`vulnerable-secret`，5 题那次和第 1 轮，zycode 和 pi 各 1 次（2 次）。
- 证据：会话记录里只有一条助手消息，`content: []`、`stopReason: "stop"`、所有 token 数为 0，然后运行结束，
  没有报错，也没有重试。同一道题的 mcode 把它判为 `EMPTY_RESPONSE`（`retryable: true`），重试 3 次后以非零退出码结束，
  并写出了错误原因。
- 代码：`v1.10.0:crates/zycode-core/src/agent_loop.rs:373`——只有 `stop_reason.is_failure()` 才算失败；
  `:390` 取出工具调用，空列表就让 `has_more_tool_calls = false`，循环随即结束。
  一条 `stop_reason: Stop`、正文为空、没有工具调用的消息，两道关卡都不拦。
- 原因：**zycode**（回合判定）。模型或服务商那一端也有问题（200 却没有正文，推测是安全过滤），
  但"空回答当作正常结束"是 agent 这一侧可以改的。
- 建议：一条既没有正文、也没有工具调用的助手消息，不应当算作完成。应当报错或重试一次。pi 也是这样，
  所以这是从 TS 版带过来的行为；改动要同时改契约测试。

### 2. 没有配置搜索服务时，仍然把 `web_search` 交给模型

- 题目和轮次：`dna-insert` zycode 第 1、2 轮；`tune-mjcf` zycode 第 2 轮。两轮一共 4 次 `web_search` 调用，
  全部返回 "No search provider configured"。模型随后改用 curl 查 DuckDuckGo 和 Bing（也没有拿到有用内容）。
- 代码：`v1.10.0:crates/zycode-web/src/lib.rs:22` 的 `web_tools()` 无条件注册 `WebSearchTool`；
  pi-rust 把这两个 web 工具**内置**（不像 Python 版要装扩展），所以总是交给模型。
  `crates/zycode-web/src/search.rs:33` 的 `NO_PROVIDER` 只在调用时返回
  "No search provider configured."（环境里没有 `BRAVE_API_KEY` / `TAVILY_API_KEY` / `SEARXNG_URL`）。
- 原因：**zycode**（工具注册）。
- 建议：没有可用的搜索服务时不要注册这个工具，或者在工具说明里写明它当前不可用。
  每次无效调用要花一个回合（约 1,000 个输出 token）。

### 3. `bash` 没有默认超时

- 题目和轮次：**第 4 轮 `chess-best-move`**（zycode 失败，四轮里唯一一次）：第 59 秒发出的
  bash 命令用 python-chess 调 Stockfish，再也没有返回；会话记录到此为止，题目在 900 秒超时，
  `/app/move.txt` 没有写出。同一道题 pi 和 mcode 四轮全通过。
  另外：Flint 那次的 `constraints-scheduling`，zycode 的一条 bash 命令进入死循环，跑到 1200 秒上限；
  第 1 轮 `chess-best-move` 有一次 "Command timed out after 180 seconds"，停下它的是外层限制，不是工具自己。
- 代码：`v1.10.0:crates/zycode-tools/src/bash.rs:99` 的注释写明 "The tool has no default timeout"，
  `:589` 的参数说明也写着 "no default timeout"；`:611`–`:616` 只在模型自己传了 `timeout`、
  或权限层给了 `limits.timeout_seconds` 时才设上限，两者取小。
- 原因：**zycode**（工具默认值）。
- 建议：给一个默认超时（例如 120 秒），超时的结果里写清楚"可以用更长的 timeout 或放到后台重跑"。
  现在一次失控的命令会吃掉整道题的时间。

### 4. 每个回合只发一个工具调用

- 数据（4 轮，去掉 `vulnerable-secret`，每家 96 次运行）：

  | 程序 | 请求数 | 工具调用数 | 每请求的调用数 |
  | --- | --- | --- | --- |
  | zycode | 2,118 | 2,262 | 1.07 |
  | pi | 2,407 | 2,365 | 0.98 |
  | mcode | 1,779 | 4,121 | 2.32 |

- 花费的构成（第 1、2 轮合计）：zycode 未缓存输入 $0.0820、缓存输入 $0.0518、输出 $0.3971，
  其中推理 $0.2720。**输出占总花费的 75%**，输入只占 25%，而且输入的 96% 命中缓存。
- 原因：**模型**为主（要不要并行调用由模型决定），**zycode** 的提示词可以影响它。推测：
  mcode 的系统提示更明确地要求合并互不依赖的调用。没有验证。
- 建议：降低花费最直接的办法是减少回合数，不是压缩输入。可以在提示词里要求把互不依赖的
  读取/检查合并到一个回合，并用一次对照实验验证效果。

### 5. 没有把剩余时间告诉模型

- 数据：**zycode 四轮共超时 7 次**（96 次运行），pi 3 次，mcode 2 次。zycode 的 13 次失败里有 4 次是超时。
- 最清楚的两次："跑到超时，一个答案文件也没写"：
  - 第 3 轮 `tune-mjcf`：900 秒里一次也没有写 `/app/model.xml`，验证器报 "Tuned model file does not exist"。
  - 第 4 轮 `chess-best-move`：900 秒超时，没有 `/app/move.txt`（卡在一条 bash 命令上，见第 3 点）。
- `tune-mjcf` 第 2 轮的记录显示，第 395 秒时它已经找到 PGS + dense + tol 1e-12 的方案
  （约 0.47 倍，要求 0.6 倍以内），之后仍然继续在找更快的做法，直到超时；
  第 2 轮和第 4 轮侥幸在超时前写出了文件（算通过），第 1 轮写出的不合格（98.97%），第 3 轮没写。
- 原因：**模型**（不收敛）为主；**zycode** 可以改进的是：不向模型说明本次运行的时间上限和已用时间，
  模型无从判断该不该收手。推测这会改善结果；没有验证。
- 建议：在系统提示或定期的系统消息里给出剩余时间，并要求"先把当前最好的结果写到产物文件，再继续优化"。
  这一条和第 3 点（默认超时）合起来，能解释 zycode 四轮里 4 次失败。

### 6. 不是 zycode 的问题，但记录在此

- `kv-store-grpc`：题目的测试要求 `SetValRequest` 的字段叫 `value`，而响应字段叫 `val`。
  题面没有写明这一点。四轮里 mcode 全错（0/4），zycode 错 1 次（3/4），pi 全对。
  这是**题目**不明确造成的失分。
- `fix-code-vulnerability`：漏洞是未提交的改动，`git diff HEAD` 就能看到原代码，三家每一轮都这样做了。
  这道题测不出找漏洞的能力。**题目**的问题。
- `pytorch-model-cli`：三家给出完全相同的错误预测，题面没有写明图像如何归一化。
  四轮通过数 2 / 2 / 3。**题目**的问题。
- `dna-insert`：zycode 第 3、4 轮失败的是同一条 57 nt 引物（超过 45 nt 上限），两轮的序列完全相同，
  mcode 第 2 轮也是同样的错。这是**模型**在这道题上的固定错误，不是 agent 的问题。
- `large-scale-text-editing`：zycode 第 3、4 轮都因为 vim 脚本里没有 `:wq` 或 `:x` 失败；pi 四轮里
  三轮 1200 秒超时。这道题三家都不稳（2 / 1 / 4）。

## 二、MiniMax Code（mcode 0.9.2）可能的缺陷

只写记录能证明的。

### 1. `--output-format stream-json` 的事件格式与 Harbor 的适配器对不上

- 现象：Harbor 记录的 mcode token 数一直是空的（`agent_result.n_input_tokens` 等为 `null`），
  zycode 和 pi 都有。
- 证据：mcode 0.9.2 的 `stream-json` 输出（`schemaVersion: 1`）只有
  `exec.started` / `session.started` / `turn.started` / `item.started` / `item.updated` /
  `item.completed` / `turn.completed` / `exec.completed` 这些事件，token 数在 `turn.completed.usage`
  里（例如 `{"inputTokens": 8880, "outputTokens": 6738, "cacheReadTokens": 226672}`）。
  Harbor 的 `harbor/agents/installed/mcode.py:356` 的 `populate_context_post_run` 只认
  `type == "message"` 且 `message.role == "assistant"` 的事件，因此一条也匹配不上。
- 最小复现：`mcode exec --output-format stream-json '...'`，查看输出里有没有 `"type":"message"` 事件。
- 判断：这是格式与适配器不一致，不能确定是哪一边先改的。可以报给 Harbor，也可以报给 MiniMax，
  问 `stream-json` 的事件格式是否稳定、是否有兼容旧格式的选项。
- 更正：第 1 轮笔记第 6 节写的"mcode 不报告自己的 token 数"不准确。mcode 有报告，是适配器没有解析到。

### 2. 其余没有发现 mcode 本身的缺陷

mcode 失败的题（`dna-insert`、`kv-store-grpc`、`rstan-to-pystan`、`tune-mjcf`、`video-processing`、
`model-extraction-relu-logits`）都是模型给出的答案不符合要求，或者超时，记录里看不出程序本身的问题。
空回答那次（`vulnerable-secret`）mcode 的处理是三家里最清楚的：判为 `EMPTY_RESPONSE`、可重试、写出原因。

## 三、还没有做的

- 第 4 节的"合并工具调用"和第 5 节的"给出剩余时间"都没有做对照实验。
- 第 1 节（空回答）只有 2 个样本，都来自同一道题。
- 标记的运行只读了结论相关的部分，没有逐条细读。

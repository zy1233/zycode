# `pi-rust` v1 开发计划（Phase 2）

- 分支：`feat/pi-rust-v1`，从 PR #159 的 head（`feat/zycode-refactor`，`03913fd`）切出。M2.0 与 M2.1 的已完成部分由 PR #162 合入 `main`（2026-12-04）；`pi-rust` 从 1.3.0 起以 alpha 发布。之后的工作在 `main` 上继续。
- 上位规划：`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md` §4、§5.2 Phase 2。
- 审计依据：`docs/AUDIT/AUDIT-ROADMAP-2026-11-28.md`（RM-4、RM-5、RM-9）。

## 1. 目标

`pi-rust` v1 是 `pi-python` 的忠实 Rust 移植。参考实现是 `pi_agent_core/agent_loop.py`、`pi-agent-harness` 与 `pi-agent-cli`。行为以 Python 为准；Python 与 TS 上游不一致时，以 Python 为准，并在本文 §6 记一条。

v1 的交付形态：一个独立的 stdio ACP agent，二进制名 `pi-rust`（暂定）。

理由：

1. 现有契约测试 `packages/pi-agent-cli/tests/test_acp_stdio_contract.py` 只测线协议。设 `PI_ACP_CONTRACT_COMMAND` 就能对 `pi-rust` 跑同一组断言。
2. `zycode-daemon` 的 `PythonAcpWorker` 用 ACP 驱动 agent。`pi-rust` 作为 ACP agent，daemon 的双引擎开关（M2.4）不用改协议。
3. D6 已定（用户，2026-12-08）：ACP 不再是唯一接缝，允许 TUI 与 `pi-rust` 直接对接（路线图 §7 的 D6，剥离计划的 ADR8）。独立 ACP agent 仍然要做：daemon、VS Code 与契约测试用它。TUI 直连时调用 `zycode-harness`，不影响本计划的 crate 分层。

## 2. Crate 分层（`crates/`，MIT）

| Crate | 职责 | 对应 Python |
|---|---|---|
| `zycode-core` | 规范消息、`AssistantMessageEvent`、`AgentEvent`、`Model`、`Tool` trait、双层 agent loop（steer / follow-up、顺序与并行工具执行、terminate、`max_turns`、`tool_timeout`、取消） | `messages.py`、`types.py`、`agent_loop.py` |
| `zycode-llm` | `StreamFn` 的实现：`mock`（固定回复 `Hello from mock`）、OpenAI 格式流式（`reqwest` + SSE）。之后加 Anthropic、DeepSeek 官方、Gemini | `adapters/`、`transform.py` |
| `zycode-tools` | 7 个编码工具 `read` / `write` / `edit` / `bash` / `grep` / `find` / `ls`，带 `ToolAnnotations` | `coding_tools/` |
| `zycode-harness` | JSONL v3 会话（与 pi v3 互读）、会话仓库（`<home>/sessions/<时间>-<id>.jsonl`）、延迟写（首条消息才建文件）、标题 | `pi-agent-harness` |
| `zycode-acp` | stdio JSON-RPC、ACP 1.0 方法、`session/update` 投影、二进制 `pi-rust` | `pi-agent-cli` |
| `zycode-web` | `web_search`（Brave、Tavily、SearXNG）与 `fetch_url`，内置在 `pi-rust` 里 | `pi-web-access` |

依赖方向：`zycode-protocol` ← `zycode-core` ← `zycode-llm` / `zycode-tools` ← `zycode-harness` ← `zycode-acp`。`zycode-core` 不依赖 HTTP 库。

ACP 层手写 JSON-RPC（`serde_json`），不用 `agent-client-protocol` crate。原因：`_meta` 字段、`pi/*` 扩展方法（X1–X11）与错误的 `data` 要逐字节对齐 Python 的输出，手写更容易控制。以后若要换，只改 `zycode-acp`。

## 3. 里程碑

每一步都要：`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过。

### M2.0 第一个纵切（本分支第一批提交，已完成）

- [x] `zycode-core`：消息、事件、agent loop。单测覆盖 Invariant 1（事件顺序）、2（并行工具的完成顺序与结果顺序）、3（全部 `terminate` 才停）、4（流出错不抛，记为 `error` / `aborted`）、6（usage 按字段取最大）。
- [x] `zycode-llm`：`mock` 与 OpenAI 格式流式（文本、思考 `reasoning_content`、工具调用分片）。用本地假服务器测。
- [x] `zycode-tools`：`read` / `write` / `edit` / `ls` / `bash` / `grep` / `find` 的基本行为。
- [x] `zycode-harness`：JSONL v3 写入与读取，过 `tests/conformance/jsonl_v3/` 两个夹具的解析。
- [x] `zycode-acp`：`initialize`、`session/new`（含 `_meta.sessionId`，X2）、`session/prompt`、`session/list`（标题、分页游标）、`session/load`（回放，`_meta.isReplay`）、`session/resume`、`session/close`、`session/cancel`、`session/set_config_option`（`model`）、未知方法报错、stdin EOF 退出码 0。
- [x] 权限（提前做了 M2.2 的一部分）：`ask` 与 `always-approve`；`ask` 模式按 `ToolAnnotations` 决定是否发 `session/request_permission`（Invariant 8）。`tool_call` / `tool_call_update` 投影（含 `bash` 的终端 `_meta`、`edit`/`write` 的 `diff` 块）。
- [x] 验收：`PI_ACP_CONTRACT_COMMAND=<pi-rust>` 跑 `test_acp_stdio_contract.py`，13/13 通过（0.4 s；Python agent 同一组用 21 s）。

M2.0 的验证记录（2026-12-03，Linux x86_64）：

| 检查 | 结果 |
|---|---|
| `cargo fmt --check`、`cargo clippy --workspace --all-targets -D warnings` | 通过 |
| `cargo test --workspace`（含已有的 daemon、client crate） | 全部通过；新 crate 共 56 项 |
| `test_acp_stdio_contract.py` 对 `pi-rust` | 13/13 |
| `tests/conformance/jsonl_v3/` 两个夹具 | Rust 读出的结果与 `expected.json` 一致；每一行写回后与原行逐字节相同 |
| `edit` 的 patch 与 CPython `difflib` 对比 | 随机 380 例逐字节相同（含 200 行以上、触发 `autojunk` 的文件） |
| 会话互读 | Python 建的会话由 `pi-rust` 列出、回放、续写；反向也一样；两者写同一个文件 |
| 工具与权限端到端（假 OpenAI 服务器） | `ask` 先问后跑、拒绝与取消不跑、`always-approve` 不问、无模型时的提示、`session/cancel` 结束正在跑的 `bash` |

没有验证：Windows 与 macOS（本机不能下载 Windows target；靠 `crates-ci.yml`）、真实模型。

### M2.1 配置与真实模型（代码完成，2026-12-08）

- [x] `agent.toml` 的 `[model]`、`[[models]]`、`local.env`（M2.0 已做）。
- [x] `transform_messages`：工具调用 id 规范化（`call_` / `toolu_`）、思考降级、去图片；三种格式都先经过它。
- [x] Anthropic Messages API（`provider = "anthropic"`）：`budget_tokens` 按级别，`max_tokens = budget + 8192`；`signature` 往返；系统提示词与滑动断点的 Prompt Caching；连续的工具结果合并为一条 user 消息；`refusal` 记为失败，ACP 停止原因为 `refusal`。
- [x] Gemini：OpenAI 兼容层的 `thinking_format = "gemini"`（`extra_body.google.thinking_config`；Google 的主机自动选用，Gemini 2.5 除外；`<thought>` 标签拆分）；原生 Gemini API（`provider = "google_genai"`，也认 `google`、`gemini`）：`thinkingConfig`（Gemini 3 用 `thinkingLevel`，2.x 用 `thinkingBudget`）、函数调用的 `thoughtSignature` 往返、`SAFETY` 等结束原因记为失败。
- [x] 重试：408、429、500、502、503、504、529 在首字节前重试，读 `Retry-After`（与 Python 的 `_RETRYABLE_STATUS` 相同）。
- [x] DeepSeek 官方 API（2026-12-08，`zycode-llm/src/openai.rs`）：没有 `base_url`（再看 `DEEPSEEK_API_BASE`）或主机在 `deepseek.com` 上时是官方 API，否则是网关。官方 API：思考关闭（或模型不推理）时发 `thinking: {"type": "disabled"}`，打开时发 `{"type": "enabled"}` 与 `reasoning_effort`（`xhigh` 以下都是 `high`，`xhigh` 与 `max` 是 `max`）；网关不发思考参数。默认端点 `https://api.deepseek.com/v1`。回放：官方 API 总是回放，别的端点在模型条目的 `replay_reasoning = true` 时回放；每条 assistant 消息带 `reasoning_content`（没有思考时是空字符串），有工具调用的消息 `content` 是 `""` 而不是 `null`。降级：端点在第一个数据块之前回答 400 或 422 且文字里有 `reasoning_content` 时，立即不带思考再问一次（不算重试）；这次成功后，本进程对这个端点与模型不再回放，并记一条警告。官方 API 不降级。测试：`openai.rs` 的单元测试、`tests/openai_stream.rs` 的假服务器测试（拒绝、别的 400、再次拒绝、不回放）、6 个新的 provider 向量。没有验证：真实的 DeepSeek 官方 API（没有 key）；结构化输出也没有用真实模型试过。
- [x] 结构化输出（Invariant 7，2026-12-08）：`StreamOptions::response_schema` 与 `AgentLoopConfig::response_schema`（循环把它交给每次 LLM 调用）。三种格式都把 schema 指令加在系统提示词后面（`zycode-core/src/structured.rs`；文字与 `json.dumps` 的分隔符与 Python 逐字节相同）；OpenAI 格式（`openai`、`deepseek`）在请求没有工具时再发 `response_format`（`json_schema`，不带 `strict`）。以 `stop` 结束的消息，其文字解析为 `structured_output`（去掉 markdown 围栏；不是 JSON 时为空并记警告）；有工具调用的消息不解析。不同：Python 接受 pydantic 类并用它校验、补默认值，`pi-rust` 只接受 JSON schema，不校验（与 Python 给 dict 时相同）。ACP 不传 schema，所以这只是库的功能。测试：`zycode-core` 的单元测试与 `tests/agent_loop.rs`，`zycode-llm/tests/providers.rs` 的 6 项。
- [x] 真实模型的端到端检查：脚本 `scripts/pi_rust_real_check.py`（经 ACP 驱动 `pi-rust` 与 Python agent，任务 `tools` / `edit` / `resume` / `cancel` / `cross`；`--self-test` 用内置假模型，2026-12-03 两个 agent 10/10 通过）。步骤见 `docs/handoff/2026-12-03-pi-rust-real-model-check.md`；结果见下面的"真实模型检查"。
- [x] TLS 根证书：`SSL_CERT_FILE`，否则 `SSL_CERT_DIR`，替换内置根证书（与 httpx 的 `trust_env` 相同）；都没有设时用 `webpki-roots`（与 certifi 同为 Mozilla 根证书）。真实模型检查发现了这个错误：重签 TLS 的代理后面，`pi-rust` 的每个请求都失败（`UnknownIssuer`），Python agent 正常。请求失败的文字现在带上原因链（`zycode-llm/src/http.rs`，测试 `crates/zycode-llm/tests/tls_roots.rs`）。

#### 真实模型检查（2026-12-03）

环境：Claude Code 云会话（Linux），OpenRouter（`https://openrouter.ai/api/v1`，`provider = "openai"`），key 由代理的网络密钥加入（会话里 `OPENROUTER_API_KEY` 为空）。代码：`a7e5fd0` 加上本节的 TLS 修复（同一个 commit）。每格是 `PASS`/`FAIL`；思考打开时括号里是 `thought chars`（`cancel` 的模型只调用工具，所以是 0）。

| 模型 | 思考 | agent | tools | edit | resume | cancel | cross（读对方的会话） |
|---|---|---|---|---|---|---|---|
| `openai/gpt-4.1-mini` | off | 两个 | FAIL | FAIL | FAIL | FAIL | FAIL |
| `deepseek/deepseek-chat-v3.1` | off | `pi-rust` | PASS | PASS | PASS | PASS | PASS |
| | | Python | PASS | PASS | PASS | PASS | PASS |
| `deepseek/deepseek-v4.1-flash` | high | `pi-rust` | PASS (229) | PASS (78) | PASS (31) | PASS | PASS (117) |
| | | Python | PASS (515) | PASS (87) | PASS (0) | PASS | PASS (352) |
| `qwen/qwen3.8-27b` | high | `pi-rust` | PASS (432) | PASS (385) | PASS (63) | PASS | PASS (86) |
| | | Python | PASS (470) | PASS (270) | PASS (73) | PASS | PASS (116) |
| `mistralai/mistral-small-3.2-24b-instruct` | off | 两个 | FAIL | PASS | FAIL | PASS | FAIL |

观察结果：

- `openai/gpt-4.1-mini`：OpenRouter 对两个 agent 都回答 403 "violation of provider Terms Of Service"，`curl` 也一样。`openai/*`、`anthropic/*`、`google/gemini-3.8-flash` 对这个 key 都是 403；这是账号一侧的限制，不是移植问题。修 TLS 以前，`pi-rust` 在这一次运行里还没有到达 OpenRouter（`UnknownIssuer`）。
- Mistral：两个 agent 的 `read` 给模型的文字逐字节相同（7 行，最后有换行），模型两次都数成 8；重跑 `--tasks tools` 结果一样。按 handoff 3.5，这是模型的行为，不改代码。`resume` 与 `cross` 只是问同一个数字，所以随之失败。
- 思考内容：OpenRouter 在 `reasoning` 字段返回（不是 `reasoning_content`），并且流式返回：`tools` 任务里 `pi-rust` 收到 24 / 54 个 `agent_thought_chunk`，Python 收到 39 / 63 个（DeepSeek / Qwen）。两个 agent 都发 `reasoning_effort`，OpenRouter 接受。
- 网络密钥：`pi-rust` 不发 `Authorization` 头，Python 发占位值 `key-added-by-proxy`；两者都成功，所以代理会替换已有的 `Authorization` 头。
- 没有检查：OpenAI、Anthropic、Gemini 的模型（这个 key 不能用）；原生 Anthropic 与 Gemini API（没有这些厂商的 key）。
- 验收：`tests/conformance/providers/` 的向量全过。Rust 的消费者是 `crates/zycode-llm/tests/conformance.rs`（2026-12-08）：18 个向量全部通过，已知缺口表是空的。缺口通过时、出现测试不认识的键时，测试失败。Python 测试里另外两项不是向量：`StreamFn` 不抛异常在 Rust 里由类型保证（流只发事件）；`reasoning_content` 的 400/422 降级由 `crates/zycode-llm/tests/openai_stream.rs` 测试。

### M2.2 权限与工具契约

- [x] `ask` / `always-approve` 与投影（M2.0）。
- [x] `test_acp_stdio_tools.py` 对 `pi-rust` 运行（2026-12-08）：设 `PI_ACP_CONTRACT_COMMAND` 时，测试用 `PI_USE_MOCK=1` 启动它，把工具调用放进 `PI_TEST_TOOL_CALL`，把模式写进 `agent.toml` 的 `permission`。`pi-rust` 只在 `PI_USE_MOCK=1` 时读 `PI_TEST_TOOL_CALL`（`zycode-llm/src/mock.rs`）。31 项全部通过（10 项 Auto 检查自 M2.4 起不再跳过，`needs_auto` 已删除）。`crates-ci.yml` 在 Linux 上运行它。
- [x] `tests/conformance/coding_tools/` 的 Rust 消费者：`crates/zycode-tools/tests/conformance.rs`（2026-12-08），检查与 Python 的测试相同，在 Linux 上全部通过（Windows 与 macOS 由 `crates-ci.yml` 的 `cargo test` 运行，本次没有在这两个平台上验证）；`bash` 一项只在 Unix 上运行（§6 第 7 项）。
- [x] Windows 的 `bash`（2026-12-08，`zycode-tools/src/process.rs`）：`ProcessTreeKiller` 与 Python 相同：Windows 上 shell 启动后立即放进一个新的 Job Object，超时或取消时 `TerminateJobObject` 结束它启动的所有进程（MSYS 的 `exec` 换了进程号，`taskkill /T` 找不到它们）；job 不设关闭即杀，所以正常结束时后台子进程保留；建不了 job 时用 `taskkill /F /T /PID`。Unix 上 `killpg` 失败时再 `kill` shell 本身。`which` 与 `shutil.which` 相同：Unix 上要有执行位，Windows 上按 `PATHEXT` 加扩展名（所以找到 `bash.exe`、`rg.exe`）。`bash` 与 `rg` 在 Windows 上用 `CREATE_NO_WINDOW` 启动（2026-12-09 起 `grep` 不再启动 `rg`，§6 第 22 项）；旧的 WSL `System32\bash.exe` 从 stdin 读命令（`-s`）。验证：Linux 上全部测试通过，变异检查（`kill` 不做事）使两项进程树测试失败；Windows 代码只做了 `cargo check` 与 `clippy`（`x86_64-pc-windows-msvc`），测试没有在 Windows 上运行（`crates-ci.yml` 的 `windows-latest` 在 PR 上运行它们）。

### M2.3 Harness 其余部分

- Compaction、X1 `pi/session/delete`、X9 steer、X10 `/btw`、X11 单写者锁（Invariant 10）、Project Trust（Invariant 9）、Skills。
- 已做：`thinking_level_change` / `model_change` 的保存与恢复（`set_config_option` 写入，`session/load` 恢复）；系统提示词里的 `AGENTS.md` / `CLAUDE.md`（`system_prompt.rs`）。
- [x] 项目信任（Invariant 9，2026-12-08，`zycode-acp/src/trust.rs`）：与 `pi_agent_cli` 的 `extension_trust.py`、`trust_fingerprint.py`、`trust_store.py`、`trust_prompt.py` 相同。门控的项目内容、指纹（`sha256:`，同一棵测试树在两种语言里得到同一个值，测试 `the_fingerprint_is_the_one_pi_python_computes`）、`<home>/agent/trust.json`（版本 1，两种 agent 读写同一个文件）、决定的顺序（`PI_TRUST_PROJECT_EXTENSIONS` / `--trust-project-extensions`、`default_project_trust`、`trusted_projects`、保存的指纹）、问题的文字与选项（没有“允许一次”）都相同。问题在 `session/new` / `load` / `resume` 回答之后发出，先发说明文字，再发 `session/request_permission`；同一项目一次只问一个；回答后重新计算指纹，文件变了就不信任；第一个 prompt 等问题结束，`session/cancel` 使它以 `cancelled` 结束。没有信任时发“Skipped project resources”提示，保存失败时发 `unsaved_trust_notice`。不同（§6 第 9 项）：只有项目带 `pi-rust` 自己会读的内容（提示词文件、技能）时才问。验证：Linux 上单元测试与 stdio 测试通过；变异检查（prompt 不等问题）使两项 stdio 测试失败。
- [x] 系统提示词（2026-12-08，`zycode-acp/src/system_prompt.rs`、`git_context.rs`，`zycode-harness/src/skills.rs`）：与 `prompt_options.py`、`system_prompt.py`、`git_context.py`、`skills.py` 相同。`[prompt]` 的 `custom_system_prompt` / `append_system_prompt`（文字，否则 `*_file` 指的文件），否则 `.pi/SYSTEM.md` / `.pi/APPEND_SYSTEM.md`（只在项目受信任时），否则 `<home>/agent/` 下的同名文件；`no_context_files`；`[skills]` 的文件夹（相对项目的只在受信任时；同名的后者胜出，按名字排序），技能的 frontmatter 用 YAML 解析；`<git_status>` 只在受信任的项目里运行 `git`（Invariant 9：项目自己的 `.git/config` 可以用 `core.fsmonitor` 运行程序），四条命令共用 `[git] timeout_seconds` 的时间，`max_status_lines` 截断。提示词在会话的第一个回合建好并保留（与 harness 的缓存相同），改模型、思考级别或信任后重建。提示词文件存在但读不了时，回合回答 `-32603`，什么都不写。`edit` 工具补上了 Python 的第四条 guideline。验证：同一个项目与配置下，受信任时 Rust 的提示词与 Python 逐字节相同（除去内置技能），测试 `a_trusted_project_prompt_is_the_one_pi_python_builds` 钉住这个结果；不受信任时除去 pi 文档几行与 `PI_*` 一行之外相同；技能加载与 Python 对同一棵树的结果相同（名字、描述、隐藏标志、诊断代码）；stdio 测试检查受信任时模型收到项目的提示词与 `<git_status>`、拒绝时两者都没有，变异检查（不看信任就运行 `git`、不看信任就读项目提示词）各使一项测试失败。`git_context.rs` 的 Windows 部分（`CREATE_NO_WINDOW`）没有在 Windows 上编译或运行（`zycode-acp` 依赖 `ring`，本机不能对 Windows 做 `cargo check`）。
- [x] 上下文用量、命令列表与技能命令（2026-12-08，`zycode-acp/src/context_usage.rs`，`zycode-harness/src/skills.rs`）：与 `context_usage.py`、`_advertise_commands`、`_expand_skill_command`、`skill_invocation_command` 相同。`usage_update` 在每个回合结束时发（提供方的数加上本回合工具结果的估计；失败或取消的回合没有数），`session/load` / `resume` 后发保存的历史的数（只在最后一次 compaction 之后有带数的 assistant 消息时），换模型后再发；模型在 `agent.toml` 里没有 `context_window` 时不发。`session/prompt` 的回答带 `usage`（各次模型调用之和；缓存与思考的数只在不为零时给）。会话的技能（打开会话时读一次，项目变为受信任后重读）作为 `skill:<name>` 命令在信任问题结束后发 `available_commands_update`；没有技能时不发，每个 prompt 再试一次。`/skill:<name> [args]` 展开为技能的文字；重放与会话标题显示用户打的那一行。`session_sync` 早已由 X11 的 `pi/synced` 重放做到。验证：Linux 上单元测试与 stdio 测试通过；同一个带 compaction 的会话文件，13 个前缀上 `stored_context_tokens` 的值与 Python 相同（测试 `the_stored_count_is_the_one_pi_python_gives`）；技能展开与回读在同样的输入上与 Python 相同。没有在 Windows、macOS 或真实 API 上运行。
- [x] 自动 compaction（2026-12-08，`zycode-harness/src/compaction.rs`，`zycode-acp/src/agent.rs`）：与 `compaction/compaction.py`、`compaction/utils.py`、`_maybe_auto_compact`、`prepare_next_turn`、`factory.compaction_settings` / `auto_compact_enabled` 相同。每个回合结束时（失败的回合也算）估计上下文；超过 `window − reserve_tokens` 时，模型为旧的部分写摘要，会话文件加一条 `compaction`（`summary`、`firstKeptEntryId`、`tokensBefore`、`details`），同一次运行的下一回合用摘要与保留的消息；客户端先收到本回合的数，再收到 compaction 之后的估计（只在已有数时）。`auto_compact` 写在 `agent.toml` 时由它决定，否则 `max_turns ≥ 30` 或模型有 `context_window` 时打开；有窗口时 `reserve_tokens` 与 `keep_recent_tokens` 缩到窗口的四分之一与三分之一。已取消的回合不再做摘要调用。摘要调用失败时什么都不写（`pi-python` 原来把失败调用的空文字当作摘要写入，2026-12-08 已改为同样什么都不写）。ACP 上两边都没有手动 compaction。验证：Linux 上单元测试与 stdio 测试通过；估计、切分点、摘要提示词与文件详情在同一个会话文件上与 Python 相同（`zycode-harness/tests/compaction.rs`）；配置的判断与限值与 Python 相同；变异检查（下一回合不换上下文）使 stdio 测试失败。没有在 Windows、macOS 或真实 API 上运行。
- [x] X9 steer 与 X10 `/btw`（2026-12-08，`zycode-acp/src/agent.rs`、`btw.rs`、`config.rs`）：与 `_handle_steer`、`_emit_queue_update`、`project_steered_user_message`、`_handle_btw`、`_handle_btw_cancel`、`btw.py` 与 `[btw]` 配置相同。`initialize` 的 `pi/capabilities` 加上 `steer` 与 `btw`。Steer：检查与错误的顺序、`reason`（`waiting_for_trust`、`aborting`、`waiting_for_barriers`、`idle`）、一次给模型一条（下一个回合边界）、`pi/queue_update`（预览：去掉两端空白，换行换成空格，120 个字符后加 `...`）、注入时的 `user_message_chunk`（`_meta` 的 `pi/steered` 与 `pi/steerId`）都相同；运行结束时模型没看到的 steer 被清掉并以 `clearedByAbort: true` 与 `clearedSteerIds` 报告；`session/cancel` 立即清空队列，prompt 结束后报告清掉的 id。`/btw`：快照（保留的系统提示词，没有就新建一个但不保留；会话文件里的上下文）、补上进行中的工具调用、把工具历史转成文字、没有工具；每个会话最多 2 个，`history` 最多 20 条、32768 字节；`[btw]` 的 `model`、`thinking`、`timeout_seconds` 与提示的文字相同；不写会话文件；主回合运行时也回答（读请求的循环不等它）。`/btw` 命令只发给声明了 `pi/capabilities.btw` 的客户端；字面的 `/btw` prompt 得到一条提示，不运行回合，不写文件；会话关闭、删除或客户端离开时结束它的 `/btw`。验证：`tests/conformance/acp` 与 `packages/pi-agent-cli` 的三个 stdio 测试文件对 `pi-rust` 运行，41 项通过，10 项跳过（都是 Auto）；新的 stdio 测试检查 steer 在工具结果之后到达模型、取消清掉 steer、`/btw` 在主回合运行时流式回答且文件不变、并发上限与 `btw_cancel`；`build_btw_context` 与历史解析在同样的输入上与 Python 相同；变异检查（回合边界不取 steer）使 steer 测试失败。没有在 Windows、macOS 或真实 API 上运行。

### M2.4 Auto 与 MCP

- `zycode-safety`：Auto 规则与 fail-closed 模型步骤（Invariants 9b–9d），过 `tests/conformance/auto_mode/` 的语料。
- [x] Auto 规则（2026-12-08，`crates/zycode-safety`）：`auto_rules.py` 与 `auto_reasons.py` 的移植（`rules.rs`、`shell.rs`、`bash.rs`、`reasons.rs`）。规则 id、原因、ALLOW / ASK / JUDGE 与 floor 都与 Python 相同；规则的代码出错时（panic）回答 ASK `pipeline.internal_error`。为了对同一个调用给出同一个回答，Python 的字符串、路径与 Unicode 规则也移植了：`fnmatch` 的类与范围（`pyglob.rs`）、Python 3.13 的 `posixpath` / `ntpath`（`pypath.rs`，规则用主机的那一种，测试可以选）、`realpath`（`realfs.rs`）、`str.isspace` / `isdecimal` / `isdigit` / `isalpha`、`casefold`、`re.IGNORECASE` 与 `\d`（任何文字的十进制数字）（`pyuni.rs`；表由 `scripts/gen_pyuni_tables.py` 从 Python 生成）。`tests/conformance/auto_mode/rules_parity.json`（`scripts/auto_rules_parity.py` 生成）记录 Python 的回答：语料、Auto 测试里各表的字符串及其组合、种子随机命令与路径、Unicode 边界情况，共 7854 个调用（126 个规则 id），另有 2000 个注释判断、2000 个 `fnmatch`、3000 个路径函数。Python 测试 `test_rules_parity_fixture_is_current` 在 `auto_rules.py` 改了而文件没有重新生成时失败。验证：Linux 上全部行与 15 个 floor 向量都与 Python 相同；`realpath` 在一棵带链接（含循环）的树上与 Python 相同；变异检查（去掉 `disguise`、注释判断的空白、`timeout 0`、`IGNORECASE`）各使测试失败（`IGNORECASE` 一项先没有被发现，补了 Unicode 边界情况之后被发现）。Windows 代码只做了 `clippy`（`x86_64-pc-windows-msvc`），没有在 Windows 或 macOS 上运行；Windows 的 `realpath` 是简化版（最长存在部分的最终路径加其余部分），没有与 Python 对比。已知不同：小写与 NFKC 来自 Rust（Unicode 16 / 18），Python 3.13 是 Unicode 15.1，只对之后加入的字符可能不同。
- [x] 模型步骤（2026-12-08，`crates/zycode-safety/src/classifier.rs`、`pyjson.rs`）：`auto_classifier.py` 的移植。策略文字与它的哈希（`policy_hash`）、回答的读法（只认 `ALLOW` 与 `ASK <CODE>`）、给模型的文字（`encode_json` 与 Python 的 `json.dumps(ensure_ascii=False, sort_keys=True)` 相同，含浮点数的 `repr` 与不可打印字符的转义；用户消息的挑选与截断；随机标记包住的两段）、请求（温度 0、最多 16 个 token、不重试、不推理、没有工具）、超时（默认 8 秒，最多 120 秒）、断路器（连续 3 次失败后 300 秒不调用，并告诉用户一次）、取消与规则 id 都相同。`tests/conformance/auto_mode/classifier_parity.json`（`scripts/auto_classifier_parity.py` 生成）记录 Python 的回答：83 个回答、400 个 JSON 值、100 次挑选、30 个消息记录、100 个提示词；Python 测试 `test_classifier_parity_fixture_is_current` 在 `auto_classifier.py` 改了而文件没有重新生成时失败。为了浮点数与 Python 读得一样，workspace 的 `serde_json` 打开了 `float_roundtrip`。
- [x] `AutoSession` 与权限模式的接入（2026-12-08，`crates/zycode-acp/src/auto.rs`、`agent.rs`、`config.rs`；`zycode-tools` 的 `BashLimits`）：`auto_mode.py` 与 `agent.py` 中 Auto 部分的移植。`[auto]` 表的读法与提示（与 `_auto_config` 相同）；`ask`、`auto` 可选，`_meta.autoMode`、`agent.toml` 的 `permission = "auto"` 与 `pi/yolo_mode_changed` 都进入 Auto（通知还给每个改了模式的会话发标准的 `config_option_update`）；进入 Auto 先检查会话（项目文件夹、`PATH`、`bash` 是不是 bash、`[auto]` 的值），检查失败时每个不是只读的调用都问；进入时的说明文字（含 `from_config` 提示、模型步骤关闭或模型 id 不存在的句子）；Auto 打开时一次运行一个调用（下一批也是，`AutoOrdered`），同一条消息里别的调用还没结束时问（`session.parallel_batch`）；问题的标题 `工具 (Auto: 原因)`；取消模型步骤时不问而阻止；Auto 放行的 `bash` 调用受 `bash_timeout_seconds` 与 `bash_max_output_mb` 限制，用户放行的不受；审计记录 `pi.auto_decision`（字段与 Python 相同，不含命令内容）在回合结束时写入会话文件；`/auto-log` 命令（列在 `available_commands_update` 的第一个）作为一个不调用模型的回合，写入用户消息与回答；模型步骤读用户自己的消息（prompt、steer、重新打开时会话文件里的用户消息）。验证（Linux）：`test_acp_stdio_tools.py` 对 `pi-rust` 31 项通过；`tests/conformance/acp`、`test_acp_stdio_contract.py`、`test_acp_single_writer.py` 对 `pi-rust` 20 项通过；新的 stdio 测试检查 `/auto-log` 与审计记录、一条消息里的两个调用、时间限制、模型步骤的请求与三种回答（`ALLOW`、`ASK NETWORK`、读不懂的回答）；变异检查（Auto 时不按顺序运行）使测试失败。`zycode-acp` 没有在 Windows 上编译（`ring` 需要 C 编译器）；`zycode-safety`、`zycode-tools`、`zycode-core`、`zycode-harness` 只做了 Windows 目标的 `clippy`。没有在 Windows、macOS 或真实 API 上运行（§6 第 3 项）。
- [x] MCP 客户端（2026-12-08，`crates/zycode-mcp`，`zycode-acp/src/agent.rs`）：`pi-mcp`（`manager.py`、`connection.py`、`transport.py`、`tools.py`、`settings.py`、`redact.py`、`errors.py`）的移植。客户端在 `session/new` / `load` / `resume` 给的 `mcpServers`（stdio、Streamable HTTP、SSE；`initialize` 的 `mcpCapabilities` 声明 `http` 与 `sse`，这是标准 ACP）在项目信任问题结束后启动，位置与 Python 的 `load_extensions` 相同；之前的提示（启动失败等）等会话的命令列表发出之后才发，与 `pi.notify` 相同。第一个 prompt 最多等 10 秒（`session/cancel` 结束这次等待）；还没好的服务器得到一条提示，它的工具在之后加入。与 Python 相同的有：工具名（`mcp__<server>__<tool>`，最多 64 个字符，重名加后缀）、描述与标签、参数（`inputSchema`，描述不空时加 LangChain 的 `description`）、标注（只取布尔值；ask 模式下有 `readOnlyHint` 的工具不问，没有标注的问，Invariant 8）、结果的形状（文字、图片、`structuredContent`、截断与说明）、错误文字、超时（`PI_MCP_STARTUP_TIMEOUT` 默认 60 秒，`PI_MCP_CALL_TIMEOUT` 默认 120 秒）、断线后下一次调用自动重连（最多 3 次）、日志（`<home>/logs/mcp/<name>.log`，512 KB）、秘密值的掩码（env、header 与 URL 里的值不出现在提示、错误与 `/mcp` 里）与提示的文字。`PI_MCP_EXPOSURE` 只读来给警告：`pi-rust` 没有 `codemode` 与 `tool_search`，所以 MCP 工具总是直接给模型，与 Python 没有这两样时相同（计划原来写的“延迟暴露”因此不做）。`/mcp` 命令（在 `available_commands_update` 里列在 `auto-log` 之后；没有服务器时也列）显示每个服务器的状态，`/mcp reconnect <name>` 重新连接；它与 `/auto-log` 一样是一个不调用模型的回合，写入用户消息与回答。会话关闭、删除、再次打开（`load` / `resume` 替换旧的绑定，与 `_end_replaced_harness` 相同），或客户端离开时，结束它的服务器（客户端离开时最多等 10 秒）；stdio 服务器在自己的进程组里，Windows 上在关闭即杀的 Job Object 里（`ProcessTreeKiller::new_kill_on_close`，与 MCP SDK 相同）。Auto 打开时 MCP 工具也一次运行一个（`AutoOrdered`）。验证（Linux）：`zycode-mcp` 的单元测试 21 项、stdio 56 项、HTTP / SSE 10 项（测试服务器 `zycode-mcp-test-server`，不发布）；对 MCP Python SDK 的 `FastMCP` 服务器（`packages/pi-mcp/tests/mock_server.py`；stdio、HTTP、SSE）3 项，只在设了 `PI_MCP_REFERENCE_PYTHON` 时运行，`crates-ci.yml` 在 Linux 上设它；`tests/conformance/mcp/vectors.json` 2 项（暴露方式的向量跳过，原因同上）；`zycode-acp` 的 MCP stdio 测试 12 项（工具的提供与调用、`tool_call` 更新、ask 模式按标注问、拒绝、启动失败的提示、不显示 token、`/mcp`、`initialize` 的能力与命令、关闭会话 / 客户端离开 / 替换会话时服务器进程结束）；`tests/conformance/acp` 与三个 stdio 测试文件对 `pi-rust` 51 项通过。变异检查：掩码不做事使两项测试失败；关闭会话时不结束服务器使一项测试失败。没有验证：Windows 与 macOS（`zycode-mcp` 经 `reqwest` 依赖 `ring`，本机不能为 Windows 编译；`zycode-tools` 的 Job Object 改动只做了 Windows 目标的 `clippy`；`crates-ci.yml` 的 `windows-latest` 与 `macos-latest` 在 PR 上运行这些测试，进程组与结束进程的几项只在 Unix 上运行）；真实的远程 MCP 服务器；对本机地址不用代理（只有单元测试）。差异见 §6 第 20 项。

### M2.5 Daemon 接入与对比门禁

- [x] `zycode-daemon` 的 `engine = "python" | "rust"`（2026-12-08，`zycode-daemon/src/engine.rs`、`lib.rs`、`main.rs`，`zycode-protocol/src/daemon.rs`）：两个 agent 都是 stdio ACP agent，读同一个 home 与会话文件，所以 daemon 用同一个 ACP worker 驱动它们，只换程序。`pi-rust` 的程序：`ZYCODE_RUST_AGENT_BIN`，否则 daemon 同一文件夹里的 `pi-rust`，否则 `PATH` 上的 `pi-rust`；与 Python agent 相同，不查当前文件夹（Item 9）。daemon 的默认引擎由 `--engine python|rust` 设（默认 `python`；别的值使 daemon 不启动），`--rust-bin` 指定程序，`--pi-use-mock` 对两个引擎都设 `PI_USE_MOCK=1`；握手的 `engine_default` 报告它。每个会话可在 `zycode/session/create` 与 `zycode/session/load` 的 `engine` 里选（`python`、`rust`、`mock`；`load` 的 `engine` 是新加的可选字段；会话已打开时不用它）；别的名字回答 `-32602`，`data.reason` 是 `unknown_engine`，不启动任何 agent（原来未知的名字都走 Python）。预热的 standby 只做默认引擎的；别的引擎的会话新启动一个进程。`--mock-engine` 时所有会话仍用 mock，会话报告请求给的名字（与原来相同）。不在本项：桌面端与 VS Code 选择引擎的界面（桌面端的 `createSession` 现在只发 `mock` 或不发），按工作区的默认引擎（客户端在请求里给），`pi-rust` 与 daemon 放在同一个发布包里。验证（Linux）：`zycode-daemon/tests/engine_switch.rs` 5 项（两个 stub agent：按请求与默认引擎路由、standby 只用于默认引擎、未知名字在启动 agent 之前被拒绝、mock 模式、在 daemon 旁边找到 `pi-rust`）；`zycode-client/tests/pi_rust_engine_e2e.rs` 1 项：daemon 驱动真实的 `pi-rust`（`PI_USE_MOCK=1`；权限模式、思考级别、prompt、X9 steer、X10 `/btw`），然后在新的 daemon 里用 `python` 引擎 `load` 同一个会话，`pi-python` 重放 `pi-rust` 写的消息并接着回答；变异检查（选程序时忽略引擎）使两项测试失败；桌面端的 `zycode-nshm` 对新字段 `cargo check` 通过。没有在 Windows 或 macOS 上运行。
- [ ] 按 §4.1 预锁定阈值产出对比报告（RM-5）。`workflow` 与 Python `codemode` 不在 v1 范围，在报告里单列（RM-4）。**第一轮，部分结果**（2026-12-08）：[`docs/benchmarks/PI-RUST-V1-RM5-2026-12-08.md`](../benchmarks/PI-RUST-V1-RM5-2026-12-08.md)，脚本 `scripts/rm5_bench.py`。只在一台 Linux 容器上测（不是参考机）：启动（5,000 会话列表的第一页 5 ms）、首字转发、体积、内存都在阈值之内；`grep` / `find` 第一轮没有达到（0.77× / 0.80×），2026-12-09 改后达到（0.46× / 0.38×，`grep` 余量小，见本项末）；FrontierHarness 30、参考机、JSONL 写入与 Compaction 切片没有测。测量中修正了 stdout 逐条写出的问题（2,000 条消息的 `session/load` 从 344 ms 到 48 ms）。已定，“5,000 会话列表”指第一页；“≤ 0.5×”对 `grep` 也适用（用户，2026-12-09）。已定，FrontierHarness 30 先运行试点，每题 1 次 × 2 个 agent，算作 3 轮中的第 1 轮（用户，2026-12-09）。**试点第 1 轮**（2026-12-09，报告 §8，脚本 `scripts/frontier_acp_eval.py`）：成对有效的 29 题中 `pi-rust` 24 题（82.8%）、`pi-python` 20 题（69.0%）；Terminal-Bench 两边 18/20、每题相同，DeepSWE 6/9 对 2/9；结果不同的 8 题 6 比 2（符号检验 p ≈ 0.29），一次运行，经网关，不是 §4.1 的门禁结论。运行中修正了 `docker_runner.py` 的 Docker 检查（忙时超时使整次运行停止）。已定，再运行第 2 轮，FrontierHarness 用 2 轮的均值，不运行第 3 轮；接受 §6 第 21 项（用户，2026-12-09）。已定，第 2 轮的 DeepSWE 改用按量计费的端点，固定一个服务端（用户，2026-12-09）。**第 2 轮**（2026-12-09，报告 §8）：`pi-python` 22 / 29（75.9%）、`pi-rust` 18 / 29（62.1%）；Terminal-Bench 18/20 对 16/20，DeepSWE 4/9 对 2/9；结果不同的 8 题 6 比 2，方向与第 1 轮相反。**2 轮均值**：两边都是 72.4%（42 / 58），差 0.0 个百分点；只看数字，满足 §4.1 的 −2 个百分点。两条访问路径都不是直连端点，两轮的 DeepSWE 路径不同。已定，把 2 轮均值（差 0.0 个百分点）作为 FrontierHarness 的门禁结果写入，但之后要重测（用户，2026-12-09）。**`grep` / `find`**（2026-12-09，报告 §3 注 5）：`pi-rust` 的 `grep` 在进程内搜索（ripgrep 的库与 `rg` 的设置，不启动 `rg`），`grep` 与 `find` 用多个线程读文件夹，结果顺序固定。完整运行一次 `grep` 10.7 对 23.6 ms（0.46×）、`find` 5.1 对 13.4 ms（0.38×）；另外 3 次 `grep` 0.44× 到 0.57×，`find` 0.35× 到 0.44×，所以 `grep` 在这台机器上大约在阈值上。与 rg 的不同记为 §6 第 22 项。只在 Linux 上测与测试。**待办**：FrontierHarness 重测，条件（访问路径、轮数）没有定。已定，接受 §6 第 22 项（用户，2026-12-09）。已定，采取路线 B（用户，2026-12-09）：两个引擎长期并存，`zycode-daemon` 按工作区或会话切换，默认引擎不切到 `pi-rust`（路线图 §4.1 第 3 点的“路线决议”）。没有定：Phase 3 是否开始。

### M2.6 路线 B 之后补的工具

- [x] `web_search` 与 `fetch_url`（2026-12-09，`crates/zycode-web`，`zycode-acp/src/agent.rs`、`system_prompt.rs`）：`packages/pi-web-access` 的移植。打包的 `pi-python` 自带这个扩展，所以 `pi-rust` 把两个工具内置：排在 7 个编码工具之后、MCP 工具之前；系统提示的工具行与准则与 Python 相同；`/web_search`、`/fetch_url` 两个命令列在 `/mcp` 之后，与 Python 一样是直通命令（原文发给模型）。两个工具都声明 `readOnlyHint`，所以 ask 模式不问（Invariant 8）；Auto 不管它们读什么、发什么（Auto 不是沙箱）。`fetch_url` 的安全规则与 Python 相同：只到公网（字面地址的各种写法、按惯例是本地的名字、解析到非公网地址的名字、重定向的每一跳都检查）；不用代理时连接检查过的地址，`Host` 与 TLS 服务器名是原来的名字（`reqwest` 的解析器只回答这个名字）；代理从环境变量选（`HTTP(S)_PROXY`、`ALL_PROXY`、`NO_PROXY`，与 `urllib` 的读法相同），这时只拒绝不用查询就能判断的；最多 5 MiB、5 次重定向、共 30 秒；HTML 转文字的扫描与输入成线性，在异步线程之外运行；结果文字、说明与 `details` 相同。URL 的解析按 httpx 与 `urljoin` 对齐（拒绝的原因、`Location` 的合并、相对路径去掉空段）。`web_search` 的提供方选择、请求、结果文字与错误文字（`raise_for_status` 的格式）与 Python 相同。共享向量 `tests/conformance/web_access/vectors.json`（由 `pi-python` 算出）：Python 消费者 148 项、Rust 消费者 6 组都通过。验证（Linux）：`zycode-web` 单元测试 108 项（`test_fetch_url_safety.py` 与 `test_web_access.py` 的移植；假网络，加上回环地址上的真实客户端：不跟随重定向、代理收到完整 URL、不读环境里的代理、超时、固定地址的请求带原来的名字、TLS 按名字检查证书）；`zycode-acp` 全部测试通过（工具与命令列表的期望值随之更新）。没有验证：Windows 与 macOS（`crates-ci.yml` 在 PR 上运行这些测试）；真实的 Brave、Tavily、SearXNG 与真实网站；Python 在 Windows 注册表与 macOS 系统设置里找到的代理。差异见 §6 第 23 项（已接受）。`vectors.json` 由 `scripts/gen_web_access_vectors.py` 用 `pi-python` 生成（`--check` 检查文件是否最新）。

## 4. 不在 v1 的范围

- `workflow`（`pi-dynamic-workflows`）：留在 `pi-python`（RM-4）。
- `codemode`：已定，D4 用 QuickJS（`rquickjs`，在 `pi-rust` 进程内运行，脚本写 JavaScript）；不做 Starlark 与 Python Sidecar；要运行 Python `codemode` 的项目用 `engine = "python"`（用户，2026-12-09）。还没有排期。实现时的推荐（没有定）：脚本格式照上游 `pi-codemode`（JavaScript 的 async 函数体，顶层可用 `await` 与 `return`）；脚本里的每个工具调用经过 harness 的同一条权限路径，来源标为 `codemode`；用 `rquickjs` 的内存上限、栈大小与中断回调做限制、超时与取消。注意：`rquickjs` 打开 `rust-alloc` 或 `allocator` feature 时内存上限不起作用。
- TUI 进程内直连：D6 已允许（用户，2026-12-08）。它属于 Phase 3，不在 v1。接入之前要先定剥离计划 ADR8 的待定项（安全边界、崩溃隔离、一致性测试、桌面端）。

## 5. 运行

```bash
cd crates && cargo build -p zycode-acp --release
PI_ACP_CONTRACT_COMMAND="$PWD/target/release/pi-rust" \
  ../.venv/bin/python -m pytest ../packages/pi-agent-cli/tests/test_acp_stdio_contract.py -q
```

`pi-rust` 读 `PI_USE_MOCK=1`：此时所有模型都用 `mock`，不联网。这时 `PI_TEST_TOOL_CALL`（`{"name": …, "arguments": {…}, "id": …}`）让 mock 模型在还没有工具结果的回合里调用这个工具。工具调用的契约测试：

```bash
PI_ACP_CONTRACT_COMMAND="$PWD/target/release/pi-rust" \
  ../.venv/bin/python -m pytest ../packages/pi-agent-cli/tests/test_acp_stdio_tools.py -q
```

## 6. 与 Python 的差异记录

| # | 位置 | 差异 | 状态 |
|---|---|---|---|
| 1 | `zycode-core` 参数校验 | 只查 `required` 与各字段的 `type`；错误文字与 pydantic 不同。pydantic 的宽松模式接受 `"limit": "5"` 与 `"limit": true` 并转换；`pi-rust` 拒绝，模型要多调用一次 | 待定 |
| 2 | 系统提示词 | 没有 pi 文档的几行（`pi-rust` 不带文档）；没有内置技能（`skill-creator` 讲的是 `pi-python` 的安装方法，`include_builtin_skills` 不起作用）；没有 “You can inspect PI_* environment variables” 一行（`bash` 不给命令 `PI_*` 变量，第 7 项）。技能的 frontmatter 用 YAML 1.2 解析（`yaml-rust2`），Python 用 YAML 1.1（PyYAML）：`yes` / `no` / `on` / `off` 按 1.1 读成真假，其他 1.1 独有的写法（如八进制 `010`、`1_000`）结果可能不同 | 接受 |
| 3 | 权限模式 | Auto 与 Python 相同（M2.4）。不同：`pi-rust` 没有工作流子代理与 codemode，所以记录的 `subagent` 总是 `false`，也没有按来源的检查；它不加载扩展，所以回合里叫 `bash` / `write` / `edit` 的工具就是内置的那个（Python 按对象判断）；`/auto-log` 读会话文件里此刻的全部记录（含别的进程写的），Python 读打开时的记录加本进程写的 | 接受 |
| 4 | 扩展项 | X1 `pi/session/delete`、X9 steer、X10 `/btw`、X11 单写者锁（见第 16 项）与 X12 都有（M2.3）；`initialize` 的 `pi/capabilities` 与 Python 相同（`steer`、`btw`、`singleWriter`、`toolName`）。客户端给的 `mcpServers` 自 M2.4 起连接（`zycode-mcp`），`/mcp` 命令也有；差异见第 20 项。原来发的“没有连接”提示（`mcp_notice.py` 的文字）已删除 | M2.4 后相同 |
| 5 | Provider | 有 OpenAI 格式（`openai`；`deepseek` 的官方 API 与网关）、Anthropic、Gemini（OpenAI 兼容层与原生 API）。DeepSeek 的思考参数、`reasoning_content` 回放与降级与 Python 相同（见 M2.1）。不同：`pi-rust` 自己把消息转成请求，所以没有 Python 的保护“LangChain 的消息与请求条目数不同时不回放”；警告的文字不同 | 接受 |
| 10 | Gemini 原生 API | `pi-python` 只经 LangChain 的 `init_chat_model` 访问 `google_genai`，不发思考参数；`pi-rust` 按 Invariant 5 发 `thinkingConfig`。工具参数的 schema 只留 Gemini 接受的键；失败的工具结果发 `{"error": …}`，其他发 `{"output": …}`；密钥读 `GOOGLE_API_KEY`，再读 `GEMINI_API_KEY` | 接受 |
| 11 | Gemini 签名 | OpenAI 兼容层上，`pi-rust` 记下 `tool_calls[].extra_content.google.thought_signature` 并原样发回（存为工具调用的 `thoughtSignature`，pi-ai 的字段名；Python 读这类会话时保留该键）。`pi-python` 不发回 | 接受 |
| 12 | Anthropic | 关闭思考且调用方未给值时 `max_tokens` 为 8192（LangChain 按模型选值）；没有 `signature` 的思考块（来自别的 provider）不发；失败消息里的工具调用、空的文本块不发（API 会拒绝）。`pi-python` 照发，会得到 400 | 接受 |
| 13 | TLS 根证书 | `SSL_CERT_DIR` 读文件夹里的每个文件（OpenSSL 的 `capath` 只认哈希文件名）；`SSL_CERT_FILE` / `SSL_CERT_DIR` 读不了或没有证书时，记一条警告并用内置根证书（httpx 在建客户端时报错） | 接受 |
| 14 | 没有结果的工具调用 | 一批工具调用在中途取消后，后面的调用没有 `toolResult`；之后每次请求都会被 OpenAI 与 Anthropic 以 400 拒绝。`pi-rust` 在 `transform_messages` 里先去掉每条失败（`error` / `aborted`）消息里的工具调用（模型流式发出调用时被取消，调用从未运行；pi-ai 整条跳过失败消息，这里保留文字），再给其余没有结果的调用补一条错误结果 `No result provided`（与 pi-ai 的 `transformMessages` 相同；只在发给模型的历史里补，不写进会话文件）。去掉调用后什么都不剩的消息不发：OpenAI 格式跳过既没有文字也没有调用的 assistant 消息（与 pi-ai 相同；Mistral 等会以 400 拒绝），Anthropic 格式先去掉 assistant 消息末尾的 thinking 块（API 拒绝以 thinking 结尾的 assistant 消息；`length` 停在 thinking 之后也是这样），三种格式都不发空的 assistant 消息。`pi-python` 不补（只有 `/btw` 补） | 接受 |
| 15 | 重试 | 证书不被信任（`invalid peer certificate`）与无法构造的请求不重试，立即失败；`pi-python` 对每个连接错误都重试（`APIConnectionError`）。退避没有随机抖动（Python 加 0 到 25%） | 接受 |
| 16 | 会话文件的写入 | 与 Python 相同（X11，Invariant 10）：锁文件 `<sessions>/.locks/<file>.lock`，内容是持有者 JSON `{pid, since, client}`；Unix 上是 `flock`，Windows 上是 `LockFileEx` 锁 1<<30 那一个字节（与 Python 的 `msvcrt.locking` 相同，所以持锁时别的进程仍能读持有者 JSON），所以两种 agent 互斥。锁文件的路径和进程内的锁登记用同一个规范化路径（绝对路径，按文本折叠 `.` 与 `..`，与 Python 的 `abspath` 相同；Windows 上登记再转小写），所以同一个文件的两种写法是同一把锁。持有者 JSON 里的客户端名只留可打印字符（Python 的 `isprintable`；`pi-rust` 用一张短表，未分配的码位不去掉）。一个回合持锁（等 1 秒），回合外的单次写入持锁（等 2 秒）；写之前先读入别的进程追加的完整的行，每行像 `parse_entry_line` 一样检查（`type`、`id`、`parentId`、`timestamp`；`parentId` 还必须是已有的条目，Python 到建上下文时才报错；`leaf` 的 `targetId` 也必须是已有的条目，Python 的 `get_leaf_id` 同样拒绝），有坏行时拒绝追加，内存与文件都不变；新条目的 `parentId` 是文件里最新的叶子；回合开始前把读入的消息以 `_meta {"isReplay": true, "pi/synced": true}` 重放给客户端。别的进程持锁时，回合与删除回答 `session_in_use`（`-32602`，带持有者）。读时跳过写了一半的末行，末行缺换行时下一次写入先补 `"\n"`，文件末尾有没写完的行时拒绝追加。写入失败时回合停止并回答 `-32603`，与 Python 相同；不同的是错误文字：`data.details` 是 “This chat could not be saved: …”（读入失败是 “could not be read”），Python 是 “AgentHarness run failed and failure synthesis also failed”。回合外的写入在等锁时不挡住其他请求（`session/set_config_option` 作为单独的任务运行，与 Python 每个请求一个任务相同）。没有消息的新会话改模型或级别时只记在内存里，不建锁文件（与 Python 相同）。`test_acp_single_writer.py` 对 `pi-rust` 运行，并让 `pi-rust` 与 `pi-python` 轮流写同一个会话；`file_lock.py` 或 `jsonl_storage.py` 改动时 `crates-ci.yml` 也运行它（只在 Linux 上）。会话里改模型、改思考级别时先写文件，写失败时回答错误，设置不变（与 Python 的 `set_model` 相同） | 接受 |
| 6 | 会话 | compaction、`usage_update`、`available_commands_update`（技能命令）与 `session_sync`（X11 `pi/synced`）都有（M2.3）。自动 compaction 的摘要调用失败时两边都什么都不写（`pi-python` 原来写入空摘要，旧的上下文因此丢失；2026-12-08 在 `compaction.py` 修正，与 pi 相同） | 修正后相同 |
| 7 | `bash` | 不向命令暴露 `PI_*` 会话变量（只像 Python 一样把它们从环境里去掉）。查找 `bash` 时不看当前文件夹（`grep` 不运行 `rg`，§6 第 22 项）：Python 在 Windows 上先看当前文件夹（`shutil.which`），那通常是项目，项目放的 `bash.exe` 不能在信任之前运行（Invariant 9）。ACP 的“取消会杀掉 `bash`” 测试只在 Unix 上运行；契约测试只在 Linux 上运行；Windows 的进程树测试只在 CI 上运行 | 接受 |
| 8 | `agentInfo` | `name` 是 `pi-rust`，`version` 是 crate 版本 | 接受 |
| 17 | panic | 工具、`before_tool_call` 或 `after_tool_call` 的 panic 变成一条错误结果（`Tool <name> panicked: …`），模型可以再试，与 Python 捕获 `Exception` 的三处相同；回合本身的 panic 回答 `-32603`，会话不会一直 `busy` | 接受 |
| 18 | `agent.toml` | 读法与 `config.py` 相同：模型 id 是 `id`，否则 `model_id`；`[model]` 没给的 `provider`、`model_id`、`base_url`、`api_key_env` 取顶层的同名键（旧文件的平铺写法）。没用上的值在每个会话建好后提示一次（`config_notes_message` 的文字；同一进程里再次 `load` 或 `resume` 同一个会话不再提示，与 Python 相同）。TOML 写错的提示只给行号、列号和原因，不带那一行的原文（那一行可能有 key）。不同：TOML 写错时 Python 在启动时退出（traceback），`pi-rust` 用 mock 模型启动并提示；模型条目里的 `model = "…"` 两边都不读，`pi-rust` 多提示一句；`[auto]` 两边都读，提示的文字相同（两个未知键时，`pi-rust` 按键名排序列出，顺序可能与 Python 不同）；只有 Python 有的设置（`[codemode]` 等）不提示；`[btw]` 两边都读，提示的文字相同。没有模型时的文字不提 `--setup`（`pi-rust` 没有这个参数） | 接受 |
| 19 | 工具调用 id 的新后缀 | 别的格式的 id（例如 `chatcmpl-tool-…`、`functions.read:0`）改成 `call_` / `toolu_` 时，后缀是原 id 的 SHA-256 的前 24 个十六进制字符，所以每次请求的前缀相同，provider 的 prompt cache 可以用（`docs/benchmarks/RUNTIME-SPEED.md` 的 7.1.2）。PR #174 给 `pi-python` 做同样的改动；它合并之前，`main` 上的 Python 用随机后缀 | PR #174 合并后相同 |
| 9 | 项目信任 | 决定、指纹、`trust.json` 与问题都与 Python 相同（M2.3）。不同：`pi-rust` 不加载 Python 扩展与保存的工作流，所以项目只带这两样时不问，也不提示（`pi-python` 打开这个项目时会问）；“Skipped project resources” 提示只列提示词文件与技能 | 接受 |
| 20 | MCP | 与 `pi-mcp` 相同（M2.4）。不同：Streamable HTTP 没有 GET 流（服务器主动发的消息）与断点续传（`Last-Event-ID`）；一个回答流结束而没有回答时，这次调用按断线处理，下一次调用重连；POST 的回答是 202 与 404 以外的非 2xx 状态，或发送中途出错时，立即结束连接；不按 `outputSchema` 检查 `structuredContent`（Python SDK 用 jsonschema 检查）；连接错误的文字来自 `reqwest`，不同于 `httpx`；`resource_link` 转成的文字没有 LangChain 加的随机 `id`；重定向只跟随不换源的 307 / 308；启动超时也包括打开传输；stdio 服务器的 stdout 里不是 UTF-8 的字节换成替换字符；stdio 服务器在自己的进程组里（Unix `process_group(0)`），结束时结束整个组；stdio 服务器的进程结束由 stdout 的 EOF 发现；没有 `name` 的工具跳过，没有 `inputSchema` 的用 `{}`；标注只认 JSON 布尔值（Python SDK 的 pydantic 会把 `"true"` 这样的值转成布尔值）；没有延迟暴露（第 4 节：没有 `codemode`）。工具列表在每个 prompt 开始时取：启动慢的服务器的工具在下一个 prompt 加入，Python 在同一个 prompt 的下一个模型回合就加入（`prepare_next_turn`） | 接受 |
| 21 | 工具定义 | 7 个工具的说明文字相同，但发给模型的定义有两处不同。顺序：`pi-python` 按名字排序（`create_all_tools`），`pi-rust` 用 pi 的顺序（`read`、`bash`、`edit`、`write`、`grep`、`find`、`ls`）。参数 schema 的写法：`pi-python` 用 pydantic 生成（`title`、`anyOf [..., null]`、`default: null`，`edit` 有 `$defs`），`pi-rust` 用 pi 的写法；去掉这几样后两边相同。工具的 JSON 是 6,538 对 5,228 个字符。FrontierHarness 试点中发现（RM-5 报告 §8.3），没有分开测对结果的影响。已定，接受（用户，2026-12-09） | 接受 |
| 22 | `grep` | `pi-python` 运行 `rg --json --line-number --hidden`；`pi-rust` 在进程内搜索，不运行 `rg`，也不要求装 `rg`（`zycode-tools/src/grep_engine.rs`）。它用 ripgrep 自己的库（`grep-regex`、`grep-searcher` 与 `ignore` 的匹配器）和 `rg` 的设置：同样的正则写法、隐藏文件、`.rgignore` / `.ignore` / `.gitignore`（只在仓库里）/ `.git/info/exclude` / 全局 excludes 文件（也读路径的上级文件夹）、`glob` 以进程的当前文件夹为根、不跟随符号链接、遍历到的二进制文件在含 NUL 的读缓冲处停止、直接给出的文件全部搜索。`tests/grep_matches_rg.rs` 在 31 个路径与选项的组合上与 rg 14.1 比较找到的行，全部相同（没有 `rg` 时跳过）。不同：(1) 顺序固定：一个文件夹先列文件、后列子文件夹，各按名字排序，`.` 开头的名字排在后面；rg 的顺序每次不同，所以达到 `limit` 时留下哪些行也不同。(2) 读不了的文件跳过；rg 报错、以 2 退出，Python 工具因此整个失败（只是 `limit` 先到时不失败）。(3) `.jj` 文件夹算作仓库，与 `ignore` 0.4.35 和较新的 rg 相同；rg 14.1 不认它。(4) 直接给出的路径不是普通文件（FIFO、设备）时不搜索，rg 会去读它。(5) 没有 `rg` 时，`pi-python` 用 Python 的退路（跳过 `DEFAULT_IGNORE_DIRS`，不读忽略文件）；`pi-rust` 总是用上面的规则。`find` 的结果与顺序不变，只是多个线程读文件夹。Windows 与 macOS 上没有运行这些测试。已定，接受（用户，2026-12-09） | 接受 |
| 23 | `web_search`、`fetch_url` | 与 `pi-web-access` 相同（M2.6）。不同：(a) HTML 只用简单的转换器；Python 装了 `trafilatura` 时先用它（可选依赖，打包的 agent 不带）。(b) 代理只从环境变量读；Python 的 `urllib` 在 Windows 上还读注册表，在 macOS 上读系统设置。(c) URL 用 URL 标准解析（`url` crate），与 httpx 不同之处已对齐到向量里的每一项；剩下的：路径里的 `\` 发成 `%5C`（httpx 原样发），`%2e` 路径段读作 `.`，国际化名字用 UTS 46 映射（IDNA 2008 拒绝的名字，例如带表情符号的，`pi-rust` 会去取，Python 说 “not a valid URL”；映射成地址的名字两边都拒绝）。(d) 字符集用 Encoding Standard（`encoding_rs`）：`latin-1` 按 windows-1252 解码（0x80–0x9F 不同），Python 认识而它不认识的（`cp437`、`utf-7`）按 UTF-8 读。(e) `max_length` 为 0 或负数时用默认的 2000 行（Python 对负数的结果没有意义）。(f) 错误文字里来自库的部分不同：连接与读取错误（`reqwest`）、`Location` 无效的原因、JSON 解析错误（`serde_json`）；状态行用标准的原因短语，不用服务器发的。(g) `web_search` 发 `User-Agent: pi-python/0.1 (web-access extension)`（httpx 发它自己的）；结果里的数字、列表与对象写成 JSON，不写成 Python 的 `repr`。(h) 两个工具总是有；`pi-python` 只在装了这个扩展时有。命令顺序固定（`/auto-log`、`/mcp`、`/web_search`、`/fetch_url`），Python 按扩展加载的顺序。已定，接受（用户，2026-12-09） | 接受 |

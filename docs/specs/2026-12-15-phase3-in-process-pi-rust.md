# Phase 3：`zypi` 在进程内直连 `pi-rust`（决策草稿）

> **状态**（2026-12-18）：**Phase 3 结束**（用户，2026-12-18）。代码在 #199–#221 中合并，在 1.7.0 中发布。门禁的结果、与门禁不同的地方以及移出 Phase 3 的事项见 §6.5.2。
>
> 开始时的状态（2026-12-15）：已定，开始 Phase 3（用户，2026-12-15）。4 个未定项都已定（用户，2026-12-15）：Q1 C2，Q2 A2，Q3 B3，Q4 D1（§0）。§6 是实施计划；§6.1 的 4 个前置步骤 P1–P4 已写好（§6.1.1），和本文在同一个 PR 里；其余步骤还没有开始。各节"方案（定之前写的）"保留定之前的方案与代价，供以后查。
>
> 来源：[路线图](2026-11-25-zycode-refactor-and-roadmap.md) §4.3、§5.2 Phase 3、§7（D6 与"D6 的后果与未定的部分"）；[剥离计划](../PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md) P1、P4、P5、ADR1、ADR8、D.4。代码的事实读自 `main` `d79c25b`。

## 0. 4 个未定项与建议

| # | 未定项 | 建议 | 本文 |
|---|---|---|---|
| Q1 | 进程内怎样接、一致性测试怎样测到进程内的路径（路线图 §7 (d)） | **已定，C2：直接做类型化 API，加双适配器场景测试（用户，2026-12-15）**。建议是 C3，没有采用 | §3 |
| Q2 | 安全边界（§7 (b)，剥离计划 P5） | **已定，A2：A1 的全部，再把 Sentry 与 Mixpanel 从 `zypi` 的依赖图里删掉（用户，2026-12-15）**。建议是 A1 | §4 |
| Q3 | 崩溃隔离（§7 (c)） | **已定，B3：`zypi` 改为 `panic = "unwind"`，加一个 panic hook，agent 以外的 panic 仍和现在一样结束进程（用户，2026-12-15）** | §5 |
| Q4 | 桌面端是否也直连（§7 第 3 点） | **已定，D1：不直连。Phase 3 不改 daemon，`zycode-daemon` 仍用 `pi-rust` 的 ACP 子进程（用户，2026-12-15）** | §5.4 |

Q1 决定 TUI 调用 agent 的形状；Q2 至 Q4 的方案按 C2 写。

## 1. 现在的代码（与决策有关的事实）

1. `zypi` 经 ACP 子进程运行 `pi-rust`（1.6.0 起的默认引擎）。`tui/crates/codegen/pi-pager/src/acp/spawn.rs` 启动子进程；`pi-pager` 用 `agent-client-protocol` 0.10.4 讲 ACP。
2. `pi-rust` 的会话逻辑在 `crates/zycode-acp/src/agent.rs`（3,213 行）。它是一个 ACP 处理器：输入与输出都是 JSON-RPC 文本，经 `rpc::Connection`（`mpsc::UnboundedSender<String>`）。路线图 §4.3 写进程内调用 `zycode-harness`；但 `zycode-harness` 只有会话文件、压缩、技能等（约 3,000 行），一轮对话、`steer`、`/btw`、权限询问、项目信任都在 `zycode-acp`。所以"进程内调用"实际要调用 `zycode-acp` 的 `Agent`。
3. 权限：`pi-rust` 自己决定（`zycode-safety` 的规则与 Auto 分类器、`zycode-acp/src/trust.rs` 的项目信任）。要问用户时，它发 `session/request_permission`，`zypi` 显示对话框并回答。`pi-workspace` 里另有一个权限管理器，没有代码启动它；`scripts/tui_baseline.toml` 的 `no_callers` 门禁守着它。
4. OS 沙箱：`zypi` 在 `async_main` 里对自己的进程施加沙箱（`pi_shell::config::apply_sandbox`），子进程继承。进程内的 agent 因此在同一个沙箱里。这一条边界不变。
5. 凭据：`pi-rust` 启动时 `load_local_env` 把 `<home>/local.env` 的键值用 `set_var` 放进环境变量（只在 runtime 起线程之前做）；`--trust-project-extensions` 也用 `set_var`。进程内时，若照搬，`zypi` 的环境变量里就有这些值，`zypi` 启动的每个子进程（编辑器、剪贴板工具、shell 命令等）都继承它们。而且 `zypi` 的 tokio runtime 在那之前已经起了线程，此时 `set_var` 不安全。
6. 会进入同一进程的 `tui/` crate：
   - `pi-crash-handler`：在信号处理器里只记回溯帧（`last-crash.bin`），不转储内存。用户在配置里打开才安装。
   - `pi-diag-server`：只有 `pi-workspace` 的 `workspace_server` 程序启动它。`zypi` 不启动它。
   - `pi-telemetry`（Sentry）：只在运行时的环境变量 `SENTRY_DSN` 或编译时的 `SENTRY_DSN` 有值时才发送；发布流程不设它。`send_default_pii = false`，有 `before_send` 过滤器。
   - `pi-mixpanel`：令牌只来自编译时的 `GROK_TELEMETRY_BUILD_MIXPANEL_TOKEN`；发布流程不设它，所以不发送。
   - `pi-telemetry` 的调试日志（firehose、unified log）写本地文件；它现在记 ACP 更新（`ACP_UPDATE_PAYLOAD_TARGET`）。进程内时，`zycode-llm` 等 crate 的 `tracing` 事件也会进这些文件。还没有查 `zycode-llm` 是否记请求头。
7. panic：`tui/Cargo.toml` 的 `[profile.release]` 与 `[profile.dev]` 是 `panic = "abort"`；发布用的 `release-dist` 继承它。`crates/` 用默认的 `unwind`。`pi-rust` 在 6 处用 `catch_unwind` 把 panic 变成错误：`zycode-core/src/agent_loop.rs` 的工具调用（`guarded`，"工具的一次 panic 不能结束这次运行"）、`zycode-acp/src/agent.rs` 的 `run_turn`（一轮的 panic 回答 -32603）、`zycode-acp/src/auto.rs`、`zycode-safety` 的 `rules.rs` 与 `classifier.rs`、`zycode-tools/src/walk.rs`。在 `abort` 下这 6 处都不起作用，panic 直接结束进程。
8. 测试：`tests/conformance/acp/`（`wire_contract.json`）与 `PI_ACP_CONTRACT_COMMAND` 的契约测试经 stdio 驱动一个 ACP 程序；`crates/zycode-acp/tests/` 也经 stdio。`scripts/tui_pty/` 驱动整个 `zypi`。
9. 桌面端：路线图 §3.2.2（RM-2）定了 `zycode-daemon` 永远是独立进程。daemon 为每个会话启动 ACP worker（`pi-python` 或 `pi-rust`，`crates/zycode-daemon/src/lib.rs` 的 `worker_config`）。桌面应用经 `zycode-client` 连 daemon，不直接运行 agent。

## 2. 不是决策，但接入前要做的事

| 事项 | 事实 | 要做的 |
|---|---|---|
| 工具链 | `tui/rust-toolchain.toml` 是 1.94.0；`crates/Cargo.toml` 的 `rust-version` 是 1.96 | `tui/` 先升到 ≥ 1.96（同时改 `scripts/tui_baseline.toml` 的 `channel`），单独一个 PR |
| 两个工作区 | `tui/` 与 `crates/` 各有 `Cargo.lock` | `tui/` 用 path 依赖 `crates/`；共同依赖（`tokio`、`reqwest`、`rustls` 等）的版本在 `tui/Cargo.lock` 里合并，可能要先对齐 |
| 依赖图上限 | `graph.max_nodes` 是 954 | 加入 `zycode-*`（含 `tokenizers`、QuickJS 将来也会来）会超过；接线 PR 有意抬高并写明原因 |
| 环境变量 | 第 1 节第 5 点 | `local.env` 与信任开关改为显式传给 `Agent` 的配置，不用 `set_var`（Q2 的一部分） |
| 门禁 | `deny_crates`、`deny_words`、`session_disk_reads`、`no_callers` | 接线 PR 重看（路线图 §7 第 4 点）。按 C2，会话列表与恢复经类型化 API 由进程内的 `zycode-harness` 给出（剥离计划 P4、ADR1 的 2026-12-08 修订）；`pi-pager` 自己的代码仍不读会话文件，`session_disk_reads` 照旧守着 `pi-pager` 等 crate |
| 剥离计划 D.4 | "`pi-agent` 留给将来的 pi-rust；不做 `pi-workspace` 的重构" | 已定，D.4 不适用了（用户，2026-12-15）；§6.4 的批次 1 与批次 3 照做 |

## 3. Q1：进程内怎样接，以及一致性测试

### 决定

已定，C2：直接做类型化 API，并加双适配器场景测试（用户，2026-12-15）。建议的 C3（先 C1 再按需 C2）没有采用。后果：

- 先从 `zycode-acp/src/agent.rs` 抽出类型化的会话服务，ACP（`pi-rust` 程序、daemon 的 worker）改为它外面的适配器；接线在这之后。
- `zypi` 的 `InProcessPiRustBackend` 实现路线图 §4.3 的 `SessionBackend`，含 `Arc<BackendEvent>`、`event_seq` 与 `snapshot_session()`；Phase 3 退出门禁里的 RM-6 `Lagged` 单测照旧要做。
- 一致性：同一套场景经 ACP 适配器与进程内后端各跑一遍，比较归一化后的事件序列；现有 ACP 契约测试继续守 ACP 适配器。

### 方案（定之前写的）

**C1：进程内仍讲 ACP（内存通道）。** `zypi` 在自己的 tokio runtime 里创建 `zycode-acp` 的 `Agent`，用一对内存通道代替子进程的 stdin 与 stdout。`pi-pager` 的 ACP 客户端代码不变，只是传输变了（`spawn.rs` 旁边加一个"进程内"分支）。
- 得到：没有子进程，冷启动少一次进程启动与 `initialize` 往返；现有全部 ACP 测试只要换传输就测到进程内的路径；权限仍经 `session/request_permission`，决定者不变；ADR1（会话只经 `session/list`）不用推翻，`session_disk_reads` 门禁不变。
- 代价：仍有 JSON 编码与解码（每条消息微秒级）；得不到路线图 §4.3 设想的类型化 `SessionBackend`（`Arc<BackendEvent>`、原生 `/tree`、`snapshot_session`）。§4.3 的 RM-6 `Lagged` 恢复不适用（ACP 通道不丢事件）。

**C2：类型化 API + 双适配器场景测试。** 从 `zycode-acp/src/agent.rs` 抽出一个类型化的会话服务（方法与事件是 Rust 类型），ACP 变成它外面的一层适配器。`zypi` 的 `InProcessPiRustBackend` 直接调用服务。写一套场景测试（提示、工具调用、`steer`、`/btw`、取消、权限、加载、列表、压缩），同一套场景分别经 ACP 适配器与进程内后端运行，比较归一化后的事件序列。
- 得到：§4.3 的全部设想；进程内与 ACP 两条路径的行为由同一套场景守住。
- 代价：重构 3,213 行的 `agent.rs`；新写一套测试框架；`pi-pager` 里要加一条与 ACP 并行的事件路径（今天它的状态机按 ACP 通知写）。工作量大约是 C1 的数倍，而且在拿到第一个直连版本之前完成。

**C3（建议）：先 C1，再按需 C2。** Phase 3 第一步按 C1 接线并发布。以后某个功能确实需要 ACP 带不了的东西（例如原生 `/tree` 或大 Diff 共享），再按 C2 抽类型化 API，并在那一步加双适配器场景测试。
- 得到：最快拿到直连；测试从第一天就覆盖进程内路径；C2 的工作只在需要时做。
- 代价：路线图 §4.3 与 §5.2 的"`SessionBackend` Trait"一句要改写为"后做"；Phase 3 退出门禁里的 RM-6 `Lagged` 单测推迟到 C2。

### 一致性测试怎样测到进程内（3 个方案通用的部分）

- 在 `crates/zycode-acp` 加一个进程内传输（例如 `serve_in_process(...) -> (Sender, Receiver)`），并让 `crates/zycode-acp/tests/` 的契约测试对 stdio 与进程内各跑一遍。
- `tests/conformance/acp/wire_contract.json` 加一个 Rust 驱动，用进程内传输回放。
- `scripts/tui_pty/` 的探针在 Linux 上以进程内模式再跑一遍（Phase 3 退出门禁已经要求）。

## 4. Q2：安全边界

### 决定

已定，A2（用户，2026-12-15）：A1 的全部（权限决定者不变、`local.env` 不进环境变量、两条门禁、日志检查），再把 Sentry 与 Mixpanel 从 `zypi` 的依赖图里删掉。后果：

- `pi-telemetry` 拆成两部分：本地日志（firehose、unified log、`tracing` 层）留下；向外发送的 Sentry 与 `pi-mixpanel` 不再进 `pi-pager-bin`。`pi-telemetry` 还带 OpenTelemetry 的 OTLP 导出（`opentelemetry-otlp`），它也能向外发送；用户的决定没有提到它，拆分时先查它在 `zypi` 里是否会启动，再问用户。
- 新门禁：`deny_crates` 加 `sentry`、`pi-mixpanel`（以及拆出来的发送 crate），`zypi` 的依赖图里不得出现。
- 运行时的 `SENTRY_DSN` 不再有作用；CHANGELOG 写明。
- 这一拆分与接线无关，可以单独一个 PR，放在接线之前。
- 做了（P2，§6.1.1）。没有拆成两个 crate：`zycode` 本来就不用 Sentry 与 Mixpanel，所以直接删掉，`pi-telemetry` 留下产品事件、OpenTelemetry 与 unified log。
- OTLP 导出（查过，2026-12-15，`pi-pager/src/tracing.rs`、`pi-shell` 的 `resolve_external_otel_config`、`pi-telemetry/src/external/`）：`zypi` 启动时调用 `pi_telemetry::external::init`，但默认关。只有下面之一打开它时才向外发送：`requirements.toml` 的固定值、环境变量 `GROK_EXTERNAL_OTEL`、配置的 `[telemetry] otel_enabled`。它只发事件与指标，用户的提示与工具细节另有开关（`otel_log_user_prompts`、`otel_log_tool_details`）。旧的内部 trace 管线已经没有导出器，只剩配置项。用户定了（2026-12-16）：**单开 PR 删掉**，结果见 §6.1.2。

### 方案（定之前写的）

前提：OS 沙箱这一条边界不变（第 1 节第 4 点）。变的是：凭据在哪个进程的内存与环境变量里，谁决定工具权限，以及哪些 `tui/` 代码能看到 agent 的数据。

**A1（建议）：决定者不变，凭据不进环境变量，加门禁。**
- 权限仍由 `pi-rust` 的代码决定（`zycode-safety`、`zycode-acp` 的信任），TUI 只显示问题并回答。按 C2，类型化服务经一个回调（例如 `PermissionPrompter`）向调用方要答复：ACP 适配器把它变成 `session/request_permission`，`zypi` 显示对话框。服务只收"允许一次、总是允许、拒绝"这类答复，规则与 Auto 分类器不搬进 TUI。双适配器场景测试里含权限的场景（含 Auto 模式与不信任的项目）。
- `local.env` 与 `--trust-project-extensions` 改为显式配置传给 `Agent`；进程内模式不对 `zypi` 进程调用 `set_var`。`zypi` 启动的子进程不再拿到 `local.env` 里的值。
- 新门禁（`scripts/tui_baseline.toml`）：`tui/crates` 里只有接线的那一个模块可以引用 `zycode_acp`、`zycode_llm`、`zycode_safety`；`no_callers` 保持 `pi-workspace` 的权限管理器不被启动。
- 复审结论写进本文（第 1 节第 6 点已列）。一项要改：进程内模式下，`zycode-*` 的 `tracing` 事件不写进 `pi-telemetry` 的 firehose 与 unified log，或者先证明它们不含密钥与请求头。Sentry 与 Mixpanel 维持现状（发布构建里关闭）。
- 代价：一个配置结构的改动（`zycode-acp` 与 `pi-rust` 的 `main` 都要改）；两条门禁；一次日志检查。

**A2：A1，再把 Sentry 与 Mixpanel 从 `zypi` 的依赖图里删掉。**
- 得到：`zypi` 里不再有向外发送遥测的代码，不用再靠"发布构建不设令牌"。
- 代价：`pi-telemetry` 有 20,064 行，很多 crate 用它；要拆出一个只有本地日志的部分。与 Phase 3 的目标无关，工作量大。可以以后单独做。

**A3：凭据不进 TUI 进程。** agent 在进程内，但模型请求经一个小的辅助进程（或 daemon）发出，凭据只在那个进程里。
- 得到：凭据与 TUI 分开，和今天一样。
- 代价：又加回一个进程和一条 IPC，直连的大部分好处没有了；同一用户的进程本来就能读 `~/.zycode`，这条边界的实际价值小。不建议。

## 5. Q3：崩溃隔离

### 决定

已定，B3（用户，2026-12-15）：`tui/` 改为 `panic = "unwind"`，加一个 panic hook。agent 保护范围以内的 panic 交给 `catch_unwind`（一轮结束或变成工具错误）；以外的 panic 由 hook 恢复终端、写崩溃报告、结束进程，与今天一样。要做的：task-local 标记与 hook 的代码和测试；`pi-crash-handler` 加 hook 一条写报告的路径；agent 自己 `tokio::spawn` 的任务逐个包起来；量 `release-dist` 二进制大小与启动时间的变化，写进 PR。

### 方案（定之前写的）

事实见第 1 节第 7 点：在 `abort` 下，`pi-rust` 已经写好的 6 处 panic 保护全部失效。今天经 ACP 时，工具的一次 panic 变成给模型的错误结果；进程内时，它会结束整个 `zypi`。

**B1：只改 profile。** `tui/` 的 `release` 与 `dev` 改为 `panic = "unwind"`。
- 得到：`pi-rust` 的 6 处保护生效，行为与经 ACP 时一样。
- 代价：TUI 自己的代码也变了：tokio 任务里的 panic 不再结束进程，而是被 tokio 收下（`JoinError`），某个 UI 任务可能静静地停掉，界面卡住，也不留崩溃报告。二进制变大（unwind 表），要量。

**B2：保持 `abort`，让 `pi-rust` 不 panic。** clippy 禁止 `zycode-*` 里的 `unwrap`、`expect`、下标越界等，逐个改掉。
- 得到：`zypi` 的 profile 不变。
- 代价：第三方 crate 里的 panic 仍会结束 `zypi`；审计面很大，永远做不完；6 处现有保护等于作废。不建议。

**B3（建议）：B1，再加一个 panic hook。** 改为 `unwind`，同时装一个 panic hook：panic 发生在 agent 的保护范围以内（`guarded`、`run_turn` 等，用 task-local 标记），就交给 `catch_unwind`；在保护范围以外（TUI 自己的代码），hook 和今天一样恢复终端、写崩溃报告、结束进程。
- 得到：agent 的 panic 只结束一轮或变成一个工具错误；TUI 的 panic 行为不变。
- 代价：hook 与标记的代码和测试（`pi-crash-handler` 现在靠 SIGABRT 写报告，要加 hook 一条路径）；agent 自己 `tokio::spawn` 的任务不继承 task-local 标记，要逐个包起来；二进制大小要量；`print_mode`（`-p`）一样适用。

### 5.4 Q4：桌面端是否也直连

桌面应用不运行 agent：它经 `zycode-client` 连 `zycode-daemon`，daemon 为每个会话启动 ACP worker（第 1 节第 9 点）。所以"桌面端直连"实际是"daemon 在进程内运行 `pi-rust`"。

**决定**：已定，D1，不直连（用户，2026-12-15）。daemon 不改；类型化服务（Q1）抽出后，daemon 的 `pi-rust` worker 仍是经 ACP 适配器的独立进程。

方案（定之前写的）：

**D1（建议）：Phase 3 不做，daemon 仍用 `pi-rust` 的 ACP 子进程。**
- 得到：不改 daemon；一个会话的 panic 或卡死只影响这个会话的 worker；VS Code、桌面、`zypi attach`、聊天网关都照旧。
- 代价：每个会话一个进程；会话启动慢一次进程启动。以后若要改，单独定。

**D2：daemon 也进程内运行 `pi-rust`（复用 Q1 的类型化服务）。**
- 得到：进程少，会话启动快。
- 代价：daemon 同时服务桌面、`zypi attach`、VS Code 与聊天网关；一个 agent 的崩溃或内存问题影响所有客户端的所有会话（B3 能收下 panic，收不下死循环与内存耗尽）；`pi-python` 仍要子进程，daemon 里会有两种 worker 形态。

**D3：先不定，TUI 直连发布并稳定一个版本后再定。**
- 得到：用 TUI 的经验再决定。
- 代价：路线图上这一项继续开着。实际效果与 D1 相同。

## 6. Phase 3 实施计划

每一步是一个或几个 PR，每个 PR 单独可回滚，CI 全绿才合并。合并要用户说，用 squash。发版另定。

### 6.1 前置（互不依赖，可以并行）

| 步 | 内容 | 退出条件 |
|---|---|---|
| P1 | `tui/` 工具链升到 ≥ 1.96（`rust-toolchain.toml` 与 `scripts/tui_baseline.toml` 的 `channel`），修新的 clippy 警告 | `tui-ci` 全绿，`max_warnings = 0` |
| P2 | 拆 `pi-telemetry`（Q2）：本地日志留下，Sentry 与 `pi-mixpanel` 移出 `pi-pager-bin`；`deny_crates` 加 `sentry`、`pi-mixpanel`；查 OTLP 导出在 `zypi` 里是否启动，结果报给用户再定 | `cargo tree -p pi-pager-bin` 里没有这两个；`graph.max_nodes` 下降 |
| P3 | `tui/` 改 `panic = "unwind"`，加 panic hook（Q3）。这一步还没有 agent：hook 对所有 panic 都和今天一样（恢复终端、写报告、结束进程）；"agent 保护范围"的标记接口先放空 | TUI 的 panic 测试（主线程与 tokio 任务各一个）都写报告并结束进程；`release-dist` 大小与启动时间的前后对比写进 PR |
| P4 | `zycode-acp` 的配置不再用 `set_var`：`local.env` 与 `--trust-project-extensions` 作为显式配置传给 `Agent`（Q2）；`pi-rust` 的 `main` 改用它 | 现有 `zycode-acp` 测试全绿；`pi-rust` 的子进程（bash 工具）仍能拿到 `local.env` 的值（按今天的行为，由工具的环境变量显式传） |

#### 6.1.1 前置的结果（2026-12-15）

4 步都写好了，和本文在同一个 PR 里，每步一个提交。数字是这一轮在一台 Linux 云 VM（4 核，15 GB）上的实测。

- **P1**：`tui/rust-toolchain.toml` 与 `scripts/tui_baseline.toml` 的 `channel` 从 1.94.0 直接升到 1.96.0（跳过 1.95；`crates/` 要 1.96）。`tui_baseline.py check` 全部门禁通过：消费者构建 0 条警告，`--workspace --tests` 0 个错误。
- **P2**：删 Sentry 与 Mixpanel（不是拆）。删了 `pi-telemetry/src/sentry.rs`、`pi-mixpanel` crate、客户端的 Mixpanel 路径、`mixpanel_token` 与 `mixpanel_enabled` 配置项，以及 `pi-shell` 里只给 Sentry 用的错误上报开关（`is_error_reporting_disabled_sync` 与它的 `SyncBoolFlag`）。不再有作用的变量：`SENTRY_DSN`、`GROK_TELEMETRY_MIXPANEL_TOKEN`、`GROK_TELEMETRY_MIXPANEL_ENABLED`、`DISABLE_ERROR_REPORTING`、`GROK_ERROR_REPORTING`；配置里的 `[telemetry] mixpanel_*` 与 `[diagnostics] error_reporting` 不再被读。依赖图 954 → 942（离开的有 `sentry` 的 10 个包、`pi-mixpanel`、`os_info`、`uname`、`hostname`、`ureq`、`ureq-proto` 等）；`deny_crates` 加 `sentry`、`pi-mixpanel`，`graph.max_nodes` 降到 942；`THIRD-PARTY-NOTICES` 删了 14 条。OTLP 见 §4。
- **P3**：`tui/Cargo.toml` 的 `release` 与 `dev` profile 改 `panic = "unwind"`（`release-dist` 继承）。新模块 `pi_crash_handler::panic_policy`：`install_abort_on_panic()` 在 `main` 第一行包住 panic hook，不在 agent 保护范围里的 panic 先跑原来的 hook（终端恢复、打印），再 `abort`，崩溃处理器照旧在 `SIGABRT` 上写报告；`enter_agent_scope()` 是保护范围的标记（按线程计数），现在没有调用者，S5 再用。测试：主线程 panic 与 tokio 任务里的 panic 都以 `SIGABRT` 结束并留下崩溃报告；保护范围里的 panic 被 `catch_unwind` 接住，进程继续。大小与启动时间见下面的表。
- **P4**：没有按原计划把 `local.env` 作为显式配置传给 `Agent`，而是新加 `zycode_core::env`：一个只读的覆盖层。`local.env` 的值是默认值（进程里有同名变量时不用），`--trust-project-extensions` 是强制值；`pi-rust` 读变量都经过它（API key、代理与 CA、`DEEPSEEK_API_BASE`、MCP 设置、`PATH`），bash 工具与 MCP stdio 子进程拿到它的值。这样改动小，进程内的 `zypi` 也不会把这些值放进自己的环境变量。`crates/` 里 agent 的代码不再调用 `set_var`（`zycode-daemon` 改 `PATH` 的一处在 daemon 进程里，不在 agent 里，没有动）。

P3 的大小与启动时间（`cargo build --release -p pi-pager-bin`，Linux x86_64 云 VM，4 核，同一份代码 dd32936，只差 `panic`；启动时间是 `zypi --version` 20 次的平均）：

| | `panic = "abort"` | `panic = "unwind"` | 差 |
|---|---|---|---|
| 二进制（不 strip） | 62.1 MB | 80.6 MB | +30% |
| 二进制（strip） | 51.7 MB | 63.4 MB | +23% |
| `zypi --version` | 23 ms | 23 ms | 0 |

没有测 `release-dist`（thin LTO、`codegen-units = 1`），它的差可能不同；退出门禁要的 `release-dist` 对比留到 W2 前补。

#### 6.1.2 删 OTLP 导出（2026-12-16）

用户在 P1–P4 合并前定了（§4）：OTLP 导出也删，单开一个 PR。

- 删了 `pi-telemetry` 的 `external/`（向客户自己的 collector 发事件与指标）、`otlp_http.rs`、`redact_common.rs`，`zypi` 启动与退出时对它的调用（`pi-pager` 的 `tracing.rs`、`signal_handler.rs`，`pi-pager-bin` 的 `main.rs`），`TelemetryConfig` 的 10 个 `otel_*` 配置项，事件里只给 OTLP 用的字段（`prompt_text`、`file_path`、`parameters`、`prompt_id`）与 3 个 `ExternalOtel*` 事件，`pi-shell` `EndpointsConfig` 里没人读的内部 OTLP 配置与解析函数，`pi-config-types` 的两个远端开关。
- 不再有作用的变量与配置：`GROK_EXTERNAL_OTEL`，`[telemetry] otel_*`，`requirements.toml` 对它的固定值，以及内部管线的 `OTEL_EXPORTER_OTLP_*`、`GROK_INTERNAL_OTLP_*`。`TelemetryConfig` 不拒绝未知键，所以旧的 `otel_*` 键照常解析，只是不再被读。
- 依赖图 942 → 941。`opentelemetry-otlp` 与它的依赖没有离开：`pi-tracing`（`init_fastrace`，只有 `pi-workspace` 的 `workspace_server` 程序在设了 `GROK_WORKSPACE_OTLP_ENDPOINT` 时调用，它不是 `zypi`）与 `pi-computer-hub-sdk`（`trace_donate`，`zypi` 里没有调用者）还用它们，所以不加 `deny_crates`。`zypi` 里已经没有启动 OTLP 导出的代码。
- 测试：`pi-telemetry --lib` 209 → 103（−106，删掉的代码里的单测），`pi-shell` 611 → 603（−8，外部与内部 OTLP 解析函数的配置测试），还删了 `pi-telemetry/tests/` 里 9 个 OTLP 集成测试文件与 `otlp_collector` 测试工具。


### 6.2 类型化会话服务（Q1）

| 步 | 内容 | 退出条件 |
|---|---|---|
| S1 | 新 crate（暂名 `zycode-session`，crates.io 名 `zycode-pi-session`）：会话服务的类型（请求、事件 `Arc<BackendEvent>` 加 `event_seq`、`SessionStateSnapshot`、权限回调 `PermissionPrompter`）与创建、提示、取消、`steer` | `zycode-acp` 的这几条路径改为调用服务；ACP 契约测试与 `tests/conformance/acp/` 全绿 |
| S2 | 服务加 `/btw`、权限、项目信任、Auto 模式 | 同上，含 Auto 语料测试 |
| S3 | 服务加加载、列表、删除、压缩、`/tree` 分支导航、`snapshot_session()`（`/tree` 后来定为新功能，另做，见 §6.2.3） | 同上；JSONL v3 一致性测试全绿 |
| S4 | 双适配器场景测试：同一套场景（提示、工具调用、`steer`、`/btw`、取消、权限含 Auto 与不信任的项目、加载、列表、压缩）经 ACP 适配器与直接调用服务各跑一遍，比较归一化后的事件序列；进 `crates-ci` | 两条路径的事件序列一致 |
| S5 | agent 的保护范围标记：`guarded`、`run_turn` 等设 task-local 标记；agent 自己 `tokio::spawn` 的任务包起来 | 一个会 panic 的测试工具在服务里变成工具错误，进程不结束 |

#### 6.2.1 S1 的结果（2026-12-16）

- 新 crate `crates/zycode-session`（crates.io 名 `zycode-pi-session`，lib 名 `zycode_session`）。它只放类型与端口，不放实现：
  - 请求与响应用 ACP 的 schema 类型（`agent-client-protocol-schema` 固定为 `=0.11.4`，与 `zypi` 用的版本相同），从 crate 里以 `acp` 导出。这样 `zypi` 的进程内后端与 ACP 适配器说同一套类型，不用再定义一套。
  - `BackendEvent { seq, kind }`：`seq` 从 1 开始，每个会话服务一个计数器（`Emitter`）。`EventKind` 有 3 种：`Session`（ACP 的 `session/update`）、`Queue`（`steer` 队列变化）与 `Extension`（`/btw` 这类扩展通知）。
  - `SessionClient`：一个端口，有 `event()` 与 `request_permission()` 两个方法。计划写的是两个端口（`PermissionPrompter` 加事件流）；合成一个，因为两者总是同一个客户端提供，分开只多一个要同步的对象。
  - `SessionService`：`new_session`、`prompt`、`cancel`、`steer`。`steer` 的请求、拒绝原因与响应也有类型（`SteerRequest`、`SteerRefusal`、`SteerResponse`）。
  - `ServiceError`（原 `zycode-acp` 的 `RpcError` 移到这里；`rpc.rs` 里保留同名别名）。
- `SessionStateSnapshot` 推到 S3，与 `snapshot_session()` 一起做。`zycode-protocol` 已经有 RM-1 的 `SessionStateSnapshot`，S3 时决定用它还是另定。
- `zycode-acp`：`Agent` 不再直接拿 ACP 连接，改拿 `Emitter`；`AcpClient` 把连接包成 `SessionClient`，`Agent::with_client` 给进程内的客户端用。`service.rs` 的 `PiSessionService` 实现 `SessionService`。`session/new`、`session/prompt`、`session/cancel` 与 `_pi/session/steer` 先把 JSON 读成类型化请求，再调用服务。
- 线上 JSON 不变：
  - 读请求是宽松的，与旧代码一样（例如图片没有 `mimeType` 时当作 `image/png`，权限回答读 `optionId` 也读 `option_id`，MCP 服务器配置照旧经 `client_mcp_servers` 读）。
  - 写事件时 `keep_old_wire` 补回旧输出有、schema 类型会省掉的字段（`tool_call` 的 `kind: "other"` 与 `status: "pending"`），并去掉 schema 类型会多写的 diff `"oldText": null`。
  - 一个 `session/update` 读不成 schema 类型时，debug 构建 `debug_assert!` 失败（测试会发现），release 构建退回 `Extension`，照旧发原 JSON。
- 验证：用 mock 模型录了旧程序（main 8a5e21c）6 个场景的线上 JSON（普通提示、工具调用、拒绝权限、bash、`steer`、斜杠命令），新程序在 6 个场景里输出一样（按键排序后比较；对象里键的顺序变了，ACP 不依赖它）。ACP Python 契约测试 54 个对 debug 构建（带 `debug_assert!`）全过。

#### 6.2.2 S2 的结果（2026-12-16）

- `SessionService` 加了 5 个方法：`set_mode`、`set_config_option`（`model`、`thinking_level`、`mode`）、`set_default_mode`（`zypi` 自己的模式设置，即 `pi/yolo_mode_changed`：所有打开的会话和以后的会话，可以设 `always-approve`）、`btw` 与 `btw_cancel`。`/btw` 的请求与响应有类型（`BtwRequest`、`BtwTurn`、`BtwResponse`、`BtwCancelRequest`、`BtwCancelResponse`）。
- 权限问题与项目信任问题不加方法：S1 起就经 `SessionClient::request_permission` 到客户端。S2 用一个进程内的客户端测了它们（`crates/zycode-acp/tests/in_process.rs`）。
- 这个测试找到一个问题：新会话的设置（命令列表、提示、项目信任问题）要等 ACP 程序写完 `session/new` 的响应后调用 `Agent::send_notices` 才开始。进程内的客户端没有人调用它，所以一个需要信任问题的项目的第一个提示一直等。现在 `PiSessionService` 有两种：`PiSessionService::acp`（ACP 程序用，照旧在写完响应后发设置）与 `PiSessionService::in_process`（`new_session` 返回前自己开始设置）。S3 的加载与恢复也照这样做。
- ACP 类型的特性改为 `unstable`，与 `zypi` 用的一样。W2 时 `tui/` 以 path 依赖 `crates/`，cargo 会把两边的特性合在一起；如果 `crates/` 只开一部分，合起来后有的类型会变（例如 `SetSessionConfigOptionRequest.value` 在 `unstable_boolean_config` 下是枚举），代码会编译不过。现在两边一样，`crates/` 在 CI 里就按 `zypi` 的特性编译。
- 线上 JSON：线上对比加了 4 个场景（模式与配置项、`/btw`、项目信任答“不信任”、答“信任”），共 10 个。新程序与 main 一样，只有一处不同：`session/set_config_option` 的 `value` 不是字符串也不是布尔值（例如数字或缺少）时，错误里的 `value` 现在是 `""`，以前是原值。ACP 规定这个值是字符串，没有测试用到这种值。
- Auto 语料测试（`zycode-safety` 的 `parity.rs`：`tests/conformance/auto_mode/` 的规则与底线向量）S2 没有改动，照旧通过。

#### 6.2.3 S3 的结果（2026-12-16）

- `SessionService` 加了 6 个方法：`load_session`、`resume_session`、`close_session`、`list_sessions`（ACP 类型）、`delete_session`（`_pi/session/delete`，X1；`DeleteSessionRequest`、`DeleteSessionResponse`）与 `snapshot_session`。进程内的加载与恢复在返回前开始会话的设置，与 S2 的新会话一样。
- 压缩不加方法：`/compact` 是一个提示，S1 起就经 `prompt` 走服务。
- `/tree` 分支导航不在 S3 做。`pi-rust` 现在没有这个功能：`zycode-harness` 能读 `branch_summary` 条目，但不能换分支；Python 的 harness 有 `navigate_tree`，可是 Python 的 ACP 程序也不提供它。所以 `/tree` 不是移进服务，而是一个新功能（harness 的换分支与分支摘要、服务方法、`zypi` 的界面），要单独定、单独做。
- 快照用 ACP 的更新表示，不用 RM-1 的 `SessionStateSnapshot`。原因：`zypi` 已经会应用 `session/load` 的回放更新，进程内的 `Lagged` 恢复可以用同一段代码（清空会话视图，应用 `history`，再只应用 `seq` 以后的事件）；RM-1 的类型是守护进程的投影（`daemon_epoch`、`ApprovalBroker` 的待批准项、把消息压成文本），`zypi` 要为它另写一套转换。`SessionSnapshot` 有：`seq`、`history`、`running`、`modes`、`config_options`、`commands`、`steer_queue`。
- `history` 是文件里的会话（与 `session/load` 回放的一样），加上正在运行的提示已经显示、但还没写进文件的部分。为此 `Emitter` 现在在一个锁里给事件编号、交给客户端，并按会话记下这部分：连续的文本合成一条，同一个工具调用的更新合成一条，计划只留最后一个；一条消息写进文件时（`persist`，在文件的锁里）删掉显示它的更新。快照在文件的锁里同时读文件和这部分，所以 `seq` 以前的事件都在快照里，以后的都不在。事件现在按编号的顺序到客户端（以前不保证）。
- 已知的小缺口：MCP 服务器发给用户的行不写进文件，下一条助手消息写进文件时会从快照里消失；并行的工具调用里，一个结果写进文件时不影响别的调用。
- 线上 JSON：线上对比加了 1 个场景（列表、关闭、加载、恢复、删除，含错误），共 11 个。新程序与 main 一样（只有 S2 已记下的那一处不同）。
- 进程内测试加了 1 个：提示等权限问题时取快照（`running`，有提示与工具调用）；提示结束后快照的 `history` 与关闭后再加载时回放的更新完全一样；加载后再取快照也一样；列表、错误的游标、未知的 id、删除两次。
- JSONL v3 一致性测试（`tests/conformance/jsonl_v3/` 与 `zycode-harness` 的 `jsonl_v3.rs`）S3 没有改动，照旧通过。

#### 6.2.4 S4 的结果（2026-12-16）

- 新测试 `crates/zycode-acp/tests/dual_adapter.rs`，在 `crates-ci` 里随 `cargo test --workspace` 跑。每个场景跑两次：一次启动 `pi-rust`（`PI_USE_MOCK=1`，工具调用用 `PI_TEST_TOOL_CALL`）经 stdio 说 ACP，一次在测试进程里用 `PiSessionService::in_process`（同样的 mock 模型）。进程内的事件用 `wire_event` 转成 ACP 程序写的 JSON，权限问题直接序列化。比较两样：事件与权限问题的序列，以及每个请求的响应（结果或错误）。比较前替换每次都会变的值：两个临时目录（也按真实路径）、UUID、时间、项目信任问题的 id。
- 9 个场景：普通提示加列表、关闭、加载、恢复、删除；工具调用允许；工具调用拒绝；Auto 模式（`_meta.autoMode`）加模式与配置项（含错误）；不信任的项目答“不信任”；答“信任”；权限问题等待时 `steer`；权限问题等待时取消；`/btw`、`btw_cancel` 与 `/compact`。在权限问题上做的步骤是确定的：问题到时先发这些请求、等它们的响应，再回答问题。进程内一边用多线程运行时，与 `zypi` 一样。
- 测试找到两个竞态，两条路径都可能出现，现在改掉了，顺序与 Python 一样：
  - 项目信任问题答完后，会话先算“已定”，再发命令列表；在等这个答案的提示可能在两者之间检查“命令列表发过没有”，于是命令列表发两次。现在先发设置的通知，再算“已定”（Python 在一个任务里做，中间不等待）。
  - `session/cancel` 先停提示再清空 `steer` 队列；被停的提示的更新（工具失败、“Operation aborted”）可能排在队列更新前面。现在先清空队列（Python 的取消在被取消的任务下次等待时才生效，所以队列更新总在前面）。
- 本地连跑 30 次都通过。ACP 线上对比（11 个场景）与 main 一样（只有 S2 已记下的那一处不同）；ACP 契约测试 54 个、JSONL v3 测试 3 个通过。

#### 6.2.5 S5 的结果（2026-12-16）

- 标记放在 `crates/` 里：`zycode-core` 的新模块 `panic_scope`（`zycode-core` 不依赖别的 `zycode-*` crate，所有要用它的 crate 都依赖它）。`tui/` 的 `pi-crash-handler` 不能被 `crates/` 依赖，所以 P3 的 `enter_agent_scope()` 先不用；W2 时 `zypi` 的 panic hook 改为问 `zycode_core::panic_scope::in_agent_scope()`。
- `panic_scope` 有：`in_agent_scope()`；`enter()`（按线程计数的标记，可以嵌套）；`catch(f)` 与 `catch_future(fut)`（在标记里运行并 `catch_unwind`；future 在每次 poll 时进入标记，因为它可能换线程）；`scoped(fut)`；`spawn(fut)` 与 `spawn_blocking(f)`（新任务在标记里运行；任务里的 panic 只结束这个任务，`JoinHandle` 给出错误，和 `tokio` 一样）；`panic_text(payload)`。
- 用到的地方：
  - 6 处原有的 `catch_unwind`（工具调用的 `guarded`、`run_turn`、Auto 的 `decide`、规则的 `decide`、分类器的两处、`walk.rs` 的工作线程）改用 `catch` 与 `catch_future`。
  - agent 自己起的任务都改用 `panic_scope::spawn` 与 `panic_scope::spawn_blocking`：`zycode-acp`（项目信任的任务、清空 `steer` 队列、Auto、分词器、上下文用量、写会话文件）、`zycode-llm`（3 个提供方的流）、`zycode-mcp`（stdio、SSE、HTTP 的读任务，JSON-RPC 的回答，连接任务）、`zycode-tools`（`bash`、`find`、`grep`、`ls`）、`zycode-web`（HTML 转文本）。`pi-rust` 程序自己的 `main.rs` 不改：进程内不用它。
  - `PiSessionService` 的每个方法都在标记里运行，panic 回答内部错误（-32603，`<方法> failed: <panic 文本>`），没有回答的方法（`cancel`、`set_default_mode`）只记日志。这样 `zypi` 调用服务时，agent 代码里任何地方的 panic 都在标记里。ACP 程序也经过它：以前 ACP 程序处理一个经过服务的请求时 panic，放在任务里的请求（`set_config_option`）得不到回答，其余的请求结束程序；现在回答 -32603，和 Python 对未捕获的异常一样。没有 panic 时线上 JSON 不变。
- `Agent::with_tools(tools)`：嵌入 agent 的程序给每个会话加的工具（在内置工具、`pi-goal-x` 与 `pi-web-access` 之后，MCP 工具之前）。测试用它加一个会 panic 的工具。
- 测试 `crates/zycode-acp/tests/panic_scope.rs` 装一个和 `zypi` 一样的 hook，不同的是它把标记以外的 panic 记下来，不结束进程（这样失败时测试能说出是哪个 panic）。3 个测试：会 panic 的工具经进程内服务变成工具错误，模型看到 panic 文本，这一轮照常结束；工具在 `panic_scope::spawn` 的任务里 panic，只结束那个任务；模型 panic 时提示回答 -32603，会话与服务之后照常可用。三者都要求 panic 在标记里。把 `enter()` 临时改成不计数时，3 个测试都失败。`panic_scope` 自己有 3 个单元测试。
- 还没有覆盖的：第三方 crate 自己起的任务（例如 `hyper` 的连接任务）不在标记里，那里的 panic 仍会被 `zypi` 的 hook 当作 TUI 的 panic，结束进程；客户端（`zypi`）的 `SessionClient::event` 与 `request_permission` 在 agent 的标记里被调用，它们的 panic 会被当作 agent 的 panic 收下。W2 接线时再看是否要处理。
- 线上对比（11 个场景）与 main 一样（只有 S2 已记下的那一处不同）；ACP 契约测试 54 个、JSONL v3 测试 3 个、S4 的双适配器测试通过。

### 6.3 接线（`zypi`）

| 步 | 内容 | 退出条件 |
|---|---|---|
| W1 | `pi-pager` 抽出 `SessionBackend` trait（路线图 §4.3），现有 ACP 代码包成 `ExternalAcpBackend`；行为不变 | `tui-ci` 与 `scripts/tui_pty/` 全绿 |
| W2 | `InProcessPiRustBackend`：`tui/` 以 path 依赖 `crates/`；`Lagged` 时调 `snapshot_session()` 重建；P3 的 hook 接上 S5 的标记。**用户 2026-12-16 改了计划**：进程内直接成为 `pi-rust` 引擎的默认方式，替换 ACP 子进程；开关 `ZYCODE_AGENT_TRANSPORT=acp`（或 `agent.toml` 的 `[agent] transport = "acp"`）改回 ACP 子进程 | RM-6 `Lagged` 单测；agent panic 只结束一轮，TUI panic 照旧结束进程；`graph.max_nodes` 有意抬高并写明原因 |
| W3 | 门禁（Q2）：`tui/crates` 里只有接线模块能引用 `zycode_*`；`no_callers` 保持；`session_disk_reads` 照旧；`zycode-*` 的 `tracing` 事件不进本地日志文件，或证明不含密钥与请求头。已做，见 §6.3.3 | 新门禁在 `tui-ci` 里跑 |
| W4 | 平台验收（路线图 §5.2）：Linux 进程内模式全量 `scripts/tui_pty/`；macOS PTY 冒烟；Windows ConPTY 冒烟与手工清单。见 §6.3.4 | 三端通过 |
| W5 | ~~进程内成为 `pi-rust` 引擎的默认方式。何时切换，由用户定~~ 已在 W2 做（用户 2026-12-16：“直接改成默认行为替换acp子进程，允许开关启用acp”）。剩下的：W4 三端验收后，决定 ACP 开关留多久 | 已定：保留，直到用户说删除（用户，2026-12-17） |

`DaemonClientBackend`（`zypi attach`，路线图 Phase 3 交付第 3 项）现在代码里没有；排在 W4 之后，单独设计。Phase 3 结束时移到 Phase 4（§6.5.2）。

#### 6.3.1 W1 的结果（2026-12-16）

- `pi-pager` 的新模块 `backend`：`SessionBackend` trait、`Backend`（`Arc<dyn SessionBackend>`，视图与任务共享）与 `ExternalAcpBackend`。trait 的方法用 ACP 类型与 `pi_acp_lib` 的扩展类型（`steer`、`/btw`、上下文、删除会话、权限模式），错误是 ACP 错误，所以 `pi-pager` 对所有后端用同一种错误处理。只有 `ExternalAcpBackend` 把扩展请求变成 `ExtRequest` 与 `ExtNotification`；W2 的进程内后端不编码 JSON。
- `pi-pager` 发给 agent 的请求都经过 `Backend`：`effects`（创建、加载、列表、提示、取消、模式、模型、配置项、`steer`、`/btw`、上下文、删除、登录、权限模式）、`acp/mod.rs` 的 `initialize` 与登录、`session/list` 的分页、启动时的会话解析。`AppView` 与 `AgentSession` 的 `acp_tx` 改为 `backend`（`AgentSession` 的那个以前没有人读）。`AcpConnection` 保留 `tx`（端到端测试用它），并加 `backend`。
- 这一步不动的：agent 发给 `pi-pager` 的消息（会话更新、权限问题、文件与终端请求）仍经 `AcpClientRx`；W2 为进程内后端加事件路径与 `Lagged` 时的快照重建。`zypi export` 的回放（`export_cmd/replay.rs`）有自己的 agent 与通道，没有改。
- 线上不变：`pi/session/delete`、`pi/yolo_mode_changed`、`/btw` 取消的参数与以前一样，3 个单元测试比较线上形式。只有不会发生的路径变了：扩展参数或回答的 JSON 编码失败时，错误文本现在是 ACP 内部错误的文本。
- 检查：`tui_baseline.py check` 全部门禁通过（依赖图 941 个包，与以前一样；`async-trait` 已在图里；警告 0）；`pi-pager` 单测 5282 个通过（含 4 个新测试）；Python agent 端到端 19 个通过；`scripts/tui_pty/`：`smoke` 23/23、`resume_matrix` 16/16、`exit_matrix` 12/12、`print_exit` 4/4，`mode_probe` 的表与 README 描述的一样。

#### 6.3.2 W2 的结果（2026-12-16）

计划的改变：用户 2026-12-16 说“合并，然后做w2，直接改成默认行为替换acp子进程，允许开关启用acp”。所以 W2 不再是“先用开关启用、默认仍是 ACP 子进程”，而是：

- **默认**：`pi-rust` 引擎（`ZYCODE_ENGINE` 没有设或为 `rust`，没有 `PI_AGENT_COMMAND` 与 `[agent].command`，`PI_PYTHON` 没有设）在 `zypi` 进程里运行，不再启动 `pi-rust` 程序。
- **开关**：`ZYCODE_AGENT_TRANSPORT=acp`，或 `agent.toml`（然后 `config.toml`）的 `[agent] transport = "acp"`，改回以前的方式：`pi-rust` 程序作为子进程，经 stdio 走 ACP。环境变量先于配置。值是 `in-process`（默认，也接受 `in_process`）或 `acp`，大小写不论；别的值是错误，`zypi` 不启动，不会悄悄换成另一种方式。`ZYCODE_RUST_AGENT_BIN` 只在 `acp` 时有用。
- 不变的：Python 引擎、`PI_AGENT_COMMAND` 与 `[agent].command` 照旧是子进程；`zypi -p` 与 `--setup` 照旧用 Python agent。

做了什么：

- `tui/Cargo.toml` 以 path 依赖 `zycode-acp`、`zycode-core`、`zycode-llm`、`zycode-session`；只有 `pi-pager` 的 `backend/in_process.rs` 与 `pi-pager-bin` 的一行用它们（W3 的门禁要守住这一点）。依赖图从 941 个包增加到 975 个（新增 34 个：10 个 `zycode-pi*` crate、`tokenizers` 与它的依赖、`grep-*`、`toml`、`yaml-rust2` 等），`graph.max_nodes` 有意抬高到 975。
- `InProcessPiRustBackend` 实现 `SessionBackend`：类型化的方法（创建、加载、列表、删除、提示、取消、模式、配置项、`steer`、`/btw`）直接调 `PiSessionService::in_process`；扩展请求先用 ACP 适配器的同一组解析函数读参数（`steer_request`、`btw_request` 等），所以两种方式接受与拒绝的请求一样。`initialize`、`authenticate`、上下文与 `session/set_model` 经 `Agent::handle_request`，权限模式经 `handle_notification`；这些调用都在 agent 标记里，panic 回答 -32603。
- 事件路径：`SessionClient::event` 把 `Arc<BackendEvent>` 放进有界 `broadcast`（4096），不等待。一个泵任务把事件变成 `pi-pager` 已有的 `AcpClientMessage`（会话通知、`pi/queue_update`、去掉前导 `_` 的扩展通知），放进 `pi-pager` 原有的 `AcpClientRx`，所以事件循环对两种方式一样处理。泵最多让 256 条消息等事件循环回答（背压）。
- `Lagged`（RM-6）：泵对每个打开的会话调 `snapshot_session()`，依次发 `zypi/session/resync_begin`、快照的历史（与 `session/load` 一样标 `isReplay`）、模式、配置项、命令、`steer` 队列、`zypi/session/resync_end`（带 `running`），然后丢掉这个会话中序号不大于快照序号的事件。`pi-pager` 收到 `resync_begin` 时清空这个会话的视图、开回放窗口；收到 `resync_end` 时关窗口，没有运行的提示时结束这一轮。
- 权限问题在泵里等它之前的事件都交给 `pi-pager` 后才发，所以 `pi-pager` 先看到工具调用，再看到关于它的问题，与 ACP stdio 一样。
- panic：`pi-crash-handler` 新增 `set_agent_scope_probe`，`zypi` 的 `main` 把 `zycode_core::panic_scope::in_agent_scope` 交给它；`pi-pager` 自己的 panic hook 在 agent 标记里不恢复终端、不杀子进程。标记外的 panic 照旧在 hook 之后 `abort`。
- 退出：`AgentProcessGuard` 照旧取消并 join 一个线程；进程内时这个线程停止所有运行的轮次、关闭 MCP 服务器（stdio 服务器是子进程），最多 8 秒。
- `AcpConnection.tx` 改为 `Option`（进程内时为 `None`）；`zypi export` 的回放改为经 `backend.load_session`，两种方式都能用。`pi-rust` 的 `stream_from_env()`（`PI_USE_MOCK=1` 是 mock 模型）从 `main.rs` 移到库里，`zypi` 与 `pi-rust` 用同一个。

测试：

- `backend::in_process` 的 4 个单测：积压时先收到快照再只收到更新的事件（RM-6，容量 4、发 20 条）；权限问题在它之前的事件之后（20 次）；`zypi` 里一个 panic 的工具是失败的工具调用、这一轮正常结束、标记外没有 panic；错误码与数据不变。
- `pi-pager` 的 resync 处理 1 个单测；`spawn.rs` 的开关 1 个单测；`pi-crash-handler` 1 个单测（子进程里：探针标记内的 panic 展开，接着标记外的 panic 以 `SIGABRT` 结束）。

还没有做的（W3、W4）：

- `zycode_*` 的 `tracing` 事件现在进 `zypi` 的日志（默认 WARN 级以上）；它们是否含密钥或请求头，W3 查。以前子进程的 stderr 在 `~/.zycode/logs/agent.stderr.log`，进程内没有这个文件。
- `scripts/tui_pty/` 的探针用 `PI_PYTHON`，所以跑的是 Python agent 子进程，没有覆盖进程内方式；W4 的全量 PTY 验收要加进程内的一组。
- 积压重建时 `pi-pager` 只换了视图的状态；已经写到终端回滚区里的行不能收回（内联模式）。这条路径只在落后 4096 个事件时走。

#### 6.3.3 W3 的结果（2026-12-16）

门禁（`scripts/tui_baseline.toml`，`tui_baseline.py check` 在 `tui-ci` 里跑；`scripts/tests/test_tui_baseline.py` 对真实仓库跑同样的检查，所以 Python CI 也会看到）：

- `agent_crates`（Q2）：`tui/crates` 的生产代码里，只有 `pi-pager/src/backend/in_process.rs` 可以写 `zycode_*` 的路径（`zycode_x::`、`use zycode_x`、`extern crate`）；只有 `pi-pager` 的 `Cargo.toml` 可以依赖名字以 `zycode-` 开头的包（改名的依赖按 `package` 也算，`[target.*]` 表也算）。测试文件、内联测试模块与注释不算。为此，W2 放在 `acp/spawn.rs` 里的停止线程移进 `in_process.rs`（`InProcessPiRustBackend::stop_thread`），`spawn.rs` 不再写 `zycode_*`。
- `agent_log_fields`：`crates/` 生产代码里的 `tracing` 调用（整个调用：字段名、值与消息，不分大小写）不能提到请求头、密钥、token、密码、cookie、凭据或请求体。`tokens_before` 这类计数不算。
- `no_callers` 与 `session_disk_reads` 照旧通过。
- `tui-ci` 的触发路径加上 `crates/**`：W2 以后 `zypi` 以 path 编译 `crates/`，以前只改 `crates/` 不跑 TUI CI。

`pi-rust` 的日志去哪里：

- 默认：`zypi` 的 `init_tracing` 把事件写进内存里的日志窗格（`zycode_*` 是 WARN 及以上），不写磁盘。以前 `pi-rust` 子进程把 WARN 及以上写进 `~/.zycode/logs/agent.stderr.log`；现在默认没有磁盘文件。
- 只有用户打开调试日志（`GROK_DEBUG_LOG`、`GROK_LOG_FILE`）时，`pi_telemetry::debug_log` 的 firehose 才把它们写到磁盘（INFO 或 `RUST_LOG` 给的级别）。崩溃报告（`pi-crash-handler`）只写信号与调用栈，不写事件；`instrumentation`、`sampling_log`、`hooks_log` 三个层只收它们自己的 target。

检查 `pi-rust` 的 56 个 `tracing` 调用（`crates/*/src`，不含测试）：

- 没有调用记录请求头、API key 或请求体。模型的 key 只在请求头里（Gemini 也用 `x-goog-api-key`，不放在 query）。MCP 的错误已经用 `without_url()` 与 `redact`。
- 可能带密钥的只有 URL：模型端点（用户的 `base_url` 可以写 `user:key@host` 或 `?key=`），以及请求失败的文本（`reqwest` 的错误里有 URL）。`zycode_llm::http::text_for_log` 与 `url_for_log` 去掉 URL 的用户名、密码、query 与 fragment，保留 scheme、host 与路径；`openai.rs` 的两个 WARN 与 `http.rs` 的重试 DEBUG 用它们。给用户看的错误文本不变。4 个测试在 `crates/zycode-llm/tests/log_redaction.rs`。
- 留下的、不是密钥但属于用户内容的：服务商的错误回答（最多 2000 个字符，OpenAI 等自己会遮住 key）、`response_schema` 不是 JSON 时模型回答的前 200 个字符、panic 的文本。它们只在 WARN 以上进窗格，只在调试日志打开时进磁盘。

还没有做的：W4（三端 PTY 验收，进程内的一组）。已做，见 §6.3.4。

#### 6.3.4 W4 的结果（2026-12-16）

Linux：`scripts/tui_pty/` 的脚本加了 `--agent in-process`（默认仍是 `python`）。进程内的一组用 `ZYCODE_ENGINE=rust`、`ZYCODE_AGENT_TRANSPORT=in-process`、mock 模型（`PI_USE_MOCK=1`）与 `PI_TEST_TOOL_CALL`。

| 脚本 | 进程内 | 说明 |
|---|---|---|
| `smoke.py` | 20/20 | 不能有 agent 子进程，不能写 agent 的 stderr 日志 |
| `exit_matrix.py` | 10/12 | 两个 `kill -9`（会话首进程、shell 的作业）留下工具的进程，见下面的缺口 |
| `resume_matrix.py` | 16/16 | |
| `mode_probe.py` | 与 Python agent 同一张表（16 行） | `[auto] classifier` 写进 `agent.toml` |
| `net_audit.py` | `--mock` 13/13，`--mock --no-network` 13/13 | 进程内时 `zypi` 就是 agent；真实模型时阳性对照查 `zypi` |
| `status_line_probe.py` | 2/2 | 只跑没有状态代理的两次（代理是 Python agent） |
| `print_exit.py`、`flags_probe.py`、`settings_probe.py` | 不适用 | `-p` 总是用 Python agent；后两个读 `zypi` 与 agent 之间的 ACP 线，进程内没有这条线 |

Python agent 的回归：`smoke.py` 23/23，`exit_matrix.py` 12/12，`mode_probe.py` 的表不变，`net_audit.py --mock` 13/13。

这一步的运行找到五个问题，都在这一步修了：

1. **回合结束的提示在回答上面**（`smoke.py`，3 次中 3 次）。`prompt` 的回答比它之前的事件先到 `pi-pager` 的事件循环，所以“Worked for …”画在“Hello from mock”上面。修法：`InProcessPiRustBackend::settled`。会产生事件的调用（`prompt`、新建与加载会话、模式、模型、配置项）返回前，把“已发出的最后一个事件序号”交给泵；泵把这个序号之前的事件都交给 `pi-pager` 后，再等 `pi-pager` 处理完（取回全部 256 个背压许可），才放行回答。错误也等。单测 `a_prompt_answers_after_the_pager_has_handled_its_events`（慢的 `pi-pager`，3 轮）。修后 4 次中 4 次通过。
2. **退出 `zypi` 后 bash 工具的进程还在**（`exit_matrix.py`，12 种中 10 种）。进程内时，`zypi` 退出就丢掉这一轮的任务；工具的 future 没有再被轮询，它的取消与超时分支不会运行，`ProcessTreeKiller` 随 future 一起丢掉，子进程继续运行。修法：`zycode-tools` 的 bash 工具在命令结束前持有 `KillOnDrop`，future 被丢掉时杀掉整个进程树（Unix 的进程组，Windows 的 Job Object）。单测 `a_dropped_call_kills_its_tree`。修后 12 种中 10 种通过。
3. **Windows 上 `zypi` 一启动就栈溢出**（CI 的 `portable_smoke.py`，10 次中 10 次，状态 `0xC00000FD`）。Windows 主线程的栈默认 1 MiB，Linux 与 macOS 是 8 MiB；调试版的启动 future 用的栈多于 1 MiB。这个问题与进程内无关：Linux 上 `ulimit -s 1024` 时，进程内与 `--agent python` 都在启动时 `SIGSEGV`，2 MiB 时全部通过。以前没有发现，因为 CI 以前不在 Windows 的终端里启动 `zypi`。修法：`tui/.cargo/config.toml` 的两个 Windows 目标加 `link-arg=/STACK:8388608`（主线程 8 MiB，与 Linux 一样）。
4. **Windows 上结束 `zypi` 后 bash 工具的进程还在**（CI 的 `portable_smoke.py`，`terminate` 与 `hard-kill`）。bash 工具的 Job Object 以前没有设 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，所以 `TerminateProcess` 结束 `zypi` 后，Job 里的进程继续运行。修法：bash 工具用 `ProcessTreeKiller::new_kill_on_close`；命令自己结束时调用新的 `keep_on_close`，清掉这个限制，所以命令放到后台的进程与以前一样留下来。单测 `closing_a_kill_on_close_job_ends_the_tree_unless_it_is_kept`（只在 Windows 运行）。
5. **Windows 上 `/exit` 有时要 20 秒才结束 `zypi`**（CI 的 `portable_smoke.py`，大约 10 次中 1 次，每次是不同的一项）。退出步骤的日志显示，`zypi` 停在终端恢复的“丢掉待处理的输入”这一步，直到 20 秒的退出超时强制结束进程。原因：crossterm 在 Windows 上的 `poll` 对任何输入记录都返回 true，也包括 `read` 跳过的记录（按键松开、焦点、菜单），于是 `read` 一直等下一个真正的事件。修法：Windows 上这一步改为 `FlushConsoleInputBuffer`，不再 `poll`/`read`；其他平台不变。`zypi` 现在在日志里记下退出的每一步；`portable_smoke.py` 检查每次 `/exit` 在 5 秒内结束，失败时打印屏幕与 `zypi` 的调试日志的末尾。

macOS 与 Windows：新的 `scripts/tui_pty/portable_smoke.py`（驱动在 `any_term.py`）。Linux 与 macOS 用 POSIX pty，Windows 用 ConPTY（`pywinpty`），进程用 `psutil` 查，不读 `/proc`。检查：启动（没有 agent 子进程）、一轮与状态栏的模型名、`/exit`（状态 0，不留进程）、`--continue`、未知的 `--resume`（状态 1）、权限问题与 Allow once、一轮运行 `bash` 时的 Ctrl-C（命令结束，`zypi` 继续）、Ctrl-Q 两次与 SIGTERM（Windows 是 TerminateProcess；`zypi` 与命令都结束）、硬结束（`hard-kill`）；`--print` 加上 `zypi -p`。Linux 上进程内全部通过，`--agent python` 的对照也全部通过。`tui-ci.yml` 在三端跑它：新任务 `macos`（macos-15，编译 `zypi`，装 Python agent 以跑 `-p`）；`windows` 任务在单测之后跑；`test` 任务跑它与 `smoke.py --agent in-process`。`scripts/tui_pty/**` 的改动现在也触发 TUI CI。Windows 只有人能看的部分（中文输入法、真彩色、改变窗口大小、剪贴板）在 `docs/specs/2026-12-16-phase3-windows-manual-checklist.md`，发布前由人做一次。

缺口：硬结束（`kill -9`）。ACP 子进程方式下，`zypi` 死后 agent 子进程看到 stdin 关闭，自己结束工具的进程。进程内时没有进程留下来做这件事：Linux 与 macOS 上工具的进程组继续运行（`exit_matrix.py` 的两个 `kill-9`，`portable_smoke.py` 的 `hard-kill` 报 `GAP`，不算失败）。Windows 上没有这个缺口（修法 4 之后）：Job Object 设了 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，`zypi` 的句柄关闭时 Job 结束全部进程。可选的做法：

**决定（用户，2026-12-16）：A。** 不改代码；`zypi` 的用户指南（`tui/crates/codegen/pi-pager/docs/user-guide/01-getting-started.md`）写明这个限制和处理办法。B 与 C 留作以后的选项。

- A：接受，并写进文档。`kill -9` 是少见的操作，留下的进程是用户的命令。
- B：Linux 上工具的子进程设 `PR_SET_PDEATHSIG`（只管直接子进程，而且是相对启动它的线程，要一个专用的启动线程）；macOS 没有对应的机制。
- C：一个小的看守进程：`zypi` 启动它，把工具的进程组告诉它；它与 `zypi` 之间的管道关闭时，它杀掉这些进程组（Linux 与 macOS 都能用）。

还没有做的：Windows 手工清单（要人做）。

### 6.4 按 4 个批次替换旧支持层（W2 之后）

| 批次 | 替换 | 现在的用处 | 要先定的 |
|---|---|---|---|
| 1 | `pi-agent`、`pi-sampling-types` → `zycode-core`、`zycode-protocol` | `tui/crates` 里 `pi-agent` 以外有 12 个文件引用 `pi_agent::` | 无。剥离计划 D.4（2026-11-03）已不适用（用户，2026-12-15） |
| 2 | `pi-tools`、`pi-tools-api` → `zycode-tools`、`zycode-safety` | 待数 | 无 |
| 3 | `pi-workspace`、`pi-workspace-*`、`pi-codebase-graph` → daemon 工作区服务与 `ignore`、`nucleo`、`gix` | `pi-workspace` 以外有 42 个文件引用 `pi_workspace::` | 无。D.4 已不适用（用户，2026-12-15） |
| 4 | `pi-shell` → `zycode-harness` 的配置体系（含 §2.4.1 目录规则） | 待数 | 无 |

每个批次都要降低 `graph.max_nodes`，并保持 `tui_pty` 全绿。

**批次 1 的做法（用户，2026-12-17："先删旧代码"）。** `zycode-core` 与 `zycode-protocol` 里没有 `pi-agent` 的对应部分（插件、子 agent 定义、skills 发现、AGENTS.md 读取、`RepoDirChain`），所以批次 1 不是"换成"，而是分几个 PR 删掉 `zypi` 不再调用的旧代码，再把剩下仍在用的几个函数移进 `pi-workspace`，最后删掉 `pi-agent` 与 `pi-subagent-resolution`。`pi-sampling-types` 是 `zypi` 自己的聊天消息模型，留到最后单独一批。

1. `zypi` 启动时不再建旧 agent 的配置，只读登录设置；`pi-pager` 不再依赖 `pi-agent`。
2. 删 `pi-shell` 里旧 agent 的配置（`agent::config::Config` 与只有它用的代码）。
3. 把 `RepoDirChain` 与两个项目目录检查移进 `pi-workspace`，删 `pi-agent`、`pi-subagent-resolution`，降低 `graph.max_nodes`。

**批次 2 第 1 步的结果（2026-12-17）。** `zypi` 只用 `pi-workspace` 里的文件夹信任、权限规则（规则匹配、bash 命令拆分、命令风险、Auto 模式的快速通过列表）、项目配置、`envrc` 的超时和几个 git 帮助函数。旧的 workspace 服务端（`workspace_server` 等程序、`pi-workspace-daemon`、hub、MCP 桥、上传、遥测和权限管理器）`zypi` 一个也不调用，所以这一步把它们全部删掉：

- `pi-workspace` 的源码从约 100,100 行减到约 5,800 行，`Cargo.toml` 不再直接依赖 `pi-tools`。
- 只有这部分旧代码使用的 6 个 crate 一起删掉：`pi-codebase-graph`、`pi-computer-hub-mcp-adapter`、`pi-diag-server`、`pi-hooks`、`pi-hunk-tracker`、`pi-workspace-client`。它们和 `pi-workspace-daemon` 进入 `deny_crates`。
- `graph.max_nodes` 从 973 降到 949；残留门禁 `leader` 209 → 182，`x.ai` 236 → 198。
- `no_callers` 门禁检查的是 `spawn_permission_manager` 只在权限模块里被调用。这个函数已删掉，所以门禁换成禁用词 `spawn_permission_manager`。

`pi-tools` 还通过 `pi-config-types`（`pi-announcements`）和 `pi-mcp` 进入 `zypi` 的依赖图。第 2 步删掉 `pi-tools` 里 `zypi` 不链接的代码，第 3 步把剩下的小类型移出去，删掉 `pi-tools` 与 `pi-tools-api`。

**批次 2 第 2 步的结果（2026-12-17）。** `zypi` 只链接 `pi-tools` 里的工具展示类型（工具输出、通知、提问、技能、会话模式）和几个工具函数（进程分组、`pager_env`、图片校验、`grok_home`）。工具的实现、搜索、网页抓取、LSP、旧的持久化、构建脚本和它们的测试都删掉：

- `pi-tools` 的源码从约 138,700 行减到约 13,200 行。构建脚本删掉了，所以编译时不再下载 ripgrep、ugrep、bfs 和 fd。`pi-tools` 不再依赖 `pi-tools-api`、`pi-sandbox`、`pi-file-utils`、`reqwest` 等约 40 个包。
- `graph.max_nodes` 从 949 降到 848。随之离开依赖图的有 `pi-tracing`、`pi-computer-hub-core`、`pi-computer-hub-sdk`、`pi-interjection-core`、`opentelemetry-otlp` 与它的整套依赖、`fastrace`、`pdf_oxide`、`scraper`、`async-lsp`。`pi-tools-api` 仍经 `pi-tool-runtime` 留在图里，第 3 步处理。
- 残留门禁 `leader` 182 → 171，`x.ai` 198 → 155。
- 剩下的 236 个测试全部通过；删掉的代码的测试一起删了。`pi-tools` 不在门禁的测试 suite 里。

**批次 2 第 3 步的结果（2026-12-17）。** 第 3 步删掉 `pi-tools` 外围 `zypi` 不用的 crate 和代码：

- `pi-tool-runtime` 不再用 `pi-tools-api`，所以删掉了 `pi-tools-api` 和只被它用的 protobuf 构建 crate `pi-proto-build`。第 2 步之后在 `zypi` 里没有使用者的 `pi-tracing`、`pi-tracing-macros`、`pi-computer-hub-core`、`pi-computer-hub-sdk`、`pi-interjection-core`、`pi-secrets` 也删掉了（`pi-mcp` 里只测 computer hub 的一个测试一起删）。
- `pi-tool-runtime`、`pi-tool-protocol`、`pi-tool-types` 只留 `zypi` 用的代码：含测试分别从约 5,400、7,000、4,300 行减到约 4,600、4,900、1,100 行。`pi-tool-types` 不再依赖 `minijinja`，`prompt-render` feature 删掉了。
- 整个 `tui/` 少了约 34,000 行。`graph.max_nodes` 从 848 降到 830：`pi-tools-api`、`pi-proto-build` 和 protobuf 与 gRPC 的构建依赖（`prost`、`prost-build`、`tonic`、`tonic-build`、`pbjson-build` 等）离开了依赖图。残留门禁 `x.ai` 155 → 153。
- `pi-tools` 本身还在（约 13,200 行）。它剩下的是 pager 的工具展示类型和几个工具函数，12 个 crate 用了其中 71 个不同的路径，所以"移走小类型"不成立。怎么处理由用户决定：移到别的 crate 再删 `pi-tools`（主要是改路径）、保持现状，或让 pager 改用 pi-rust（`zycode-protocol`）的类型（较大的设计改动）。

用户的决定（2026-12-17）："保持现状"。`pi-tools` 先留着，接着做批次 3。

**批次 3 的结果（2026-12-17）。** `pi-workspace` 剩下的代码（文件夹信任、权限对话框的"始终允许"范围与 bash 规则辅助、模糊文件搜索、git 恢复）都有 pager 调用。pi-rust（`zycode-safety`、`zycode-harness`）里没有对应的部分，所以批次 3 也不是"换成"，而是删掉没有调用者的代码：

- 删掉 `pi-workspace-types`（约 10,400 行，旧工作区服务端的线上类型）。`zypi` 只用其中两个名字：`MCP_TOOL_NAME_DELIMITER` 移进 `pi-mcp`，`TargetClientId` 移进 `pi-workspace::file_system`。它进入 `deny_crates`。
- `pi-pager` 里的 `parse_permission_rules_lenient` 没有调用者，删掉；随之 `pi-workspace` 的权限规则解析（`permission::rules`）也没有调用者，删掉。还删了批次 2 第 1 步留下的空模块文件。`pi-workspace` 从约 5,800 行减到约 5,300 行。
- `graph.max_nodes` 从 830 降到 829；残留门禁 `x.ai` 153 → 144。

**批次 4 的结果（2026-12-17）。** `pi-shell` 是 pager 的设置、登录和会话辅助代码。pi-rust 里没有对应的部分，所以批次 4 也是删掉 `zypi` 不调用的代码：

- `pi-shell` 含测试从约 23,700 行减到约 14,600 行。删掉的有：没有调用者的设置解析与再导出、旧 agent 的模型与 MCP 设置残留、子进程辅助、空模块文件。
- 登录的令牌刷新：`zypi` 从不装配刷新器（`set_refresher` 只在测试里调用），所以刷新器接口（`TokenRefresher`、`RefreshOutcome`）、刷新结果的处理、系统睡眠时推迟刷新的逻辑（`sleep_gate`）和只测它们的测试一起删掉。留下的行为不变：先采用别的进程写到磁盘的新令牌；没有可采用的令牌时报告"没有配置刷新器"的暂时错误。
- `effective_auto_for_launch`（pager 启动时判断是否进入 Auto）留着；没人用的交互版本删掉。
- 只被删掉的代码用的 crate 一起删掉：`pi-bundle`、`pi-shell-terminal`、`pi-system-power`；`pi-shell` 不再依赖 `git2`、`image`、`strum`、`async-trait`、`backon` 等 11 个包。
- `graph.max_nodes` 从 829 降到 824（`backon`、`process-wrap` 也离开了依赖图）；残留门禁 `leader` 171 → 157，`x.ai` 144 → 133。
- `pi-shell` 的测试 420 → 255（−165：`auth` 79 个，其中多数测刷新器；`config` 49 个；`agent` 27 个；`util` 9 个；`session` 1 个），门禁的下限 403 → 238，距离不变。

**批次 5 的结果（2026-12-17）。** `pi-sampling-types` 是 pager 用的对话项与采样请求类型，是 Phase 3 的最后一批。批次 5 同样只删 `zypi` 不调用的代码：

- `pi-sampling-types` 含测试从约 13,000 行减到约 4,700 行。删掉的有：采样错误类型（`error.rs`）、上游错误体的解析（`provider_error.rs`）、doom-loop 检查的线上类型（`doom_loop.rs`）、没有调用者的消息辅助函数，以及对话类型里没人用的转换与构造函数。
- 剩下的都有调用者：`pi-acp-lib`、`pi-chat-state`、`pi-compaction-transcript` 与 `pi-shell`（pager 经 `pi_shell::sampling`）用这些对话项、请求类型与 reasoning-effort 元数据。
- `pi-sampling-types` 不再依赖 `reqwest` 与 `pi-circuit-breaker`。这两个包还有别的使用者，所以 `graph.max_nodes` 不变（824）。残留门禁 `x.ai` 133 → 131。
- `pi-sampling-types` 的测试 280 → 80（−200：测被删代码的测试），门禁的下限 270 → 70，距离不变。
- 到这里，§6.4 的批次 1–5 都做完了。`pi-tools`（约 13,200 行）按用户的决定保留（2026-12-17："保持现状"）。

### 6.5 Phase 3 退出门禁

路线图 §5.2 的门禁照旧（`pi-pager` 单测、RM-6 `Lagged` 单测、Linux `tui_pty`、macOS PTY 冒烟、Windows ConPTY 冒烟与手工清单、`ExternalAcpBackend` 对 `pi-python` 的回归）。另加：

- S4 的双适配器场景测试全绿；
- `zypi` 的依赖图里没有 `sentry` 与 `pi-mixpanel`；
- agent panic 与 TUI panic 的测试（S5、W2）；
- §6.4 的 4 个批次都做完，`pi-sampling-types` 也替换掉（用户，2026-12-17："留在 Phase 3"）：`tui/` 里不再有 `pi-agent`、`pi-sampling-types`、`pi-tools`、`pi-tools-api`、`pi-workspace`、`pi-workspace-*`、`pi-codebase-graph`、`pi-shell`，它们都在 `deny_crates` 里；
- `release-dist` 的大小与冷启动对比（ACP 子进程与进程内）写进 Phase 3 的报告。

#### 6.5.1 `release-dist` 的大小与冷启动（2026-12-17）

这一节是上面最后一条门禁要的报告。

**怎样量。** 代码是 main 的 8e57d37（批次 1 的第 1、2 步已合并）。机器是一台 Linux x86_64 云 VM（4 核，15 GB）。

- `zypi`：`cargo build --locked --profile release-dist -p pi-pager-bin`（thin LTO，`codegen-units = 1`，`panic = "unwind"`），再像发布 CI 一样 `objcopy --strip-all`。
- `pi-rust`：`cargo build --locked --release --bin pi-rust`（`crates/`），再像发布 CI 一样 `strip`。
- 冷启动：新脚本 `scripts/tui_pty/cold_start.py`。同一个 `zypi` 跑两种方式：进程内（`ZYCODE_AGENT_TRANSPORT=in-process`），以及 ACP 子进程（`ZYCODE_AGENT_TRANSPORT=acp`，`ZYCODE_RUST_AGENT_BIN` 指向上面的 `pi-rust`）。每次都是新的临时 home、mock 模型（`PI_USE_MOCK=1`）、120×40 的伪终端。两种方式交替跑，各 1 次预热（不计）加 15 次。脚本每 2 ms 看一次屏幕。
  - "欢迎页"：从启动 `zypi` 到屏幕上出现欢迎页。
  - "第一个回答"：欢迎页一出现就输入 `hello`，到屏幕上出现 mock 的回答。这包括 agent 启动、新会话和一轮。
  - "内存"：第一个回答之后，`zypi` 与它所有子进程的 `VmRSS` 之和。

**大小（Linux x86_64，strip 之后）。**

| | 进程内（现在的默认） | ACP 子进程（开关） | 1.6.0 发布（ACP 子进程） |
|---|---|---|---|
| `zypi` | 55.0 MB | 55.0 MB | 49.2 MB |
| `pi-rust` | 不要 | 17.6 MB | 16.4 MB |
| 合计 | **55.0 MB** | 72.6 MB | 65.6 MB |

不 strip 的 `release-dist` `zypi` 是 380.6 MB（`debug = 1` 的行表与符号；发布 CI 把它们放进 `.debug` 文件）。1.6.0 的两个数是 GitHub Release 上 `zypi-linux-x86_64` 与 `pi-rust-linux-x86_64` 的大小。

- `zypi` 比 1.6.0 大 5.8 MB（+12%）。里面加了 pi-rust 的 agent 代码，`panic` 改成了 `unwind`（P3：`release` 下 strip 之后 +23%）；删掉的有 Sentry、Mixpanel、OTLP 与批次 1 的旧代码。
- 只用进程内时，用户只要一个程序：比 1.6.0 的 `zypi` 加 `pi-rust` 少 10.6 MB（−16%）。只要发布包还带 ACP 开关要的 `pi-rust`，就省不下这一部分；它什么时候可以不带，跟着"ACP 开关保留多久"的决定走。

**冷启动与内存（15 次的中位数，括号里是最小与最大）。**

| | 进程内 | ACP 子进程 | 差 |
|---|---|---|---|
| 欢迎页 | 35.1 ms（34.7–39.5） | 36.1 ms（34.9–42.2） | −1.0 ms |
| 第一个回答 | 47.9 ms（47.1–57.8） | 48.9 ms（47.2–54.4） | −1.0 ms |
| 内存（`zypi` 与子进程） | 38.3 MiB（37.9–38.7） | 47.4 MiB（47.2–47.9） | −9.1 MiB（−19%） |
| 进程数 | 1 | 2 | −1 |

- 冷启动差不到 1 ms，在测量的散布以内：两种方式都在 50 ms 以内回答第一轮。用户感觉不到差。
- 进程内少一个进程，少 9 MiB 内存（一个 `pi-rust` 进程与它的 tokio 运行时）。
- 这些数只来自一台 Linux 云 VM 与 mock 模型。真实模型的一轮由网络决定，两种方式一样。macOS 与 Windows 没有量（`cold_start.py` 用 `/proc`）。

#### 6.5.2 Phase 3 的结束（2026-12-18）

用户 2026-12-18 决定结束 Phase 3，并在 1.7.0 中发布（"收尾pr顺便要发布新版本"）。这是对一个建议的回答：Windows 粘贴记为已知限制，`zypi attach` 与 `/tree` 移出 Phase 3。

**门禁的结果。**

| 门禁 | 结果 |
|---|---|
| `pi-pager` 单测，RM-6 `Lagged` 单测 | 通过（W2）。#221 修了重建时的二次落后与扩展事件丢失（Phase 3 审计的两个中等问题） |
| Linux：进程内全量 `scripts/tui_pty/` | 通过，但 `exit_matrix.py` 是 10/12：两个 `kill -9` 留下工具的进程（§6.3.4 的缺口）。用户决定不修（2026-12-16） |
| macOS：PTY 冒烟 | 通过（`portable_smoke.py`，`tui-ci` 的 `macos` 任务） |
| Windows：ConPTY 冒烟 | 通过（`portable_smoke.py`，`tui-ci` 的 `windows` 任务） |
| Windows：手工清单 | 用户 2026-12-18 做了第一次（Windows 10，Windows Terminal，`7e454d0` 的构建）。13 项中 10 项通过；第 3 项部分通过，第 7 项不稳定，第 8 项 Ctrl+V 不通过。见[清单](2026-12-16-phase3-windows-manual-checklist.md)的"第一次的结果" |
| `ExternalAcpBackend` 对 `pi-python` 的回归 | 通过（W4：`smoke.py` 23/23，`exit_matrix.py` 12/12） |
| S4 的双适配器场景测试 | 通过 |
| 依赖图里没有 `sentry` 与 `pi-mixpanel` | 通过（`deny_crates`） |
| agent panic 与 TUI panic 的测试 | 通过（S5、W2）。#221 加了：被捕获的 panic 不再让锁中毒 |
| §6.4 的批次 | 做完，但与门禁的写法不同，见下面 |
| `release-dist` 的大小与冷启动 | 报告在 §6.5.1 |

**与门禁不同的地方。**

- 批次：`pi-agent`、`pi-subagent-resolution`、`pi-tools-api`、`pi-codebase-graph`、`pi-workspace-types` 与其他只有旧代码用的 crate 已删，都在 `deny_crates` 里。`pi-shell`（约 14,600 行）、`pi-workspace`（约 5,300 行）与 `pi-sampling-types`（约 4,700 行）只留下 `zypi` 调用的代码；`pi-tools`（约 13,100 行）按用户的决定保留（2026-12-17："保持现状"）。所以这 4 个 crate 还在 `tui/` 里。
- Windows 手工清单没有全部通过。已知限制：(1) Ctrl+V 粘贴多行文字时，有时分成几次发送（第一次运行 10 次中 1 次）；粘贴约 2,500 行时，Ctrl+V 把文字作为消息发送。Alt+V 正确。原因（读代码得出，没有测试确认）：Windows 上没有 bracketed paste，`pi-pager` 按按键的时间间隔猜粘贴（`event_loop.rs` 的 2 ms 与 10 ms）。这段代码与 1.6.0 一样，不是 Phase 3 的改动。(2) `zypi` 画不透明的背景，所以用壁纸或亚克力的终端配置在界面周围有一圈边。

**移出 Phase 3 的事项。**

- `DaemonClientBackend`（`zypi attach`，路线图 Phase 3 交付第 3 项）：代码里没有。移到 Phase 4，因为它依赖 `zycode-daemon` 的远程连接。
- `/tree` 分支导航（路线图 Phase 3 交付第 2 项的一部分）：没有做。它是新功能，放进待办，由用户决定何时做。
- Windows 粘贴的修复：单独做，由用户决定。

**留下的事项。**

- ACP 开关（`ZYCODE_AGENT_TRANSPORT=acp`）保留，直到用户说删除（2026-12-17）。发布包因此仍带 `pi-rust`。
- Phase 3 审计的 6 个低等问题：只在用户要求时修。
- 手工清单没有做的部分：Windows 11、`cmd.exe`、PowerShell 7 的第 1–9 项、不透明的终端配置、真人输入。

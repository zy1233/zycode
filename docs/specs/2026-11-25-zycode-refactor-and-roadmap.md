# zycode 全平台重构方案与 Roadmap

> **状态**（2026-12-30，1.12.0）：Pre-Refactor（`steer` + `/btw`）与审计代码修复（C1–C3、C5）已在 1.2.0 发布；GitHub 仓库改名（`zy1233/zycode`）已在 `9ae0db8` 完成（见 §2.5.1）。Phase 0：RM-7 配置目录与 `tests/conformance/` 已在 1.3.0 发布，PyPI Trusted Publishing 还没有做。Phase 1：`zycode-daemon` 与桌面应用自 1.3.0 起以 alpha 版发布。Phase 2：`pi-rust` v1 自 1.3.0 起以 alpha 版发布；1.5.0 中它已有 Python 版 agent 的大部分功能，并发布到 crates.io（`zycode-pi`）；已定，路线 B（用户，2026-12-09，见 §4.1）；已定，TUI（`zypi`）的默认引擎换成 `pi-rust`（用户，2026-12-11），已在 1.6.0 发布（见 §4.1）；已定，桌面应用也用 `pi-rust`，VS Code 插件带两个引擎、默认仍是 Python agent（用户，2026-12-24），已在 1.11.0 与插件 1.32.0 发布；完整对比报告还没有完成。Phase 3：结束（用户，2026-12-18），在 1.7.0 中发布：`zypi` 默认在进程内运行 `pi-rust`，旧支持层删到只剩 `pi-tools` 等少数 crate；`zypi attach` 移到 Phase 4，`/tree` 移到 backlog；见 [`2026-12-15-phase3-in-process-pi-rust.md`](2026-12-15-phase3-in-process-pi-rust.md) §6.5.2。Phase 4：交付 3（`zypi attach`，本机）已在 1.8.0 发布；`zypi attach --remote`（局域网、Tailscale、WireGuard）已在 1.11.0 发布，默认关闭，还没有在两台真实电脑之间测过；中继与移动端 App 没有代码；已定，做手机 App（用户，2026-12-22），见 [`2026-12-22-phase4-remote-and-mobile-plan.md`](2026-12-22-phase4-remote-and-mobile-plan.md)。各阶段的进展见 §5.2。  
> **日期**：2026-11-25（2026-11-27 修订：按 [AUDIT-ROADMAP-2026-11-27.md](../AUDIT/AUDIT-ROADMAP-2026-11-27.md) 闭环 **RM-1 ~ RM-8**，并将跨平台桌面/移动 App 框架切换为 **`longbridge/nsh`（TSX UI + Rust `nshm`）**；2026-12-10 修订：状态与基线事实更新到 1.5.0；2026-12-14 修订：更新到 1.6.0；2026-12-27 修订：更新到 1.11.0；2026-12-30 修订：更新到 1.12.0）  
> **基线事实**（2026-12-30）：发布提交 `e8bd8db`（tag `v1.12.0`）：Python 包、`zycode-agent`、`zypi`、`zycode-daemon` 与 `pi-rust` 为 `1.12.0`；VS Code 插件 `zycode.zycode` 为 `1.36.0`（内置 agent、daemon 与 `pi-rust` `1.12.0`，2026-12-30 发布）。上一个版本：发布提交 `016bf2f`（tag `v1.11.0`，2026-12-27），VS Code 插件 `1.32.0` 与 `1.34.0`。本文最初的基线（2026-11-25）：`main` @ `9ae0db8`（Python 包与 `zycode-agent` `1.1.0`，VS Code 插件 `1.12.0`，`zypi` `1.1.0`）。  
> **目标范围**：
> 0. **重构前置优化（已完成）**：在现有 `pi-python` + VS Code + TUI 体系上落地**对话中途引导（`steer`，X9）**与**无污染侧边聊天（`/btw`，X10）**，并完成 2026-11-27 审计的代码修复（C1–C3、C5）；
> 1. **仓库更名（核心切换已完成，待验证发版与收尾）**：GitHub 仓库重命名为 `zy1233/zycode`，同步 OIDC / PyPI / 官网 / Registry，并落地跨语言统一的配置目录规范（RM-7）与 `tests/conformance/` 黄金测试集；
> 2. **全平台架构（NSH TSX + Rust `nshm` + 独立 `zycode-daemon`）**：以**独立进程 `zycode-daemon`** 为核心控制面，采用 **`longbridge/nsh`（Native Shell，TSX 界面 + Rust `nshm` 原生模块）** 统一构建跨平台桌面端 ADE（macOS / Windows / Linux，不做 IDE）与远期移动端（iOS / Android）；
> 3. **`pi-rust` 与 Rust TUI 深度集成**：持续维护 `pi-python`；并行研发 `pi-rust` v1，**待 `pi-rust` v1 稳定后按预先锁定的客观门禁阈值与 `pi-python` 做全面对比，再决定后续切换与双栈分工**；TUI 重构聚焦保留并演进现有 `pi-pager` UI，实现与 `pi-rust` 进程内紧耦合直连（不经 ACP）。

---

## 0. 执行摘要与现状诊断

### 0.1 量化现状（2026-11-27 审计实测基线）

| 维度 | 现状实测数据（2026-11-27） | 核心痛点与机会 |
|---|---|---|
| **Python 核心与扩展 (`pi-python`)** | `pi_agent_core/` + 7 个 `packages/*` 非测试源码共 **36,494 行**，PyPI 发行 **8 个稳定包**（`1.1.0`）；收集测试 **6,951 项**（Windows 实跑 6,830 通过 / 88 跳过 / 33 排除；WSL 6,705 通过） | 语义完整、迭代效率高，已完成 `X9` `steer`、`X10` `/btw` 及 C1–C3/C5 修复（LangChain 上界 `<2`、`constraints.txt` 锁版本）；持续维护，并作为 `pi-rust` 的行为基线与性能对照对象 |
| **冻结二进制 `zycode-agent`** | 5 平台 PyInstaller one-file（74 项精确锁版本，`packaging/agent/constraints.txt`，含 `cryptography<49` 保 macOS x86_64 wheel）：Windows 实测 **42.0 MB**（历史参考 `linux-x64` ~77 MB、`darwin-arm64` ~41 MB）；Windows 本机 `initialize` 首次启动 **13.8 s**、二次启动 **4.3 s** | 体积大、冷启动受 OS 解压/扫描影响波动大、仅内置 `langchain-openai`、缺 `windows-aarch64`（`tiktoken` 无 wheel）、沙箱需二次打包 `pi-sandbox-child` |
| **Rust TUI (`tui/`)** | 基于 `grok-build` 硬分叉的成熟终端 UI（`pi-pager` 家族）；当前全 workspace **80 个成员 / 990,088 行 `.rs`** | ① TUI（Rust）与 Agent（Python）跨进程走 ACP stdio，存在冷启动、序列化与 X1–X10 协议折中；② 仍传递依赖旧支持层（`pi-tools`、`pi-workspace`、`pi-shell`、`pi-tools-api` 阻塞原生 Windows 编译） |
| **VS Code 插件 (`vscode/`)** | `src/` **12,037 行** + `test/` **11,039 行** = **23,086 行 `.ts`**，其中 `vscode/src/core/` 有 **23 个零 `vscode` 依赖模块**；548+ 单元测试 | 边界清晰，继续作为独立轻量的 TypeScript IDE 插件维护；桌面端与移动端改由 **NSH（TSX + Rust `nshm`）** + 共享 Rust `zycode-client` 统一承接，无需强行将 Node 依赖的 TS 模块搬到原生端 |
| **发布与品牌现状** | GitHub 仓库已于 2026-11-27 改名为 **`zy1233/zycode`**，官网（`zycode.dev`）、插件 ID（`zycode.zycode`）、二进制名（`zycode-agent`）已统一；配置目录（`~/.pi-python`）和 PyPI 包名按策略保持兼容 | Open VSX 与 VS Marketplace OIDC 已重建待下次发版实测；Phase 0 需统一 Python / Rust / TS 三端的配置目录解析规则（RM-7） |

> **计数规则（RM-8，同 `docs/AUDIT/AUDIT-ROADMAP-2026-11-27.md` §6.4）**：
> - **Python**：统计 `pi_agent_core/` 与 `packages/*` 下 `.py` 文件按 `splitlines()` 计行；路径含 `tests`/`test` 目录或文件名为 `test_*.py` / `*_test.py` / `conftest.py` 计入测试，其余计入源码。
> - **Rust**：统计 `tui/` 下全部 `.rs` 文件总行数。
> - **TypeScript**：统计 `vscode/` 下 `.ts` 文件（`test/` 或 `*.test.*` 计入测试，`src/` 计入源码）。
> - 所有统计排除 `.venv`、`.venv-test-real`、`node_modules`、`target`、`.git`、`__pycache__`、`dist`、`out`。

### 0.2 整体演进脉络

```mermaid
flowchart LR
    PRE["Pre-Refactor (已完成)<br/>对话 steer + /btw + C1-C3/C5 修复<br/>(pi-python + VS Code + TUI)"]
    P0["Phase 0：品牌统一与 Conformance 基线<br/>仓库改名已完成 → 统一配置目录(RM-7)<br/>+ tests/conformance/ 黄金测试集"]
    P1["Phase 1：独立 zycode-daemon<br/>+ NSH App (TSX + Rust nshm)<br/>桌面 ADE MVP (跑 pi-python)"]
    P2["Phase 2：pi-rust v1 研发<br/>与 pi-python 持续维护并行"]
    GATE{"客观决策门禁 (RM-5)<br/>pi-rust v1 vs pi-python<br/>预锁定阈值实测对比"}
    P3["Phase 3：TUI 直连 pi-rust<br/>保留演进 pi-pager（不经 ACP）<br/>+ 渐进替换旧支持层"]
    P4["Phase 4：远程 E2EE Relay<br/>+ 同一 NSH 工程输出移动端 App<br/>(iOS / Android)"]

    PRE --> P0 --> P1
    P0 --> P2
    P2 --> GATE
    GATE -->|"按预锁定阈值决策替换范围与分工"| P3
    GATE -.->|"按实测数据决定是否切换默认引擎"| P1
    P1 --> P4
```

**核心架构判断**：
1. **独立 `zycode-daemon` + NSH（TSX UI + Rust `nshm`）统一跨端 App**：Daemon 始终作为独立常驻/按需拉起进程，生命周期与 GUI 窗口解耦（解决 RM-2）；全平台 App 选用 [`longbridge/nsh`](https://github.com/longbridge/nsh) 混合模式——UI 层用 TSX + Tailwind 享受热更新并一套代码覆盖桌面三端（AppKit / Win32+D2D / GTK 4）与移动双端（UIKit / Android Views），协议/状态机/加密/进程管理全部下沉到零 NSH 依赖的 Rust crate（`zycode-client`）并通过 `nshm` 暴露给 TSX。
2. **`pi-python` 持续维护，不预设过早退场**：`pi-python` 继续迭代与维护；待 `pi-rust` v1 稳定后，按 Phase 2 开始前锁定的客观阈值与实测方法（RM-5）做对比，并如实评估 `workflow` 与 Python `codemode` 的差异范围（RM-4），再决定切换还是长期双栈并行。
3. **保留并持续演进现有 `tui/`（`pi-pager`）**：TUI 重构的目标是与 `pi-rust` 紧耦合直连（默认不经 ACP），而非冻结或推倒重做 `grok-build` 的成熟终端 UI。

---

## 1. 重构前置优化：对话 `steer` 与 `/btw` 侧边聊天（PR #157 + 审计修复已完成）

> **详细实现规格**：[Pre-Refactor 前置体验优化设计规格：对话 `steer` 与 `/btw` 侧边聊天](2026-11-26-pre-refactor-steer-and-btw-design.md)（权威协议契约以 [2026-11-05-acp-extension-registry.md](2026-11-05-acp-extension-registry.md) 的 X9 / X10 条目为准；审计修复记录见 [AUDIT-ROADMAP-2026-11-27.md](../AUDIT/AUDIT-ROADMAP-2026-11-27.md) C1–C3）。

在启动仓库改名与全平台重构前，已在当前 `pi-python`（`pi_agent_harness` + `pi_agent_cli`）与两个现有交互端（VS Code 插件、`zypi` TUI）上落地两项高频能力。所有新增 ACP 协议项严格遵循 `docs/specs/2026-11-05-acp-extension-registry.md` 的五条准入规则（无标准等价、Python 侧带测试、登记入册、Rust 类型统一放 `pi-acp-lib`、经 `initialize` 能力协商且对 Zed 等第三方客户端无害）。

### 1.1 优化一：对话支持 `steer`（运行中即时引导）

#### 1.1.1 落地总览（PR #157 与 C1–C3 审计修复均已合并 `main`）

- **核心与 Harness 层（`packages/pi-agent-harness/pi_agent_harness/agent_harness.py`）**：
  - 基于内置 `self.steer_queue`（`steering_mode: "one-at-a-time"`）与 `agent_loop` 的 turn 边界消费回调 `get_steering_messages`，以**条目状态机（`pending` / `announced` / `cleared`）**追踪每条 steer 并直接持有消息对象引用（修复 C1、C2：即使被 `agent_loop` 取走后在 `max_turns`/流错误前未能送达模型，也会按入队顺序通过 `QueueUpdateEvent.undeliveredSteer` 完整回报；同时彻底消除 `id(message)` 地址复用风险，且不改动 JSONL v3 schema）。
  - 以 **`_abort_epoch` + 按忙碌期隔离的 `_idle_event`** 实现同步中止门控（修复 C3：空闲时的 `session/cancel` 不会误杀紧随其后的新 prompt，也不会阻塞后续 steer）。
- **ACP 协议与 Agent 层（`packages/pi-agent-cli/pi_agent_cli/agent.py`、`events.py`）**：已接入 `X9` 扩展方法 `pi/session/steer`、队列通知 `pi/queue_update`，以及被引导消息真正注入时的 `user_message_chunk` 投影（带 `_meta["pi/steered"] = true` 与 `_meta["pi/steerId"]`）；`on_event` 额外校验 `role == "user"` 作为交给 `AutoSession.note_user_message` 的第二道防线（C2）。
- **客户端层（`vscode/` 与 `tui/`）**：VS Code 插件与 `zypi` 均已打通忙碌态 steer 排队、队列状态徽章、空闲回退、取消/异常结束草稿恢复；`pi-acp-lib/src/extensions/steer.rs` 统一定义 Rust 线类型。

#### 1.1.2 端到端协议与安全语义

1. **ACP 协议扩展（已登记项 `X9`：`pi/session/steer`）**：
   - **能力协商**：Agent 在 `initialize` 响应的 `_meta["pi/capabilities"]["steer"] = true` 宣告支持；opt-in 客户端（`zypi`、VS Code 插件）同步在 `clientCapabilities._meta["pi/capabilities"]["steer"] = true` 宣告（不支持该能力的旧 Agent 或第三方客户端不受影响）。
   - **请求**：client → agent，方法名 `pi/session/steer`（ACP wire 名 `_pi/session/steer`），参数 `{"sessionId": string, "steerId"?: string, "prompt": ContentBlock[]}`（复用 `_prompt_to_text_images`，同时支持文字与图片）。
   - **竞态、安全与清理语义**：
     - 当 `harness` 处于活跃 turn 且未进入中止流程时：调用 `await harness.steer(text, images, steer_id=steer_id)` 入队，返回 `{"sessionId": string, "steerId": string, "queued": true, "queueLength": N}`。
     - **Auto 安全不变量（S2，注入时生效）**：`AutoSession.note_user_message(text)` **绝不在入队时调用**，而**仅在被引导消息于 turn 边界真正被 `agent_loop` 消费注入（`message_start`）时调用**；若在消费前被 `session/cancel` 或异常结束清空，该文本不会进入 Auto 分类器上下文。
     - 当主 turn 已回到 `idle`、正在 `aborting`、或阻塞在 `waiting_for_trust` / `waiting_for_barriers` 时：返回 `{"sessionId": string, "steerId": string, "queued": false, "reason": "idle" | "aborting" | "waiting_for_trust" | "waiting_for_barriers"}`。若返回 `idle`，客户端自动无感回退为常规 `session/prompt`（VS Code 在本地尚未收到上一轮 `prompt` 返回时亦自动排队等待转 `ready` 后补发，确保不丢消息）。
   - **事件回显与草稿恢复语义**：
     - 队列变更通过通知 `pi/queue_update`（wire 名 `_pi/queue_update`，参数 `{"sessionId", "steer": [{"steerId", "preview"}], "clearedByAbort": boolean, "clearedSteerIds"?: string[]}`）推送。
     - 当 `agent_loop` 在当前工具批次结束后的 turn 边界真正消费该 steer 消息时，通过标准 `session/update` 发出 `user_message_chunk`（带 `_meta["pi/steered"] = true` 与可选 `_meta["pi/steerId"]`），让时间线按真实生效位置展示该条用户引导。
     - 无论因 `session/cancel` 还是流错误 / `max_turns` / stop hook 导致 run 结束，未消费的 steer 都会被清空并通过 `pi/queue_update`（`clearedByAbort: true` + `clearedSteerIds`）回报，客户端将其前置回填至输入框（保留用户已输入的草稿文本，不丢字）。
2. **VS Code 插件（`vscode/`）**：
   - `status === "busy"` 时保持输入框可输入；检测到 agent 支持 `steer` 能力时，回车 / 点击 **Steer** 发送 `_pi/session/steer`（保留显式 Stop 按钮用于中断；忙碌态下其他斜杠命令如 `/model`、`/auto-log` 禁止当普通 steer 发送，提示等待当前 turn 结束并恢复草稿）。
   - 聊天区底部展示紧凑的「待注入引导（Steer）」待生效条目；生效后自然转为对话流中的带 `Steered` 标记的用户气泡；若被取消或非取消异常结束仍未消费，则自动回填输入框。
3. **Rust TUI（`tui/`）**：
   - `X9` 线类型统一定义在 `pi-acp-lib/src/extensions/steer.rs`（符合准入规则 4）。
   - Turn 运行期间允许继续输入并提交：先走斜杠命令解析，普通文本在 agent 宣布 `steer` 能力时发送 `_pi/session/steer` 并展示排队状态；否则平滑保持本地等待队列；收到 `clearedByAbort: true` 时前置拼接回填到输入框。

---

### 1.2 优化二：`/btw` 侧边聊天（无污染临时问答）

#### 1.2.1 核心产品语义

用户在主对话执行过程中（**无论主对话是 `idle` 还是 `busy` 正在运行长耗时工具/多轮推理**），需要临时问一个与当前上下文相关的旁路问题（例如「刚才改的那个函数签名是什么」「这个报错码什么意思」「总结目前改了哪几个文件」）。`/btw` 必须严格满足四条语义不变量：

1. **共享主上下文只读快照**：模型能看到当前主会话的 system prompt 与截至当前的对话历史快照（含悬空 tool call 自动闭合与无工具文本投影，单条 tool result 截断至 4,000 字符），无需用户重新粘贴背景。
2. **零污染主会话**：`/btw` 的提问与回答**绝不写入主会话 JSONL v3 文件**、**不进入主会话下一轮 LLM 上下文**、**不消耗主会话上下文窗口**、**不触发主会话 Compaction**。
3. **无工具、零副作用、可并行**：`/btw` 固定以 `tools = []` 纯问答模式调用 LLM，不修改文件、不跑命令、**无需权限弹窗**；且**不争抢 `AgentHarness` 的 Phase 锁**，因此在主对话 `busy` 跑测试/编代码期间可完全并行问答！
4. **即用即走（Ephemeral）**：回答展示在独立侧边气泡/浮层中，支持复制、继续追问（仅在该次侧边浮层生命周期内保留多轮内存上下文，按 20 轮与 32 KiB UTF-8 字节双重裁剪，关闭即销毁）和一键 `Esc` 关闭。

#### 1.2.2 端到端协议与实现方案

1. **Harness 层（`pi_agent_harness`）**：
   - 无锁只读方法 `harness.snapshot_context_for_btw() -> BtwContextSnapshot`：浅拷贝当前 system prompt + 已落盘消息快照（不持 Phase 锁、不修改 SessionStorage，不触发延迟写文件的落盘）。
2. **Agent 与 ACP 协议层（`pi_agent_cli`，已登记项 `X10`：`pi/session/btw`、`pi/btw_update`、`pi/session/btw_cancel`）**：
   - **双向能力协商与防误触兜底**：
     - Agent 在 `initialize` 响应声明 `_meta["pi/capabilities"]["btw"] = true`。
     - `available_commands_update` **仅向在 `clientCapabilities._meta["pi/capabilities"]["btw"] = true` 中显式 opt-in 的客户端（`zypi`、VS Code 插件）广播 `/btw`**，避免不支持 `pi/session/btw` 的第三方 ACP 客户端（如 Zed）误展示该命令。
     - 若客户端仍经 `session/prompt` 直接发送字面 `/btw ...`（且没有扩展注册 `btw` 命令），Agent 直接返回简短提示并结束（`end_turn`），**不调用 LLM、不写 JSONL**。
   - **请求**：client → agent，方法名 `pi/session/btw`（wire 名 `_pi/session/btw`），参数：
     ```json
     {
       "sessionId": "<main-session-id>",
       "btwId": "<client-uuid>",
       "prompt": [{"type": "text", "text": "..."}],
       "history": []
     }
     ```
     （`history` 可选，仅用于用户在同一个未关闭的 `/btw` 浮层内连续追问，服务端硬上限 20 轮 / 32 KiB UTF-8，客户端自动裁剪最旧轮次；Agent 端不持久化）。
   - **独立并发执行与配置**：`PiAcpAgent` 在 `await snapshot_context_for_btw()` 之前同步预占并发与 `btwId` 槽位（单会话并发上限 2，防重复 id），随后启动独立 `asyncio.Task` 执行 `btw.py:run_btw()`（`tools=[]`，经 `[btw]` 配置表支持独立 `model`、`thinking = "off" | "inherit"` 及 `timeout_seconds` 默认 120s、范围 5–600s；未知 `model` 记录配置 note 并回退会话模型）。**数据流说明**：`/btw` 会将完整主会话上下文（system prompt、用户/助手文本、截断至 4,000 字符的工具结果）发送给 `[btw].model`，后者可能指向不同的 provider 与 API key。
   - **独立流式通道**：通过 notification `pi/btw_update`（wire 名 `_pi/btw_update`，参数 `{"sessionId", "btwId", "kind": "thought_delta" | "text_delta" | "done" | "error", "delta": string, "error": string | null, "stopReason"?: string}`）推送流式增量，**完全不混入主会话的 `session/update`**；配套 `pi/session/btw_cancel`（wire 名 `_pi/session/btw_cancel`，幂等）允许单独中断侧边回答而不影响主 turn。
3. **VS Code 插件（`vscode/`）**：
   - `initialize` 声明 `clientCapabilities._meta["pi/capabilities"] = { steer: true, btw: true }`；即使 `status === "busy"`，输入 `/btw <问题>` 也可直接提交（不走主 turn 互斥校验）。
   - 聊天区弹出轻量 **BTW 侧边浮层卡片**（就地增量更新 DOM 以保留 Thinking `<details>` 展开态、Stop/Copy 按钮焦点与用户上滚阅读位置，回答容器带 `aria-live="polite"`；焦点在 `/btw` 浮层内或主会话 `idle` 时按 `Esc` 关闭浮层并取消在途侧边请求，主会话 `busy` 时主输入框按 `Esc` 优先取消主 turn）。
4. **Rust TUI（`tui/`）**：
   - `pi-acp-lib/src/extensions/btw.rs` 定义 `X10` 请求与通知线类型；`pi-pager` 在 `initialize` 声明 `clientCapabilities._meta["pi/capabilities"] = { steer: true, btw: true }`，斜杠菜单支持 `/btw` 并按 32 KiB UTF-8 裁剪多轮历史。
   - 触发后弹出轻量 **Overlay 浮层**（底部主对话仍持续流式刷新不被冻结），支持流式阅读、滚动、复制及 `Esc` 一键关闭。

> **架构复利**：`steer` 与 `/btw` 在 `AgentHarness` 与协议层的抽象，在 Phase 1 桌面端 ADE App 和 Phase 2 `pi-rust` 中将被原样继承——桌面端可将 `/btw` 展示为可停靠的侧边抽屉，而 `pi-rust` 会将其纳入 `tests/conformance/` 一致性验收清单。

---

## 2. 目标一：GitHub 仓库重命名为 `zycode` 的影响分析与操作指引

> **明确边界**：本次重命名范围限定为 **GitHub 仓库标识**（`zy1233/pi-python` → `zy1233/zycode`）及文档/元数据引用。**不重命名已发布的 8 个 PyPI 包名**，也**不破坏现有用户 `~/.pi-python` 配置目录兼容性**（详见 §2.4）。

### 2.1 对 PyPI 发布流程的影响分析

核查 `.github/workflows/release.yml`（第 198–215 行）与 8 个 `pyproject.toml`：

| 检查项 | 当前状态 | 仓库改名后的影响 | 处理策略 |
|---|---|---|---|
| **发布认证机制** | 使用 `pypa/gh-action-pypi-publish@release/v1` + `secrets.PYPI_API_TOKEN`（GitHub Environment `pypi`）；**尚未启用 PyPI OIDC Trusted Publishing** | **无阻断性影响（安全）**。GitHub Secrets 与 Environments 绑定到仓库内部数字 ID（`repository_id`），改名后自动保留且 token 仍有效 | 改名后可直接沿用现有发布链路 |
| **未来升级 PyPI OIDC Trusted Publishing** | 规划中待办（见 `PLAN-RUST-AGENT-RUNTIME-REMOVAL.md` §下一步） | **强相关**：PyPI Trusted Publisher 按字符串精确校验 `(owner, repository, workflow, environment)` | **务必在仓库改名完成后再一次性配置 8 个包的 PyPI Trusted Publisher**，避免改名前配置导致全部失效重配 |
| **8 个 `pyproject.toml` 元数据 URL** | 改名前 `Homepage` / `Repository` / `Issues` / `Changelog` 硬编码 `https://github.com/zy1233/pi-python` | **低风险（不阻断）**：GitHub 自动对旧仓库名提供 301 重定向；但 PyPI 项目页的 GitHub 仓库统计与 Verified 链接显示旧路径 | 已在 `9ae0db8` 批量更新为 `https://github.com/zy1233/zycode`，随下次发版在 PyPI 页面生效 |
| **GitHub Release 标题** | 改名前 `release.yml:273` 硬编码 `--title "pi-python ${{ github.ref_name }}"` | **无阻断（仅展示问题）** | 已在 `9ae0db8` 改为 `--title "zycode ${{ github.ref_name }}"` |
| **`agent-binaries.yml` 上传逻辑** | 使用 `${{ github.repository }}` 动态变量（第 195 行） | **无影响** | 无需修改脚本逻辑，仅核对文档与注释 |

### 2.2 对 VS Code 插件发布流程的影响分析

核查 `.github/workflows/vscode-extension.yml`（第 154–204 行）、`vscode/RELEASING.md`（第 90–116 行）、`vscode/agent-assets.json` 与 `vscode/package.json`：

| 检查项 | 当前状态 | 仓库改名后的影响 | 处理策略 |
|---|---|---|---|
| **Open VSX Trusted Publishing（OIDC）** | 注册值固定为 `zy1233` / **`pi-python`** / `vscode-extension.yml` / `vscode-publish` | **🔴 未更新前会拒签（RM-8 核实）**：Open VSX 的 `GitHubTrustedPublishingProviderSupport.matches()` 比对 `repository_id`、`repository_owner_id`、`workflow_ref` 与 `environment`（不比对 `repository` claim）。两个数字 ID 改名后不变，但 `workflow_ref` 含仓库名，改名后变化导致拒签 | 按 §2.2.1 指引在网页删除旧条目、新建 `zycode` 条目（条目不支持原地编辑） |
| **VS Code Marketplace Trusted Publishing（OIDC）** | 策略 `zycode release` 绑定 `zy1233/pi-python` / `vscode-extension.yml` / `vscode-publish` | **🟡 后台显示按永久仓库 ID 校验（见 §2.5.1）**：旧策略可能仍有效，但为保持元数据与实际仓库一致建议重建 | 先建 `zy1233/zycode` 新策略再删旧策略（两条同名策略可并存，无空窗；策略不支持原地编辑） |
| **GitHub Environment `vscode-publish`** | 审批人 `zy1233`，仅允许 `main` 分支部署，无 secrets | **🟢 自动随 `repository_id` 保留**，无需改动 | 改名后在 GitHub Settings → Environments 顺手目视确认即可 |
| **`vscode/agent-assets.json` 资产下载** | 改名前硬编码 `"repository": "zy1233/pi-python"`；`fetch-agent.mjs:19` 开启了 `redirect: "follow"` | **🟡 短期靠 301 重定向存活，长期脆弱** | 已在 `9ae0db8` 更新为 `"repository": "zy1233/zycode"` |
| **`vscode/package.json` 仓库链接** | 改名前 `repository.url` 与 `bugs.url` 指向 `zy1233/pi-python` | **🟡 不影响安装/更新**（插件 ID 已是 `zycode.zycode`） | 已在 `9ae0db8` 同步为 `zy1233/zycode` |
| **已安装用户的自动更新** | Marketplace / Open VSX 标识符为 `zycode.zycode` | **🟢 零影响**，现有用户无感知平滑升级 | 无需操作 |

#### 2.2.1 VS Code 插件发布 OIDC 更新操作指引（已完成，记录见 §2.5.1）

**结论：操作简单、零密钥。** 无需申请或粘贴任何 PAT/API Token，无需改动 `.github/workflows/vscode-extension.yml` 文件名或 GitHub Environment 名称，只需在两个注册表管理页重建绑定 `zycode` 的条目（两处均不支持原地编辑），并同步仓库内配置文件。

##### 第 1 步：更新 Open VSX Trusted Publisher

1. 打开 <https://open-vsx.org/user-settings/trusted-publishers> 并登录 `zy1233` 账号。
2. 删除旧的 `zycode` / `zycode` / `pi-python` 记录，点击 **Add Trusted Publisher（新增）**：

| 字段 | 填写值 | 备注 |
|---|---|---|
| Namespace | `zycode` | 保持不变 |
| Extension | `zycode` | 保持不变 |
| Provider | `GitHub Actions` | 保持不变 |
| Organization or User name | `zy1233` | 保持不变 |
| **Repository name** | **`zycode`** | **由 `pi-python` 改为 `zycode`** |
| Workflow filename | `vscode-extension.yml` | 保持不变 |
| Environment name | `vscode-publish` | 保持不变 |

##### 第 2 步：更新 Visual Studio Marketplace Trusted Publishing

1. 打开 <https://marketplace.visualstudio.com/manage> → Publisher **`zycode`** → **Trusted Publishing**。
2. 策略不支持原地编辑，先新建一条绑定 **`zy1233/zycode`** / `vscode-extension.yml` / `vscode-publish` 的策略确认 Active，再删除旧策略（避免空窗）。

##### 第 3 步：核对 GitHub Environment 与验证

1. 打开 `https://github.com/zy1233/zycode/settings/environments` → 确认 `vscode-publish` 审批人、分支限制为 `main`、secrets 为空。
2. **注意**：`VS Code extension` 的 Dry Run（不勾选 `publish`）仅验证资产下载与冒烟，不会调用注册表，**不能证明 OIDC 注册成功**；需在下一次正式发布时验证（工作流内置 `--skip-duplicate`，失败可安全重跑，极端情况可网页免 Token 手动上传 CI 产出的 5 个 `.vsix`）。

### 2.3 容易被遗漏的其他外部集成影响

1. **Cloudflare Workers Builds（`web/` → `https://zycode.dev`）**（见 `web/README.md`）：
   - Worker `zycode-web` 按 `repo_id`（`1246454160`）绑定，改名不影响触发（见 §2.5.1）；下一次推送含 `web/` 改动的提交时验证构建变绿。
2. **ACP Registry（`agentclientprotocol/registry#735`）与 `omacom/omarchy#19501`**：
   - 两处外部 PR 的 fork 分支均已在 2026-11-27 同步为 `zy1233/zycode`（记录见 §2.5.1）。
3. **GitHub 重定向保护红线**：
   - **绝对禁止**在改名后在 `zy1233` 账号下新建名为 `pi-python` 的仓库！GitHub 只有在原名未被重新占用时，才会永久维持所有 Web URL、Release 下载链接和 `git clone/fetch` 的 301 重定向。

### 2.4 命名边界与配置目录统一规范（RM-7）

| 实体 | 策略 | 理由 |
|---|---|---|
| **GitHub 仓库** | 已改名为 `zy1233/zycode` | 与官网 `zycode.dev`、插件 `zycode.zycode`、二进制 `zycode-agent` 统一 |
| **PyPI 8 个现有包名** | **保持不变**（`pi-agent-core-lc`、`pi-agent-harness-lc`、`pi-agent-cli-lc`、`pi-*-py`） | 已稳定发布 1.1.0 且 `pi-python` 持续维护，改名会割裂下载统计、破坏现有 `pip`/`uvx`/Zed 配置 |
| **用户配置目录** | **单一真值规范（见下）**：三端（Python / Rust / TS）严格遵守同一读写与回退规则 | 消除当前 3 份实现的分歧（Python/TS 不读 `GROK_HOME`，Rust 读 `GROK_HOME`），防止隐式写入导致旧配置"消失" |

#### 2.4.1 配置目录单一真值规则（Python `pi_agent_core/home.py`、Rust `pi-home` / `zycode-protocol`、TS `vscode/src/core/first-run.ts` 同步落地）

1. **环境变量优先级（三端完全一致）**：
   1. 显式函数/CLI 参数（如 `home=`）
   2. `ZYCODE_HOME`（trim 后非空即生效；三端统一按 POSIX/Windows 规则展开前导 `~`）
   3. `PI_HOME`（trim 后非空即生效；展开 `~`）
   4. **废弃 `GROK_HOME` 回退**：Phase 0 从 Rust `pi-home` 移除 `GROK_HOME` 生产回退，确保 Python / Rust / TS 三端零分歧（测试隔离脚本仍继续清除 `GROK_HOME` 以防污染）。
2. **未设置环境变量时的默认目录（读写一体粘性回退，绝不隐式创建新目录覆盖旧目录）**：
   - **规则 A**：若 `~/.zycode` 已存在 → **读、写均使用 `~/.zycode`**。
   - **规则 B**：若 `~/.zycode` 不存在且 `~/.pi-python` 已存在 → **读、写均粘性回退到 `~/.pi-python`**（新写入绝不私自创建 `~/.zycode`，防止下次启动时把 `~/.pi-python` 中的 `agent.toml`、`sessions/`、`trust.json` 隐藏掉）。
   - **规则 C**：若两者都不存在（全新安装） → **读、写均使用 `~/.zycode`**。
3. **两目录同时存在时的行为**（例如用户同时运行了旧版 1.x VSIX/PyPI 二进制与新版）：
   - 按规则 A 确定性选用 `~/.zycode`；启动时发出一条一次性提示告知 `~/.pi-python` 仍存在并包含旧数据，引导用户运行 `zycode migrate-home` 或显式设置 `ZYCODE_HOME` / `PI_HOME`。
4. **显式迁移策略**：
   - 不做静默自动搬迁（避免破坏同机仍在使用的旧版 1.x 组件）。提供显式命令 `zycode migrate-home`（及 App 设置页引导按钮）：原子复制/合并 `~/.pi-python` 到 `~/.zycode` 并写入迁移标记文件 `.migrated-from-pi-python`，原目录保留为只读备份提示由用户自行清理。
5. **跨语言测试向量表（`tests/conformance/home-dir-vectors.json`）**：
   - Python、Rust、TypeScript 三端 CI 必须共同运行同一张 JSON 测试向量表，覆盖以下全部组合：

| `ZYCODE_HOME` | `PI_HOME` | `GROK_HOME` | `~/.zycode` 存在 | `~/.pi-python` 存在 | 预期读路径 | 预期写路径 | 启动双目录提示 |
|---|---|---|---|---|---|---|---|
| `"~/custom-z"` | `"~/custom-p"` | `"~/g"` | 任意 | 任意 | `<HOME>/custom-z` | `<HOME>/custom-z` | 否 |
| 未设/空 | `"~/custom-p"` | `"~/g"` | 任意 | 任意 | `<HOME>/custom-p` | `<HOME>/custom-p` | 否 |
| 未设/空 | 未设/空 | `"~/g"` | 否 | 否 | `<HOME>/.zycode` | `<HOME>/.zycode` | 否（忽略 `GROK_HOME`） |
| 未设/空 | 未设/空 | 未设 | 否 | 是 | `<HOME>/.pi-python` | `<HOME>/.pi-python` | 否（粘性回退） |
| 未设/空 | 未设/空 | 未设 | 是 | 否 | `<HOME>/.zycode` | `<HOME>/.zycode` | 否 |
| 未设/空 | 未设/空 | 未设 | 是 | 是 | `<HOME>/.zycode` | `<HOME>/.zycode` | **是** |

### 2.5 零中断改名操作 Runbook

1. **改名前检查**：确认当前没有正在进行的 `Release`、`Agent binaries` 或 `VS Code extension` 发布任务。
2. **执行 GitHub 改名**：GitHub Settings → Repository name → 改为 `zycode`。
3. **立即重配外部 OIDC**：按 §2.2.1 重建 Open VSX 与 VS Code Marketplace 条目，并核对 Cloudflare Workers Builds 的 `repo_id` 关联。
4. **提交单次统一清理**：同步 8 个 `pyproject.toml`、`release.yml`、`vscode/`、`web/`、`README*`、`docs/` 与外部 PR（`registry#735`、`omarchy#19501`）。
5. **改名后验证门禁**：
   - 下一次真实插件发布验证 Open VSX + Marketplace OIDC；
   - 推送含 `web/` 改动的提交验证 `Workers Builds: zycode-web` 绿灯；
   - （可选）在 PyPI 上为 8 个包配置 OIDC Trusted Publishing（仓库名 `zycode`，workflow `release.yml`，environment `pypi`），随后移除 `PYPI_API_TOKEN`。

#### 2.5.1 执行记录（2026-11-27）

| 步骤 | 状态 | 记录 |
|---|---|---|
| 2. GitHub 改名 | 完成 | 仓库现在是 `zy1233/zycode`。仓库 ID `1246454160` 与所有者 ID `40223340` 没有变。`origin` 已指向新地址。 |
| 3. Open VSX | 完成 | 条目不能编辑。旧条目已删除，新条目已建（`zy1233`、`zycode`、`vscode-extension.yml`、`vscode-publish`）。 |
| 3. VS Marketplace | 完成 | 策略不能编辑，只能删除。先建新策略 `zycode`（仓库 ID `1246454160`，状态 Active），再删旧策略。两条同名策略可以并存，所以中间没有无策略的空窗。 |
| 3. Cloudflare Workers Builds | 只读核对 | 连接按 `repo_id` `1246454160` 绑定，所以改名不影响它。保存的名称标签 `repo_name` 还是 `pi-python`。没有修改。 |
| 4. 统一清理 | 完成（本提交） | 8 个 `pyproject.toml`、`release.yml`、`vscode/`、`web/`、两个 `README`、`docs/`、`CHANGELOG.md` 和两个脚本里的仓库 URL 与名称。 |
| 4. `agentclientprotocol/registry#735` | 完成 | fork 分支 `zy1233/registry:add-zycode` 新增提交 `bfbf48b`：`repository`、`license_url` 与 5 个 `archive` 的 URL 改为 `zy1233/zycode`。`sha256` 没有变，与 `zy1233/zycode` 下发布资产的摘要逐个相同。PR 仍可合并，在等维护者。**后续（2026-11-30）：** 新增提交 `60223de` 把条目改到 agent 1.2.0：`version`、5 个 `archive` URL 和 5 个 `sha256` 变了，其他字段没变。`sha256` 与发布资产的摘要和 `vscode/agent-assets.json` 的 pin 逐个相同；Linux x86_64 的压缩包也在本地下载并算过。对 registry `main`（`c3f11ee`）的三个检查（`build_registry.py`、`verify_agents.py --type binary`、`--auth-check`）通过。PR 正文原先写的是 `pi-python` 与 0.9.0，已更新。`Build Registry` 的运行显示 `action_required`，要维护者批准。 |
| 4. `omacom/omarchy#19501` | 完成 | fork 分支 `zy1233/omarchy:feat/add-zycode-agent` 新增提交 `1dcee41`：4 个文件里的 URL 改为 `zy1233/zycode`（`bin/omarchy-default-agent`、`etc/mise/conf.d/omarchy-tools.toml`、`manual/17-ai.md`、`test/shell.d/default-agent-test.sh`）。`~/.pi-python` 没有改。这个 PR 在改名前就与 `quattro` 冲突，这次没有处理。**后续（2026-11-30）：** 冲突的原因不是文件改动，而是上游 [#19917](https://github.com/omacom/omarchy/pull/19917)（2026-11-25 合并）把所有 coding agent 从 mise 工具改成 `omacom/omarchy-pkgs` 的软件包。这个 PR 的 mise 方案（`http:zycode`）不再适用。所有者在 2026-11-30 关闭了它：没有留评论，fork 分支 `feat/add-zycode-agent`（`1dcee41`）保留作参考。fork 的 `quattro` 已与上游同步到 `fa3c833`。新的安装方式要先在 `omarchy-pkgs` 加 `zycode` 包，再按包的设计重做 Omarchy 的改动。 |
| 5. 验证门禁 | 完成，可选项除外 | 本地检查、`VS Code extension` 的 Dry Run、`Release`（真实发布 `v1.2.0`）和 `Workers Builds: zycode-web` 都已通过。改名后的真实发布也已验证。可选的 PyPI OIDC 还没做。见下面"验证结果"。 |

**更正（与 §2.1 到 §2.3 的原文相比）：**

- **Marketplace 不一定会拒签。** 后台显示策略按仓库的永久 ID 校验。所以旧策略在改名后可能仍然有效。这一点没有实测。§2.2 表格里的"未更新前会拒签"可能只对 Open VSX 成立：按 Open VSX 的源码，它比对 `workflow_ref`，而 `workflow_ref` 含仓库名。这一点也没有实测。两条新注册都已建好，所以结果相同。
- **两个注册表的条目都不能编辑。** §2.2.1 第 2 步的"若界面允许编辑"这一支不适用。
- **Dry Run 不能证明 OIDC 注册。** `VS Code extension` 的 Dry Run（`publish` 不勾选）不会调用注册表。只有下一次真实发布能证明两条注册。
- **Cloudflare 不用改。** 连接按 `repo_id` 绑定，只有名称标签是旧的。

**验证结果（2026-11-27，原先列为"还没有验证的项"）：**

1. 改名后的真实发布（Open VSX 与 Marketplace）：**已验证。** 扩展 1.14.0 的发布运行 `46016850220`（`main`，提交 `1d70cb1`）一次成功。Open VSX 用 Trusted Publishing 接受 5 个包，Marketplace 用 `vsce publish --oidc` 接受 5 个包，都不用 token。两条新注册都有效。记录在 `vscode/RELEASING.md` 的 1.14.0 一节。
2. 改名后的 `Workers Builds: zycode-web` 构建：**已验证。** 提交 `9ae0db8`（改名）和 `cfa74e4` 触发的构建都成功。
3. PyPI 项目页上的链接：**已验证。** 8 个包的 1.2.0（2026-11-27 发布）的 `Homepage` 和 `Repository` 都指向 `https://github.com/zy1233/zycode`。

---

## 3. 目标二：全平台架构设计（首期跨平台桌面 ADE App，远期移动端 App）

### 3.1 产品定位：纯 ADE，不做 IDE

参考 **OpenAI Codex App**、**Antigravity (AGY App)**、**Claude Code Desktop** 等新一代 Agentic Development Environment（ADE）范式，明确 zycode 桌面端的能力边界：

| 维度 | zycode ADE 要做的（核心竞争力） | zycode ADE 明确不做的（避免膨胀成 IDE） |
|---|---|---|
| **工作台模型** | **多项目 × 多任务/多会话并发指挥台**：左侧按 Workspace / Repo 分组，**已受信任项目**的每个任务可绑定独立 **Git Worktree** 并行跑 Agent（未受信任项目严格遵循 RM-3 信任门，绝不自动建 Worktree）；全局状态聚合（运行中 / 等待审批 / 已完成 / 出错） | 不做通用多标签代码编辑器、不做重度文件树管理 |
| **执行与对话流** | 流式 Markdown、可折叠 Thinking 块、结构化 Tool Call 卡片、实时只读终端流（ANSI 渲染）、**运行中 `steer` 引导**、**`/btw` 可停靠侧边抽屉**、`codemode` / `workflow` 子代理进度树（注：`workflow` 为 `pi-python` 引擎能力，见 §4.1–§4.2）、上下文占用与 Compaction | 不做内置交互式多窗格 Terminal Multiplexer（需要手敲命令时一键跳系统终端） |
| **审批与变更评审** | **人类在环（HITL）审批中心 + Diff 评审器**：支持 Ask / Auto / Always-Approve 切换；完整展示待执行命令/脚本/代码；按文件/Hunk 审阅变更、行级批注回传 Agent、一键接受/回滚/Commit/创建 PR | 不做 LSP 补全、不做语言服务器、不做断点调试器、不做第三方编辑器插件生态 |
| **IDE 协作** | **一键 Handoff**：对任意文件、Diff Hunk 或 Worktree 一键在用户偏好的外部编辑器（VS Code / Cursor / Zed / 系统终端）中打开 | 不试图替代用户的代码编辑器 |
| **配置与治理** | 可视化模型/Provider 配置向导（写 `agent.toml`）、安全密钥管理（`local.env` + 系统 Keychain）、MCP 服务器管理、Skills 浏览与启用、Project Trust 信任列表 | 不要求用户手改 TOML / JSON 才能上手 |

### 3.2 核心架构范式：独立 `zycode-daemon` + 可插拔双引擎（RM-1 / RM-2 / RM-3）

当前 VS Code 插件与 `zypi` TUI 均采用「1 个客户端直接 spawn 1 个 stdio `zycode-agent` 子进程」模式，无法支撑桌面 ADE 的多任务后台常驻及未来移动端的断线续传与跨端审批。

因此，全平台架构的核心枢纽是引入**独立可执行文件形态**的常驻/按需拉起守护进程 **`zycode-daemon`**，底层执行引擎采用**可插拔双引擎适配层**（既可驱动持续维护的 `pi-python`，待 `pi-rust` v1 通过预锁定客观门禁后也可配置切换或按需直嵌 `pi-rust`）：

```mermaid
flowchart TB
    subgraph Clients["多端表现层"]
        D["Desktop ADE App<br/>longbridge/nsh (TSX UI + Rust nshm)<br/>AppKit / Win32+D2D / GTK 4"]
        M["Mobile App (Phase 4, 同 NSH 工程)<br/>longbridge/nsh (TSX UI + Rust nshm)<br/>UIKit / Android Views"]
        T["zypi / zycode TUI<br/>现有 pi-pager 演进重构"]
        E["VS Code / Zed / JetBrains<br/>标准 ACP 客户端"]
    end

    subgraph SharedClient["共享 Rust 客户端内核 (零 UI 依赖)"]
        CL["crates/zycode-client<br/>Daemon 发现/拉起 / IPC+WSS+E2EE<br/>gap 快照重同步 / 审批与 steer 状态机"]
    end

    subgraph Transport["接入与传输层"]
        T1["Local IPC (UDS / Named Pipe)<br/>+ Localhost WS (daemon.token 鉴权)"]
        T2["WSS Direct (LAN / Tailscale)<br/>或 E2EE Relay (X25519 + ChaCha20)<br/>+ APNs / FCM 推送网关"]
        T3["标准 ACP stdio<br/>(零破坏兼容现有编辑器)"]
        T4["进程内直连 Rust Trait<br/>(SessionBackend + Arc 事件 / 快照)"]
    end

    subgraph Daemon["zycode-daemon (独立 Rust 守护进程)"]
        SUP["Session Supervisor<br/>多工作区 × 多并发会话 + steer / btw 路由"]
        BUS["Event Bus & Bounded Ring Buffer<br/>daemon_epoch + event_seq + gap 快照重同步"]
        APP["Cross-Client Approval Broker<br/>跨端权限单次抢占 + 权威挂起态"]
        WT["Workspace & Git Worktree Manager<br/>受 TrustedRepoGate 强门控 (RM-3)"]
        CFG["Config / Keychain / Trust / MCP Hub<br/>严格执行 §2.4.1 单一目录规则 (RM-7)"]
    end

    subgraph Runtime["可插拔 Agent 引擎层（双栈并存，按预锁定门禁决策默认项）"]
        PY["pi-python 引擎（持续维护）<br/>经内部 ACP stdio 池驱动，完整 Python/LangChain/workflow 生态"]
        RS["pi-rust 引擎（Phase 2 研发 + 客观门禁对比）<br/>进程内直连，零子进程序列化开销"]
    end

    D --> CL
    M --> CL
    CL --> T1 --> Daemon
    CL --> T2 --> Daemon
    T -->|"zypi attach (共享/后台会话)"| CL
    T -->|"本地直连模式 (Phase 3)"| T4 --> RS
    E --> T3 --> Daemon
    Daemon --> PY
    Daemon -.->|"支持引擎切换与客观对比"| RS
```

#### 3.2.1 协议分层

1. **外部编辑器面（标准 ACP + `pi/*` 扩展）**：保留标准 ACP + 登记在册的 `pi/*` 扩展（含 `X9` `pi/session/steer` 与 `X10` `pi/session/btw`），确保 Zed、VS Code 及第三方 ACP 客户端零破坏兼容。
2. **Daemon 控制面（`zycode/*` JSON-RPC 命名空间，供 NSH App Desktop/Mobile 与 `zypi attach` 使用）**：
   - `zycode/daemon/handshake` & `drain_and_restart`：协议版本协商、获取 `daemon_epoch`、排空优雅重启。
     - **远程客户端的范围**（2026-12-10，聊天网关 G4，[网关设计](2026-11-28-chat-gateway-design.md) §13.6，审计 D9）：握手可带 `client_scope: "local" | "remote"`（不带：`local`），应答回报 `client_scope`。别的值得到 `-32602`。一条以 `remote` 握手的连接一直是 `remote`：再握手时要求 `local` 得到错误。daemon 对 `remote` 连接执行：只允许一组方法（`daemon/status`、`attach`、`detach`、`session/create`、`list`、`history`、`history_page`、`load`、`prompt`、`cancel`、`steer`、`btw`、`btw_cancel`、`set_permission_mode`、`set_model`、`set_thinking_level`、`approval/respond`），别的方法得到 `-32060`（`REMOTE_CLIENT_FORBIDDEN`，`data.reason = "remote_client_forbidden"`）；不能回答项目信任问题（包括"不信任"）；不能选 `allow_always` 的选项；不能进入 `always-approve`（`create`、`load` 的 `permission_mode`，`set_permission_mode`），除非 daemon 的 `<home>/agent.toml` 有 `[daemon] remote_always_approve = true`（每次请求时读）。已定，后两条（用户，2026-12-10）。这不是对同一用户的恶意进程的边界：拿到 `daemon.token` 的进程可以声明 `local`。测试：`crates/zycode-daemon/tests/g4_remote_client.rs`。
   - `zycode/daemon/sessions_changed`（通知，daemon → 客户端，2026-12-12 加）：一个会话在 daemon 里打开（`session/create`、`session/load` 打开了新的）或离开（`session/close`、`session/delete`）时，daemon 发给每一条已经握手的 `zycode/*` 连接（IPC 与 WebSocket，本机与远程都发），不管是哪个客户端做的：`{ session_id, change: "added" | "removed" }`。客户端据此刷新会话列表。没有握手的连接收不到。原因：用户在 Windows 上实测，聊天网关（daemon 后端）开的会话，桌面端要点 Refresh 才看得到。测试：`crates/zycode-client/tests/sessions_changed.rs`；桌面端 `apps/zycode-app/App.test.tsx` 的 ADE E2E 11。
   - `zycode/daemon/attach` & `detach`：订阅指定 `session_id` 的实时事件流，携带 `last_epoch` 与 `after_seq` 参数实现增量续传或 `gap: true` 快照重同步（详见 §3.2.3）。
   - `zycode/session/steer` & `zycode/session/btw`：原样透传 `X9`/`X10` 的 `steer` 引导与 `/btw` 侧边问答语义。
   - `zycode/session/context`（2026-12-15 加）：把 `X13` 的 `pi/session/context`（上下文分项统计）原样转给会话的 agent（两个引擎都可以），参数 `{ session_id, count? }`，`count` 只能是 `local` 或 `provider`，别的值得到 `-32602`；agent 不支持时得到 `-32601`。结果是 agent 的结果，不改。远程客户端不能调用。桌面端和 Agents 窗口用它显示详细用量卡（[上下文分项设计](2026-12-12-context-breakdown.md) §4.1）。测试：`crates/zycode-client/tests/client_daemon_e2e.rs`、`pi_rust_engine_e2e.rs`。
   - `zycode/workspace/*`：注册/移除项目目录、创建/列出/合并/清理 Git Worktree、获取工作区状态/Diff、执行 Stage/Commit/Push（**全部 git 相关操作受 §3.2.4 Project Trust 门控**）。
   - `zycode/approval/respond`：跨端审批仲裁——Desktop 与 Mobile 同时在线时，任一端响应即原子消费并广播 `approval_resolved`。
   - `zycode/config/*`：结构化读写模型列表、Thinking 默认等级、权限模式、MCP Servers、Skills、Project Trust、引擎选择（`python` / `rust`）与脱敏密钥状态。
   - `zycode/handoff/open`：一键在用户偏好的外部 IDE 或系统终端打开文件/Worktree。
   - `zycode/remote/pair_start`、`zycode/remote/devices`、`zycode/remote/revoke`（2026-12-23 加，Phase 4 B3）：生成配对链接、列出已配对的设备、撤销一个设备。只有本机连接能调用。daemon 只向设备发两条通知：`zycode/remote/paired` 与 `zycode/remote/refused`。见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §3、§4、§6。
3. **本地零开销面（进程内 Rust Trait）**：供 `tui/`（`pi-pager`）直连 `pi-rust` 使用，与 §3.2.3 共用同一份 `SessionStateSnapshot` 结构（详见 §4.3）。

#### 3.2.2 `zycode-daemon` 独立进程形态与生命周期规范（RM-2）

为彻底消除“内嵌于 GUI 进程”与“后台常驻支持 `zypi attach` / 移动端离线审批”之间的形态冲突，明确规定如下：

1. **唯一部署形态**：`zycode-daemon` **永远是独立的操作系统可执行文件进程**，绝不内嵌进桌面 App（NSH 进程）的生命周期中。桌面 App 与 `zypi attach` 均通过 `crates/zycode-client` 作为客户端连接 `zycode-daemon`。
2. **拉起方式与单实例互斥**：
   - **按需自动拉起（默认）**：桌面 App（经 `ext/zycode-nshm` → `zycode-client`）或 `zypi attach` 连接时若未发现存活实例，以脱离父进程组（POSIX `setsid` / Windows `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`）的方式后台启动 `zycode-daemon`。
   - **可选系统登录服务**：提供 `zycode daemon install-service`（macOS `launchd` / Linux `systemd --user` / Windows Scheduled Task），供重度远程/移动端用户在未开桌面 App 时保持常驻。
   - **单实例锁**：`zycode-daemon` 启动时必须对 `<home>/daemon/daemon.lock` 获取 OS 排他文件锁（POSIX `flock` / Windows `LockFileEx`）。当多个客户端并发拉起 daemon 时，未抢到锁的新进程立即退出，发起拉起的客户端退避等待锁持有者写出就绪发现文件后复用该实例。
3. **发现文件与访问令牌**：
   - 拿到单实例锁后，daemon 以「写临时文件 + 原子 rename」更新 `<home>/daemon/daemon.json`（含 `pid`、`daemon_epoch`、`daemon_version`、`protocol_version`、`ipc_endpoint`、`ws_port`）。
   - 同时生成随机 256-bit 十六进制访问令牌 `<home>/daemon/daemon.token`：`<home>/daemon/` 目录权限 POSIX `0700`，令牌与锁文件权限 `0600`；Windows 使用仅允许当前用户 SID 读写的 SDDL DACL 保护目录与文件，并设置 Named Pipe 同等 ACL，防止本机其他用户或浏览器网页跨站连接。
4. **退出策略（与 GUI 窗口解耦）**：
   - **关闭桌面 App 窗口不会停止 `zycode-daemon`**。只要满足任一条件——存在活跃 Agent turn、存在未决审批（`pending_approvals` 非空）、存在已连接的 `zypi attach` / 远程移动端 / 已启用的 E2EE Relay 会话——daemon 必须保持运行。
   - 按需拉起模式下，仅当上述活动全部清零且连续空闲超过宽限期（默认 10 分钟，可在 `agent.toml` 配置）时优雅退出；系统服务模式下禁用空闲自动退出。同时提供显式 `zycode daemon stop` 与桌面托盘菜单「停止后台服务」。
5. **版本不一致处理**：
   - 客户端连接时调用 `zycode/daemon/handshake` 交换 `protocol_version`（semver）与 `daemon_version`。
   - `PROTOCOL_VERSION` 的升级规则（2026-12-22，Phase 4 A6）：增加事件、方法或可选字段，升 patch 版本，旧客户端忽略它不认识的事件；改变或删除已有的内容，升 minor 版本，握手拒绝这一对。规则写在 `crates/zycode-protocol/src/rpc.rs`，由 `tests/forward_compat.rs` 固定。1.9.0 及更早的客户端不能跳过新的事件。
   - 主版本一致且能力向后兼容时直接复用运行中实例；若发现不兼容或应用升级带来了新版 daemon 二进制，客户端发送 `zycode/daemon/drain_and_restart`：若当前无活跃 turn/审批，daemon 立即优雅退出并由新版接管；若有活跃 turn/审批，则先在 UI 提示用户等待当前 turn 结束或显式确认排空重启。重启后会生成全新的 `daemon_epoch`，所有在线客户端按 §3.2.3 自动完成快照重同步。

#### 3.2.3 事件重放、`daemon_epoch` 纪元与 `gap: true` 快照重同步协议（RM-1）

由于 JSONL v3 会话文件仅在 `message_end` 落盘（不包含流式 `message_update`、运行中工具进度与内存中的挂起审批），有界事件缓冲区自身无法支撑“断线零丢失”与“审批零重复”。因此确立**纪元 + 有界重放 + 缺口快照重同步**闭环协议：

1. **纪元与序号**：
   - 每次 `zycode-daemon` 启动生成唯一的 **`daemon_epoch`**（UUIDv7）。
   - 每个会话维护严格单调递增的 **`event_seq: u64`**（从 `1` 开始，单调不回退，直到 daemon 重启开启新 `daemon_epoch`）。
2. **有界环形缓冲区与淘汰规则**：
   - 每个活跃会话在 daemon 内存中维护有界 Event Ring Buffer，默认容量上限为 **`2,048` 条事件或 `8 MiB` 序列化字节（先触发者为准）**。
   - 达到上限时按 **FIFO 淘汰最老事件**，并更新该会话的 `oldest_seq`（缓冲区中当前仍保留的最小序号）与 `latest_seq`。
3. **`zycode/daemon/attach` 缺口判定规则**：
   - 请求：`zycode/daemon/attach { session_id, last_epoch?: string, after_seq?: u64 }`。
   - **增量续传路径（`gap: false`）**：仅当 `last_epoch == current_epoch` 且 `after_seq >= oldest_seq - 1` 且 `after_seq <= latest_seq` 时，返回 `gap: false`、`current_epoch` 及 `(after_seq, latest_seq]` 区间的事件数组，随后无缝推送 `> latest_seq` 的实时事件。
   - **缺口快照路径（`gap: true`）**：只要满足任一条件——① 首次附着（未传 `last_epoch` 或 `after_seq`）、② `last_epoch != current_epoch`（daemon 发生过重启）、③ `after_seq < oldest_seq - 1`（离线期间事件已被环形缓冲区淘汰）、④ `after_seq > latest_seq`——daemon 必须返回 **`gap: true`**、`current_epoch`、`snapshot_seq` 与完整的 **`SessionStateSnapshot`**，并在 `snapshot_seq` 之后紧接推送实时增量事件（客户端收到 `gap: true` 时以快照原子替换本地投影状态，而非增量拼补）。
4. **`SessionStateSnapshot` 规范结构**（同时复用于 §4.3 `SessionBackend` 进程内 `Lagged` 重同步）：
   - `snapshot_seq: u64` 与 `daemon_epoch: string`：与后续实时流对齐的精确水位线；
   - `committed_messages`：JSONL v3 中已落盘的消息尾部窗口（默认最近 200 条）与向上翻页游标；
   - `in_flight_assistant`：当前尚未到达 `message_end` 的流式助手消息完整累计态（已生成文本、thinking 块、partial tool call 块，无进行中回复时为 `null`）；
   - `running_tools`：所有执行中工具调用的元信息、运行状态与有界输出尾部（如终端流最近 64 KiB）；
   - `pending_approvals`：**直接读取 `ApprovalBroker` 权威内存态**（含 `request_id`、完整待执行载荷、发起时间），彻底不依赖事件缓冲区重放，确保断线重连后审批既不遗漏也不重复展示；
   - `pending_steers`：当前 `steer_queue` 中全部 `pending` 条目（含 `steer_id` 与预览）；
   - `session_meta`：会话运行态（`idle` / `busy` / `aborting`）、模型、`thinking_level`、权限模式、上下文占用、绑定 Worktree 状态。
5. **强制门禁测试**：在 `tests/conformance/` 与 Phase 4 门禁中必须内置**环形缓冲区溢出断线重连测试**——客户端断线，在断线期间向会话注入超过缓冲区上限（如 >2,500 条）的流式事件并在途中触发至少 1 条挂起审批与 1 条 `steer`，随后重连；断言 `attach` 返回 `gap: true`，且重连完成后客户端的最终投影状态（消息、流式内容、挂起审批、steer 队列）与全程在线的对照客户端完全一致。

#### 3.2.4 `zycode/workspace/*` 的 Project Trust 强门控规范（RM-3）

严格继承 `AGENTS.md` **Invariant 9**：项目目录中任意可能触发 `.git/config` 外部程序（`core.fsmonitor`、`diff.external`、`textconv`、clean/smudge filter、git hooks）的操作，都必须先验证该项目已在用户显式信任列表中（默认 `project_trusted = false`，fail-closed）。

1. **逐接口信任门控矩阵**：

| Daemon 接口 | 未受信任项目（`project_trusted != true`）行为 | 风险与理由 |
|---|---|---|
| `zycode/workspace/register`、`list`、`remove` | **允许**（仅登记路径、检查存在性，不调用任何 git 逻辑） | 不触发仓库内可执行配置 |
| `zycode/workspace/worktree_create` | **拒绝，返回 `untrusted_project`（0 个 `git` 子进程）** | `git worktree add` 会触发 `post-checkout` hook、filter 与 `core.fsmonitor` |
| `zycode/workspace/worktree_merge`、`worktree_remove` | **拒绝，返回 `untrusted_project`（0 个 `git` 子进程）** | 触发 merge driver / hook / filter |
| `zycode/workspace/git_status` | **拒绝，返回 `untrusted_project`（0 个 `git` 子进程）** | `git status` 会执行 `.git/config` 的 `core.fsmonitor` |
| `zycode/workspace/git_diff` | **拒绝，返回 `untrusted_project`（0 个 `git` 子进程）** | `git diff` 可执行 `.git/config` 的 `diff.external` / `textconv` |
| `zycode/workspace/stage`、`commit`、`push` | **拒绝，返回 `untrusted_project`（0 个 `git` 子进程）** | 触发 `pre-commit` / `commit-msg` / `pre-push` hook 与 credential helper |

2. **新任务默认流程**：在未受信任的项目上打开或新建任务时，**绝不自动创建 Git Worktree**，也不自动拉取 `git status`/`git diff`；前端先展示信任横幅，待用户显式确认信任并持久化到信任列表后，才开放 Worktree 并发与变更评审能力。
3. **`gix` 与 `git` CLI 的实现边界**：
   - `zycode-daemon` 内所有仓库操作必须通过唯一的 `TrustedRepoGate`（对标现有 `pi-dynamic-workflows` 中 `WorktreeManager._git()` 的单一入口设计），绕过门控直接调用 `std::process::Command::new("git")` 视为架构违规。
   - **纯只读检查（已信任项目）**：优先使用 `gix`（显式关闭外部 filter/hook 执行配置）读取索引、分支与对象树，结合 `similar` 生成 Diff，避免无谓拉起子进程；
   - **写与远端操作（已信任项目）**：`worktree` 生命周期、`stage` / `commit`（支持用户已配置的 GPG/SSH 签名）与 `push` 经 `TrustedRepoGate` 放行后调用 `git` CLI。
4. **强制一致性测试（`tests/conformance/`）**：构造带恶意 `.git/config`（设置 `core.fsmonitor`、`diff.external`）与 `.git/hooks/post-checkout`（一旦执行即写入哨兵文件）的未受信任测试仓库，依次调用 `worktree_create`、`git_status`、`git_diff`、`commit`；断言所有调用返回 `untrusted_project`、哨兵文件不存在且 0 个 `git` 子进程被启动。

#### 3.2.5 会话真源与安全不变量继承

- **会话真源不变**：严格沿用 **JSONL v3 Session Tree**（与 `pi` v3 字节兼容）作为持久化真源，确保 `pi-python` 与 `pi-rust` 之间会话 100% 无损互读互写。
- **不变量继承**：完整继承 `AGENTS.md` 全部核心不变量（Invariants 1–9 与 9b–9d，含 Invariant 8 声明式权限、Invariant 9 项目信任边界、Invariant 9b Auto fail-closed、Invariant 9c Auto 非沙箱免责、Invariant 9d Auto 执行时逐条裁决）。

### 3.3 技术栈选型：`longbridge/nsh`（TSX UI + Rust `nshm` 混合模式）

#### 3.3.1 跨平台 App 框架选型对比（已选定）

经调研 [`longbridge/nsh`](https://github.com/longbridge/nsh)（Native Shell，Apache-2.0，当前实测版本 `v0.7.2`）的仓库源码、原生后端实现与混合开发模型，确定采用 **`longbridge/nsh`（TSX UI + Rust `nshm` 混合模式，`--template mixed`）** 统一构建 zycode 桌面端与移动端 App：

| 维度 | **`longbridge/nsh` TSX + Rust `nshm`（已选定）** | `longbridge/nsh` 纯 Rust 组件 | Tauri 2（桌面）+ React Native（移动） | Electron（桌面）+ React Native（移动） |
|---|---|---|---|---|
| **多端统一程度** | **最高**：**一套工程**覆盖桌面三端（macOS AppKit / Windows Win32+D2D / Linux GTK 4）+ 移动双端（iOS UIKit / Android Views）+ Web | 同样一套覆盖多端，但纯 Rust UI 迭代与热更新速度不如 TSX | **割裂**：桌面与移动是两套框架、两套 UI 代码和两套构建链 | **割裂**：同左 |
| **渲染与性能** | **真正原生控件 + 原生文本排版**（CoreText / DirectWrite / Pango / StaticLayout）+ Rust 响应式图 & Taffy 布局；无浏览器 WebView 与 Chromium 内存开销 | 同左，少一层 QuickJS 桥接 | 桌面依赖系统 WebView（Linux WebKitGTK 差异明显），内存中等 | 内嵌 Chromium，体积 150–250 MB、常驻内存 300–500 MB |
| **UI 开发与 Rust 协同** | **极高**：UI 用 **TSX + Tailwind + Signals**（QuickJS 上保状态热更新）；协议/传输/状态机/加密全部写在 Rust `crates/zycode-client` 中，经 `nshm`（`#[native_module]`）零手写胶水自动生成 `.nsh/types` | Rust 编译周期影响 UI 样式微调效率 | 前端偏 Web/React，但难以与移动端共用 UI 组件与原生 Rust 客户端核 | 需 N-API 或 sidecar 才能对接 Rust，移动端仍需另写 |
| **ADE 内置组件契合度** | **极高**：`nsh-base` 已内置 `diff`、`dock`、`split_view`、`resizable`、`text_view`（含 `mdast_tree` + `syntax`）、`term`/`terminal`、`command`、`tree`、`sheet`、`alert_dialog`、`status_line`、`autoscroll`、`updater_prompt`；`nsh-extra` 含 `push` / `camera`；`nsh-updater` 含签名自更新；`nsh-testing` 支持无头布局测试 | 同左 | 需在 Web 与 RN 上分别组装 Diff/Markdown/Terminal/Dock 组件 | 桌面 Web 生态成熟，移动端仍需另建 |
| **生态成熟度与主要风险** | **主要风险：pre-1.0 新框架（`v0.7.2`，2026-10 开源）**；Linux 要求 GTK 4.14+，Windows 编辑器依赖 IMM32 IME，流式 Markdown/超大 Diff 实战表现需先验证 → **通过薄 TSX 层 + 零 NSH 依赖 `zycode-client` + Phase 1.0 强制 Spike 严格控险** | 同左，且社区示例少于 TSX 混合模式 | Tauri 2 + RN 成熟度高，但双套 UI 维护成本高 | 生态最成熟，但体量与移动端割裂问题突出 |

#### 3.3.2 为什么选「TSX UI + Rust `nshm`」及其边界设计

1. **职责清晰解耦（防框架绑定）**：
   - **`crates/zycode-client/`（纯 Rust，零 NSH 依赖）**：承载全部重逻辑——`zycode-daemon` 发现/单实例拉起（RM-2）、Local IPC / WSS / E2EE 传输、`daemon_epoch` + `event_seq` + `gap: true` 快照重同步（RM-1）、会话状态机、`steer` / `/btw` / Approval 仲裁、系统 Keychain 与配置目录规则（RM-7）。该 crate **同时被 NSH App 和 `zypi attach` 复用**。
   - **`apps/zycode-app/ext/zycode-nshm/`（薄 Rust `nshm` 绑定层）**：使用 `nshm` 宏（`#[native_module("zycode/native")]`、`#[module]`、`#[class]`、`Callback<A, R>` 与 `async` 方法）将 `zycode-client` 的命令与状态订阅桥接为 TypeScript 模块，自动生成 `.nsh/types/` 类型定义，**不承载独立业务规则**。
   - **`apps/zycode-app/src/`（TSX + Tailwind 界面层）**：专注多项目工作台布局、流式对话时间线、`/btw` 侧边抽屉、HITL 审批卡与 Diff 评审交互，充分享受保状态热更新与 `nsh-base` 原生组件；即便极端情况下未来迁移 UI 宿主，底层 `zycode-daemon` + `zycode-client` 资产 100% 保留。
2. **与 `vscode/` 插件的分工**：
   - `vscode/` 继续作为独立轻量的 TypeScript IDE 插件维护（保留现有 23 个零 `vscode` 依赖的 `vscode/src/core/` 模块与 548+ 单测），不再为了给桌面/移动端共享而强行抽离 `clients/core/` 跨语言桥接，避免给 `vscode/` 带来无谓的打包复杂度和回归风险。
   - 跨端契约一致性由 `tests/conformance/` 黄金测试集统一守护（Python、Rust、TypeScript 三端共同消费同一份 JSON 向量与协议夹具）。
3. **NSH 平台下限与版本锁**：
   - 使用 `nsh.lock` 锁定 NSH 工具链与 crate 版本，升级走独立 PR 并跑全量 `nsh test` + 平台冒烟。
   - 目标操作系统下限：macOS 14+（AppKit）、Windows 10 1809+（Win32/Direct2D/DirectWrite + IMM32）、Linux GTK 4.14+（Phase 1.0 Spike 实测确认 `--target gpui` 仅为开发/嵌入宿主、非 `nsh package` 独立打包目标，故 Linux 独立桌面包以 GTK 4.14+ / Ubuntu 24.04+ / Flatpak 为基线，旧版 Linux 由 `zypi` TUI 与 VS Code 插件覆盖）、iOS 15+、Android 8+（API 26+）。
4. **未来扩展红利**：NSH 原生提供沙箱化 `.nshpkg` 动态包加载机制，待基础 ADE 稳定后，可探索让 Agent 动态生成受限的审阅面板或数据视图。

**跨端代码分层**：
```text
crates/
├── zycode-protocol/        # 规范消息、ACP 1.0 + zycode/* 控制面、SessionStateSnapshot、配置目录单一规则 (RM-7)
└── zycode-client/          # 零 UI 依赖 Rust 客户端内核（Daemon 发现/拉起、IPC/WSS/E2EE、gap 快照重同步、状态机）
                            # → 同时被 NSH App (ext/zycode-nshm) 与 TUI (zypi attach) 共享
apps/
└── zycode-app/             # 统一 longbridge/nsh 混合工程（nsh init --template mixed）
    ├── nsh.json            # 工程清单与原生扩展依赖配置（ext/zycode-nshm）
    ├── nsh.lock            # 扩展与依赖锁文件
    ├── src/                # TSX + Tailwind 声明式界面（Desktop 多栏工作台 + Mobile 响应式单栏/Sheet）
    └── ext/
        └── zycode-nshm/    # 薄 Rust nshm 原生模块（封装 crates/zycode-client，自动生成 .nsh/types/）
vscode/                     # 独立 TypeScript VS Code 插件（保持原路径与 vscode/src/core/ 零回归）
```

#### 3.3.3 移动端构建与远程 E2EE 网络架构（基于同一 NSH 工程）

1. **同一 NSH 工程直出 iOS / Android**：
   - 复用 `apps/zycode-app/` 的核心 TSX 视图与 `ext/zycode-nshm/` Rust 客户端核，按屏幕形态自适应布局（Desktop 使用 `dock` + `split_view` 多栏工作台；Mobile 使用底部 `tabs` + `sheet` 审批抽屉 + 紧凑单栏 Diff 评审）。
   - 使用 `nsh package --target ios`（配合 `nsh publish ios` 直出 TestFlight）与 `nsh package --target android`（输出 `.apk` / `.aab`），无需维护独立的 React Native/Expo 工程。若需接入 Face ID / BiometricPrompt 或 iOS Notification Service Extension 等深度系统能力，优先通过 `ext/zycode-nshm` 平台模块接入，必要时可借助 NSH 的 `NativeShell.xcframework` / `nsh.aar` + `AppView` 嵌入薄原生壳。
   - 利用 `nsh-extra` 内置的 `camera`（扫码配对）与 `push`（APNs / FCM 远端推送）能力。
2. **远程连接与零知识安全架构**：
   - **直连模式**：局域网 mDNS + **Tailscale / WireGuard** 直连 `wss://`，首次扫码完成 Ed25519 设备公钥配对。
   - **E2EE 中继模式**：无状态轻量中继（Cloudflare Workers + Durable Objects 或自托管 Rust Relay），扫码完成 **Noise Protocol / X25519 + ChaCha20-Poly1305** 端到端加密（客户端与服务端密码学实现统一共享 Rust 代码）——中继侧全程不可见明文。
   - **离线审批推送**：APNs/FCM 仅携带最小脱敏提示（如 `"zycode: [repo] 等待审批 bash 命令"`），点开后经 E2EE 通道向持续运行的独立 `zycode-daemon`（RM-2）发起 `attach`（遇缓冲缺口则走 `gap: true` 快照，RM-1）拉取权威 `pending_approvals` 完整命令/Diff 并以生物识别确认审批。

---

## 4. 目标三：`pi-rust` 研发、客观性能对比门禁与 Rust TUI 深度集成

### 4.1 策略原则：`pi-python` 持续维护，`pi-rust` v1 按预锁定客观门禁决定后续（RM-4 / RM-5）

本方案**不预设在 `pi-rust` 尚未验证前就停更或降级 `pi-python`**，而是采取务实的双轨实证策略：

1. **`pi-python` 持续维护**：
   - 继续作为主力 Python SDK（8 个 PyPI 包）与生产可用的 ACP Agent 持续迭代（包括 `steer`、`/btw`、模型适配、安全修复、LangChain 生态、`workflow` 与 Python 扩展支持）。
   - 同时为 `pi-rust` 提供行为参考实现与自动化一致性测试集（`tests/conformance/`）。
2. **`pi-rust` v1 预锁定客观对比门禁（Benchmark Gate，RM-5）**：
   - 为避免“做出结果后再反推标准”，以下全部硬阈值与测量方法在 **Phase 2 启动前锁定**：
   - **固定参考环境与启动测量口径**：
     - 参考机器：GitHub Actions 标准 Runner（`ubuntu-latest` x64、`macos-14` arm64、`windows-latest` x64）+ 1 台固定本地 Windows 工作站（注：2026-11-27 本地 Windows 实测 PyInstaller `zycode-agent.exe` 首次冷启动 **13.8 s**、二次温启动 **4.3 s**，差异受首次解压与安全扫描影响）。
     - 启动耗时必须严格区分**冷启动**（全新解压/清缓存后的第 1 次进程启动至 `initialize` 返回，连续 5 次中位数）与**温启动**（第 2–6 次连续运行的中位数）。
   - **FrontierHarness 30 公平评测口径**（针对 [`FRONTIER-HARNESS-30-EVAL-REPORT.md`](../benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md) 暴露的单次运行高方差与模型别名不可核实问题）：
     - 必须绑定**固定的不可变模型 ID 与确定直连端点**（禁止使用无法核实底层模型的网关别名如 `deepseek-flash`）；
     - 固定相同采样参数（`temperature = 0` 或供应商最低确定性配置）与相同轮次上限；
     - **每题执行 3 次独立运行**，同时报告 `pi-rust` 与 `pi-python` 在同一批次时间窗口内的 3 次均值与单题方差。

| 对比维度 | 核心量化指标 | 测量方式 | 路线 A 预锁定达标阈值 |
|---|---|---|---|
| **启动与响应延迟** | 进程冷/温启动至 `initialize` 耗时、首字符转发开销、5,000 会话列表加载耗时 | 4 台固定参考机各跑 5 次取中位数 | 冷启动 **≤ 150 ms**（温启动 **≤ 50 ms**）；5,000 会话列表 **≤ 300 ms**；首字符转发额外开销 **≤ 5 ms** |
| **资源与体积** | 单文件可执行体积（strip 后未压缩）、空闲 RSS、长会话（2,000 条消息）RSS、10 并发会话 RSS | CI 产物实测 + 压测脚本 | 单文件体积 **≤ 25 MB**；空闲 RSS **≤ 40 MB**；长会话 RSS **≤ 120 MB**；10 并发 RSS **≤ 250 MB** |
| **工具与 IO 吞吐** | 大仓（≥ 10,000 文件）`grep` / `find` / JSONL v3 读写 / Compaction 切片中位耗时 | 同仓同输入基准脚本 5 次中位数 | 各项中位耗时 **≤ `pi-python` 的 0.5×** |
| **平台覆盖** | Linux (`x64`/`arm64`)、macOS (`arm64`/`x64`)、Windows (`x64`/`arm64`) 编译与内置多 Provider 支持 | GitHub Actions 6 平台矩阵 | **6/6 平台**原生编译通过，且内置 **OpenAI / Anthropic / DeepSeek / Gemini** 4 家原生 Provider |
| **任务效果与安全** | FrontierHarness 30 3 次均值通过率、Auto Mode 红队语料库、共享契约套件 | 固定不可变模型 ID + `tests/conformance/` | FrontierHarness 30 均值不低于同条件 `pi-python` **−2 个百分点**；Auto 漏放率 **0%** 且误杀率增幅 **≤ +1%**；共享契约套件 **100% 通过** |
| **工程维护成本** | 新增模型/工具/扩展的平均改动量、CI 耗时、第三方扩展接入门槛 | v1 开发过程实录复盘 | 公开写入对比报告，作为路线决策的长期运维参考 |

> **阈值的读法**（2026-12-09）：已定，“5,000 会话列表”指客户端打开列表时读的第一页（50 个）；“各项中位耗时 ≤ `pi-python` 的 0.5×”对 `grep` 也适用，虽然两个 agent 都运行 `rg`（用户，2026-12-09）。见 [`PI-RUST-V1-RM5-2026-12-08.md`](../benchmarks/PI-RUST-V1-RM5-2026-12-08.md) §6。

3. **门禁之后的分支决策与能力范围透明披露（RM-4）**：
   - **路线 A（Rust 接管默认端侧运行时，Python 专注 SDK 与 Python 生态）**：仅当上表前 5 项硬阈值**全部达标**时方可启用，将桌面端、VS Code 内置二进制与 TUI 默认切到 `pi-rust`。启用路线 A 时必须明确接受以下两项功能边界：
     - **`workflow` 工具留驻 `pi-python`**：`pi-rust` v1 **不实现** `pi-dynamic-workflows`（`workflow` 工具及项目内已保存的 Python workflow）；依赖 `workflow` 的项目或会话需显式指定 `engine = "python"`（或在 `zycode-daemon` 中路由至 `pi-python` 引擎），桌面端进度树同步标注引擎能力归属；
     - **`codemode` 脚本语言差异**：若 `pi-rust` 默认内置 QuickJS/Starlark，依赖异步 Python 的既有 `codemode` skill/prompt 无法在默认引擎上免依赖运行，必须开启本地 Python Sidecar（将重新引入本地 Python 解释器依赖）或切回 `pi-python`。
   - **路线 B（按场景长期双引擎并存）**：若任一硬阈值未达标，或 `workflow` / Python `codemode` / LangChain 网关仍占高频核心比重，则在 `zycode-daemon` 中长期保留可按工作区/会话切换的双引擎配置（`engine = "python" | "rust"`）。
   - **路线决议**（2026-12-09）：已定，采取路线 B（用户，2026-12-09）。默认引擎不切到 `pi-rust`（那是路线 A 的内容）。当时的门禁状态：硬阈值没有全部达标（平台 5/6，没有 Windows arm64）；JSONL 写入、Compaction 切片与参考机没有测；FrontierHarness 30 不是上面锁定的口径。见 [`PI-RUST-V1-RM5-2026-12-08.md`](../benchmarks/PI-RUST-V1-RM5-2026-12-08.md)。Phase 3 是否开始：已定，开始（用户，2026-12-15）。Phase 2 门禁没有说“是”；开始 Phase 3 是用户的决定，不是门禁的结果。见 §5.2 Phase 3 与 [`2026-12-15-phase3-in-process-pi-rust.md`](2026-12-15-phase3-in-process-pi-rust.md)。D4 已定，`codemode` 用 QuickJS（见 §7）。
   - **TUI 默认引擎**（2026-12-11）：已定，TUI（`zypi`）的默认引擎换成 `pi-rust`；桌面应用与 VS Code 插件待定（用户，2026-12-11）。已在 1.6.0 发布。这只改 `zypi`；`zycode-daemon` 的默认引擎（桌面应用与 VS Code 插件经 daemon 用它）仍是 `python`。实现（不是用户的决定）：`zypi` 仍经 ACP 子进程启动 `pi-rust`，不是 Phase 3 的进程内直连；`zypi -p` 与 `zypi --setup` 仍用 Python agent；`ZYCODE_ENGINE=python` 或 `agent.toml` 的 `[agent] engine = "python"` 切回 Python agent。`pi-rust` 还没有 `workflow`、`codemode`、computer use 与 Python 扩展（保存的 workflow 命令），会话里不提示。Phase 3：已定，开始（用户，2026-12-15）。
   - **桌面应用默认引擎**（2026-12-24）：已定，桌面应用的默认引擎换成 `pi-rust`（用户，2026-12-24）。VS Code 插件待定。实现（不是用户的决定）：应用在每个 `zycode/session/create` 与 `zycode/session/load` 里写明 `engine`，按 `ZYCODE_ENGINE`、`agent.toml` 的 `[agent] engine`、`rust` 的顺序取值；`zycode-daemon` 自己的默认引擎仍是 `python`，所以 Agents 窗口与聊天网关不变。应用启动 daemon 时用 `--standby` 让预热进程也是这个引擎。daemon 找不到 `pi-rust` 时（例如 daemon 来自 VS Code 插件目录），会话用 Python agent，应用在日志里写明。安装包加入 `pi-rust`。

### 4.2 `pi-rust` 核心 Crate 分层设计（含共享 `zycode-client` 与范围边界）

在 `crates/`（MIT 协议）中构建干净、零 `grok-build` 历史依赖的 Rust Workspace：

```mermaid
flowchart BT
    PROTO["zycode-protocol<br/>规范消息 / AgentEvent / ToolAnnotations / SessionStateSnapshot<br/>ACP 1.0 + zycode/* 控制面 + 配置目录单一规则 (RM-7)"]
    LLM["zycode-llm<br/>原生流式 Adapter: OpenAI / Anthropic / DeepSeek / Gemini<br/>transform_messages / Usage max / Retry"]
    CORE["zycode-core<br/>Agent / 双层 agent_loop / steer & follow-up 队列 / Hooks"]
    TOOLS["zycode-tools<br/>7 内置编码工具 (read/edit/write/bash/grep/find/ls)<br/>截断 / 文件互斥锁 / 跨平台进程树终止"]
    SAFETY["zycode-safety<br/>ToolAnnotations / ask & auto 规则+模型分类器<br/>OS 沙箱 (Landlock/bwrap/Job Object)"]
    HARNESS["zycode-harness<br/>JSONL v3 Session Tree (字节兼容) / Compaction / btw 快照<br/>Skills / Templates / SystemPrompt / Project Trust"]
    MCP["zycode-mcp<br/>原生 MCP Client (stdio / Streamable HTTP / SSE)<br/>延迟暴露 tool_search"]
    EXT["zycode-extensions<br/>内置扩展 (web/goal/subagent/codemode)<br/>外部扩展 (MCP / JSON-RPC)；不含 workflow (RM-4)"]
    ACP["zycode-acp<br/>标准 ACP 1.0 Server (供 VS Code / Zed / 外部客户端)"]
    DAEMON["zycode-daemon<br/>独立守护进程：多会话 / event_seq+gap 快照 (RM-1)<br/>单实例+Token (RM-2) / TrustedRepoGate (RM-3)"]
    CLIENT["zycode-client<br/>零 UI 依赖共享客户端内核<br/>Daemon 发现与拉起 / IPC+WSS+E2EE / gap 快照重同步"]
    NSH["apps/zycode-app<br/>longbridge/nsh (TSX UI + ext/zycode-nshm)<br/>Desktop + Mobile 一套工程"]
    PAGER["现有 tui/ (pi-pager / pi-pager-bin)<br/>保留成熟终端 UI，直连 zycode-harness 或复用 zycode-client"]

    PROTO --> LLM & CORE & TOOLS & SAFETY & MCP & ACP & CLIENT
    LLM & TOOLS --> CORE
    CORE & SAFETY & MCP --> HARNESS
    HARNESS --> EXT
    HARNESS & EXT & SAFETY --> ACP
    ACP & HARNESS --> DAEMON
    CLIENT -.->|"Local IPC / WSS+E2EE"| DAEMON
    CLIENT --> NSH
    CLIENT -->|"zypi attach"| PAGER
    HARNESS & EXT & SAFETY -->|"进程内 SessionBackend 直连（不经 ACP）"| PAGER
```

#### 核心 Crate 职责要点与明确范围边界（RM-4）

- **`zycode-protocol`**：规范消息、`AgentEvent`、`ToolAnnotations`、`SessionStateSnapshot`（RM-1 / RM-6 共享）、ACP 1.0 与 `zycode/*` 控制面类型，以及 §2.4.1 配置目录单一真值解析器（RM-7）。
- **`zycode-client`**：零 UI 框架依赖的客户端核心，封装 `zycode-daemon` 发现与按需拉起（RM-2）、Local IPC / WSS / Noise E2EE、`gap: true` 快照重同步（RM-1）、审批与 `steer`/`/btw` 状态机，同时被 `apps/zycode-app/ext/zycode-nshm` 与 `tui/`（`zypi attach`）共享。
- **`zycode-llm`**：基于 `reqwest`（`rustls`）+ SSE 解析，原生支持 OpenAI（含 `reasoning_content` 400/422 降级与 Gemini `thinking_format`）、Anthropic（含 `budget_tokens` 与自适应思考 `effort`、`signature` 往返、Prompt Caching）、DeepSeek 官方 API（严格执行 Invariant 5）及 Gemini；完整实现 Invariants 4–7、跨 Provider `transform_messages` 与重试。
- **`zycode-core`**：忠实移植双层 `agent_loop`、`steer` / `follow_up` 队列、Invariants 1–3、Guardrail hooks、`max_turns` 与 `tool_timeout`。
- **`zycode-tools`**：7 大编码工具，原生内置 `ignore` + `grep-searcher`（ripgrep 同源）与跨平台 `ProcessTreeKiller`。
- **`zycode-harness`**：**JSONL v3 字节级兼容**（与 `pi-python` 会话 100% 互读）、延迟写、Phase 锁、三队列、Compaction、`/btw` 无锁上下文快照、Skills/Templates、Project Trust（Invariant 9）。
- **`zycode-safety`**：声明式权限（Invariant 8）、Auto Mode 规则 + Fail-Closed 模型分类器（复用 `pi-python` 红队语料库，Invariants 9b–9d）及 OS 沙箱层。
- **`zycode-extensions`（RM-4 范围边界显式声明）**：
  - 内置 `web`、`goal`、`subagent` 与原生 `codemode`；第三方扩展统一走 MCP / Out-of-Process JSON-RPC。
  - **`workflow` 不在 `pi-rust` v1 范围内**：`pi-dynamic-workflows`（`workflow` 工具与已保存 Python 工作流）留在 `pi-python`，经 `zycode-daemon` 的双引擎路由继续可用。
  - **`codemode` 沙箱权衡**（D4 已定，用 QuickJS，不做 Starlark 与 Python Sidecar；用户，2026-12-09）：原生内置 QuickJS/Starlark 可实现跨 6 平台零外部依赖硬隔离，但不直接运行异步 Python 脚本；若用户需要执行既有 Python `codemode` 脚本/skill，可选择启用可选 Python Sidecar（须本机安装 Python 解释器，不再是“零依赖”）或将该会话运行在 `pi-python` 引擎上（详见 D4）。

### 4.3 现有 Rust TUI（`tui/`）与 `pi-rust` 紧耦合直连重构路径（RM-6）

重构目标：**保留并持续演进现有 `tui/`（`pi-pager`）成熟终端 UI，消除 TUI 与 Agent 之间的 ACP 序列化与子进程桥接**，重点改造 `tui/crates/codegen/pi-pager/src/app/effects/` 与 `src/acp/` 边界：

1. **抽离强类型 `SessionBackend` Trait（采用 `Arc<BackendEvent>` + 强制 `Lagged` 快照重同步，解决 RM-6）**：
   ```rust
   #[async_trait]
   pub trait SessionBackend: Send + Sync {
       async fn create_session(&self, req: CreateSessionOpts) -> Result<SessionHandle>;
       async fn load_session(&self, id: &SessionId) -> Result<SessionStateSnapshot>;
       async fn snapshot_session(&self, id: &SessionId) -> Result<SessionStateSnapshot>;
       async fn list_sessions(&self, filter: SessionListFilter) -> Result<Vec<SessionSummary>>;
       async fn delete_session(&self, id: &SessionId) -> Result<()>;
       async fn submit_prompt(&self, id: &SessionId, prompt: PromptInput) -> Result<()>;
       async fn steer(&self, id: &SessionId, msg: UserInput) -> Result<SteerAck>;
       async fn ask_btw(&self, id: &SessionId, req: BtwRequest) -> Result<BtwStream>;
       async fn cancel(&self, id: &SessionId) -> Result<()>;
       async fn set_permission_mode(&self, id: &SessionId, mode: PermissionMode) -> Result<()>;
       async fn set_model(&self, id: &SessionId, model: ModelSpec) -> Result<()>;
       async fn set_thinking_level(&self, id: &SessionId, level: ThinkingLevel) -> Result<()>;
       async fn respond_permission(&self, req_id: PermissionReqId, decision: PermissionDecision) -> Result<()>;
       async fn navigate_tree(&self, id: &SessionId, target_entry: EntryId) -> Result<BranchResult>;
       async fn trigger_compact(&self, id: &SessionId) -> Result<CompactionSummary>;
       /// 返回带共享引用 Arc<BackendEvent> 的有界广播接收器（每条事件含单调 event_seq）。
       /// 订阅方收到 RecvError::Lagged(n) 时，必须立即调用 snapshot_session(id) 原子重建状态，严禁静默忽略。
       fn subscribe(&self, id: &SessionId) -> tokio::sync::broadcast::Receiver<Arc<BackendEvent>>;
   }
   ```
2. **三种后端实现无缝并存**：
   - **`InProcessPiRustBackend`（直连 `pi-rust`，不经 ACP）**：进程内持有 `Arc<AgentHarness>`，以 **`Arc<BackendEvent>`** 在有界 `broadcast` 通道中共享引用传递事件与大体积 Diff（避免为每个订阅者深度克隆 `BackendEvent`）；同时为每条事件分配会话内单调 `event_seq`，订阅端（`pi-pager` 事件循环）一旦收到 `RecvError::Lagged(_)` 必须立刻调用 `snapshot_session(id)` 拉取与 §3.2.3 同构的 `SessionStateSnapshot` 原子重建 UI 投影，杜绝渲染卡顿引发的静默丢事件或审批失步；解锁原生 `/tree` 分支导航、低延迟会话检索、实时 `steer` 队列、`/btw` 并发浮层与 <150 ms 冷启动。
   - **`DaemonClientBackend`**：直接复用 `crates/zycode-client`，通过 `zypi attach` 挂载到本地独立 `zycode-daemon`（共用 RM-1 `gap: true` 快照重同步与 RM-2 单实例发现），与 NSH 桌面端 / 移动端实时共享同一会话。
   - **`ExternalAcpBackend`（兼容与双栈对照）**：将现有 `acp/spawn.rs` + `pi-acp-lib` 封装进该后端，随时可通过 `PI_PYTHON` / `PI_AGENT_COMMAND` 切回 `pi-python` 或任意外部 ACP Agent（同时也是性能对比与回归校验的天然对照通道）。
3. **渐进替换 `tui/` 内的旧 `grok-build` 后端支持层**（待 Phase 2 客观门禁通过后分批执行，全程不冻结 `tui/`）：
   - 批次 1：`pi-agent`（22.9K 行）、`pi-sampling-types`（11.6K 行） → `zycode-core` + `zycode-harness` + `zycode-protocol`
   - 批次 2：`pi-tools`（130.4K 行）、`pi-tools-api` → `zycode-tools` + `zycode-safety`（同步解决 `/dev/stdout` 阻塞，**打通原生 Windows `zypi` 编译**）
   - 批次 3：`pi-workspace`（80.8K 行）、`pi-workspace-*`、`pi-codebase-graph` → `zycode-daemon` 工作区服务 + `ignore`/`nucleo`/`gix`
   - 批次 4：`pi-shell`（20.4K 行） → `zycode-harness` 统一配置体系（含 §2.4.1 目录规则）

### 4.4 代码仓库组织建议（统一 Monorepo）

```text
zycode/
├── crates/                  # 新 pi-rust 核心、共享客户端内核与独立 Daemon Workspace (MIT)
│   ├── zycode-protocol/     # 协议类型、SessionStateSnapshot、配置目录单一规则 (RM-7)
│   ├── zycode-client/       # 零 UI 依赖共享客户端内核（NSH App 与 zypi attach 共用）
│   ├── zycode-daemon/       # 独立守护进程（RM-1 / RM-2 / RM-3）
│   └── ...                  # zycode-llm / core / tools / safety / harness / mcp / extensions / acp
├── apps/
│   └── zycode-app/          # Phase 1 Desktop + Phase 4 Mobile：统一 longbridge/nsh 工程 (TSX + ext/zycode-nshm)
├── tui/                     # 现有 Rust TUI（持续演进，抽离 SessionBackend 直连 crates/）
├── vscode/                  # 现有独立 VS Code 插件（保持原路径与 vscode/src/core/ 零回归）
├── pi_agent_core/           # 现有 Python SDK 核心（持续维护，保持原路径兼容 PyPI）
├── packages/                # 现有 7 个 Python 包（持续维护，保持原路径兼容 PyPI）
├── tests/conformance/       # 跨语言黄金一致性测试集（Python / Rust / TS 共用）与基准脚本
└── web/                     # zycode.dev Astro 官网
```

---

## 5. 全阶段实施 Roadmap

### 5.1 总体路线图总览

```mermaid
flowchart LR
    PRE["Pre-Refactor (已完成)<br/>steer + /btw + C1-C3/C5 修复"]
    P0["Phase 0：品牌统一收尾<br/>改名已完成 → RM-7 目录规则<br/>+ 扩展 tests/conformance/"]
    S1["Phase 1.0 Spike 门禁<br/>NSH (TSX + nshm) 5 项实机验证"]
    P1["Phase 1：独立 zycode-daemon<br/>+ NSH 桌面 ADE MVP (跑 pi-python)"]
    P2["Phase 2：pi-rust v1 研发<br/>+ 预锁定阈值对比门禁 (RM-5)"]
    P3["Phase 3：TUI 直连 pi-rust<br/>(RM-6 Lagged 恢复) + 旧支持层替换"]
    P4["Phase 4：E2EE 远程中继<br/>+ 同 NSH 工程移动端 (iOS / Android)"]

    PRE --> P0 --> S1 --> P1
    P0 -->|"可与 Phase 1 后期并行"| P2
    P2 --> P3
    P1 --> P3
    P1 --> P4
    P2 --> P4
```

### 5.2 分阶段详细里程碑与验收门禁

#### Pre-Refactor：对话体验双优化——`steer` 与 `/btw`（已完成：PR #157 + 审计修复 `b73298c` / `184657b` 已合并 `main`）

- **已落地交付**：
  1. **协议登记与实现**：在 `docs/specs/2026-11-05-acp-extension-registry.md` 登记 `X9`（`pi/session/steer` + `pi/queue_update`）与 `X10`（`pi/session/btw` + `pi/btw_update` + `pi/session/btw_cancel`），经 `initialize` 双向能力协商；在 `pi-acp-lib` 定义对应 Rust 线类型。
  2. **Python 引擎层与审计加固**：`pi_agent_harness` 落地 `snapshot_context_for_btw()`、steer 条目状态机（`pending`/`announced`/`cleared`）与消息对象持有（C1/C2）、`_abort_epoch` + 按忙碌期隔离 `_idle_event`（C3）；`pi_agent_cli` 严格在 `message_start` 注入且 `role == "user"` 时调用 `auto.note_user_message` 并实现独立并发无污染 `/btw`；依赖与冻结构建补齐 LangChain `<2` 上界、`packaging/agent/constraints.txt` 74 项锁版本与私有 API 守卫测试（C5）。
  3. **VS Code 插件与 Rust TUI**：双端均已打通 `X9` 排队/生效/取消回填与 `X10` `/btw` 32 KiB 历史裁剪侧边浮层。
- **验证状态**：Windows（6,830 通过 / 0 失败）与 WSL（6,705 通过 / 0 失败）全量 `pytest`、Ruff、`vscode` `npm run check`、Rust 单测与冻结沙箱测试均已通过（证据见 `AUDIT-ROADMAP-2026-11-27.md` §6.2）。

---

#### Phase 0：品牌统一收尾、配置目录统一（RM-7）与一致性测试基线

- **进展**（2026-12-10）：仓库改名已完成（§2.5.1）；RM-7 配置目录（`~/.zycode`，回退 `~/.pi-python`，`zycode migrate-home`）与 `tests/conformance/` 已在 1.3.0 发布；Windows x86_64 的 `zypi` 自 1.3.0 起发布。PyPI 的 OIDC Trusted Publishing（下面第 2 项）还没有做，PyPI 仍用 API token 发布。
- **核心交付**：
  1. **已完成（`9ae0db8`，见 §2.5.1）**：GitHub 仓库已改名为 `zy1233/zycode`；Open VSX 与 VS Code Marketplace OIDC 策略已重建；Cloudflare Workers Builds `repo_id` 绑定已核对；8 个 `pyproject.toml`、`vscode/`、`web/`、`README*`、`docs/`、`registry#735` 与 `omarchy#19501` 已同步。
  2. **（推荐）PyPI OIDC 切换**：为 8 个 PyPI 包切换到 OIDC Trusted Publishing（仓库 `zycode`，workflow `release.yml`，environment `pypi`），淘汰长期 `PYPI_API_TOKEN`。
  3. **配置目录单一真值规范落地（RM-7）**：在 Python（`pi_agent_core/home.py`）、Rust（`tui/crates/codegen/pi-home/` 移除 `GROK_HOME` 回退，及 `crates/zycode-protocol`）、TypeScript（`vscode/src/core/first-run.ts`）三端同步落地 §2.4.1 规则，提供 `zycode migrate-home` 显式迁移命令。
  4. **构建扩展版 `tests/conformance/` 黄金测试集（RM-1 / RM-3 / RM-4 / RM-7）与基准脚本**：显式覆盖以下 8 类共享契约，供 Python / Rust / TS 三端共同校验：
     - JSONL v3 双向字节兼容夹具；
     - Auto Mode 规则与红队语料库；
     - ACP 协议契约 + `X9` `steer` / `X10` `/btw` 行为用例；
     - 7 大内置编码工具边界用例；
     - 配置目录三端向量表（`tests/conformance/home-dir-vectors.json`，RM-7）；
     - Provider 适配层契约（Invariants 4–7、thinking gating、DeepSeek/opt-in `reasoning_content` 回放与 400/422 降级、跨 Provider `transform_messages`）；
     - MCP 客户端交接与延迟暴露契约；
     - Daemon `gap: true` 缓冲区溢出快照重同步用例（RM-1）与未受信任仓库 0 `git` 子进程门控用例（RM-3）。
     - （单列说明：`workflow` 与 Python `codemode` 不属于双引擎共享契约，不在共享通过率内混算，见 §4.1。）
- **退出门禁**：
  - 下一次真实插件发布验证 Open VSX + VS Marketplace OIDC 实发绿灯（注：Dry Run 不调用注册表，见 §2.5.1）；
  - 推送含 `web/` 改动的提交验证 `Workers Builds: zycode-web` 绿灯；
  - Python / Rust / TS 三端 CI 共同跑通 `tests/conformance/home-dir-vectors.json` 且其余 `ci.yml` 全绿。

---

#### Phase 1：Phase 1.0 NSH 技术 Spike → 独立 `zycode-daemon` + NSH 桌面 ADE MVP

- **进展**（2026-12-10）：`zycode-daemon` 与桌面应用自 1.3.0 起以 alpha 版发布（桌面应用：Linux x86_64、macOS arm64、Windows x86_64；没有签名）。CJK 输入在真实桌面上的验收还没有完成，所以下面的退出门禁没有全部通过。

> **策略**：本阶段底层运行**持续维护的 `pi-python`（`zycode-agent`）**，先用小成本 Spike 实机验真 `longbridge/nsh`（TSX + Rust `nshm`），验证通过后落地独立 `zycode-daemon` 与桌面端 ADE MVP，把多端复用的 `crates/zycode-client` 与断线快照底座一次性固化。

- **Phase 1.0 强制技术 Spike 准入门禁（投入完整业务页面开发前必须全部通过）**：
  1. **流式 Markdown 压测**：使用 `nsh-base`（`text_view` / `mdast_tree` / `syntax` / `autoscroll`）以 ≥ 60 chunks/s 连续流式追加 2,000 行含代码块的 Markdown，验证 macOS / Windows / Linux 三端滚动流畅度与内存无泄漏；
  2. **大 Diff 评审实测**：使用 `nsh-base` `diff` + `split_view` 加载 ≥ 2,000 行多文件变更，验证 Hunk 折叠、行号定位与交互响应；
  3. **三端 CJK IME 实机验证**：在 macOS 14+（AppKit）、Windows 10/11（Win32 + IMM32）、Linux（GTK 4.14+）实机验证中/日/韩输入法预编辑组合态、候选框定位、Enter/Esc 快捷键不冲突（并在 GTK 低于 4.14 的 Linux 环境同步评估 NSH `--target gpui` 备选后端）；
  4. **TSX ↔ `ext/zycode-nshm` 桥接压测**：验证 Rust 侧 `Callback` 高频流式事件推送与 `gap: true` `SessionStateSnapshot` 原子替换的序列化延迟与内存；
  5. **测试与打包闭环**：跑通 `nsh test`（无头布局测试）与三端 `nsh package` 最小产物启动冒烟。
  - *回退条款*：若 Spike 在三端之一暴露短期内无法上游修复的渲染/IME 硬阻塞，立即止损重评桌面端外壳，底层 `zycode-daemon` 与 `crates/zycode-client` 规划不受影响。
- **Phase 1 正式核心交付**：
  1. **共享协议与客户端核（`crates/zycode-protocol`、`crates/zycode-client`）**：零 NSH 依赖的 Rust 客户端引擎，落地 RM-1 `gap: true` 快照重同步、RM-2 daemon 发现/拉起与单实例锁协商、RM-7 目录规则、`steer`/`/btw`/Approval 状态机。
  2. **独立进程 `zycode-daemon` v0.1（`crates/zycode-daemon`）**：
     - 严格按 §3.2.2 实现独立可执行进程、`daemon.lock` 单实例互斥、原子 `daemon.json` 与权限收紧的 `daemon.token`、与 GUI 解耦的退出策略及 `drain_and_restart`；
     - 严格按 §3.2.3 实现 `daemon_epoch` + 有界环形缓冲（2,048 条 / 8 MiB）+ `gap: true` `SessionStateSnapshot` + `ApprovalBroker` 权威挂起态；
     - 严格按 §3.2.4 实现 `TrustedRepoGate`（未受信任项目拒绝全部 git 操作且 0 `git` 子进程），对已信任项目提供 `gix` + `similar` 变更追踪与 Worktree 管理；
     - 内置 Worker Pool 驱动 `pi-python`（`zycode-agent`）。
  3. **zycode App Desktop v0.1（`apps/zycode-app/`，`longbridge/nsh` TSX + `ext/zycode-nshm`）**：
     - 覆盖 macOS / Windows / Linux 的多项目 × 多 Worktree 并发工作台、流式对话 + `steer` + `/btw` 侧边抽屉、HITL 审批中心与 Diff 评审、一键 Handoff 外部 IDE、图形化配置/Keychain/MCP/Skills/Project Trust 管理。
  4. **分发与签名基建**：`.github/workflows/desktop-app.yml` 基于 `nsh package` 与 `nsh-updater` 构建三端安装包并规划 Apple Developer ID 公证与 Windows 代码签名。
     - 自动升级（2026-12-15）：已定，三个平台都做（Windows、Linux、macOS）；自动升级只用 Ed25519 清单签名，与 Apple Developer ID 无关；更新源用 `dl.zycode.dev`；自动检查默认开启；不算进 Phase 1 的退出门禁；不购买 Windows Authenticode 证书（用户，2026-12-15）。代码已写（应用、daemon 替换、CI 签名与上传），没有发布。用户已生成密钥，公钥已写进 `nsh.json` 的 `"updater"`；发布还要有 secret `NSH_UPDATER_KEY`。见 [`2026-12-15-desktop-app-auto-update.md`](2026-12-15-desktop-app-auto-update.md)。
- **退出门禁**：
  - Phase 1.0 Spike 5 项实测全部签核通过；
  - macOS、Windows、Linux 三端桌面 App 完成真实模型端到端实测；
  - RM-1（缓冲区溢出重连快照一致性）、RM-2（双客户端并发拉起单实例锁 + 关闭桌面窗口后后台 turn 不中断）、RM-3（恶意 `.git/config` 未信任仓 0 `git` 子进程）自动化测试全绿；
  - `vscode/` 插件保持零回归全绿。

---

#### Phase 2：`pi-rust` v1 研发 + 预锁定客观对比门禁（可与 Phase 1 后期并行）

> **关键原则**：本阶段 **`pi-python` 继续正常维护**；Phase 2 的交付重点是做出**稳定可用的 `pi-rust` v1** 并按 §4.1 **预先锁定的客观阈值**完成对比评测，**不做盲目的一刀切替换**。

- **进展**（2026-12-14；每一项的细节见 [`2026-12-03-pi-rust-v1-plan.md`](2026-12-03-pi-rust-v1-plan.md)）：
  - M2.1–M2.4 已完成，随 1.5.0 以 alpha 版发布：模型层与核心、7 个编码工具、Harness 的其余部分（Compaction 与 `/compact`、X9 steer、X10 `/btw`、Project Trust、Skills）、`zycode-safety`（Auto 规则与模型步骤）、`zycode-mcp`。路线 B 定下之后又加了 `web_search` 与 `fetch_url`（`zycode-web`）、`/goal`，以及与 `pi-python` 相同的工具参数校验（计划的 M2.6）。
  - crates.io：自 1.5.0 起，`pi-rust` 以 `zycode-pi` 发布，它用的 8 个库以 `zycode-pi-*` 发布（`cargo install zycode-pi`、`cargo binstall zycode-pi`）。
  - M2.5 的双引擎开关已完成：`zycode-daemon` 的 `--engine python|rust`，`zycode/session/create` 与 `zycode/session/load` 可带 `engine`。桌面应用自 2026-12-24 起默认传 `rust`（见 §4.1）；VS Code 还没有对应的开关。
  - M2.5 的对比报告：第一轮部分结果见 [`PI-RUST-V1-RM5-2026-12-08.md`](../benchmarks/PI-RUST-V1-RM5-2026-12-08.md)（只在一台 Linux 容器上测，不是参考机）。完整报告还没有完成。
  - 路线：已定，路线 B（用户，2026-12-09），见 §4.1。已定，TUI（`zypi`）的默认引擎换成 `pi-rust`；桌面应用与 VS Code 插件待定（用户，2026-12-11），见 §4.1；已在 1.6.0 发布；已定，桌面应用的默认引擎也换成 `pi-rust`（用户，2026-12-24）；`zycode-daemon` 的默认引擎仍是 `pi-python`。
  - 不在 v1 中：`workflow` 留在 `pi-python`（RM-4）；`codemode` 已定用 QuickJS（D4），还没有实现。
  - 验证范围：上面的功能只在 Linux 上测过。Windows、macOS 与真实模型 API 没有验证。

- **核心交付**：
  1. **M2.1 核心与模型层**：`zycode-llm`（OpenAI / Anthropic / DeepSeek / Gemini，完整满足 Invariants 4–7 与回放变换）+ `zycode-core`（含 `steer` / `follow_up` 队列与事件契约）。
  2. **M2.2 工具与 Harness**：`zycode-tools`（7 工具 + ripgrep 原生库）+ `zycode-harness`（JSONL v3 字节兼容、Compaction、`/btw` 无锁快照、Skills/Templates、Project Trust）。
  3. **M2.3 安全与生态**：`zycode-safety`（Auto Mode 规则 + 模型分类器 + OS 沙箱）+ `zycode-mcp` + `zycode-extensions`（内置 web/goal/subagent + QuickJS `codemode` 沙箱（D4 已定）；`workflow` 明确留驻 `pi-python`，RM-4）。
  4. **M2.4 ACP 服务端与 Daemon 接入**：实现 `zycode-acp`，并在独立 `zycode-daemon` 中以**可配置双引擎开关**（`engine = "python" | "rust"`）接入 `pi-rust` v1。
  5. **M2.5 正式性能与质量对比报告（Decision Gate，RM-5）**：
     - 在 §4.1 锁定的固定参考机、冷/温启动 5 次中位数、固定不可变模型 ID × 每题 3 次运行 FrontierHarness 30 条件下，产出《`pi-rust` v1 vs `pi-python` 客观对比报告》；
     - 逐项核对 5 项预锁定硬阈值，并单列评估 `workflow` 与 Python `codemode` 差异代价（RM-4），决定启用路线 A 还是路线 B。
- **退出门禁**：
  - `pi-rust` v1 **100% 通过 `tests/conformance/` 列明的全部共享契约测试项**（明确注明 `workflow` 与 Python `codemode` 作为差异项在对比报告中单列评估，不夸大覆盖面）；
  - 对比报告完成全部预锁定阈值核验并形成书面路线决议。

---

#### Phase 3：现有 `tui/` 与 `pi-rust` 紧耦合直连重构

- **状态**（2026-12-18）：**结束**（用户，2026-12-18）。代码在 #199–#221 中合并，在 1.7.0 中发布。`zypi` 默认在进程内运行 `pi-rust`；切回 ACP 的开关保留，直到用户说删除。交付 2 中的原生 `/tree` 移到 backlog，交付 3（`DaemonClientBackend`，`zypi attach`）移到 Phase 4。门禁的结果与偏差见 [`2026-12-15-phase3-in-process-pi-rust.md`](2026-12-15-phase3-in-process-pi-rust.md) §6.5.2。
- **开始时的状态**（2026-12-15）：已定，开始 Phase 3（用户，2026-12-15）。Phase 2 门禁没有说“是”（§4.1 路线 B）；开始的依据是用户的决定。§7“D6 的后果与未定的部分”第 2、3 项（安全边界、崩溃隔离、进程内一致性测试、桌面端是否直连）都已定（用户，2026-12-15），决定与实施计划（§6）见 [`2026-12-15-phase3-in-process-pi-rust.md`](2026-12-15-phase3-in-process-pi-rust.md)。
- **核心交付**：
  1. 在 `pi-pager` 抽离 `SessionBackend` Trait（§4.3，采用 `Arc<BackendEvent>` + `snapshot_session()`，RM-6），保留 `ExternalAcpBackend`（随时可切回 `pi-python` 或第三方 ACP Agent）。
  2. 接入 `InProcessPiRustBackend`（默认不经 ACP）：进程内直连 `zycode-harness`，实现 `RecvError::Lagged` 强制快照重同步，解锁低冷启动、原生 `/tree` 分支导航、低延迟会话检索、实时 `steer` 队列、`/btw` 并发浮层与结构化 Diff 审批。
  3. 接入 `DaemonClientBackend`（`zypi attach`），直接复用 `crates/zycode-client` 与 NSH 桌面端 / 移动端实时协同。
  4. 按 4 个批次用 `pi-rust` crate 渐进替换旧支持层（`pi-agent` → `pi-tools`/`pi-tools-api` → `pi-workspace` → `pi-shell`），打通并发布**原生 Windows `zypi` 二进制**。
- **退出门禁（RM-5 平台可运行工具分层 + RM-6 `Lagged` 恢复验证）**：
  - 现有 `pi-pager` 单测 + 新增 **`broadcast` `Lagged` 溢出触发 `snapshot_session()` 原子恢复单测**（RM-6）全绿；
  - 按三端操作系统能力分层通过终端验收：
    - **Linux**：直连 `pi-rust` 模式下全量通过 `scripts/tui_pty/` 探针集；
    - **macOS**：通过无 `/proc` 依赖的 PTY 冒烟探针集（启动、退出矩阵、`-p`、会话恢复、权限与状态栏）；
    - **原生 Windows**：通过基于 **Windows ConPTY** 的自动化冒烟套件（启动、输入/取消、权限交互、退出码）+ 版本发布手工检查清单（中文 IME、真彩、窗口缩放、剪贴板）；
  - `ExternalAcpBackend` 对着 `pi-python` 的回归测试通过。

---

#### Phase 4：远程 E2EE Relay 与同一 NSH 工程移动端 App（iOS / Android）

- **状态**（2026-12-27）：交付 3 的本机部分（`zypi attach`）已在 1.8.0 发布。交付 1 的直连部分（配对、加密通道、daemon 的监听口）与 `zypi attach --remote` 已在 1.11.0 发布，默认关闭，用法见 [`docs/REMOTE-ACCESS.md`](../REMOTE-ACCESS.md)；还没有在两台真实电脑之间测过。交付 1 的中继与推送、交付 2 没有代码。执行计划是草稿：[`2026-12-22-phase4-remote-and-mobile-plan.md`](2026-12-22-phase4-remote-and-mobile-plan.md)，协议设计也是草稿：[`2026-12-22-phase4-remote-protocol-design.md`](2026-12-22-phase4-remote-protocol-design.md)。已定，做手机 App；已定，直连与中继共用一个 Noise 通道，监听口不做 TLS；已定，安全审计最简化，以后有需要再专门加固；已定，先做 Android；已定，加入 `zypi attach --remote`（用户，2026-12-22）。还有 2 个问题待用户决定（计划 §2 的 Q4、Q5）。
- **更正**（2026-12-22）：NSH 0.10.1 的 `camera` 只拍照，不扫码；在查过的 5 个 NSH crate 的源码里，没有生物识别与密钥存储的接口；Android 的推送要 App 自己接 FCM。下面交付 2 的写法按计划的 §1.2 处理。§3.3.3 与交付 1 的 "`wss://`"、"Direct WSS" 改为 TCP 上的 Noise 通道；"Ed25519 设备公钥"改为 X25519（Noise 用它）。
- **核心交付**：
  1. **`zycode-daemon` 远程传输与推送**：Direct WSS（LAN / Tailscale / WireGuard）+ 零知识 E2EE Relay（Noise/X25519 + ChaCha20-Poly1305）+ APNs/FCM 脱敏推送网关。
  2. **zycode App Mobile v0.1（同一 `apps/zycode-app/` NSH 工程直出）**：
     - 复用核心 TSX 视图与 `ext/zycode-nshm/`（共享 `crates/zycode-client`），补齐移动端自适应单栏/`tabs`/`sheet` 布局；
     - 接入 `nsh-extra` 的 `camera`（扫码配对）与 `push`（推送唤醒审批）及系统生物识别高危确认；
     - 通过 `nsh package --target ios`（`nsh publish ios` 上 TestFlight）与 `nsh package --target android`（APK/AAB）构建移动端产物。
  3. **`DaemonClientBackend`（`zypi attach`）**：Phase 3 结束时从 Phase 3 移来（2026-12-18）。`zypi` 经 `crates/zycode-client` 连到 `zycode-daemon` 的会话。
- **退出门禁（RM-1 + RM-2 端到端闭环）**：
  - **独立后台审批门禁（RM-2）**：完全关闭并退出桌面端 App 后，`zycode-daemon` 保持运行，移动端能收到脱敏审批推送并经 E2EE 通道完成审批且任务继续执行；
  - **缓冲溢出断线重连门禁（RM-1）**：移动端断线期间向会话注入超过环形缓冲区上限（>2,500 条）的事件并穿插挂起审批与 `steer`，重连后 `attach` 返回 `gap: true` 并通过 `SessionStateSnapshot` 恢复出与全程在线端逐字段一致的状态，审批零遗漏、零重复；
  - E2EE 中继端到端加密安全审计通过（按计划 Q6 的最简化做法：威胁清单加自动测试，没有独立审查）；iOS TestFlight 与 Android 内部测试闭环。

---

## 6. 关键风险评估与缓解措施

| 风险项 | 严重度 | 缓解策略 |
|---|---|---|
| **`steer` 与 Auto 模式/取消竞态导致状态错乱或安全绕过** | 🔴 高（已加固） | PR #157 + C1–C3（`b73298c`）已落地：`auto.note_user_message` 仅在 `message_start` 注入且 `role == "user"` 时调用（Invariant S2）；条目状态机 + 对象持有确保任何 run 结束清空未消费 steer 并完整回报；`_abort_epoch` 防止空闲 cancel 误杀后续 prompt |
| **`/btw` 并发读写主会话引发状态竞争、污染 JSONL 或第三方误触** | 🟡 中（已加固） | `snapshot_context_for_btw()` 严格只读拷贝、不持 Phase 锁、`tools=[]`、独立 `_pi/btw_update` 通道与同步占槽（上限 2）；仅向 opt-in 客户端广播且字面 `/btw` 零副作用兜底；单测断言主会话 JSONL 字节零变化 |
| **事件环形缓冲溢出或桌面关闭导致移动端丢状态/审批漏报（RM-1 / RM-2）** | 🔴 高 | `zycode-daemon` 始终独立进程运行不随桌面关闭退出（单实例锁 + `daemon.token` ACL）；`daemon_epoch` + `event_seq` + `gap: true` 触发 `SessionStateSnapshot` 全量重同步；`pending_approvals` 直读 `ApprovalBroker` 权威态并设溢出重连自动化门禁 |
| **Daemon 对未受信任仓库执行 git 触发 `.git/config` 恶意命令（RM-3）** | 🔴 高 | 所有仓库操作统一收口至 `TrustedRepoGate`（默认 `project_trusted = false`）；未受信任项目拒绝全部 `worktree_*`、`git_status`、`git_diff`、`stage`/`commit`/`push` 返回 `untrusted_project` 且 0 `git` 子进程；未信任项目绝不自动建 Worktree；内置恶意 `.git/config` 一致性测试 |
| **`longbridge/nsh`（`v0.7.2` pre-1.0）API 变动、GTK 4.14+ 门槛与 Windows IMM32 CJK IME 风险** | 🟡 中 | `nsh.lock` 锁版本；核心客户端逻辑 100% 沉淀在零 NSH 依赖的 `crates/zycode-client`（`ext/zycode-nshm` 与 TSX 保持薄层，随时可换壳）；强制通过 Phase 1.0 5 项实机 Spike（含三端 CJK IME、流式 Markdown、大 Diff、低版本 GTK 备选 `--target gpui` 评估）后才进入完整开发；公开分发前规划 Apple 公证与 Windows 代码签名 |
| **`pi-rust` v1 语义漂移、收益不及预期或与 `workflow`/Python `codemode` 生态冲突（RM-4 / RM-5）** | 🔴 高 | `pi-python` 持续维护不提前停更；Phase 2 前锁定客观阈值、固定参考机、冷/温启动与 FrontierHarness 30 3 次运行评测口径；显式披露 `workflow` 与 Python `codemode` 边界，按实测达标情况决定路线 A 或长期双引擎路线 B |
| **配置目录多端规则漂移或隐式覆盖旧 `~/.pi-python`（RM-7）** | 🟡 中 | §2.4.1 单一真值规则 + 粘性读写回退（绝不私自建 `~/.zycode` 隐藏旧目录）+ 显式 `zycode migrate-home`；Python/Rust/TS 三端 CI 共跑 `tests/conformance/home-dir-vectors.json` |
| **`tui/` 接入 `pi-rust` 时慢渲染丢事件或依赖冲突（RM-6）** | 🟡 中 | `SessionBackend` 使用 `Arc<BackendEvent>` + 收到 `RecvError::Lagged` 强制调用 `snapshot_session()` 原子重建状态；按 4 批次渐进替换旧支持层，每批独立过 CI |
| **改名后 OIDC 实发尚未首次验证** | 🟡 中 | Open VSX 与 VS Marketplace 策略已在 `9ae0db8` 重建（§2.5.1），待下一次真实发布验证；保留 `--skip-duplicate` 幂等重试与网页免 Token 手动上传兜底 |

---

## 7. 关键决策项与拍板状态

| # | 决策点 | 状态 | 选定 / 推荐方案 | 备选方案与代价 |
|---|---|---|---|---|
| **D1** | **PyPI 包名与配置目录（RM-7）** | **已定方案** | 保持 8 个现有 PyPI 包名不变；配置目录三端统一执行 §2.4.1 单一真值规则（`explicit > ZYCODE_HOME > PI_HOME`，移除 `GROK_HOME`，粘性读写回退 + `zycode migrate-home`） | 同步在 PyPI 新发布 `zycode` 元包指向 `pi-agent-cli-lc` |
| **D2** | **Phase 1 与 Phase 2 推进顺序** | **推荐** | **Pre-Refactor（已完成）→ Phase 0 收尾 → Phase 1（1.0 NSH Spike → 独立 Daemon + NSH 桌面 ADE 跑 `pi-python`）→ Phase 2（`pi-rust` v1 + 预锁定客观门禁）** | 跳过先跑 `pi-python` 的桌面端，等 `pi-rust` v1 门禁完再启动桌面端 |
| **D3** | **全平台 App 框架选择** | **已选定** | **`longbridge/nsh`（TSX UI + Rust `nshm` 混合模式）**——一套工程输出桌面三端 + 移动双端；重逻辑沉入零 NSH 依赖的 `crates/zycode-client`，经 Phase 1.0 强制 Spike 控险 | 若 Phase 1.0 Spike 暴露不可绕过的原生渲染/IME 硬阻塞，评估回退 Tauri 2 + React 或 Electron（`zycode-daemon` + `zycode-client` 零损失） |
| **D4** | **`pi-rust` 的 `codemode` 与 `workflow` 边界（RM-4）** | **`codemode` 已定（用户，2026-12-09）** | 已定，`pi-rust` 的 `codemode` 用 **QuickJS**（`rquickjs`，脚本写 JavaScript）；不做 Starlark 与 Python Sidecar；要运行既有 Python `codemode` 脚本或 skill 的项目用 `engine = "python"`（路线 B）（用户，2026-12-09）。QuickJS 在**子进程**里运行（用户，2027-01-01；原来是在 `pi-rust` 进程内），原因与设计见 [`2027-01-01-rust-code-mode.md`](2027-01-01-rust-code-mode.md)。`workflow` 留驻 `pi-python`（`pi-rust` v1 计划 §4） | Starlark：没有异常，没有 async，不能并行调用工具。Python Sidecar：带回本机 Python 解释器依赖。Bun：独立程序，不能嵌入；脚本能直接用文件、网络与进程的 API，绕过工具的权限检查；Windows 上 75–85 MB（Bun 1.4 发布文章） |
| **D5** | **代码仓库形态** | **推荐** | 统一 **Monorepo（`zy1233/zycode`）**，通过 CI `paths` 过滤实现各子系统独立构建与测试 | 拆分为 `zycode`（Rust + NSH App）、`pi-python`（Python SDK）多仓库 |
| **D6** | **Phase 3 的 TUI 是否保留 ACP 作为唯一接缝（RM-9）** | **已定，否（用户，2026-12-08）** | ACP 不再是 TUI 与 agent 之间唯一的接缝：允许 `tui/` 与 `pi-rust` 直接对接（§4.3 的 `InProcessPiRustBackend`，进程内调用 `zycode-harness`）。`pi-python` 与第三方 agent 仍经 ACP（`ExternalAcpBackend`）；`pi-rust` 仍保留独立的 stdio ACP agent（`pi-rust` 二进制，供 daemon、VS Code 等客户端使用） | 审计 RM-9 推荐的方案，未采用：保留 ACP 作为唯一接缝，`pi-rust` 只作为独立 ACP agent，TUI 不变 |
| **D7** | **桌面应用的自动升级** | **已定（用户，2026-12-15）** | 已定，三个平台都做，用 `nsh-updater`（Ed25519 签名的清单），与 Apple Developer ID 无关；更新源 `dl.zycode.dev`；自动检查默认开启；不算进 Phase 1 退出门禁；不购买 Windows Authenticode 证书（用户，2026-12-15）。是否购买 Apple 开发者账号没有定，自动升级不需要它（[`2026-12-15-desktop-app-auto-update.md`](2026-12-15-desktop-app-auto-update.md) §0） | 不做自动升级，用户继续手动下载 |

**D6 的后果与未定的部分**（2026-12-08）：已定，开始 Phase 3（用户，2026-12-15）。下面第 2、3 项的方案与建议见 [`2026-12-15-phase3-in-process-pi-rust.md`](2026-12-15-phase3-in-process-pi-rust.md)。

1. 修订了剥离计划（[`PLAN-RUST-AGENT-RUNTIME-REMOVAL.md`](../PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md)）的 P1、P4、P5、ADR1、ADR2，并加了 ADR8；D.4 的理由要重看。已定，D.4 不适用了（用户，2026-12-15）。推翻 ADR1 的依据是用户的决定，没有 ADR1 写的冷启动实测。
2. 还没有定（审计 RM-9 建议 2 的 (b)–(d)），Phase 3 接入 `InProcessPiRustBackend` 之前要定：
   - (b) 安全边界：直连时 LLM 凭据进入 TUI 进程，工具权限由 TUI 进程内的代码决定，不再经过 `session/request_permission`。`tui/` 里会进入同一进程的 crate（`pi-crash-handler`、`pi-diag-server`、`pi-telemetry`、`pi-mixpanel` 等）要重新审。已定：权限仍由 `pi-rust` 的代码决定，TUI 只显示问题并回答；`local.env` 不放进 `zypi` 的环境变量；加门禁；再把 Sentry 与 Mixpanel 从 `zypi` 的依赖图里删掉（用户，2026-12-15）。
   - (c) 崩溃隔离：`tui/Cargo.toml` 的 release profile 是 `panic = "abort"`，进程内 agent 的一次 panic 会结束整个 TUI。已定，`tui/` 改为 `panic = "unwind"`，加一个 panic hook：agent 的 panic 由它自己的 `catch_unwind` 收下，TUI 自己的 panic 仍恢复终端、写崩溃报告、结束进程（用户，2026-12-15）。
   - (d) 一致性测试：`tests/conformance/` 与 `PI_ACP_CONTRACT_COMMAND` 的契约测试只测 ACP 线协议，测不到进程内的路径。已定，直接做类型化 API（从 `zycode-acp` 抽出类型化会话服务，ACP 改为它的适配器），同一套场景经 ACP 适配器与进程内后端各跑一遍（用户，2026-12-15）。
3. 桌面端（§3.3.1 的"进程内嵌 `pi-rust`"）是否同样直连：D6 只定了 TUI。已定，不直连：Phase 3 不改 `zycode-daemon`，它仍用 `pi-rust` 的 ACP 子进程（用户，2026-12-15）。
4. 代码现在没有变：`zypi` 进程内仍不创建 agent；`scripts/tui_baseline.toml` 的门禁（`deny_crates`、`deny_words`、`session_disk_reads`、`no_callers`）不变，接入直连的 PR 要同时重看它们。

---

## 8. 2026-11-27 架构审计闭环索引（RM-1 ~ RM-8）

对照 [`docs/AUDIT/AUDIT-ROADMAP-2026-11-27.md`](../AUDIT/AUDIT-ROADMAP-2026-11-27.md)（历史审计原文保持不变），本文 2026-11-27 修订逐项闭环全部 8 项规划审计发现：

| 编号 | 审计发现摘要 | 修订落点 | 闭环措施 |
|---|---|---|---|
| **RM-1** | `event_seq` 重放无容量/淘汰/缺口快照规则 | §3.2.3、§5.2（Phase 1/4）、§6 | 定义 `daemon_epoch` + `event_seq` + 有界环形缓冲（2,048 条 / 8 MiB FIFO）+ `gap: true` `SessionStateSnapshot` 完整字段（`pending_approvals` 直读 `ApprovalBroker`）+ 缓冲溢出重连强制测试 |
| **RM-2** | `zycode-daemon` 独立进程与内嵌桌面两处形态矛盾、无生命周期定义 | §0.2、§3.2.2、§5.2（Phase 1/4）、§6 | 唯一选定独立可执行进程形态；定义按需脱离拉起/系统服务、`daemon.lock` 单实例锁、原子 `daemon.json` 与 `0600`/SDDL `daemon.token`、与 GUI 解耦的退出规则、`drain_and_restart` 及 Phase 4“关闭桌面端后手机仍可审批”门禁 |
| **RM-3** | Daemon 在项目内运行 git 缺少逐接口 Project Trust 门 | §3.1、§3.2.4、§5.2（Phase 0/1）、§6 | 列出 `zycode/workspace/*` 逐接口信任门控矩阵（未信任一律返 `untrusted_project` 且 0 `git` 子进程）；禁止未信任项目自动建 Worktree；收口至 `TrustedRepoGate` 并明确 `gix` vs `git` CLI 边界；增加恶意 `.git/config` 一致性测试 |
| **RM-4** | `pi-rust` 缺 `workflow`、`codemode` 换语言代价及黄金测试集覆盖面缺口 | §3.1、§4.1、§4.2、§5.2（Phase 0/2）、§7（D4） | 显式声明 `workflow` 留驻 `pi-python` 并写进路线 A 条件；D4 如实写明 QuickJS/Starlark 对 Python 脚本与 Sidecar 零依赖的影响；扩充 `tests/conformance/`（补齐 Provider Invariants 4–7、回放变换、MCP）并将 Phase 2 门禁收窄为“100% 通过共享契约项 + 差异项单列评估” |
| **RM-5** | 性能门禁无预锁定阈值、FrontierHarness 30 单次方差与 Phase 3 Linux-only `tui_pty` 不可跑在 Windows | §4.1、§5.2（Phase 2/3） | Phase 2 前预锁定全部 5 项硬阈值、固定参考机、冷/温启动 5 次中位数及 FrontierHarness 30（固定不可变模型 ID × 每题 3 次运行均值）口径；Phase 3 按平台分层验收（Linux `tui_pty` / macOS PTY 冒烟 / 原生 Windows ConPTY 冒烟 + 手工清单） |
| **RM-6** | `SessionBackend::subscribe` 用 `broadcast<BackendEvent>` 会深克隆且慢订阅者静默丢事件 | §4.3、§5.2（Phase 3）、§6 | 改为 `broadcast::Receiver<Arc<BackendEvent>>` 共享引用传递；新增 `snapshot_session()` 返回与 RM-1 同构的 `SessionStateSnapshot`；强制收到 `RecvError::Lagged` 时原子快照重同步并增设专门单测 |
| **RM-7** | 配置目录 3 份实现分歧且 `~/.zycode` 回退未定义写入与双目录冲突行为 | §2.4、§2.4.1、§5.2（Phase 0）、§7（D1） | 确立唯一优先级（`explicit > ZYCODE_HOME > PI_HOME`，移除 Rust `GROK_HOME` 回退）、粘性读写回退（绝不私自创建 `~/.zycode` 隐藏旧目录）、双目录确定性选 `~/.zycode` + 提示、显式 `zycode migrate-home` 及三端共享 `home-dir-vectors.json` 向量表 |
| **RM-8** | §0.1 数据不可复现、§2.2 Open VSX 拒签归因不准、steer 清空声明前置条件 | §0.1、§1.1.1、§2.2、§2.5.1 | 同步 2026-11-27 审计实测数字并附上 §6.4 计数规则；更正 Open VSX 拒签原因为 `workflow_ref`（非 `repository`）；同步标注 C1–C3 修复（`b73298c`）已合并 `main` 使 steer 清理声明成立 |

# zycode 接入 PDD Kit 的调研报告（重点：plan 模式）

日期：2026-12-20。
本报告回答七个问题。每个事实都给出文件路径。没有运行过的事项标为"未验证"。

---

## 0. 结论摘要

1. 零代码接入可行。PDD Kit 的 23 个 core 技能和 2 个 agent-only 技能，能被 zycode 的 Rust 和 Python 技能加载器原样加载。0 个诊断。这个结果是实测的（见 §3.2）。
2. 零代码接入有三个缺口。第一，`zypi` 不向 agent 传 MCP 服务器，所以 `ast_grep` 和 `pldb` 在 `zypi` 里不可用。第二，zycode 没有会话启动钩子，所以 PDD 的环境（固定版本的 Verus 在 `PATH` 首位）不会自动加载。第三，pi-rust 不支持 `[skills] disabled`。
3. VS Code 扩展可以零代码拿到 `ast_grep` 和 `pldb`。方法是设置 `zycode.mcpServers`。VS Code 默认用 Python 引擎。Python 默认会延迟加载 MCP 工具，需要设 `[codemode] defer_mcp = false`（建议，效果未验证）。
4. 在 Auto 模式下，PDD 技能推荐的"每条命令先加载环境"写法会触发 ASK 下限（`$(...)` 与 `eval`，以及 `~` 路径）。`pdd-kit tool verus install` 只到模型判断层，不被网络下限拦住。这些结果用 zycode 的 Auto 规则代码实测（见 §6.6）。
5. Plan 模式接入必须先由用户重新决定 D10。PDD 的 `pdd-plan` 在计划阶段要写源码中的签名与契约、运行校验器、安装后端。所以 PDD 的"计划"不等于只读的 Plan 模式。推荐方案：Plan 模式用"写入白名单 + 契约编辑必问 + 批准时展示差异"，不强制 "plan only"。
6. `zypi` 里的 Plan 代码是休眠的。批准视图只在测试里被构造。`x.ai/exit_plan_mode` 在入口处被丢弃。pi-rust 和 Python 都不接受 `plan` 模式 id。
7. 子代理审阅者可用 `task` 工具实现（两个引擎都有，pi-rust 在未发布版本里）。"不同模型家族"只能在会话的 provider 同时提供多个家族时满足（例如聚合网关）。
8. 推荐顺序：P0 零代码试用 → P1 原生 `ast_grep` 与环境桥（pi-rust 和 Python 各一份）→ P2 Plan 模式（仅当用户重新决定 D10）。

---

## 1. 范围、版本与方法

### 1.1 版本

| 仓库 | 提交 | 日期 |
|---|---|---|
| githubnext/pdd-kit | `669208890009047e686b40896cb8097e1527f22c` | 2026-12-19 |
| zy1233/zycode | `3dac2c65719fefef19d86a832f63d5dfa1ab4e48` | 2026-12-20 |

本文中，`pdd-kit/` 开头的路径指上表那个提交中 githubnext/pdd-kit 的文件。没有前缀的路径指本仓库在上表那个提交中的文件。

PDD Kit 最新发布是 0.0.14（2026-12-20，`pdd-kit/CHANGELOG.md:5`）。

### 1.2 实际运行过的检查

| 检查 | 方法 | 位置 |
|---|---|---|
| Rust 技能加载器 | 把 `crates/zycode-harness/src/skills.rs` 原样复制（去掉测试模块）到独立 crate，依赖版本与 zycode 锁文件相同（`yaml-rust2 =0.13.2`，`ignore =0.4.35`），对 PDD 技能目录运行 | `/tmp/skillcheck/` |
| Python 技能加载器 | 在 venv 里以可编辑方式安装 zycode 的 `pi_agent_core` 与 `pi-agent-harness`，调用真实的 `load_skills` | `/tmp/scripts/pyskillcheck.py`，venv `/tmp/pyskill` |
| Auto 规则 | 以路径依赖引用 `crates/zycode-safety`，对 PDD 命令调用 `decide` 和 `decide_rules_only` | `/tmp/autocheck/` |

"位置"一列是调研环境中的临时目录。这些脚本没有提交到本仓库（见附录）。

没有修改任何一个仓库。`git status` 在 zycode 中为空。

### 1.3 没有运行的检查

- 没有运行 PDD Kit 安装器。没有安装 Node 依赖。没有构建 PDD 的原生模块。
- 没有运行 `pdd-kit` 命令、`pdd-kit mcp`、Verus 或任何证明后端。
- 没有构建或运行 `zypi`、pi-rust、VS Code 扩展。
- 没有用真实模型测试任何流程。

---

## 2. PDD Kit 的事实核对

### 2.1 与已知信息一致的事实

- 三个部分：工作流技能、`pdd-kit` 命令、`ast_grep` 工具（`pdd-kit/adr/0001-universal-agents.md:7`）。
- 技能只存一份，在 `apps/skills/core`，格式是 Agent Skills（同上，第 13–17 行）。
- 没有扩展 API 的 agent 通过 `pdd-kit mcp` 拿 `ast_grep`，参数与输出相同（同上，第 21 行）。
- 会话环境由钩子、安装器或 `pdd-kit tool env` 提供（同上，第 30 行）。
- 计划写在 `plans/__plan__.md` 与 `research/__research__.md`。`Status: ready to prove` 后，用户说 "Prove the plan."（`pdd-kit/README.md` "Review the plan" 与 "Start the proof" 两节）。
- 计划阶段会在源码中加签名和契约。只要计划文档时，用户要说 "plan only"（同上）。
- Verus 在 Linux 上需要 glibc ≥ 2.38（`pdd-kit/packages/core/docs/proof-backends.md:22`）。
- 许可证是 MIT（`pdd-kit/LICENSE.md`）。

### 2.2 需要更正的事实

| 已知信息 | 实际情况 | 证据 |
|---|---|---|
| `pdd-status`、`pdd-graph` 是 core 技能 | 它们在隐藏目录 `apps/skills/.agent-only/`，只发给没有命令机制的 agent（Codex、Copilot CLI、Kiro） | `pdd-kit/docs/agent-guides/agent-integrations.md:36`；`apps/skills/.agent-only/*/SKILL.md` 含 `disable-model-invocation: true` |
| Amp 走"配置 + 技能"路线 | Amp 现在是原生插件，注册 `ast_grep` 工具与技能。ADR 还写着"配置 + 技能"，与代码不一致 | `pdd-kit/apps/amp-plugin/.plugin-root/index.ts:69-96`；ADR 第 21 行 |
| Codex 只是"配置 + 技能" | Codex 插件有 `SessionStart` 钩子 | `pdd-kit/apps/codex/.plugin-root/hooks/hooks.json` |
| 安装器把技能放到 `~/.agents/skills` | 当前的 `pdd-kit setup` 不写 `~/.agents/skills`。Pi 扩展中的注释仍这样说，属于旧注释 | `packages/setup/src/agents.ts:380-707` 中没有此路径；`apps/pi-extension/index.ts:37` |
| Node.js "当前 LTS" | `package.json` 写明 `"node": "^22.18.0 \|\| >=24.3.0"` | `pdd-kit/package.json` `engines` |

### 2.3 安装器把文件放在哪里

- 应用放在 `~/.pdd-kit/app`。命令放在 `~/.local/bin/pdd-kit`（`pdd-kit/scripts/install.sh:3-4,20-23`）。
- 发布包含仓库中除 CI、测试和原生模块源码以外的文件（`pdd-kit/scripts/release-archive.mjs:21-30`）。所以技能在 `~/.pdd-kit/app/apps/skills/core/`。这一点由归档规则推出，未在真实安装上验证。
- `~/.local/bin/pdd-kit` 是一个 sh 脚本。它只从 `PATH` 中的绝对目录找 `node`（`install.sh:450-480`）。
- 证明工具装在 `~/.pdd-kit/tools`，或 `PDD_KIT_TOOLS_HOME`（`pdd-kit/THIRD_PARTY_NOTICES.md` "Tools that PDD Kit downloads" 一节）。
- 每个已知 agent 的安装步骤在 `packages/setup/src/agents.ts:380-707`。列表中没有 zycode。

---

## 3. 问题 1：零代码接入（配置 + 技能）

### 3.1 zycode 怎样找技能

两个引擎都只从 `agent.toml` 的 `[skills] paths` 找技能。没有默认目录。

- pi-rust：`crates/zycode-acp/src/system_prompt.rs:315-341`（`load_session_skills`）。配置解析在 `crates/zycode-acp/src/config.rs:1104-1131`。
- Python：`packages/pi-agent-cli/pi_agent_cli/factory.py:277-306`。配置解析在 `packages/pi-agent-cli/pi_agent_cli/config.py:710-733`。
- 文件是 `<home>/agent.toml`。`home` 是 `ZYCODE_HOME` > `PI_HOME` > `~/.zycode`（旧目录 `~/.pi-python` 作后备）（`pi_agent_core/home.py:174-181`；`crates/zycode-protocol/src/home.rs:10-13`）。
- `zypi` 自己不读技能。它只把 `config.toml` 的 `[skills]` 表原样写回（`tui/crates/codegen/pi-shell/src/util/config/mcp.rs:9-12`）。
- 注意：守护进程用的 `discover_skills_metadata` 在 `paths` 为空时列出 `<home>/skills` 和 `.pi/skills`（`crates/zycode-protocol/src/home.rs:2818-2830`）。两个引擎都不加载这两个目录。这是一个界面与引擎不一致的地方。

### 3.2 加载器兼容性实测

| 输入路径 | Rust 加载器（复制品） | Python 加载器（真实） |
|---|---|---|
| `apps/skills/core` | 加载 23 个，0 个诊断 | 加载 23 个，0 个诊断 |
| `apps/skills/.agent-only` | 加载 2 个，`hidden=true` | 加载 2 个，`disableModelInvocation=True` |
| `apps/skills`（父目录） | 加载 25 个，1 个诊断：`CHANGELOG.md` 缺描述 | 同左 |
| 子目录是符号链接 | 不加载（见下文） | 未测 |

`<available_skills>` 段的大小是 12,270 字节（两个加载器相同）。

技能描述最长 456 字符（`lean4`）。限制是 1024。最大的 `SKILL.md` 是 36,307 字节（`lemmascript-typescript`）。最大的引用文件是 44,067 字节（`create-plan-artifact/references/sections.md`）。`read` 工具的默认上限是 50 KiB 和 2000 行（`crates/zycode-tools/src/truncate.rs:5-6`）。所以每个文件都能一次读完。

### 3.3 规则逐项核对

| 规则 | zycode 行为 | 对 PDD 技能的影响 | 证据 |
|---|---|---|---|
| frontmatter | YAML；`name`、`description`、`disable-model-invocation`；其他键忽略 | `license`、`metadata`（嵌套映射）无害 | `skills.rs:265-296`；`skills.py:154-185` |
| 折叠块 `>` | 支持 | 所有 PDD 描述都用 `>`，全部通过 | 实测 |
| 名称 | 小写 kebab-case，≤ 64 字符，必须等于目录名 | 全部通过 | `skills.rs:364-387`；`skills.py:15,196-203` |
| 嵌套目录 | 有 `SKILL.md` 的目录算一个技能，不再下钻 | `references/` 不会被当成技能 | `skills.rs:228-231` |
| 相对路径 | 系统提示要求模型以技能目录解析相对路径 | `../pdd-voice/SKILL.md` 这类跨技能链接可用，只要保持兄弟目录布局 | `skills.rs:63`；`pdd-kit-manual/SKILL.md:15` |
| 符号链接 | 目录内的符号链接不跟随。配置的顶层路径先经 `realpath` 解析 | 可以把 `paths` 指向一个链接；不能指向"含链接的目录" | `skills.rs:4-9,172-184`；`trust.rs:123-131` |
| `disabled` | Python 支持；pi-rust 不解析 | pi-rust 下想隐藏技能，只能逐个列出技能目录 | `config.py:725-733`、`factory.py:302-303`；`zycode-acp/src/config.rs` 无 `disabled` |
| 同名技能 | 后找到的覆盖先找到的 | 无冲突 | `system_prompt.rs:336-340` |
| `/skill:<name>` | 展开为技能全文，包括隐藏技能 | `/skill:pdd-status` 可用 | `skills.rs:144-162` |

### 3.4 项目信任门

- 只有相对于项目的 `paths` 条目受信任门控制。绝对路径和 `~` 路径总是加载（`system_prompt.rs:322-330`；`factory.py:281-287`；`trust.rs:134-136`）。
- 所以 `~/.pdd-kit/app/...` 不受信任门影响。
- `.pdd-kit/`、`plans/`、`research/` 不是 zycode 管控的项目资源。zycode 的资源类型只有 extensions、workflows、prompt、skills（`crates/zycode-acp/src/trust.rs:144-160`）。
- 项目提供的子代理定义 `.pi-python/agents/*.md` 只在项目受信任时加载（`crates/zycode-acp/src/agents.rs:8-11`）。
- Auto 模式下，未受信任项目中运行项目代码的命令会触发 ASK（实测 `cargo test`，见 §6.6）。

### 3.5 操作步骤

#### 步骤 A：安装 PDD Kit（所有客户端相同）

1. 确认 `node --version` 满足 `^22.18.0 || >=24.3.0`。
2. 运行安装器，只装命令，不改任何 agent：

```bash
curl -fsSL https://raw.githubusercontent.com/githubnext/pdd-kit/main/scripts/install.sh | bash -s -- --minimal
```

3. 确认 `~/.local/bin` 在启动 zycode 的 shell 的 `PATH` 中。

#### 步骤 B：`zypi` + pi-rust（默认引擎）

编辑 `~/.zycode/agent.toml`：

```toml
[skills]
paths = [
  "~/.pdd-kit/app/apps/skills/core",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-status",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-graph",
]
```

pi-rust 不支持 `disabled`。要减少提示词长度，就逐个列出需要的技能目录。例如只做 Rust：

```toml
[skills]
paths = [
  "~/.pdd-kit/app/apps/skills/core/pdd-kit-manual",
  "~/.pdd-kit/app/apps/skills/core/pdd-plan",
  "~/.pdd-kit/app/apps/skills/core/pdd-prove",
  "~/.pdd-kit/app/apps/skills/core/pdd-ship",
  "~/.pdd-kit/app/apps/skills/core/pdd-setup",
  "~/.pdd-kit/app/apps/skills/core/create-plan-artifact",
  "~/.pdd-kit/app/apps/skills/core/pdd-voice",
  "~/.pdd-kit/app/apps/skills/core/pl-research",
  "~/.pdd-kit/app/apps/skills/core/verus",
]
```

未列出的技能文件仍在磁盘上。技能之间的相对链接仍能被 `read` 读到。只是它们不出现在 `<available_skills>` 中。

可选：在启动 `zypi` 之前，在同一个 shell 中加载 PDD 环境：

```bash
eval "$("$HOME/.local/bin/pdd-kit" tool env)"
zypi
```

这样子进程继承固定版本的 Verus 路径。注意 `tool env` 的结果依赖当前目录（`pdd-kit/packages/core/src/session.ts:244-259`）。所以要在项目目录里运行。此效果未验证。

`zypi` 中没有 `ast_grep` 和 `pldb`。原因见 §5.3。技能会退回文本搜索。`pl-research` 会说明没有做文献检查（`apps/skills/core/pl-research/SKILL.md:41`）。

#### 步骤 C：`zypi` + Python 引擎

1. 设 `ZYCODE_ENGINE=python`，或在 `agent.toml` 中写 `[agent] engine = "python"`（`README.md:76`）。
2. 使用步骤 B 的 `[skills]`。Python 支持 `disabled`，所以可以列出父目录，再禁用不需要的技能：

```toml
[skills]
paths = ["~/.pdd-kit/app/apps/skills/core"]
disabled = ["pulse-c", "pulse-csharp", "pal-proving", "fstar-coder",
            "fstarverifier", "krmlextraction", "proofdebugging",
            "smtprofiling", "specreview"]
```

3. `zypi` 同样不传 MCP。`ast_grep` 同样不可用，除非写一个用户级 Python 扩展（见 §5.4）。

#### 步骤 D：VS Code 扩展

1. VS Code 扩展默认打包 Python 引擎（`vscode/agent-assets.json`；`README.md:62` 说 pi-rust 还不是 VS Code 的默认引擎）。
2. 使用步骤 C 的 `[skills]`。
3. 在用户设置（application 作用域）中加入：

```json
"zycode.mcpServers": [
  { "name": "pdd-kit", "command": "/home/<用户>/.local/bin/pdd-kit", "args": ["mcp"], "env": [] },
  { "type": "http", "name": "pldb", "url": "https://pldb.kirancodes.me/mcp", "headers": [] }
]
```

4. 命令要写绝对路径。`parseMcpServers` 不展开 `~`（`vscode/src/core/host.ts:46-82`）。
5. 工作区必须是受信任的。否则扩展不发送任何 MCP 服务器（`vscode/src/core/chat-controller.ts:686-688`）。
6. HTTP 服务器只在 agent 声明 `mcpCapabilities.http` 时发送（同上，686-700 行）。Python agent 只在装有 `pi-mcp` 时声明（`packages/pi-agent-cli/pi_agent_cli/agent.py:345-347`）。VS Code 打包了 `pi-mcp-py`（`agent-assets.json`）。
7. 建议在 `agent.toml` 中加入 `[codemode] defer_mcp = false`。Python 默认延迟 MCP 工具（`config.py:255`）。延迟后模型要先用 `tool_search` 才能看到 `ast_grep`。此影响未验证。

---

## 4. 问题 2：技能需要的工具与能力

### 4.1 对照表

| 技能需要的能力 | 出处 | pi-rust | Python | 缺口 |
|---|---|---|---|---|
| 读技能文件（`read`） | 系统提示 | 有 | 有 | 无 |
| shell（`bash`），运行 `pdd-kit tool ...` | 全部工作流技能（`pdd-kit tool plan check` 出现 16 次等） | 有，`sh -c`，每次新进程（`crates/zycode-tools/src/bash.rs:99,577-619`） | 有（`pi_agent_core/coding_tools/bash.py:359`） | 无 |
| 文件编辑（`edit`、`write`） | `pdd-plan` 第 3 步、`pdd-prove` 第 2 步 | 有 | 有 | 无 |
| `ast_grep` 工具 | `pdd-plan/SKILL.md:55-56`；`pdd-prove/SKILL.md:80-81` | 无原生工具；只能经客户端传入的 MCP | 同左，或用户扩展 | `zypi` 不传 MCP |
| `pldb` 远程 MCP | `pl-research/SKILL.md:15-41` | 可经客户端传入（声明 http/sse，`crates/zycode-acp/src/agent.rs:793`） | 需 `pi-mcp` | `zypi` 不传 MCP；有降级说明 |
| 子代理（2 个审阅者、2 个对手） | `pdd-plan/SKILL.md:228-235`；`pdd-prove/SKILL.md:123-127` | `task` 工具（未发布版本，`crates/zycode-acp/src/task.rs`） | `task` 工具（`pi-dynamic-workflows`） | 家族限制，见 §7 |
| 向用户提问的工具 | `pdd-plan/SKILL.md:66`："Use the agent's question prompt when available, otherwise chat." | 无 | 无 | 用聊天代替，可接受 |
| 会话启动环境（`PATH`、`VERUS_Z3_PATH`） | `pdd-setup/SKILL.md:61-71`；`verus/SKILL.md:52-62` | 无会话钩子 | 扩展可订阅 `session_start` | 技能有退路：每条命令内联加载 |
| 进度状态行 | `pdd-kit-manual/SKILL.md:77-100` | 无状态行 API | 无 | 技能要求在聊天中显示该行，可接受 |
| `/pdd-status` 命令 | `.agent-only/pdd-status/SKILL.md` | `/skill:pdd-status` | `/skill:pdd-status` | 无 |
| 待办或清单工具 | 未发现技能引用 | — | — | 无 |
| git | `create-plan-artifact` 要求固定源码链接（`pdd-plan/SKILL.md:276-277`） | 经 `bash` | 经 `bash` | Auto 中提交需模型判断 |
| 网络下载（后端安装） | `pdd-setup`；`proof-backends.md` "What happens on first use" | 经 `bash` | 经 `bash` | 见 §6.6 |

### 4.2 其他适配器怎样做会话设置

| agent | 机制 | 证据 |
|---|---|---|
| Pi、Atomic | 扩展订阅 `session_start`，调用 `sessionEnvironment`，修改进程 `PATH` 与环境变量 | `apps/pi-extension/index.ts:80-87` |
| Claude Code、Droid | `SessionStart` 钩子运行 `pdd-kit tool env --shell sh`，追加到 `CLAUDE_ENV_FILE` 一类文件；Windows 跳过 | `apps/claude-code-plugin/.plugin-root/hooks/hooks.json`；`scripts/session-env.mjs`；`docs/agent-guides/agent-integrations.md:44` |
| Codex | `SessionStart` 钩子只运行进度钩子 | `apps/codex/.plugin-root/hooks/hooks.json` |
| Amp | 插件在 `session.start` 刷新进度，不设环境 | `apps/amp-plugin/.plugin-root/index.ts:89-95` |
| 无钩子的 agent | 技能在每条命令前内联加载环境 | `pdd-setup/SKILL.md:93-100` |

### 4.3 zycode 可以怎样做会话设置

- pi-rust 没有会话启动钩子。搜索 `session_start` 只找到 `/goal` 的恢复逻辑（`crates/zycode-acp/src/agent.rs:987`；`goal.rs:8`）。
- pi-rust 有进程级环境覆盖层：`zycode_core::env::force`（`crates/zycode-core/src/env.rs:49`）。`bash` 工具把覆盖层传给子进程（`bash.rs:619`）。
- `local.env` 只设"默认值"，不覆盖已有变量（`config.rs:1217-1227`）。所以它不能改 `PATH`。
- Python 扩展可以订阅 `session_start`（`packages/pi-agent-harness/pi_agent_harness/agent_harness.py:552`）。`bash` 在启动时复制 `os.environ`（`bash.py:359`）。所以扩展修改 `os.environ["PATH"]` 即可生效。
- `[prompt] append_system_prompt` 可以告诉模型"环境已加载"（`config.rs` `AgentConfig`，字段 `append_system_prompt`）。这样模型就不必每次内联加载。

建议：P1 中由 zycode 在会话开始时运行 `pdd-kit tool env --shell sh`（项目目录），解析输出，写入环境覆盖层，再在系统提示中加一行说明。局限：覆盖层是进程级的。守护进程中多个会话位于不同项目时会互相覆盖。

---

## 5. 问题 3：`ast_grep`

### 5.1 PDD Kit 中的定义

参数（`pdd-kit/packages/core/src/tools/ast-grep.ts:18-28`）：

| 参数 | 类型 | 必需 | 说明 |
|---|---|---|---|
| `pat` | string | 是 | 一个 ast-grep 结构模式。`$NAME` 匹配一个节点，`$$$` 匹配一串节点 |
| `paths` | string 数组，`minItems: 1` | 是 | 文件、目录或 glob。相对路径以 cwd 解析 |
| `skip` | number | 否 | 分页偏移，默认 0，最大 4294967295 |

JSON Schema 等价写法：

```json
{
  "type": "object",
  "properties": {
    "pat":   { "type": "string" },
    "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
    "skip":  { "type": "number" }
  },
  "required": ["pat", "paths"]
}
```

工具名 `ast_grep`，标签 `AST Grep`。描述与 `promptGuidelines` 在 `ast-grep.ts:36-61`。MCP 版本声明 `readOnlyHint: true`、`openWorldHint: false`（`packages/core/src/mcp/server.ts:342`）。

输出合同（`ast-grep.ts:453-521`）：

- 每页最多 50 个匹配（`DEFAULT_AST_LIMIT`，第 14 行）。
- 第一行：`N match(es) in M file(s)`；或 `No matches found`；有解析问题时加一句提示。
- 每个文件一段：`[相对路径]`。
- 每个匹配：首行 `*<行号>|<文本>`，后续行以一个空格开头。
- 有捕获时：`meta: K=V, ...`，按键排序。
- 超过上限时：`Result limit reached: matches a-b of N shown. Page with skip: b, or narrow paths.`（`ast-grep-paging.ts`）。
- 解析错误（非致命）：最多列 20 条，再加 `... N more parse errors omitted`。
- 错误（`ToolError`）：空模式、空路径、URL、路径不存在、搜索 `.pdd-kit/`（`ast-grep.ts:337-404`）。
- `details` 对象：`AstGrepToolDetails`（第 76-92 行）。

语言覆盖：Rust 使用 Verus 语法（Rust 的超集）。还有 Lean、F*、Pulse、TLA+ 等。语法来自原生模块（`packages/natives/Cargo.toml`；`packages/natives/vendor/`）。

### 5.2 Pi 扩展怎样注册它

`apps/pi-extension/index.ts:55-72` 把核心定义原样传给 `pi.registerTool`，执行时调用 `runAstGrep(params, { cwd: ctx.cwd, signal })`。第 74 行注册 `pldb`。第 76 行把技能目录交给 Pi。

### 5.3 方案对比

| 方案 | `zypi` | VS Code | 代码量 | 风险 |
|---|---|---|---|---|
| (a) 客户端传入 `pdd-kit mcp` | 不可行：`zypi` 的 `session/new` 不带 `mcp_servers`（`tui/crates/codegen/pi-pager/src/app/effects/mod.rs:121-124,145`） | 可行：`zycode.mcpServers`（§3.5 步骤 D） | 0 | Python 默认延迟 MCP 工具 |
| (b1) pi-rust 内置 MCP 桥：agent 自己启动 `pdd-kit mcp` | 可行 | 可行（若 VS Code 改用 pi-rust） | 中（估计 300–500 行加测试） | 需新增 `agent.toml` 配置表；与"MCP 无配置文件"的决定冲突（`crates/zycode-mcp/src/settings.rs:3-4`） |
| (b2) pi-rust 嵌入 `ast-grep-core` 与语法 | 可行 | 可行 | 大 | 要编译 C 语法（Verus、Lean、F*），增大 `zypi`；依赖图上限 825（`CHANGELOG.md` Unreleased 中 `zypi attach` 一条） |
| (c) Python 扩展：注册 `ast_grep`，内部调用 `pdd-kit mcp` | 可行（Python 引擎） | 可行 | 小（估计 150–300 行） | 用户扩展目录不受信任门限制（`pi_agent_core/extensions/loader.py:1-17`） |

细节：

- `zypi` 代码注释说明了不传 MCP 的原因：Python agent 在计划 1.P4 时不连接 MCP（`effects/mod.rs:121-124`）。现在 pi-rust 能连接 MCP。这个理由已经过时。但改它属于用户决定。
- `pdd-kit mcp` 的 cwd 规则：客户端声明 roots 时，搜索限制在 roots 内；没有声明时，相对路径以服务器启动目录解析（`server.ts:137-139`）。
- zycode 的 MCP 客户端不声明任何客户端能力（`crates/zycode-mcp/src/jsonrpc.rs:5-6,263`），并拒绝 `roots/list`（同文件第 186 行）。所以 `pdd-kit mcp` 走 cwd 规则。
- pi-rust 以会话 cwd 启动 stdio 服务器（`crates/zycode-acp/src/agent.rs:975-985`；`crates/zycode-mcp/src/transport/stdio.rs:166-167`）。Python 也传 cwd（`packages/pi-mcp/pi_mcp/connection.py:91`）。所以相对路径正确。
- Python MCP 客户端用 `ClientSession(read, write)`，没有 roots 回调（`pi_mcp/transport.py:202`）。我认为 SDK 因此不声明 roots。未验证。
- zycode 把 MCP 工具的注解传给权限门（`crates/zycode-mcp/src/tool.rs:53,87-88`）。所以 `mcp__pdd-kit__ast_grep` 在 ask 与 Auto 模式下都不询问。
- 工具名会变成 `mcp__pdd-kit__ast_grep`。技能写的是 `ast_grep`。模型能否对上，未验证。

推荐：

- pi-rust 用 (b1)。在 `agent.toml` 中加 `[pdd_kit]` 表，只从 home 文件读（不变量 9）。会话绑定时把 `pdd-kit mcp` 与 `pldb` 加入 `zycode_mcp::Manager` 的服务器列表。把工具以裸名 `ast_grep` 暴露。同时做 §4.3 的环境桥。
- Python 用 (c)。做成 `pi_agent.extensions` 入口点包，或先做用户扩展文件。

---

## 6. 问题 4：Plan 模式接入设计

### 6.1 前提：必须先重新决定 D10

- D10 写明："Plan mode — Not wanted. `PLAN` and `DEFAULT` stay `false`."（`docs/specs/2026-11-02-auto-mode-design.md:442`）。
- 该文第 4 行说明这是用户的决定，对应 Rust TUI 精简计划的决策 7（`docs/PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md:132`）。
- 本节只是设计。实施前，用户必须改变这个决定。按仓库规则，决定要写成"已定，…（用户，日期）"（`AGENTS.md:95`）。
- 不改 D10 也能用 PDD：用户在聊天中说 "Prove the plan." 即可。Plan 模式只是体验改进，不是必需条件。

### 6.2 `zypi` 中休眠的 Plan 代码清单

| 部分 | 文件 | 现状 |
|---|---|---|
| 开关 | `tui/crates/codegen/pi-pager/src/app/agent_modes.rs:29` `PLAN: bool = false` | Plan 不在 Shift+Tab 环、设置项、`--permission-mode` 中（同文件 1-26 行注释）。测试 `the_python_agent_honours_auto_and_neither_plan_nor_default` 断言它为 false |
| 模式类型 | `tui/crates/codegen/pi-tools/src/types/session_mode.rs` `SessionMode { Default, Plan, Ask }` | 线上 id：`default`、`plan`、`ask`；未知 id 视为 `default` |
| 进入/退出 | `tui/crates/codegen/pi-pager/src/app/dispatch/modes.rs:60-87,670-750` | 发送 `Effect::SetSessionMode`；关闭时发 `default`，不是先前模式 |
| 发送 | `pi-pager/src/app/effects/mod.rs:517-527` | `session/set_mode`；失败只记日志 |
| 确认 | `pi-pager/src/app/acp_handler/session_notification.rs:697-715` | 只认 `current_mode_update`。pi-rust 不发这个通知（`crates/zycode-acp/src/agent.rs` 中无此字符串） |
| 工具 | `pi-tools/src/implementations/grok_build/enter_plan_mode/mod.rs`、`exit_plan_mode/mod.rs` | 只剩输入类型和文档注释；实现已删 |
| 批准协议 | `exit_plan_mode/types.rs:6-25` | 扩展方法 `x.ai/exit_plan_mode`；请求 `{sessionId, toolCallId, planContent?}`；响应 `{outcome: approved/cancelled/abandoned, feedback?}` |
| 入口过滤 | `pi-pager/src/acp/vendor.rs:1-16`；`app/acp_handler/mod.rs:724-757` | 所有 `x.ai/` 扩展方法在入口处被确认为空结果并丢弃 |
| 批准视图 | `pi-pager/src/views/plan_approval_view.rs`（490 行）；`app/agent_view/plan.rs`（1384 行） | 支持预览、行内评论、修改意见、批准、放弃。生产代码不构造它；构造点只在测试与测试辅助函数中（`agent_view/mod.rs:1784-1803`；`links.rs:898`；`plan.rs:926,1331`） |
| 待处理交互 | `tui/crates/codegen/pi-acp-lib/src/extensions/pending_interaction.rs:20-28` | `PendingKind::PlanApproval` 仍存在 |
| 提问视图 | `pi-pager/src/views/question_view.rs`（3397 行） | 对应 `x.ai/ask_user_question`，同样休眠 |
| 其他 | `pi-pager/src/tips/plan_nudge.rs`；`pi-pager-minimal/src/plan.rs` | 提示与精简界面的残留 |

### 6.3 agent 侧现状

- pi-rust 处理 `session/set_mode`，但只接受 `ask`、`auto`（`agent.rs:359-363,1390-1414`）。`plan` 返回 `invalid_params`，原因 `unknown mode`。
- pi-rust 把模式作为配置项 `mode`（类别 `mode`）发布（`agent.rs:814-832`）。
- Python 也处理 `session/set_mode`，同样只接受 `ask`、`auto`（`packages/pi-agent-cli/pi_agent_cli/agent.py:754-761`；`permission_modes.py:33-36`）。
- Auto 设计文档的事实 F4（"set_mode 没有处理器"）已经过时。
- ACP v2 去掉了 `modes`、`session/set_mode`、`current_mode_update`，只保留类别为 `mode` 的配置项（Auto 设计文档事实 F16，第 50 行）。
- 两个引擎的权限门：pi-rust 在 `agent.rs:3153-3205`（`gate_call`）；Python 在 harness 的 `check_tool_call`（Auto 设计文档事实 F10）。

### 6.4 冲突：PDD 的"计划阶段"不是只读的

`pdd-plan` 在计划阶段做这些事：

1. 在目标模块写新函数的签名与契约。函数体为空或是"计划桩"（`pdd-plan/SKILL.md:150-158`）。Verus 的桩是 `external_body`（`verus/SKILL.md:165`）。
2. 运行后端检查：契约要能类型检查，SPOT 要成立，反例要被拒绝（`pdd-plan/SKILL.md:209-213`）。
3. 运行 `mutate` 与 `spec-quality`（同上）。
4. 需要时用 `pdd-setup` 安装后端，"inline and without asking"（`pdd-kit-manual/SKILL.md:70-73`）。
5. 启动两个审阅者，每个审阅者自己运行检查器（`pdd-plan/SKILL.md:217-235`）。
6. `Status: ready to prove` 的条件：`pdd-kit tool plan check` 通过、两名审阅者同一轮批准、每个不变量都有形式规范或模型以及测试（`pdd-plan/SKILL.md:255-257`）。

"plan only" 请求只改文档，不装工具，不改源码（`pdd-plan/SKILL.md:26-27`；`create-plan-artifact/SKILL.md:52-53`）。所以 "plan only" 的计划达不到第 6 条。它无法进入 `ready to prove`。

### 6.5 三个选项与推荐

| 选项 | 内容 | 能否到达 `ready to prove` | 安全 | 结论 |
|---|---|---|---|---|
| A 只允许写契约 | 计划模式下允许编辑源码，但只允许加契约 | 能 | 机械判断"只加契约"很难；需要按语言解析 | 不推荐作为唯一手段 |
| B 强制 "plan only" | 计划模式等于只读加文档 | 不能（§6.4） | 最安全 | 不推荐：断开 plan → prove 的流程 |
| C 写入白名单 + 契约编辑必问 + 批准时展示差异 | 见下 | 能 | 好：用户看到每次源码改动 | **推荐** |

方案 C 的规则（在权限门中，排在 `AlwaysApprove` 提前返回之前）：

1. 只读工具：放行。
2. `write`/`edit` 的目标在 `plans/`、`research/`、`.pdd-kit/` 下：放行。
3. `write`/`edit` 的目标是其他项目文件：总是询问。标题写明"Plan 模式：契约编辑"。即使在 Auto 或 always-approve 下也询问。
4. 项目外路径：询问（与 Auto 下限一致）。
5. `bash`：`pdd-kit tool` 的只读子命令（`backend`、`<后端> knowledge`、`plan check`、`progress *`、`<后端> report`、`<后端> trust`）走当前权限模式；`install`、`source`（会克隆）以及所有其他命令询问。
6. `task`：允许。子代理的每个调用照样经过同一个门（`task.rs:7-10`），所以继承 Plan 规则。
7. 批准请求中附上源码差异摘要（例如 `git diff --stat` 以及契约行）。用户批准计划时，同时批准契约改动。

### 6.6 Auto 模式与 PDD 命令的交互（实测）

用 `crates/zycode-safety` 的 `decide` 对 PDD 命令求值（`/tmp/autocheck/src/main.rs`）。项目目录 `/tmp/autoproj`。

| 命令 | 受信任项目 | 未受信任项目 |
|---|---|---|
| `pdd-kit tool plan check plans/...` | Judge（模型判断），`bash.not_proven` | 同左 |
| `pdd-kit tool progress record ...` | Judge | Judge |
| `pdd-kit tool backend ...`、`verus knowledge ...`、`verus mutate ...` | Judge | Judge |
| `pdd-kit tool verus install` | Judge（**不是**网络下限） | Judge |
| `"$HOME/.local/bin/pdd-kit" tool env` | ASK 下限，`path.outside_project` | 同左 |
| 技能推荐的内联环境加载 + `cargo-verus` | ASK 下限，`bash.hidden.subst` | 同左 |
| `cargo verus verify ...` | Judge | Judge |
| `cargo test` | Judge | ASK 下限，`bash.untrusted_project_code` |
| `write plans/__plan__.md`、`write .pdd-kit/state/progress.json`、`edit src/lib.rs` | 放行，`allow.edit.in_project` | 未测 |

`classifier = "rules"` 时，所有 Judge 都变成 ASK（`decide_rules_only`）。

结论：

- 不做环境桥时，每条 Verus 命令在 Auto 下都会询问。这是因为技能的内联写法含 `$(...)`、`eval` 和 `~` 路径。
- 做了环境桥并在提示中告知模型后，命令变成 `cargo verus verify`，进入模型判断层。效果未验证。
- `pdd-kit tool * install` 会下载工具，但 Auto 规则不认识它，只交给模型判断。模型可能放行下载。设计 Plan 规则时应把它列为必问。也可以考虑给 Auto 的网络规则加上这个模式（需用户决定）。
- Auto 放行的 `bash` 调用有 300 秒上限（`crates/zycode-acp/src/config.rs:191`）。后端安装或大证明可能超时。可调 `[auto] bash_timeout_seconds`。允许范围未验证。
- 按仓库规则，文档不能说 Auto 是沙箱（`AGENTS.md:91`）。

### 6.7 与 PDD 流程的映射

```text
用户进入 Plan 模式（Shift+Tab 或 /plan）
  → agent 设置 plan 标志，发送 current_mode_update{plan} 与 config_option_update
  → 系统提示加一行：当前是 Plan 模式，用 pdd-plan；不要实现函数体
pdd-plan 工作（方案 C 的规则生效）
  → 写 plans/<key>.md，首行 Status: draft → ready to prove
  → 模型调用新工具 request_plan_approval(key)
agent 读取 plans/<key>.md（从磁盘读，不收模型传入的文本）
  → 检查首行是否为 Status: ready to prove
  → 收集 ## Decisions 中的未答问题与假设
  → 发送标准 session/request_permission：
       工具调用内容 = 计划 Markdown + 源码差异摘要
       选项 = "Prove the plan"（allow_once）/"Request changes"（reject_once）/"Stay in plan mode"
       _meta = { "zycode/planApproval": { "key": "<key>", "openQuestions": [...] } }
用户点 "Prove the plan"
  → agent 清除 plan 标志，发送 current_mode_update
  → 工具结果写明："用户明确要求按记录的假设证明 plans/<key>.md"
  → 模型运行 pdd-kit tool progress record <key> approved，然后进入 pdd-prove
用户点 "Request changes"
  → zypi 的批准视图收集评论，作为下一条用户消息发送
```

设计要点：

- 批准必须来自用户的点击。`pdd-kit-manual/SKILL.md:109-111` 要求用户明确要求证明，并禁止 agent 替用户回答批准提示。
- 有未答问题时，对话框必须列出每个问题与假设，按钮文字写"按这些假设证明"。依据：`pdd-plan/SKILL.md:259-261`；`packages/core/docs/readable-plan.md:99`。
- 用标准 `session/request_permission`，而不是 `x.ai/exit_plan_mode`。原因：VS Code、Zed 不需改动就能显示；`zypi` 的入口过滤不必放开。
- `zypi` 识别 `_meta["zycode/planApproval"]` 后，把请求交给休眠的 `PlanApprovalViewState`，而不是普通权限视图。
- 新的 `_meta` 键与模式 id 不是标准 ACP。按规则要登记到 `docs/specs/2026-11-05-acp-extension-registry.md`（`AGENTS.md:90`）。
- ACP 的 `ToolKind` 是否有 `switch_mode` 可用于此请求：未验证。

### 6.8 各端需要新增的内容

| 位置 | 新增内容 |
|---|---|
| pi-rust `crates/zycode-acp/src/agent.rs` | 会话 `plan` 标志；`set_mode` 接受 `plan` 与 `default`（`default` = 退出 Plan，保留权限模式）；发送 `current_mode_update`；配置项增加 Plan（或单独的 `plan` 配置项）；`gate_call` 中加入 §6.5 规则；`request_plan_approval` 工具 |
| pi-rust `system_prompt.rs` | Plan 模式提示行 |
| Python `pi_agent_cli/agent.py`、`permission_modes.py` | 同样的模式处理与通知 |
| Python harness `check_tool_call` 钩子 | 同样的门规则 |
| `zypi` `agent_modes.rs` | `PLAN = true`；更新对应测试 |
| `zypi` 权限请求处理 | 识别 `_meta["zycode/planApproval"]`，打开 `PlanApprovalViewState`，把结果映射到选项 id |
| `zypi` `dispatch/modes.rs` | 关闭 Plan 时发送 `default`（已有）；确认逻辑改为也读 `config_option_update` |
| 测试脚本 | `scripts/tui_pty/mode_probe.py`（Auto 设计文档 §4.3 第 4 条同类改动） |
| 文档 | D10、决策 7、`AGENTS.md` 模式说明、README "Status"、ACP 扩展登记 |

---

## 7. 问题 5：子代理审阅者与对手

### 7.1 PDD 的要求

- 计划阶段要两个审阅者，证明阶段要两个对手（`pdd-plan/SKILL.md:217-235`；`pdd-prove/SKILL.md:95-127`）。
- 有子代理就用子代理。否则用另一个会话，或请用户开一个（同上）。
- 两个模型家族都不能是作者的家族。同一家族的两个版本不算独立（`pdd-kit-manual/SKILL.md:115-125`）。
- 达不到独立要求时，要报告"没有审阅"（同上）。

### 7.2 zycode 的 `task` 工具

- 参数：`description`、`prompt`、`agent?`、`tier?`、`isolation?`（`crates/zycode-acp/src/task.rs:56-66`）。
- 子代理没有对话历史。它只拿到 `prompt`（`task.rs:3-10`）。这符合 PDD "never your conclusions" 的要求。
- 子代理的每个工具调用都经过会话的权限门（同上）。
- 深度为 1：子代理没有 `task` 和 `workflow`（`docs/specs/2026-12-18-multi-agent-design.md` §5.2）。
- 子代理定义：`<home>/agents/*.md`（总是加载）；`<项目>/.pi-python/agents/*.md`（仅受信任项目）（`crates/zycode-acp/src/agents.rs:1-16`）。
- `task` 不声明注解。所以在 ask 与 Auto 下每次调用都询问（`task.rs:18-21`）。设计文档的 D2 尚未决定（multi-agent 设计 §11）。
- pi-rust 的 `task` 在未发布版本中（`CHANGELOG.md` Unreleased；`README.md:222` 说 "`task` and `advisor` ... are in the next release"）。

### 7.3 "不同模型家族"的限制

- 子代理只能用会话的 provider（规则 R3；`task.rs:220-230`）。
- 模型 id 按第一个 `/` 切分为 provider 与名称（`task.rs:189-193`）。
- 因此，如果会话 provider 是一个聚合网关，可以写 `<网关 provider>/<家族>/<模型>`。切分后 provider 是网关，名称是 `<家族>/<模型>`。这满足"不同家族"。这一点由代码推出，未用真实网关验证。
- 子代理沿用父模型的 `api` 风格（`task.rs:204`）。所以网关必须用同一种 API。
- 如果会话 provider 只服务一个家族，就无法满足 PDD 的独立要求。这时 PDD 会报告"没有审阅"。
- `advisor` 工具不能代替审阅者：它没有工具，不能运行检查器（CHANGELOG 中 `advisor` 一条）。

### 7.4 建议的子代理定义（示例）

文件 `~/.zycode/agents/pdd-reviewer-a.md`：

```markdown
---
name: pdd-reviewer-a
description: Independent PDD spec reviewer. Runs the checker itself.
tools: [read, grep, find, ls, bash]
model: <会话 provider>/<家族 A>/<模型>
---
You review a formal spec against the stated intent. Run the checker yourself.
Approve, or report findings with command, exit code and output.
Do not edit files.
```

再写 `pdd-reviewer-b`（家族 B）。对手可用同样格式。`tools` 列表只能删减工具（`agents.rs:13-14`）。注意：`bash` 仍能写文件。"不编辑文件"只是提示词约束。

---

## 8. 问题 6：风险与未决问题

| 风险 | 说明 | 证据 |
|---|---|---|
| D10 冲突 | Plan 模式与用户的已定决策冲突 | §6.1 |
| PDD Kit 变化快 | 0.0.1（2026-12-13）到 0.0.14（2026-12-20），8 天内 15 个发布条目（含一个 rc）；README 声明可能大幅变化 | `CHANGELOG.md` 的 `## [0.0.x]` 标题；`README.md` "Project status" |
| PDD 文档自相矛盾 | ADR 与代码对 Amp 的描述不同；Pi 扩展有旧注释 | §2.2 |
| Node.js | `pdd-kit` 需要 Node `^22.18.0 \|\| >=24.3.0`，且 `node` 必须在 `PATH` 的绝对目录中 | `package.json`；`install.sh:458-476` |
| glibc | Linux 上证明 Rust 需要 glibc ≥ 2.38；musl 没有 Rust、C、C#、Lean 的证明工具 | `docs/getting-started/installation.md:35-36` |
| Windows | zycode 的 `bash` 在 Windows 上是 Git Bash（CHANGELOG `post_edit_checks` 一条）。PDD 技能对 Windows 给 PowerShell 写法和 `%LOCALAPPDATA%\pdd-kit\bin\pdd-kit.cmd` 路径。会话环境钩子在 Windows 上被 PDD 跳过。组合效果未验证 | `pdd-setup/SKILL.md:82-86`；`agent-integrations.md:44` |
| `zypi` 无 MCP | `ast_grep` 与 `pldb` 在 `zypi` 中不可用 | §5.3 |
| Python 延迟 MCP | 默认 `defer_mcp = true` | `config.py:255` |
| pi-rust 无 `disabled` | 只能逐个列技能目录 | §3.3 |
| 提示词成本 | 全部 23 个技能占约 12 KB 的 `<available_skills>` | §3.2 |
| Auto 与下载 | `pdd-kit tool * install` 只到模型判断层 | §6.6 |
| Auto 超时 | 300 秒上限 | §6.6 |
| 子代理家族 | 单家族 provider 无法满足独立审阅 | §7.3 |
| 进程级环境 | 环境桥若用 `zycode_core::env::force`，守护进程中多项目会话会互相影响 | §4.3 |
| 许可证 | zycode 与 PDD Kit 都是 MIT。23 个技能中 9 个是 Apache-2.0（F*/Pulse 相关与 `lean-mwe`、`lean-proof`、`specreview`）。如果 zycode 复制技能进仓库，要保留许可证与 NOTICE。PDD 下载的工具中有 LGPL-2.1（OCaml、libiconv）与 GPL-2.0 带 Classpath 例外（Temurin JRE）；zycode 不打包它们就不受影响 | `LICENSE`；`pdd-kit/LICENSE.md`；`THIRD_PARTY_NOTICES.md`；`grep '^license:'` 结果 |
| 维护成本 | 不复制技能，只引用安装目录，则 PDD 更新（`pdd-kit update`）不需要 zycode 发版。原生桥只依赖 `pdd-kit mcp` 与 `tool env` 两个接口 | 建议 |

有帮助的文档：

- PDD 的"添加 agent 集成"步骤（`docs/agent-guides/agent-integrations.md:177-370`）。要先开 issue（第 179 行）。
- zycode 的 ACP 扩展登记规则与不变量 8、9（`AGENTS.md:57-58,90`）。
- multi-agent 设计的 M3（规划模型与执行模型）提到"plan mode on the planner"（`docs/specs/2026-12-18-multi-agent-design.md:195-197`）。它是"仅在有数据时"做的阶段。

需要用户回答的问题：

1. 是否重新决定 D10？
2. 是否允许 `agent.toml` 新增 `[pdd_kit]` 表（agent 自己启动的 MCP 服务器）？这与"MCP 无配置文件"的决定有关。
3. 是否让 `zypi` 转发 MCP 服务器？
4. multi-agent 设计的 D2（`task` 的注解）怎么定？它决定审阅者带来多少次询问。
5. 是否把 `pdd-kit tool * install` 加入 Auto 的网络下限？

---

## 9. 问题 7：分阶段计划

### P0：零代码试用（约半天，不改 zycode 代码）

本机试用的逐步手册与记录表见 [2026-12-20-pdd-kit-trial-guide.md](2026-12-20-pdd-kit-trial-guide.md)（按 PDD Kit 0.0.14 与 zycode 1.8.0 核对）。

1. 按 §3.5 步骤 A、B 配置。
2. 先在 `zypi` + pi-rust 上做 §9.5 的端到端试验。
3. 再在 VS Code 上配置 `zycode.mcpServers`，重复试验，看 `ast_grep` 是否被调用。
4. 可选：在 `docs/` 下写一页使用说明（只改文档）。
5. 记录每次 Auto 询问的原因，用于 P1 的决定。

### P1a：pi-rust 的 PDD 桥（中等，估计 300–500 行加测试）

| 文件 | 改动 |
|---|---|
| `crates/zycode-acp/src/config.rs` | 解析 `[pdd_kit] enabled`、`command`（默认 `~/.local/bin/pdd-kit`），只读 home 文件；坏值写入 notes |
| 新文件 `crates/zycode-acp/src/pdd_kit.rs` | 会话绑定时：运行 `<command> tool env --shell sh`（项目目录，超时 30 秒）；解析 `export` 行；写入环境覆盖层；构造 `pdd-kit mcp` 与 `pldb` 的服务器项 |
| `crates/zycode-acp/src/agent.rs`（约 975–985 行） | 把 PDD 服务器并入 `Manager::new` 的列表 |
| `crates/zycode-mcp/src/names.rs` 或新包装 | 把 `mcp__pdd-kit__ast_grep` 以裸名 `ast_grep` 暴露（可选） |
| `crates/zycode-acp/src/system_prompt.rs` | 环境已加载时加一行提示 |
| `CHANGELOG.md` | 记录 |

测试：

- `config.rs` 单元测试：键、坏值、项目文件中的 `[pdd_kit]` 被忽略（不变量 9）。
- `pdd_kit.rs` 单元测试：解析 `tool env` 输出（含引号与空格）。
- `crates/zycode-acp/tests/` 新 stdio 测试：用一个假的 `pdd-kit` 脚本（复用 `crates/zycode-mcp/src/bin/test_server.rs` 的做法）提供 `ast_grep`，断言工具出现、注解为只读、调用以会话 cwd 解析相对路径。
- Auto 测试：环境桥打开后，`cargo verus verify` 不再落入 `bash.hidden.subst`。

### P1b：Python 扩展（小，估计 150–300 行）

- 位置二选一：新包 `packages/pi-pdd-kit`（入口点组 `pi_agent.extensions`），或先做用户扩展 `~/.zycode/extensions/pdd_kit.py`（`loader.py:1-17`）。
- `register_tool(ToolDefinition(name="ast_grep", parameters=<§5.1 的 schema>, annotations=只读, ...))`，执行时通过 `mcp` SDK 的 stdio 客户端调用 `pdd-kit mcp`。
- `on("session_start", ...)`：运行 `pdd-kit tool env --shell sh`，更新 `os.environ`。
- 测试：假服务器；`session_start` 后 `bash` 子进程看到新 `PATH`；`ast_grep` 在 ask 模式下不询问。

### P2：Plan 模式（大，估计 1500–2500 行，两个引擎加 `zypi`；前提是 D10 改变）

1. 先改文档中的决定（D10、决策 7），由用户确认。
2. pi-rust：§6.8 中 agent 的各项。门规则做成表驱动，便于测试。
3. Python：同样的各项，保持两个引擎一致（仓库有"两个引擎相同文本"的惯例，例如 `system_prompt.rs` 中的对照测试）。
4. `zypi`：`PLAN = true`；把带 `_meta["zycode/planApproval"]` 的权限请求送到 `PlanApprovalViewState`。
5. ACP 扩展登记。

测试：

- 门规则矩阵：模式（ask/auto/always-approve）× Plan 开关 × 工具（read、write 到 `plans/`、edit 源码、bash 白名单、bash 安装、task 子代理调用）。
- stdio 测试：`session/set_mode plan` → `current_mode_update`；`request_plan_approval` → `session/request_permission` 内容含计划首行；批准后模式退出。
- 拒绝测试：首行不是 `Status: ready to prove` 时工具报错，不发批准请求。
- `zypi` 测试：现有 `agent_view/plan.rs` 测试改为从权限请求进入；`agent_modes.rs` 测试更新。
- 变异检查：去掉"契约编辑必问"后，至少一个测试失败（仓库已有类似做法，见 CHANGELOG `post_edit_checks`）。

### P3（可选）：向 PDD Kit 上游提交 zycode 适配器

- 在 `apps/zycode/` 放一个最小适配器；`pdd-kit setup --agents zycode` 写 `agent.toml` 的 `[skills] paths`。
- 需要先在 PDD Kit 开 issue（`agent-integrations.md:179`）。
- 好处：`pdd-kit update` 与 `uninstall` 也管理 zycode。风险：上游变化快。

### 9.5 第一次端到端试验（未验证）

目标：用 zycode 证明一个小的纯 Rust 函数。

前提：Linux，glibc ≥ 2.38，Node 满足要求，`rustup` 可用。本调研环境的 glibc 是 2.39（`ldd --version`）。但没有在这里运行 Verus。

1. 完成 §3.5 步骤 A、B。
2. 创建项目：

```bash
cargo new --lib midpoint && cd midpoint && git init && git add -A && git commit -m init
```

3. 在 `src/lib.rs` 写：

```rust
pub fn midpoint(a: u32, b: u32) -> u32 {
    a + (b - a) / 2
}
```

4. 在项目目录启动 `zypi`。信任该项目（否则 Auto 会询问 `cargo test`）。
5. 输入：

```text
Prove that midpoint(a, b), for a <= b, returns a value r with a <= r <= b and never overflows. Work inline.
```

6. 预期行为（来自技能文本，不是观察结果）：
   - `pdd-kit-manual` 选择内联路径：一个纯函数，小且低风险（`pdd-kit-manual/SKILL.md:57`）。
   - `pdd-setup` 安装固定版本的 Verus（ask 模式下会询问；Auto 下由模型判断）。
   - `verus` 技能把函数放入 `verus!`，写 `requires a <= b` 与 `ensures`，加 `pdd_spot` 测试与 `pdd_refute` 反例（`verus/SKILL.md:120-150`）。
   - 运行固定版本的 `cargo-verus verus verify`，退出码 0。
   - 报告区分 proven、tested、trusted。
7. 人工核对：
   - `cargo test` 通过。
   - 在加载 PDD 环境的 shell 中重跑 `cargo-verus verus verify`，退出码 0。
   - 代码中没有 `assume`、`admit`；如有 `external_body`，上方有 `// TRUSTED:` 注释。
   - `pdd-kit tool progress show --format checklist` 显示 `quick.done`。
8. 记录：询问次数与原因、技能是否被自动选中、`ast_grep` 是否被调用（VS Code 版本）。

---

## 10. 未验证事项清单

1. 真实 PDD Kit 安装后的目录布局（`~/.pdd-kit/app/apps/skills/core` 由归档规则推出）。
2. 任何 `pdd-kit` 命令的实际输出，包括 `tool env` 与 `mcp`。
3. `pdd-kit mcp` 与 zycode MCP 客户端的真实握手；工具名 `mcp__pdd-kit__ast_grep` 是否被模型当作技能中的 `ast_grep`。
4. Python MCP 客户端是否不声明 roots 能力。
5. `[codemode] defer_mcp = false` 对 `ast_grep` 可见性的实际效果。
6. 启动 `zypi` 前 `eval "$(pdd-kit tool env)"` 能否让子进程用上固定版本的 Verus。
7. Auto 模型判断层对 `pdd-kit tool verus install` 等命令的实际裁决（只测了规则层）。
8. `[auto] bash_timeout_seconds` 的允许范围。
9. 聚合网关下用 `<网关>/<家族>/<模型>` 选不同家族子代理的真实效果。
10. ACP `ToolKind` 是否有 `switch_mode`。
11. Windows 与 macOS 上的全部步骤。
12. §9.5 的端到端试验本身；任何真实模型的行为。
13. P1、P2 的代码量估计（只是估计）。
14. Rust 加载器测试使用的是 `skills.rs` 的复制品，不是在 zycode 工作区中编译的原文件。复制内容逐行相同，但构建环境不同。
15. 目录内符号链接的行为只在 Rust 复制品上测过，没有在 Python 上测。

---

## 附录：本调研留下的脚本

下表的脚本只存在于调研环境中，没有提交到本仓库。要复现 §1.2 的检查，需要按 §1.2 的"方法"一列重新写这些脚本。

| 路径 | 作用 |
|---|---|
| `/tmp/skillcheck/src/skills.rs`、`/tmp/skillcheck/src/main.rs` | zycode Rust 技能加载器复制品与驱动程序 |
| `/tmp/scripts/pyskillcheck.py` | 调用 zycode Python 加载器（用 `/tmp/pyskill/bin/python -I` 运行） |
| `/tmp/autocheck/src/main.rs` | 调用 zycode Auto 规则，对 PDD 命令分类 |

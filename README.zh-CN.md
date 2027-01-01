# zycode

[English](README.md) | 简体中文

[![CI](https://github.com/zy1233/zycode/actions/workflows/ci.yml/badge.svg)](https://github.com/zy1233/zycode/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/pi-agent-cli-lc)](https://pypi.org/project/pi-agent-cli-lc/)
[![Python](https://img.shields.io/pypi/pyversions/pi-agent-cli-lc)](https://pypi.org/project/pi-agent-cli-lc/)
[![crates.io](https://img.shields.io/crates/v/zycode-pi)](https://crates.io/crates/zycode-pi)
[![License](https://img.shields.io/pypi/l/pi-agent-cli-lc)](https://github.com/zy1233/zycode/blob/main/LICENSE)

**zycode** 是一个面向终端与编辑器的开源编程智能体（Coding Agent）。它通过 stdio 使用标准的 [Agent Client Protocol (ACP)](https://agentclientprotocol.com) 协议，可在终端界面（`zypi`）、VS Code（`zycode.zycode`）、Zed 或无界面命令行（`-p`）中运行。它有两个智能体引擎：模块化的 Python 智能体运行时，以及 Rust 智能体 `pi-rust`（在 crates.io 上名为 [`zycode-pi`](https://crates.io/crates/zycode-pi)）。从 1.6.0 起，`zypi` 默认使用 `pi-rust`；从 1.11.0 起，桌面应用也默认使用它。

官网：[zycode.dev/zh/](https://zycode.dev/zh/)（[English](https://zycode.dev)）

[![播放 30 秒的 zycode 介绍视频](docs/assets/zycode-intro-zh-poster.png)](docs/assets/zycode-intro-zh.mp4)

视频是示意动画，不是录屏。画面展示的是默认的 `ask` 模式。

> 非官方项目：本仓库与官方 [pi](https://github.com/earendil-works/pi) 项目及其维护者没有任何隶属关系，也未获其认可或维护。本项目与各 AI 模型厂商（例如 OpenAI、Anthropic、Google、DeepSeek、xAI、月之暗面、阿里云）同样无关：没有隶属、认可或赞助关系。文中的模型名称和公司名称只用来说明可以连接哪些模型，其权利归各自所有者。

## 架构概览

```text
  zypi（Rust 终端界面） / VS Code（zycode.zycode） / Zed 及其他 ACP 客户端
                                  │
                           经 stdio 的 ACP
                                  ▼
             zycode-agent / pi-agent-cli-lc（ACP 与无界面 CLI）
                                  │
                                  ▼
             pi-agent-harness-lc（会话、上下文压缩、技能）
                                  │
                                  ▼
             pi-agent-core-lc（智能体循环、事件协议、编程工具）
                                  │
                                  ▼
             LangChain StreamFn 适配层（OpenAI / Anthropic / DeepSeek / 兼容网关）
```

- **客户端**：
  - `zypi`（`tui/`）：全屏 Rust 终端界面，基于 [grok-build](https://github.com/xai-org/grok-build)（Apache-2.0）分支维护，已移除全部 `x.ai/*` 厂商私有扩展。`zypi` 本身不含模型客户端、工具执行器与 MCP 客户端，只通过 ACP 与智能体通信。
  - `zycode.zycode`（[`vscode/`](vscode/README.md)）：VS Code / Open VSX 扩展，提供侧边聊天视图，并已内置 `zycode-agent` 可执行文件。
  - 任意支持 ACP 的编辑器或客户端（例如 [Zed](#在-zed-中使用自定义智能体) 或 [DeepSeek Harness](docs/DEEPSEEK-HARNESS.md)）。
- **编程智能体（`pi-agent-cli-lc`）**（[`packages/pi-agent-cli/`](packages/pi-agent-cli/README.md)）：标准 ACP stdio 智能体与无界面 `-p` 命令行工具，同时打包为独立二进制 `zycode-agent`。
- **扩展包**：按需安装的 Python 扩展，包括联网搜索与抓取（[`pi-web-access-py`](packages/pi-web-access/README.md)）、目标规划（[`pi-goal-x-py`](packages/pi-goal-x/README.md)）、子智能体工作流编排与单任务 `task` 工具（[`pi-dynamic-workflows-py`](packages/pi-dynamic-workflows/README.md)）、代码模式（[`pi-codemode-py`](packages/pi-codemode/README.md)）、编辑器 MCP 桥接（[`pi-mcp-py`](packages/pi-mcp/README.md)）和桌面计算机操作（[`pi-computer-use-py`](packages/pi-computer-use/README.md)）。
- **底层 Python SDK**：忠实移植自 `pi-agent-core` 的轻量核心，LangChain 仅作为 `StreamFn` 边界适配层使用。完整底层文档已拆分至对应目录：
  - [`pi_agent_core/README.md`](pi_agent_core/README.md)：核心 Agent Loop、事件协议、LangChain / MCP 工具适配、结构化输出、护栏钩子、内置编程工具与 pi 概念映射。
  - [`packages/pi-agent-harness/README.md`](packages/pi-agent-harness/README.md)：`AgentHarness`、树状会话存储、上下文压缩、自定义消息、技能模板与 `LocalExecutionEnv`。

## 组件状态

| 组件 | 状态 | 发布渠道 |
|------|------|----------|
| `zypi`（Rust 终端界面） | **稳定** | [GitHub Releases](https://github.com/zy1233/zycode/releases)（Linux x86_64 与 aarch64、macOS arm64；Windows x86_64 从 1.3.0 起：CI 已构建并跑过单元测试；1.7.0 前，项目负责人在 Windows 10 上做了[手工检查清单](docs/specs/2026-12-16-phase3-windows-manual-checklist.md)，有两个已知问题；自 1.6.0 起，交互会话默认运行 `pi-rust`，`ZYCODE_ENGINE=python` 运行 Python 版 agent；自 1.7.0 起，`pi-rust` 在 `zypi` 进程内运行） |
| `zycode.zycode`（VS Code 扩展） | **稳定** | [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=zycode.zycode) 与 [Open VSX](https://open-vsx.org/extension/zycode/zycode)（五个平台；项目所有者已在 Windows 上测试 1.0.0 安装与 0.1.0→1.0.0 更新（2026-11-12），并于 2026-11-17 在 Windows 上用真实模型实测 1.4.0 的 `max` 思考等级与 Context 行；Windows 其余流程、macOS 与 Linux 真实 VS Code 环境尚未验证） |
| `pi-agent-cli-lc` | **稳定** | [PyPI](https://pypi.org/project/pi-agent-cli-lc/) |
| `pi-agent-core-lc` | **稳定** | [PyPI](https://pypi.org/project/pi-agent-core-lc/) |
| `pi-agent-harness-lc` | **稳定** | [PyPI](https://pypi.org/project/pi-agent-harness-lc/) |
| `pi-web-access-py` | **稳定** | [PyPI](https://pypi.org/project/pi-web-access-py/) |
| `pi-goal-x-py` | **稳定** | [PyPI](https://pypi.org/project/pi-goal-x-py/) |
| `pi-dynamic-workflows-py` | **稳定** | [PyPI](https://pypi.org/project/pi-dynamic-workflows-py/) |
| `pi-mcp-py` | **稳定** | [PyPI](https://pypi.org/project/pi-mcp-py/)（自 0.6.0 起） |
| `pi-codemode-py` | **稳定** | [PyPI](https://pypi.org/project/pi-codemode-py/)（自 1.1.0 起） |
| `pi-computer-use-py` | **Alpha** | [PyPI](https://pypi.org/project/pi-computer-use-py/)（自 1.4.0 起；可选的 `cua-driver` 桌面自动化，默认关闭；macOS、Windows 与 Linux 上针对真实 `cua-driver` 的实机 GUI 自动化尚未验收） |
| `pi-chat-gateway-py`（`zycode-chat`） | **Alpha** | [PyPI](https://pypi.org/project/pi-chat-gateway-py/)（自 1.3.0 起；飞书 / Lark、Slack 与企业微信；Slack 尚未在真实的工作区中运行过；企业微信的连接与卡片显示在真实租户上试过，Windows；自 1.6.0 起，`chat.toml` 里写 `backend = "daemon"` 时，会话经 `zycode-daemon` 运行，只在 Linux 上测过，没有用真实租户与真实 agent） |
| `zycode` 桌面应用（含 `zycode-daemon`） | **Alpha** | [zycode.dev](https://zycode.dev/zh/#apps)（`dl.zycode.dev`，最新版）· [GitHub Releases](https://github.com/zy1233/zycode/releases)（自 1.3.0 起：Linux x86_64、macOS arm64、Windows x86_64 安装程序；未签名；中日韩输入法尚未在真实桌面上验收） |
| `zycode-daemon` | **Alpha** | [GitHub Releases](https://github.com/zy1233/zycode/releases)（自 1.3.0 起：Linux x86_64 与 aarch64、macOS arm64、Windows x86_64；自 1.4.0 起增加 macOS x86_64 与可选的 VS Code Agents 窗口 AHP 端点） |
| `pi-rust`（Rust 版 ACP 智能体） | **Alpha** | [GitHub Releases](https://github.com/zy1233/zycode/releases) · [crates.io](https://crates.io/crates/zycode-pi)（`zycode-pi`，自 1.5.0 起）（自 1.3.0 起：Linux x86_64 与 aarch64、macOS arm64、Windows x86_64；自 1.4.0 起增加 macOS x86_64；自 1.5.0 起有 Auto 模式、技能、MCP、`web_search`、`fetch_url` 与 `/goal`，只在 Linux 上验证；暂无 `workflow`；1.12.0 之后有 `codemode`；自 1.6.0 起是 `zypi` 的默认引擎；自 1.11.0 起也是桌面应用的默认引擎，并可在 VS Code 扩展的设置里选用） |

## 核心特性

- **标准 ACP 编程智能体与无界面 CLI（`pi-agent-cli-lc`）**
  - 通过 stdio 提供标准 ACP 协议接口，可直接接入 `zypi`、VS Code、Zed 及其他 ACP 客户端，无厂商私有扩展。
  - 无界面单次运行模式（`python -m pi_agent_cli -p "提示词"`），适用于脚本与 CI；模型调用失败时向 stderr 输出 `error: <原因>` 并以状态码 1 退出。
  - 首次运行交互式向导（`--setup` 或 `zypi --setup`），将模型配置写入 `~/.zycode/agent.toml`，API 密钥独立保存于 `~/.zycode/local.env`（不写入 TOML）。
  - 主目录（配置、会话、扩展、工作流）：先看 `$ZYCODE_HOME`，再看 `$PI_HOME`；两者都未设置时，`~/.zycode` 存在就用它，否则 `~/.pi-python` 存在就用它（已有安装保留原目录），否则用 `~/.zycode`。`zycode migrate-home`（可先加 `--dry-run` 查看清单）把 `~/.pi-python` 复制到 `~/.zycode`，旧目录保留作备份。本 README 中的 `~/.zycode` 均指主目录。
  - 支持 `/new`、`/resume`、`/quit` 会话管理、`@` 目录浏览、上下文压缩以及 `/model` 模型切换。
  - 与 pi 对齐的系统提示词引擎：支持工具说明注入、`AGENTS.md` / `CLAUDE.md` 项目上下文文件、`<available_skills>`，以及可选的 `<git_status>` 快照（仅在受信任项目中启用；可通过 `--no-git-context` 或 `[git] enabled = false` 关闭）。
- **全屏终端界面（`zypi`）**
  - Rust 编写的交互式 TUI，支持会话历史、Markdown 渲染、Mermaid 图表以及 Shift+Tab 切换权限模式。
  - 提供独立压缩包（`zycode-<target>-<version>.tar.gz`），同时打包 `zypi` 与 `zycode-agent`，无需预先安装 Python；自 1.6.0 起还包含 `pi-rust`。
  - 引擎：自 1.6.0 起，交互会话默认运行 Rust 版智能体 `pi-rust`（项目负责人 2026-12-11 的决定）。`ZYCODE_ENGINE=python`，或在 `agent.toml` 的 `[agent]` 里写 `engine = "python"`，运行 Python 版 agent；`pi-rust` 没有 `workflow` 与 Python 扩展；它的 `codemode`（1.12.0 之后，默认打开，用 `/codemode off` 关闭）运行 JavaScript，不是 Python。`zypi -p` 与 `zypi --setup` 始终运行 Python 版 agent。自 1.7.0 起，`pi-rust` 在 `zypi` 进程内运行；设 `ZYCODE_AGENT_TRANSPORT=acp`，或在 `[agent]` 里写 `transport = "acp"`，则像 1.6.0 一样经 ACP 启动 `pi-rust` 程序。见 [Where the agent comes from](tui/crates/codegen/pi-pager/docs/user-guide/01-getting-started.md#where-the-agent-comes-from)。
  - 详见 [TUI 与编程智能体指南](docs/TUI-AND-CODE-AGENT.md)。
- **VS Code 扩展（`zycode.zycode`）**
  - 内置聊天视图、非只读工具审批卡片、`write`/`edit` 的 **Show diff** 差异预览、**Past chats** 历史会话列表、新手引导、权限模式菜单（**Ask** / **Auto** / **Always approve**）、**Thinking** 思考等级菜单，以及 **Context** 上下文用量条（在 `agent.toml` 中设置 `context_window` 后显示）。
  - 支持可选的 VS Code Agents 窗口预览（`zycode.agentsWindow.enabled`，默认关闭，自 `1.18.0` 起内置 `zycode-daemon`）与可选的计算机操作设置（`zycode.computerUse.*`，默认关闭）。
  - 覆盖五个平台并内置 `zycode-agent`，详见 [`vscode/README.md`](vscode/README.md)。
- **内置编程工具与 Python 扩展**
  - 内置七个编程工具：`read`、`edit`、`write`、`bash`、`grep`、`find`、`ls`，具备与 pi 一致的截断策略与分页提示（详见 [`pi_agent_core/README.md`](pi_agent_core/README.md#built-in-coding-tools)）。
  - 可选扩展：联网搜索与抓取（`pi-web-access-py`）、目标规划（`pi-goal-x-py`）、子进程隔离工作流与单任务 `task` 工具（`pi-dynamic-workflows-py`）、代码模式与延迟工具发现（`pi-codemode-py`）、MCP 桥接（`pi-mcp-py`，连接 ACP 客户端传入的 `stdio`/`http`/`sse` 服务器，工具名统一为 `mcp__<server>__<tool>`），以及桌面计算机操作（`pi-computer-use-py`，alpha，基于 `cua-driver`，默认关闭）。
  - 加载失败的扩展会被跳过并在会话启动时向用户报告，不会静默消失。
  - **macOS 上的 `workflow` 限制：** 脚本子进程在 macOS 上没有内核级内存与进程数上限（CI 在 `macos-15` 与 `macos-15-intel` 上实测确认），仅依赖进程内审计钩子；Linux 与 Windows 具备内核限制。在 macOS 上请保持 `ask` 模式（`auto` 同样会在每次 `workflow` 调用前询问）。详见 [`packages/pi-dynamic-workflows/README.md#macos-weaker-limits`](packages/pi-dynamic-workflows/README.md#macos-weaker-limits)。
- **三种权限模式（`ask`、`auto`、`always-approve`）**
  - **`ask`（默认）：** 按声明授权——除非工具通过 `ToolAnnotations` 声明无害（如只读），否则执行前均会询问；未作声明的工具一律询问。
  - **`auto`：** 只读及规则明确允许范围内的操作自动放行，规则未决的 `bash` 命令交由模型步骤复核（失败闭环为 `ask`；设置 `[auto] classifier = "rules"` 可关闭模型步骤）。
  - **`always-approve`：** 跳过全部工具调用确认（无界面 `-p` 模式亦采用此策略）。
  - **Plan 模式（`plan`）** 叠加在这三种模式之上：agent 只读代码和写计划，你批准计划之后才写代码。用 `zypi` 的 `Shift+Tab`、VS Code 或桌面应用的模式菜单，或 `/plan` 打开；改动较大时，agent 也可以自己进入。它不是沙箱：你允许的 shell 命令仍然可以写文件。见 [`docs/specs/2026-12-23-plan-mode.md`](docs/specs/2026-12-23-plan-mode.md)。
  - **Auto 不是沙箱。** Auto 只约束调用写入或执行的内容，不约束调用读取或外发的内容（`read`、`grep`、`find`、`ls`、`fetch_url`、`web_search` 以及 `bash` 中的递归读取均不询问）。如需隔离边界，请使用沙箱（`zypi --sandbox`、容器或虚拟机）。
- **项目信任机制**
  - 项目自带的扩展（`<project>/.pi-python/extensions`）、保存的工作流（`<project>/.pi-python/workflows`）、`.pi/SYSTEM.md`、`.pi/APPEND_SYSTEM.md`、项目相对路径技能、`<git_status>` 快照（会在仓库中执行 `git`）以及 `workflow` 的 `isolation` worktree 仅在项目受信任后启用。
  - 交互式 ACP 客户端会按目录询问一次，并将受控文件的 SHA-256 指纹保存至 `~/.zycode/agent/trust.json`，文件变动时会重新询问。也可在 `~/.zycode/agent.toml` 中配置 `[extensions] trusted_projects`、`default_project_trust`（`ask` / `never` / `always`），或通过 `--trust-project-extensions` / `PI_TRUST_PROJECT_EXTENSIONS=1` 指定。无界面 `-p` 运行从不弹窗询问，但会遵循已保存的信任记录。

## 安装与使用

### 终端界面（`zypi`）

从 [GitHub Releases](https://github.com/zy1233/zycode/releases) 下载完整独立包（同时包含 `zypi` 与 `zycode-agent`，无需 Python），或单独下载 Linux（`x86_64`、`aarch64`）/ macOS（`arm64`）的 `zypi` 二进制：

```bash
# 方式一：完整独立包（内置 zypi 与 zycode-agent，无需安装 Python）
# 以下为 Linux x86_64 示例；其他平台为 zycode-linux-aarch64-1.12.0.tar.gz 与 zycode-darwin-aarch64-1.12.0.tar.gz。
curl -L -o zycode.tar.gz https://github.com/zy1233/zycode/releases/download/v1.12.0/zycode-linux-x86_64-1.12.0.tar.gz
sudo mkdir -p /usr/local/lib/zycode
sudo tar -xzf zycode.tar.gz -C /usr/local/lib/zycode
sudo ln -sf /usr/local/lib/zycode/zypi /usr/local/bin/zypi

# 在终端中配置模型与 API 密钥，随后启动：
zypi --setup
zypi
```

独立包文件名带有版本号，因此下载链接需使用具体 tag（`v1.12.0`），而非 `latest`。自 1.4.0 起，`zycode-agent` 改为单目录打包，必须与同目录下的 `_internal/` 放在一起（`zypi` 会跟随软链接找到旁边的 `zycode-agent`；请先删除旧版遗留的 `/usr/local/bin/zycode-agent`）。自 1.6.0 起，独立包还包含 `pi-rust`，交互式 `zypi` 默认运行它；自 1.7.0 起，`zypi` 在自己的进程内运行它，只有设了 `ZYCODE_AGENT_TRANSPORT=acp` 才启动 `pi-rust` 程序；`zypi -p` 与 `zypi --setup` 仍运行 `zycode-agent`。自 1.10.0 起，独立包还包含 `zycode-daemon`，`zypi attach` 会启动它；如果使用较早的独立包，请从同一个 Release 下载 `zycode-daemon-<平台>`，改名为 `zycode-daemon`，放在 `zypi` 旁边。

```bash
# 方式二：单独使用 zypi 二进制 + pip 安装的 Python 智能体
curl -L -o zypi https://github.com/zy1233/zycode/releases/latest/download/zypi-linux-x86_64
chmod +x zypi
sudo mv zypi /usr/local/bin/

# 指定安装了 pi-agent-cli-lc 的 Python 解释器：
export PI_PYTHON=python3
zypi --setup
```

设置了 `PI_PYTHON`（且没有设置 `ZYCODE_ENGINE` 或 `[agent].engine`）时，`zypi` 仍运行 Python 版 agent。没有设置时，1.6.0 起的 `zypi` 在自己旁边或 `PATH` 上找 `pi-rust`（`cargo binstall zycode-pi`）。

Windows x86_64（从 1.3.0 起）：从 [GitHub Releases](https://github.com/zy1233/zycode/releases) 下载 `zycode-windows-x86_64-<版本>.zip`，把 `zypi.exe`、`zycode-agent.exe`、`_internal/`（1.4.0 起）与 `pi-rust.exe`（1.6.0 起）解压到同一个文件夹，先运行 `zypi.exe --setup`，再运行 `zypi.exe`。CI 会在 Windows 上构建它并跑单元测试；还没有人在真实的 Windows 终端里用过它，遇到问题请反馈。1.2.0 没有 Windows 版 `zypi`：请从源码构建，或使用 WSL2。

也可从源码构建 `zypi`（需 Rust 工具链；Linux、macOS 与原生 Windows 上都能构建）：

```bash
cd tui && cargo build --profile release-dist -p pi-pager-bin
# 产物路径：target/release-dist/zypi
```

平台限制与详细配置（Linux 需 glibc 2.39+、未签名的 macOS 与 Windows 构建、WSL2 说明）见 [TUI 与编程智能体指南](docs/TUI-AND-CODE-AGENT.md) 和 [Windows 说明](docs/WINDOWS.md)。

### VS Code 扩展

扩展 `zycode.zycode`（[`vscode/README.md`](vscode/README.md)）将 zycode 集成到 VS Code 的聊天视图中，并自带智能体二进制，无需预先安装 Python 智能体。本扩展为非官方项目，与 pi、Microsoft 及各模型厂商均无隶属关系。聊天中的吉祥物头像是社区用 AI 工具创作并公开分享的插画，不是任何公司的标志。

- **VS Code：** 前往 [Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=zycode.zycode) 安装，或执行 `code --install-extension zycode.zycode`。
- **VSCodium / Open VSX：** 前往 [Open VSX](https://open-vsx.org/extension/zycode/zycode) 安装。
- **支持平台：** `linux-x64`、`linux-arm64`、`darwin-arm64`、`darwin-x64` 与 `win32-x64`。
- **当前限制：** 内置智能体未作代码签名，且仅包含 OpenAI 格式提供方（如需 Anthropic 或 DeepSeek 提供方，请安装 Python 版 `pi-agent-cli-lc` 并配置 `zycode.agentPath`）。项目所有者已在 Windows 上测试 1.0.0 安装与 0.1.0→1.0.0 更新（2026-11-12），并于 2026-11-17 在 Windows 上用真实模型实测 1.4.0（`max` 思考等级，以及在 `agent.toml` 中设置 `context_window` 后正常显示 Context 行）。Windows 其余流程、全部 macOS 流程以及 Linux 真实 VS Code 环境尚未验证。发布记录见 [`vscode/RELEASING.md`](vscode/RELEASING.md)。

### 在 Zed 中使用（自定义智能体）

由于智能体通过 stdio 提供标准 ACP 接口，可在 [Zed](https://zed.dev) 中将其配置为自定义智能体。先安装 [uv](https://docs.astral.sh/uv/)，然后在 Zed 的 `settings.json` 中添加：

```json
{
  "agent_servers": {
    "pi-python": {
      "type": "custom",
      "command": "uvx",
      "args": [
        "--from", "pi-agent-cli-lc",
        "--with", "pi-agent-core-lc[deepseek]",
        "pi-agent-cli"
      ],
      "env": {}
    }
  }
}
```

- `--with` 用于安装对应的 LangChain 模型提供方包（使用 OpenAI 或 Anthropic 时替换为 `[openai]` 或 `[anthropic]`）。
- 首次运行时，Zed 会提供“Set up model and API key”终端登录入口（执行 `--setup` 写入 `~/.zycode/agent.toml` 与 `~/.zycode/local.env`），也可在终端手动运行 `uvx --from pi-agent-cli-lc --with "pi-agent-core-lc[deepseek]" pi-agent-cli --setup`。（该终端登录流程已通过模拟 ACP 客户端验证，尚未在 Zed 本体中实测。）
- 手动配置可参考 [`packages/pi-agent-cli/agent.example.toml`](packages/pi-agent-cli/agent.example.toml)，API 密钥通过环境变量或 `~/.zycode/local.env` 提供，切勿写入 `agent.toml`。
- 如需运行本地仓库代码，可将 `command` 指向虚拟环境的 Python，并将 `args` 设为 `["-m", "pi_agent_cli"]`。

### 无界面 CLI 与 Python 包（PyPI）

```bash
# 安装编程智能体 CLI 及模型提供方：
pip install pi-agent-cli-lc
pip install "pi-agent-core-lc[openai]"     # 或 [anthropic]、[deepseek]

# 首次运行交互式配置：
python -m pi_agent_cli --setup

# 无界面单次运行（适用于脚本与 CI）：
python -m pi_agent_cli -p "Explain this codebase" --cwd /path/to/project

# 可选扩展包：
pip install pi-web-access-py          # 联网搜索与网页抓取
pip install pi-goal-x-py              # 目标驱动规划（/goal）
pip install pi-dynamic-workflows-py   # 子智能体工作流编排
pip install pi-mcp-py                 # 连接 ACP 编辑器传入的 MCP 服务器
pip install pi-computer-use-py        # 基于 cua-driver 的桌面计算机操作（alpha；默认关闭）
pip install "pi-chat-gateway-py[feishu]"  # 在飞书 / Lark 中使用智能体（alpha；或 [slack]、[wecom]）
```

如果你希望直接以 Python 库形式使用底层的 Agent Loop 或 Harness，请参阅 [`pi_agent_core/README.md`](pi_agent_core/README.md) 和 [`packages/pi-agent-harness/README.md`](packages/pi-agent-harness/README.md)。

<details>
<summary>本地开发安装（可编辑模式）</summary>

```bash
pip install -e ".[dev]"
pip install -e "./packages/pi-agent-harness"
pip install -e "./packages/pi-agent-cli"
pip install -e "./packages/pi-web-access"
pip install -e "./packages/pi-goal-x"
pip install -e "./packages/pi-dynamic-workflows"
pip install -e "./packages/pi-mcp"
pip install -e "./packages/pi-computer-use"
```

</details>

### 桌面应用、daemon 与 `pi-rust`（alpha）

自 1.3.0 起，每个版本还附带下列文件。它们是 alpha 版：行为可能变化，遇到问题请反馈。

- **桌面应用**：`zycode-desktop-linux-x86_64-<版本>.tar.gz`、`zycode-desktop-macos-arm64-<版本>.tar.gz` 与 `zycode-desktop-windows-x86_64-<版本>-setup.exe`。每个文件都包含应用、`zycode-daemon` 和同一版本的 `zycode-agent`。最新版也可直接从 [`zycode.dev`](https://zycode.dev/zh/#apps)（`dl.zycode.dev`）下载。文件没有签名：macOS 与 Windows 首次打开时会显示警告。自 1.12.0 起，关闭按钮把窗口收到系统托盘，应用继续运行；在设置的“关闭窗口行为”里可以改成退出。应用与智能体使用同一个主目录。源码与命令见 [`apps/zycode-app/README.md`](apps/zycode-app/README.md)。
- **`zycode-daemon`**：`zycode-daemon-<平台>`（Windows 为 `.exe`；自 1.4.0 起含 `macos-x86_64`）。每个用户一个 daemon，为桌面应用运行智能体会话、常驻预热一个智能体进程，并自 1.4.0 起提供可选的 AHP 端点以接入 VS Code Agents 窗口。它先找自身目录下的 `zycode-agent`，否则运行 `python -m pi_agent_cli`（`PI_PYTHON`）；`ZYCODE_AGENT_BIN` 可指定其他智能体程序。自 1.5.0 起它也能运行 `pi-rust`：`--engine rust` 把它设为默认引擎，`zycode/session/create` 与 `zycode/session/load` 可带 `engine`：自 1.11.0 起桌面应用传 `rust`（见上）；VS Code 暂无对应的开关。
- **`pi-rust`**：`pi-rust-<平台>`（Windows 为 `.exe`；自 1.4.0 起含 `macos-x86_64`），Rust 版智能体（stdio ACP，与 `zycode-agent` 相同）。它读取同一份 `agent.toml`、`local.env` 与会话文件。自 1.5.0 起它也发布到 crates.io，包名 `zycode-pi`（crates.io 上的 `pi-rust` 是另一个包）：`cargo binstall zycode-pi` 下载这个版本的程序，`cargo install zycode-pi --locked` 从源码构建（需要 Rust 1.96 或更新）。2026-12-10 在 Linux x86_64 上对 crates.io 运行过这两条命令；Windows 与 macOS 上未验证。自 1.5.0 起它有 Auto 模式、项目信任、技能、MCP、自动 compaction 与 `/compact`、X9 steer 与 X10 `/btw`、`web_search` 与 `fetch_url`，以及 `/goal`（1.4.0 中这些都没有，`auto` 按 `ask` 处理）。这些功能只在 Linux 上运行过；Windows、macOS 与真实模型 API 未验证。暂无 `workflow`；`task` 与 `advisor`（默认关闭）自 1.8.0 起提供。1.12.0 之后它有代码模式，默认打开（项目负责人 2027-01-01 的决定）：模型可以写一个 JavaScript 脚本来调用工具，每次调用都经过与直接调用相同的权限检查。它不是沙箱。用 `/codemode off`，或在主目录 `agent.toml` 的 `[codemode]` 里写 `enabled = false` 关闭；Python 版 agent 读同一张表（[设计](docs/specs/2027-01-01-rust-code-mode.md)）。自 1.6.0 起它是交互式 `zypi` 的默认引擎（项目负责人 2026-12-11 的决定；桌面应用自 1.11.0 起也用它，2026-12-24 已定；VS Code 扩展将带上两个引擎，用设置 `zycode.engine` 选择，默认仍是 Python 版 agent，2026-12-24 已定）：`zypi` 在自己旁边或 `PATH` 上找它，`ZYCODE_ENGINE=python` 切回 Python 版 agent。CI 用 `zypi` 客户端的 stdio 契约测试过它；尚无人在 `zypi` 中实际使用。与 Python 版的差异见 [`docs/specs/2026-12-03-pi-rust-v1-plan.md`](docs/specs/2026-12-03-pi-rust-v1-plan.md) §6。

### 其他 ACP 客户端（DeepSeek Harness）

zycode 也可接入 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness)（`dsh`），作为委派子智能体（`@deepseek-ai/dsh-subagent-acp`）运行，或通过社区插件（`@zaimokuza/dsh-acp-adapter`）以完整会话形式使用。配置方式、权限/信任注意事项及验证范围见 [docs/DEEPSEEK-HARNESS.md](docs/DEEPSEEK-HARNESS.md)。

## 基准评估

**zycode、pi 和 MiniMax Code：同题、同模型对比（2026-12-28）。** FrontierHarness Arena Lite 题集的 24 题，每题 4 次，用同一个模型（Muse Ember 1.1）。测试由我们自己跑。

| 程序 | 通过 | 每次通过的花费 |
| --- | ---: | ---: |
| zycode 1.10.0（`pi-rust`） | 83 / 96（86.5%） | $0.0130 |
| pi 1.12.0 | 90 / 96（93.8%） | $0.0143 |
| MiniMax Code 0.9.2 | 81 / 96（84.4%） | $0.0126 |

- **花费：** 没有证明 zycode 更省。每次通过的花费是 MiniMax Code 的 1.03 倍（95% 区间 0.85 到 1.24），是 pi 的 0.91 倍（0.77 到 1.11）。两个区间都包含 1。
- **通过率：** pi 通过得最多。它比 zycode 高 7.3 个百分点（95% 区间 0.0 到 14.6），在这次测试能证明的边缘。zycode 和 MiniMax Code 分不出高低。

规则、每题结果、失败原因、局限和 zycode 要看的优化点：[HARNESS-COMPARE-2026-12-28.md](docs/benchmarks/HARNESS-COMPARE-2026-12-28.md)。

**早先的测试：FrontierHarness 30**（21 道 Terminal-Bench + 9 道 DeepSWE）。它用 Python 引擎，和官方 Pi 用的模型也不同，所以不能和上表比较：[FRONTIER-HARNESS-30-EVAL-REPORT.md](docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md)。

## 开发与测试

```bash
# Python 测试套件（无需 API 密钥；默认排除 real_llm 用例）
uv run --extra dev --extra harness python -m pytest
ruff check . && ruff format --check .

# Rust TUI 编译检查（Linux / WSL2）
cd tui && cargo check -p pi-pager-bin

# VS Code 扩展检查
cd vscode && npm run check
```

真实 LLM 回归测试、多提供方矩阵与冒烟脚本见 [`pi_agent_core/README.md#testing`](pi_agent_core/README.md#testing)；贡献约定见 [`AGENTS.md`](AGENTS.md)；不变量由测试持有（见 [agent 文本审计](docs/AUDIT/AUDIT-AGENT-TEXT-2026-12-04.md) §2.1）。

## 文档索引

| 文档 | 说明 |
|------|------|
| [**TUI 与编程智能体指南**](docs/TUI-AND-CODE-AGENT.md) | `zypi` 终端界面与 `pi-agent-cli-lc` 的安装、配置与使用 |
| [**VS Code 扩展文档**](vscode/README.md) | `zycode.zycode` 的功能、权限、思考等级菜单、设置与限制 |
| [**ACP CLI 包文档**](packages/pi-agent-cli/README.md) | `pi-agent-cli-lc` 入口、无界面参数、配置与向导 |
| [**核心运行时与编程工具**](pi_agent_core/README.md) | `pi-agent-core-lc`：Agent Loop、LangChain 适配、结构化输出、护栏、编程工具、事件契约与 pi 概念映射 |
| [**AgentHarness 运行时**](packages/pi-agent-harness/README.md) | `pi-agent-harness-lc`：会话树、上下文压缩、自定义消息、技能模板与 `LocalExecutionEnv` |
| [**从另一台电脑使用 zycode**](docs/REMOTE-ACCESS.md)（英文） | 经 Tailscale、WireGuard 或局域网使用 `zypi attach --remote`：设置、配对、限制。自 1.11.0 起提供，默认关闭 |
| [**PDD Kit**](docs/PDD-KIT.md)（英文） | 用 PDD Kit 计划、编写并证明代码：安装、`agent.toml`、Plan 模式、审阅子代理、限制 |
| [**MCP Apps**](docs/MCP-APPS.md)（英文） | 在桌面 App 和 VS Code 里显示 MCP 工具的界面（默认关闭）：开启方法、页面能做什么、限制 |
| [**DeepSeek Harness 集成指南**](docs/DEEPSEEK-HARNESS.md) | 在 DeepSeek Harness 中运行 zycode（子智能体与社区 ACP 适配器） |
| [Windows 使用说明](docs/WINDOWS.md) | Windows 配置、WSL2 下 TUI 构建与启动说明 |
| [与 pi、MiniMax Code 的对比](docs/benchmarks/HARNESS-COMPARE-2026-12-28.md) | Arena 24 题、同一个模型：通过率、花费、失败原因和局限（2026-12-28） |
| [基准评估报告](docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md) | FrontierHarness 30 任务评测与 Pi 对比 |
| [架构与设计规格](docs/DESIGN.md) | 项目整体架构；各阶段规格见 `docs/specs/`，审计记录见 `docs/AUDIT/` |
| [AGENTS.md](AGENTS.md) | 项目概览、模块表、命令，以及检查抓不到的规则（其余规则是 `scripts/tests/test_repo_policy.py` 中的测试） |

## 路线图

核心运行时、`AgentHarness`、编程工具、ACP CLI、`zypi` TUI 及扩展包均已发布 `1.12.0` 稳定版，VS Code 扩展 `1.36.0`（内置 agent 与 daemon `1.12.0`）已在 VS Code Marketplace 与 Open VSX 发布稳定版（完整演进记录见 [`CHANGELOG.md`](CHANGELOG.md) 与 [`vscode/CHANGELOG.md`](vscode/CHANGELOG.md)）。

完整计划见 [`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md`](docs/specs/2026-11-25-zycode-refactor-and-roadmap.md)。所有步骤都没有时间表。在第 2 阶段的对比结论出来之前，Python 版 agent 持续维护。

| 步骤 | 内容 | 状态 |
|------|------|------|
| Pre-Refactor | 对话中途**引导**（`steer`：回合运行时再发一条消息）与 **`/btw`** 侧边聊天（问一个不写入主对话的临时问题） | **已发布**（2026-11-27）：agent 与 `zypi` `1.2.0`，VS Code 扩展 `1.14.0` |
| 第 0 阶段 | 仓库已改名为 `zy1233/zycode`。改名后，发布到 PyPI、Open VSX、Marketplace 与官网均正常 | **已完成**（2026-11-27） |
| 第 0 阶段 | 配置目录 `~/.zycode`（回退到 `~/.pi-python`）与 `zycode migrate-home` 命令（审计 RM-7）、`tests/conformance/` 黄金测试集 | 1.3.0 **已发布** |
| 第 0 阶段 | 10 个 PyPI 包改用 Trusted Publishing | 计划中 |
| 第 1 阶段 | 共享守护进程与桌面应用，底层运行 Python 版 agent | 1.3.0 发布 **alpha** 版 |
| 第 2 阶段 | Rust 引擎（`pi-rust`），并发布与 Python 版 agent 的对比；结论决定 Rust 引擎是否成为默认引擎 | 1.3.0 发布 `pi-rust` v1 **alpha** 版；1.5.0 中它已有 Python 版 agent 的大部分功能，并发布到 crates.io。**已定**（2026-12-09）：路线 B，默认引擎仍是 Python 版 agent，`zycode-daemon` 可运行两种引擎。**已定**（2026-12-11）：`zypi` 的默认引擎换成 `pi-rust`（1.6.0 中是独立的 ACP 进程；自 1.7.0 起在 `zypi` 进程内，见第 3 阶段），已在 1.6.0 发布。**已定**（2026-12-24）：桌面应用自 1.11.0 起也用 `pi-rust`。**已定**（2026-12-24）：VS Code 扩展带上两个引擎，在设置里选，默认仍是 Python 版 agent。第一轮部分对比见 [`docs/benchmarks/PI-RUST-V1-RM5-2026-12-08.md`](docs/benchmarks/PI-RUST-V1-RM5-2026-12-08.md)；完整对比尚未完成 |
| 第 0 阶段 | Windows x86_64 的 `zypi` 预编译版（审计 RM-15）：原生 Windows 能构建，CI 在 Windows 上跑单元测试，Release 流程会构建它 | 仓库内**已完成**（2026-12-01）；从 1.3.0 起发布 |
| 第 3 阶段 | `zypi` 在自己的进程里调用 Rust 引擎（不再启动 ACP 子进程） | **完成**（2026-12-18），在 1.7.0 中发布。ACP 子进程作为开关保留（`ZYCODE_AGENT_TRANSPORT=acp`）。`zypi attach` 移到第 4 阶段，原生 `/tree` 没有做。决定、计划与门禁结果见 [`docs/specs/2026-12-15-phase3-in-process-pi-rust.md`](docs/specs/2026-12-15-phase3-in-process-pi-rust.md) |
| 第 4 阶段 | 远程中继与移动端应用，以及 `zypi attach`（从第 3 阶段移来） | `zypi attach` 在 1.8.0 中发布。**已定**（2026-12-22）：做移动端应用，先做 Android；加入 `zypi attach --remote`。`zypi attach --remote` 已在 1.11.0 发布，默认关闭（[使用方法](docs/REMOTE-ACCESS.md)，英文），还没有人在两台真实电脑上试过；移动端应用还没有代码；远程中继有代码（[`relay/`](relay/README.md)，英文），但是没有发布，也还没有人在 Cloudflare 上运行过。计划（草稿）：[`docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`](docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md) |

**计划中**表示范围已明确。**提案**表示计划已写成，但设计决策尚未做出，且[计划审计](docs/AUDIT/AUDIT-ROADMAP-2026-11-27.md)列出了尚未解决的设计问题。暂无且不计划提供 macOS `x86_64` 版 `zypi`，`zypi` 亦没有自动更新。

## 许可证

Python 包（`pi-agent-core-lc`、`pi-agent-harness-lc`、`pi-agent-cli-lc` 及各扩展包）与 VS Code 扩展（`vscode/`）采用 **MIT** 许可证。

`tui/` 目录为 [xai-org/grok-build](https://github.com/xai-org/grok-build) 的分支，保留 **Apache License 2.0** 许可证，详见 `tui/LICENSE`、`tui/NOTICE` 与 `tui/THIRD-PARTY-NOTICES`。`tui/` 不包含在 Python sdist 或 wheel 发布包中。

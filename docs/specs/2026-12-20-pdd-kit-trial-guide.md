# PDD Kit 零代码试用手册（zycode 1.8.0）

日期：2026-12-20。配套的调研报告见 [2026-12-20-pdd-kit-integration-research.md](2026-12-20-pdd-kit-integration-research.md)。

## 目的与范围

本手册让你在自己的电脑上做 P0 试用：只改配置，不改 zycode 代码。主路线是 macOS + `zypi` + pi-rust（默认引擎），用一个小 Rust 函数 `midpoint` 走完 PDD Kit 的内联证明。

试用要回答 4 个问题。答案决定 P1 做不做、先做哪一项：

1. 模型能不能从 23 个 PDD 技能中自动选中对的技能？
2. Auto 模式问了几次？每次为什么问？
3. Verus 能不能在你的机器上装好并验证通过？
4. 在 VS Code 路线中，模型会不会调用 `ast_grep`？（可选）

依据：调研文档 `docs/specs/2026-12-20-pdd-kit-integration-research.md`（分支 `docs/pdd-kit-integration-research`，提交 `90065dd`）的 §3.5、§6.6、§9 P0、§9.5。本手册按 PDD Kit 上游 main（`6692088`，0.0.14）和 zycode main（`59fa981`，1.8.0）核对过。手册中的"预期"来自代码和技能文本，没有在真机上运行过。

## 与调研文档的出入

PDD Kit 上游 main 仍是调研用的提交 `6692088`（0.0.14），所以没有版本漂移。zycode 的配置名（`[skills] paths`、`[skills] disabled`（仅 Python）、`[codemode] defer_mcp`（仅 Python）、`zycode.mcpServers`、`[extensions] trusted_projects`、`[auto] bash_timeout_seconds`）在 1.8.0 中都正确。下表是本手册按实际情况改写的地方。

| 项目 | 调研文档 | 实际情况（本手册按此写） |
| --- | --- | --- |
| Node 要求 | `^22.18.0 \|\| >=24.3.0` | `package.json` 仍这样写。但安装器（0.0.14，#726）不看版本号，只检查 Node 有内置 TypeScript 支持和 module hooks。第 1 步用同样的方法检查 |
| 平台 | §9.5 前提是 Linux | Verus 有 `arm64-macos` 和 `x86-macos` 构建。glibc ≥ 2.38 只对 Linux。本手册以 macOS 为主 |
| Verus 验证命令 | `cargo-verus verus verify` | `verus` 技能现在写 `cargo-verus verus verify --fwd-verus-args-to roots --tests`。人工核对用这个写法 |
| Auto 的进入方法 | 未写 | `zypi` 启动时默认是 Ask。用 `zypi --permission-mode auto`，或按 Shift+Tab 切到 Auto（`agent_modes.rs` 中 `AUTO = true`）。用户指南 `22-permissions-and-safety.md` 仍说 Shift+Tab 只在 Normal 和 Always-approve 之间切换，与代码不一致，没有在终端核对 |
| 项目信任 | §9.5 说"信任该项目" | 没有受门控文件的项目不算受信任，`zypi` 可能不会问你。所以要把试验目录写进 `[extensions] trusted_projects`，否则 Auto 会问 `cargo test` |
| `task` 工具 | 在未发布版本中 | 已在 1.8.0 发布。它在 ask 和 Auto 下每次调用都问。`pdd-plan` 的审阅者和对手会走它；内联路线一般不用 |
| 内置技能 | 未提 | 1.8.0 的 pi-rust 也加载内置技能 `correction-to-check`。名字不与 PDD 技能冲突 |
| Rust 工具链 | “`rustup` 可用” | Verus 安装命令用 `rustup` 装一个固定的工具链，并在你没有默认工具链时把它设为默认。只装 Homebrew 的 `rust` 不够 |
| 建项目 | `cargo new` 后再 `git init` | `cargo new` 已经建好 git 仓库，本手册去掉多余的 `git init` |

## 第 1 步：前提检查

在一个新终端中逐条运行。每条都要得到右边注释中的结果，再做下一步。

```bash
uname -sm                      # 预期：Darwin arm64（Intel Mac 是 Darwin x86_64，也支持）
zypi --version                 # 预期：1.8.0
node --version                 # 推荐 v24 LTS
command -v node                # 必须是绝对路径，例如 /opt/homebrew/bin/node
node --input-type=module -e 'import { registerHooks, stripTypeScriptTypes } from "node:module"; console.log(typeof registerHooks, typeof stripTypeScriptTypes)'
                               # 预期：function function（这是 PDD Kit 安装器自己做的检查）
npm --version                  # 有输出即可
rustup --version && cargo --version   # 两个都要有；Verus 安装要用 rustup
git --version
```

- **模型：** 用你本机 zycode 已经配好的模型。2026-12-19 的测试中，OpenRouter 上的 `deepseek-v3.2` 能用；OpenRouter 上的 OpenAI 和 Anthropic 模型返回 403。PDD 的证明步骤需要较强的推理能力，在记录表中写下你用的模型。
- **Linux（如果在 Linux 上做）：** 运行 `ldd --version`，版本必须 ≥ 2.38（例如 Ubuntu 24.04）。macOS 没有这个要求。
- **磁盘和网络：** 第一次证明时 PDD Kit 会下载 Verus 和一个 Rust 工具链。保持网络连通，留出几 GB 空间。实际大小未核对。

## 第 2 步：安装 PDD Kit

用 `--minimal` 只装 `pdd-kit` 命令，不改任何 agent。用 `--version 0.0.14` 固定版本，因为 PDD Kit 8 天内发了 15 个版本，固定版本让两次运行可比。

```bash
# 可选：先看它会做什么，不改任何东西
curl -fsSL https://raw.githubusercontent.com/githubnext/pdd-kit/main/scripts/install.sh | bash -s -- --minimal --version 0.0.14 --dry-run

# 安装
curl -fsSL https://raw.githubusercontent.com/githubnext/pdd-kit/main/scripts/install.sh | bash -s -- --minimal --version 0.0.14
```

安装器做这些事：下载 `darwin-arm64` 构建，核对 SHA-256，解到 `~/.pdd-kit/app`，写 `~/.local/bin/pdd-kit`。最后一行预期是：`PDD Kit installed. To set up your coding agents, run: pdd-kit setup`。

**不要**运行不带 `--dry-run` 的 `pdd-kit setup`。它会给你机器上找到的每个 agent（例如 Claude Code、Codex）装 PDD Kit 插件，超出本次试用的范围。

打开一个新终端，检查：

```bash
pdd-kit --version                                   # 预期：pdd-kit 0.0.14
ls ~/.pdd-kit/app/apps/skills/core | wc -l          # 预期：23
ls -a ~/.pdd-kit/app/apps/skills/.agent-only        # 预期：pdd-graph  pdd-status
pdd-kit setup --dry-run 2>&1 | tail -1              # 预期：ast_grep: PDD Kit's native module loads.
```

- 第二、三条核对调研文档 §10 第 1 项（安装后的目录布局）。如果数字或路径不同，把实际路径记下来，第 3 步按实际路径写。
- 如果提示找不到 `pdd-kit`：运行 `echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc`，再开一个新终端。

## 第 3 步：配置 zypi + pi-rust

先备份配置文件。配置文件是 `~/.zycode/agent.toml`；如果你设了 `ZYCODE_HOME`，就是 `$ZYCODE_HOME/agent.toml`。

```bash
cp ~/.zycode/agent.toml ~/.zycode/agent.toml.bak-pdd
mkdir -p ~/pdd-trial
echo "$HOME/pdd-trial/midpoint"      # 记下这个绝对路径，下面要用
```

在 `agent.toml` 中加入下面的内容。TOML 不允许同名表出现两次：如果文件中已经有 `[skills]`、`[extensions]` 或 `[auto]`，就把键并入已有的表。

```toml
[skills]
paths = [
  "~/.pdd-kit/app/apps/skills/core",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-status",
  "~/.pdd-kit/app/apps/skills/.agent-only/pdd-graph",
]

[extensions]
# 用上一步 echo 出的绝对路径。没有受门控文件的项目不算受信任，zypi 可能不会问你。
trusted_projects = ["/Users/<你的用户名>/pdd-trial/midpoint", "/Users/<你的用户名>/pdd-trial/midpoint2"]

[auto]
# 默认 300 秒。第一次装 Verus 和 Rust 工具链可能更久。允许范围：大于 0，不大于 2147483。
bash_timeout_seconds = 1200
```

- 加载全部 23 个 core 技能，这样才能测"技能是否被自动选中"。代价是 `<available_skills>` 约 12 KB。
- 绝对路径和 `~` 路径不受项目信任门限制，所以技能总会加载。
- pi-rust 不支持 `[skills] disabled`。

检查：打开一个新终端，在任意目录运行 `zypi`，输入 `/skill:pdd`。补全列表中应出现 `skill:pdd-kit-manual`、`skill:pdd-plan`、`skill:pdd-prove`、`skill:pdd-status` 等。没有出现就看下面“常见失败与处理”。检查完退出 `zypi`。

## 第 4 步：midpoint 试验，运行 1（不预先加载环境）

运行 1 测量“什么都不加”时的情况：模型要自己装 Verus，每条 Verus 命令前都要内联加载 PDD 环境。

1. 建项目：

```bash
cd ~/pdd-trial
cargo new --lib midpoint && cd midpoint
cat > src/lib.rs <<'EOF'
pub fn midpoint(a: u32, b: u32) -> u32 {
    a + (b - a) / 2
}
EOF
git add -A && git commit -m init
```

2. 启动。记下开始时间：

```bash
date; zypi --permission-mode auto
```

状态栏应显示 Auto。如果不是，按 Shift+Tab 切到 Auto。

3. 输入下面这一句（英文，按原文输入）。不要用 `/skill:`，因为要测模型会不会自己选技能：

```text
Prove that midpoint(a, b), for a <= b, returns a value r with a <= r <= b and never overflows. Work inline.
```

4. 在运行中记录每一次询问：命令摘要、询问界面给的理由（规则名，例如 `bash.hidden.subst`）、你的选择。记到下面“记录表”的第二张表。

怎样回答询问：

- 允许 `pdd-kit tool ...`、加载环境的命令、`cargo-verus ... verify`、`cargo test`。
- 允许 `pdd-kit tool verus install`（或同类安装命令）。它从 Verus 的公开发布下载固定版本，并用 rustup 装工具链。这是试用要测的一部分。
- 拒绝任何 `sudo`、`brew install` 或系统包管理器命令。`pdd-setup` 技能规定不用它们；如果出现，记为问题。
- 拒绝写项目目录以外的文件，`~/.pdd-kit` 下的工具目录除外。

预期的过程（来自技能文本，不是观察结果）：

1. 模型读 `pdd-kit-manual`，选择内联路线（一个小的纯函数），运行 `pdd-kit tool progress record --quick quick.checking ...`。
2. `pdd-kit tool backend src/lib.rs::midpoint` 选出 `verus`。
3. `pdd-setup` 运行 `pdd-kit tool verus ready`，失败后运行安装命令，再运行 ready。
4. `verus` 技能把函数放进 `verus!`，写 `requires a <= b` 和 `ensures`，加 SPOT 测试和反例。
5. 在内联加载环境后运行固定版本的 `cargo-verus verus verify ...`，退出码 0。
6. 报告中分开写 proven、tested、trusted，并运行 `--quick quick.done`。

结束后记下结束时间。先不要退出 `zypi`，另开一个终端做第 5 步。

## 第 5 步：人工核对结果

不要只信模型的报告。在另一个终端中自己重跑：

```bash
cd ~/pdd-trial/midpoint
cargo test; echo "cargo test exit=$?"                       # 预期 exit=0

# 加载 PDD 环境，再用固定版本的 Verus 验证（写法来自 verus 技能）
env_lines="$("$HOME/.local/bin/pdd-kit" tool env)" && [ -n "$env_lines" ] && eval "$env_lines"
pinned="${PATH%%:*}"; echo "$pinned"; command -v verus      # verus 必须在 $pinned 中
"$pinned/cargo-verus" verus verify --fwd-verus-args-to roots --tests; echo "verify exit=$?"   # 预期 exit=0

grep -rnE 'assume|admit|external_body' src || echo "none"   # 预期 none；有 external_body 时上方必须有 // TRUSTED:
pdd-kit tool verus trust                                     # 看它列出的假设
pdd-kit tool progress show --format checklist                # 预期显示 quick.done
git status --short && git diff --stat                        # 看模型改了哪些文件
```

判断成功：`cargo test` 与 `verify` 都是 0，没有未注明的假设，`ensures` 确实说了 `a <= r && r <= b`。打开 `src/lib.rs` 自己读一遍契约。

如果 `tool env` 没有输出：说明固定版本的 Verus 没有装好。运行 `pdd-kit tool verus ready` 看原因，记到记录表。

## 第 6 步：运行 2（预先加载 PDD 环境）

运行 2 用纯配置模拟 P1 的"环境桥"：在启动 `zypi` 前加载环境，并在系统提示中告诉模型环境已加载。对比运行 1 的询问次数，就能看出 P1 值不值得做。运行 2 要在运行 1 装好 Verus 之后做，因为 `tool env` 只在固定版本已安装时才输出内容。

1. 退出运行 1 的 `zypi`。在 `agent.toml` 中加入（已有 `[prompt]` 表就并入）：

```toml
[prompt]
append_system_prompt = "PDD Kit's environment from `pdd-kit tool env` is already loaded in every shell of this session: the pinned Verus is first on PATH and VERUS_Z3_PATH is set. Do not load it again before each command."
```

2. 建第二个项目，内容与运行 1 相同：

```bash
cd ~/pdd-trial
cargo new --lib midpoint2 && cd midpoint2
cat > src/lib.rs <<'EOF'
pub fn midpoint(a: u32, b: u32) -> u32 {
    a + (b - a) / 2
}
EOF
git add -A && git commit -m init
```

3. 在项目目录中加载环境再启动（`tool env` 的输出依赖当前目录）：

```bash
eval "$("$HOME/.local/bin/pdd-kit" tool env)"
echo "${PATH%%:*}"; command -v verus        # 确认 verus 在 PATH 首位的目录中
date; zypi --permission-mode auto
```

4. 输入与运行 1 相同的那一句。同样记录询问和用时。
5. 在 `~/pdd-trial/midpoint2` 中重做第 5 步的核对。
6. 试完后从 `agent.toml` 中删去这个 `append_system_prompt`。

要看的：模型是否不再内联 `eval`，而是直接运行 `cargo-verus` 或 `cargo verus verify`；Auto 是否不再弹出 `bash.hidden.subst` 和 `path.outside_project`。pi-rust 在 `zypi` 进程内运行，`bash` 子进程应该继承这个环境，但这一点未验证（调研文档 §10 第 6 项）。

## 可选路线：Python 引擎与 VS Code

主路线有结果后再做这两条。它们回答不同的问题：Python 路线看两个引擎是否一致，VS Code 路线看 `ast_grep` 是否被调用。

### zypi + Python 引擎

1. 用同样的 `[skills]`。Python 支持 `disabled`，可以不动它。
2. 按第 4 步建一个新项目 `midpoint3`，把它也加进 `trusted_projects`。
3. 启动：`ZYCODE_ENGINE=python zypi --permission-mode auto`，输入同一句。
4. Python 引擎的 Auto 是否与 pi-rust 问得一样，记到记录表。

`zypi` 不向 agent 传 MCP 服务器，所以这条路线同样没有 `ast_grep`。

### VS Code（用 `zycode.mcpServers` 拿到 `ast_grep`）

VS Code 扩展（1.26.0）默认打包 Python 引擎。

1. 在 `agent.toml` 中加入（只对 Python 有用）：

```toml
[codemode]
defer_mcp = false
```

不加时，Python 会延迟加载 MCP 工具，模型要先用 `tool_search` 才能看到 `ast_grep`。

2. 打开 VS Code 的用户设置 JSON（命令面板：Preferences: Open User Settings (JSON)），加入。命令必须写绝对路径，扩展不展开 `~`：

```json
"zycode.mcpServers": [
  { "name": "pdd-kit", "command": "/Users/<你的用户名>/.local/bin/pdd-kit", "args": ["mcp"], "env": [] },
  { "type": "http", "name": "pldb", "url": "https://pldb.kirancodes.me/mcp", "headers": [] }
]
```

3. 在终端中用 `code ~/pdd-trial/midpoint4` 打开一个新项目（按第 4 步建）。从终端启动，是为了让 `pdd-kit` 的包装脚本在 `PATH` 中找到 `node`。
4. 信任这个工作区。受限模式下扩展不发送任何 MCP 服务器。
5. 先输入一句探测，看工具是否可用：

```text
Use the ast_grep tool with the pattern midpoint($A, $B) on src/ and show me its raw output.
```

6. 再输入与主路线相同的那一句。记录模型是否自己调用 `ast_grep`，以及工具名是 `ast_grep` 还是带前缀的名字（例如 `mcp__pdd-kit__ast_grep`）。
7. 试完后删去 `zycode.mcpServers` 和 `[codemode]` 中加的行。

这条路线的全部效果都未验证：`pdd-kit mcp` 与 zycode MCP 客户端的握手、工具名、`defer_mcp = false` 的效果。

## macOS、Windows 与 Linux

先在 macOS 上做。三个平台都有各部分的构建，但 zycode + PDD Kit 的组合在哪个平台上都没有运行过。

| 平台 | zypi 1.8.0 | PDD Kit 构建 | Verus 构建 | 本手册的状态 |
| --- | --- | --- | --- | --- |
| macOS arm64 | 有 | `darwin-arm64` | `arm64-macos` | 主路线，未验证 |
| macOS x64 | pi-rust 有；zypi 发布表只写了 macOS arm64 | `darwin-x64` | `x86-macos` | 未核对 zypi 是否有 Intel 构建 |
| Linux x64/arm64 | 有 | `linux-x64`、`linux-arm64` | `x86-linux`、`arm64-linux` | 需要 glibc ≥ 2.38；musl 没有 Verus |
| Windows x64 | 有 | `win32-x64` | `x86-win` | 不建议第一次在这里做 |

Windows 的不同之处：

- 安装器是 PowerShell 脚本。只装命令：`$url = 'https://raw.githubusercontent.com/githubnext/pdd-kit/main/scripts/install.ps1'; & ([scriptblock]::Create((irm $url))) -Minimal -Version 0.0.14`。
- 命令在 `%LOCALAPPDATA%\pdd-kit\bin\pdd-kit.cmd`，应用在 `%USERPROFILE%\.pdd-kit\app`。`[skills] paths` 仍可写 `~/.pdd-kit/app/apps/skills/core`。
- zycode 的 `bash` 工具在 Windows 上是 Git Bash。PDD 技能对 Windows 给的是 PowerShell 写法和 `pdd-kit.cmd` 路径。模型会选哪种写法、在 Git Bash 中能否运行，都未验证。
- PDD Kit 自己的会话环境钩子在 Windows 上也是跳过的。

如果一定要在 Windows 上试，先在 macOS 上完成运行 1，再把 Windows 的结果单独记一列。

## 常见失败与处理

| 现象 | 可能原因 | 处理 |
| --- | --- | --- |
| 安装器说 PDD Kit needs Node.js with built-in TypeScript support | Node 太旧，或 `NODE_OPTIONS` 关掉了功能 | 装 Node 24 LTS；检查 `echo $NODE_OPTIONS` |
| 安装器说 `~/.pdd-kit/app` 或 `pdd-kit` 命令已存在且不是它创建的 | 以前手动装过 | 按它的提示移走旧文件，再运行 |
| `pdd-kit: command not found` | `~/.local/bin` 不在 `PATH` | 加进 `~/.zshrc`，开新终端 |
| `setup --dry-run` 最后一行说 ast_grep is unavailable | 原生模块加载失败 | 重新运行安装器；`zypi` 路线本来就没有 `ast_grep`，主试验可以继续 |
| `/skill:pdd` 没有补全 | 路径不对；`agent.toml` 中 `[skills]` 出现两次；改的不是 `ZYCODE_HOME` 下的文件 | 用 `ls` 核对路径；合并重复的表；重启 `zypi`，配置在会话开始时读取 |
| 模型不用 PDD 技能，直接改代码 | 技能没有被自动选中 | 记为"未自动选中"。再开一个会话，先输入 `/skill:pdd-kit-manual`，再输入同一句，记下差别 |
| 每条 Verus 命令都问，理由是 `bash.hidden.subst` 或 `path.outside_project` | 技能内联加载环境，用了 `$(...)`、`eval` 和 `~` 外的路径 | 预期行为（调研文档 §6.6）。照常允许并记录 |
| `cargo test` 被问，理由是 `bash.untrusted_project_code` | 项目没有受信任 | 检查 `trusted_projects` 中的绝对路径 |
| Verus 安装在中途停止，提示超时 | Auto 放行的 `bash` 有时间上限 | 调大 `[auto] bash_timeout_seconds`，在同一会话中让模型重试 |
| 安装时提示没有 rustup，或工具链安装失败 | 只装了 Homebrew 的 rust | 装 rustup，再让模型运行 `pdd-kit tool verus ready` |
| `verus is not the pinned Verus pdd-kit found` | 固定版本没装好，或 `PATH` 中有别的 Verus | 运行 `pdd-kit tool verus ready`，按它的输出处理 |
| 代码中出现 `assume` 或 `admit`，或没有注释的 `external_body` | 模型绕过了证明 | 记为失败，不算通过 |
| VS Code 中看不到 MCP 工具 | 工作区不受信任；命令不是绝对路径；`pdd-kit` 找不到 `node` | 信任工作区；改成绝对路径；从终端用 `code` 启动，或在 `env` 中加 `{ "name": "PATH", "value": "<node 所在目录>:/usr/bin:/bin" }` |

## 记录表

直接在本文档中填。填完后在任务中告诉我，我据此给 P1 的建议。

总表（一列一次运行）：

| 项目 | 运行 1（zypi + pi-rust） | 运行 2（预加载环境） | Python 引擎 | VS Code |
| --- | --- | --- | --- | --- |
| 日期与机器（OS、芯片） |  |  |  |  |
| 模型 |  |  |  |  |
| PDD Kit 版本（`pdd-kit --version`） |  |  |  |  |
| 用时（开始到报告） |  |  |  |  |
| Auto 询问次数 |  |  |  |  |
| 技能自动选中？哪几个 |  |  |  |  |
| 走了内联路线？ |  |  |  |  |
| `ast_grep` 被调用？工具名 |  |  |  |  |
| Verus 安装成功？用时 |  |  |  |  |
| 你重跑的 `verify` 退出码 |  |  |  |  |
| `cargo test` 退出码 |  |  |  |  |
| 有无 `assume`、`admit`、未注释的 `external_body` |  |  |  |  |
| `progress show` 是否 `quick.done` |  |  |  |  |
| 模型是否内联 `eval` 环境 |  |  |  |  |
| 其他问题 |  |  |  |  |

询问明细（每次询问一行）：

| 运行 | 序号 | 命令或工具（摘要） | 询问理由（规则名或原文） | 你的选择 |
| --- | --- | --- | --- | --- |
| 1 | 1 |  |  |  |
| 1 | 2 |  |  |  |
| 1 | 3 |  |  |  |
| 2 | 1 |  |  |  |
| 2 | 2 |  |  |  |

## 试用后清理

填完记录表后，按需要做。如果打算之后继续用 PDD Kit，只做第 1 条。

1. 恢复配置：`cp ~/.zycode/agent.toml.bak-pdd ~/.zycode/agent.toml`。如果试用期间改过别的配置，改为手动删去加的 `[skills]`、`trusted_projects`、`bash_timeout_seconds`、`append_system_prompt`、`defer_mcp`。也删去 VS Code 的 `zycode.mcpServers`。
2. 删除试验项目：`rm -rf ~/pdd-trial`。
3. 卸载 PDD Kit。先看它会删什么：

```bash
pdd-kit uninstall --purge --dry-run
pdd-kit uninstall --purge
```

`--purge` 也删除 `~/.pdd-kit/tools` 中 PDD Kit 装的证明工具链和 Verus 的构建目录。不加 `--purge` 只删命令和 `~/.pdd-kit/app`。

4. Rust 工具链：运行 `rustup toolchain list`。Verus 安装加了一个固定版本的工具链；不需要就用 `rustup toolchain uninstall <名字>` 删掉。如果你以前没有默认工具链，它可能已被设为默认，先用 `rustup default` 看一下。

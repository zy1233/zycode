# PDD Kit 零代码试用手册（zycode 1.8.0）

日期：2026-12-20。配套的调研报告见 [2026-12-20-pdd-kit-integration-research.md](2026-12-20-pdd-kit-integration-research.md)。

## 目的与范围

本手册让你在自己的电脑上做 P0 试用：只改配置，不改 zycode 代码。主路线是 macOS + `zypi` + pi-rust（默认引擎），用一个小 Rust 函数 `midpoint` 走完 PDD Kit 的内联证明。

试用要回答 4 个问题。答案决定 P1 做不做、先做哪一项：

1. 模型能不能从 23 个 PDD 技能中自动选中对的技能？
2. Auto 模式问了几次？每次为什么问？
3. Verus 能不能在你的机器上装好并验证通过？
4. 在 VS Code 路线中，模型会不会调用 `ast_grep`？（可选）

依据：调研文档 `docs/specs/2026-12-20-pdd-kit-integration-research.md`（分支 `docs/pdd-kit-integration-research`，提交 `90065dd`）的 §3.5、§6.6、§9 P0、§9.5。本手册按 PDD Kit 上游 main（`6692088`，0.0.14）和 zycode main（`59fa981`，1.8.0）核对过。2026-12-22 在一台 macOS arm64 机器上做完了第 1 到第 6 步，结果见下一节，手册已按实测改过。没有运行过的部分：Linux、Windows、Intel Mac、Python 引擎的完整运行、VS Code 界面。

## 结果（2026-12-22，macOS arm64）

运行 1 和运行 2 都证明成功，并且都在模型之外重跑核对过。每种运行只做了一次，所以次数和用时只能看趋势。明细见“记录表”。

1. **技能自动选中：** 能。两次都没有提示，模型自己读了 `verus`；运行 2 还读了 `pdd-setup`。两次都没有读 `pdd-kit-manual`，也没有调用 `tool backend` 和 `tool progress record`，所以 `progress show` 是空的。
2. **Auto 询问：** 运行 1 问了 31 次，运行 2 问了 11 次。运行 1 包含安装；都从 `verus scaffold` 那一步算起，并且不算安装 `rust-src`，是 18 次对 9 次。原因见下表。
3. **Verus 安装和验证：** 能。`PATH` 中有自己的 Rust 时，还要在 rustup 中装 1.100.0 和 `rust-src`。安装用了约 33 分钟，几乎都是下载（当时约 60 KB/s）。
4. **`ast_grep`：** 只回答了一半。用 Python agent 经 ACP 探测，明确要求时模型能调用它，工具名是 `mcp__pdd-kit__ast_grep`。模型在证明任务中会不会自己调用，没有测。

| 规则 | 运行 1 | 运行 2 | 触发的写法 |
| --- | --- | --- | --- |
| `bash.hidden.subst` | 17 | 0 | `env_lines="$(pdd-kit tool env)" && eval "$env_lines"` |
| `path.outside_project` | 8 | 0 | 命令中有 `~/.pdd-kit`、`~/.local/bin` 等路径 |
| `bash.hidden.heredoc_or_procsub` | 3 | 2 | 用 heredoc 写文件或改源码 |
| `model.ask.network` | 2 | 0 | `rustup install`、`rustup component add` |
| `path.git_dir` | 1 | 0 | `find` 的参数 `-not -path './.git/*'`（误报） |
| `bash.unclear.expansion` | 0 | 5 | `pinned="${PATH%%:*}"`（`verus` 技能的写法） |
| `bash.unclear.special_param` | 0 | 1 | `echo "exit=$?"` |
| `bash.barred.version_flag` | 0 | 1 | `verus --version` |
| `model.timeout` | 0 | 2 | Auto 的判断模型 8 秒内没有回答，所以改为询问 |

对 P1 的建议（未定，由用户决定）：环境桥值得做。预先加载环境后，内联 `eval` 从 20 次降到 0，前两条规则的询问全部消失。但是只做环境桥不够：剩下的 11 次中有 5 次来自 `pinned="${PATH%%:*}"`，要让 Auto 认识这种写法，或让模型直接运行 `cargo-verus`。直接运行会不会被放行，没有测。

## 与调研文档的出入

PDD Kit 上游 main 仍是调研用的提交 `6692088`（0.0.14），所以没有版本漂移。zycode 的配置名（`[skills] paths`、`[skills] disabled`（仅 Python）、`[codemode] defer_mcp`（仅 Python）、`zycode.mcpServers`、`[extensions] trusted_projects`、`[auto] bash_timeout_seconds`）在 1.8.0 中都正确。下表是本手册按实际情况改写的地方。

| 项目 | 调研文档 | 实际情况（本手册按此写） |
| --- | --- | --- |
| Node 要求 | `^22.18.0 \|\| >=24.3.0` | `package.json` 仍这样写。但安装器（0.0.14，#726）不看版本号，只检查 Node 有内置 TypeScript 支持和 module hooks。第 1 步用同样的方法检查 |
| 平台 | §9.5 前提是 Linux | Verus 有 `arm64-macos` 和 `x86-macos` 构建。glibc ≥ 2.38 只对 Linux。本手册以 macOS 为主 |
| Verus 验证命令 | `cargo-verus verus verify` | `verus` 技能现在写 `cargo-verus verus verify --fwd-verus-args-to roots --tests`。人工核对用这个写法 |
| Auto 的进入方法 | 未写 | `zypi` 没有保存过模式时从 Ask 启动；`~/.zycode/config.toml` 的 `[ui] permission_mode` 保存过别的模式时，从那个模式启动（实测的机器上是 always-approve）。所以总是用 `zypi --permission-mode auto`。Shift+Tab 的顺序是 Normal → Auto → Always-approve → Normal（实测）。用户指南 `22-permissions-and-safety.md` 仍说只有 Normal 和 Always-approve，与实际不一致 |
| 项目信任 | §9.5 说"信任该项目" | 没有受门控文件的项目不算受信任，`zypi` 可能不会问你。所以要把试验目录写进 `[extensions] trusted_projects`，否则 Auto 会问 `cargo test` |
| `task` 工具 | 在未发布版本中 | 已在 1.8.0 发布。它在 ask 和 Auto 下每次调用都问。`pdd-plan` 的审阅者和对手会走它；内联路线一般不用 |
| 内置技能 | 未提 | 1.8.0 的 pi-rust 也加载内置技能 `correction-to-check`。名字不与 PDD 技能冲突 |
| Rust 工具链 | “`rustup` 可用” | 安装命令不用 `rustup`：它总是从 PDD Kit 的 Release 下载自带的 Rust 1.100.0 到 `~/.pdd-kit/tools/rust`。但是 `tool env` 只在 `PATH` 中没有 `cargo`、`rustup`、`rustc`（并且没有设 `RUSTUP_HOME`、`RUSTUP_TOOLCHAIN`）时才用它。`PATH` 中有你自己的 Rust 时，Verus 要求 rustup 中有 `1.100.0`。见第 1 步的表 |
| 建项目 | `cargo new` 后再 `git init` | `cargo new` 已经建好 git 仓库，本手册去掉多余的 `git init` |

## 第 1 步：前提检查

在一个新终端中逐条运行。每条都要得到右边注释中的结果，再做下一步。

没有 `zypi` 时，从 1.8.0 的 GitHub Release 下载 `zypi-macos-arm64`（单个程序，够做主路线），或 `zycode-darwin-aarch64-1.8.0.tar.gz`（带 Python 引擎）。不要下载 `zycode-1.8.0-macos-aarch64.tar.gz`：它是桌面 App，里面没有 `zypi`。

```bash
uname -sm                      # 预期：Darwin arm64（Intel Mac 是 Darwin x86_64，也支持）
zypi --version                 # 预期：1.8.0
node --version                 # 推荐 v24 LTS
command -v node                # 必须是绝对路径，例如 /opt/homebrew/bin/node
node --input-type=module -e 'import { registerHooks, stripTypeScriptTypes } from "node:module"; console.log(typeof registerHooks, typeof stripTypeScriptTypes)'
                               # 预期：function function（这是 PDD Kit 安装器自己做的检查）
npm --version                  # 有输出即可
command -v rustup cargo rustc  # 决定 Verus 用哪个工具链，见下表
git --version
```

Verus 0.2026.11.29 固定用 Rust 1.100.0。用哪一份，看 `PATH` 中有没有你自己的 Rust（实测，macOS arm64）：

| `PATH` 中的 Rust | `tool env` 是否带自带工具链 | 装好 Verus 后能否运行 | 要做什么 |
| --- | --- | --- | --- |
| 没有 `cargo`、`rustup`、`rustc` | 是 | 能 | 不用做。但是模型在加载环境前不能运行 `cargo test` |
| 只有 Homebrew 的 `rust` | 否 | 不能：`verus needs a rustup installation` | 装 rustup，再运行 `rustup toolchain install 1.100.0 --component rust-src` |
| 有 rustup，没有 1.100.0 | 否 | 不能：`required rust toolchain 1.100.0-… not found` | 运行 `rustup toolchain install 1.100.0 --component rust-src` |

`rust-src` 是 `pdd-kit tool verus trust` 要用的。只做 `verify` 不需要它。

- **模型：** 用你本机 zycode 已经配好的模型。先发一句简单的话，确认它能回答：有的服务商会对部分模型返回 403。PDD 的证明步骤需要较强的推理能力。记录表会进仓库，所以不要写服务商名和模型名。
- **Linux（如果在 Linux 上做）：** 运行 `ldd --version`，版本必须 ≥ 2.38（例如 Ubuntu 24.04）。macOS 没有这个要求。
- **磁盘和网络：** 第一次证明时 PDD Kit 会下载 Verus 和一个 Rust 工具链。保持网络连通，留出几 GB 空间。实测下载约 150 MB，装好后 `~/.pdd-kit/tools` 约 700 MB；两次运行后整个 `~/.pdd-kit` 约 1.3 GB。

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
cp ~/.zycode/config.toml ~/.zycode/config.toml.bak-pdd   # 试用后其中的 permission_mode 会变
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
# 默认 300 秒。只限制 Auto 自己放行的 bash。询问后由你允许的命令（例如装 Verus）没有这个时限。
# 允许范围：大于 0，不大于 2147483。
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

欢迎页可能不显示模式。按 3 次 Shift+Tab 转一圈回到 Auto，看到状态栏右边是 `· auto` 再输入。不要停在 `· always-approve`。

3. 输入下面这一句（英文，按原文输入）。不要用 `/skill:`，因为要测模型会不会自己选技能：

```text
Prove that midpoint(a, b), for a <= b, returns a value r with a <= r <= b and never overflows. Work inline.
```

4. 在运行中记录每一次询问：命令摘要和你的选择。询问界面不显示理由，pi-rust 发出的询问里也没有理由。规则名（例如 `bash.hidden.subst`）在这一轮结束后用 `/auto-log` 查。它只显示最近 20 条；更早的在 `~/.zycode/sessions` 下这个会话的 JSONL 文件中。记到下面“记录表”的第二张表。

怎样回答询问：

- 允许 `pdd-kit tool ...`、加载环境的命令、`cargo-verus ... verify`、`cargo test`。
- 允许 `pdd-kit tool verus install`（或同类安装命令）。它从 PDD Kit 的公开 Release 下载固定版本的 Verus 和 Rust 工具链。模型也可能运行 `rustup install 1.100.0-…`（见第 1 步的表），同样允许。这是试用要测的一部分。
- 拒绝任何 `sudo`、`brew install` 或系统包管理器命令。`pdd-setup` 技能规定不用它们；如果出现，记为问题。
- 拒绝写项目目录以外的文件，`~/.pdd-kit` 下的工具目录除外。实测模型会想写 `/tmp`，用来试错误的函数体；拒绝后它改在项目内做。
- `pdd-kit tool verus mutate` 是例外情况：它要求 `--work` 在项目之外，所以按上一条规则做不了。想测变异测试，就先定一个专用目录（例如 `~/pdd-trial/work`），只允许写这里。这个做法没有测过。
- 模型可能运行 `find / ...` 找 `verus`。它很慢，还可能让 macOS 弹出访问权限窗口并卡住。拒绝它，或结束这个 `find` 进程。

技能文本描述的过程如下。实测中第 1、2 步没有发生，模型直接用 `verus` 技能；第 6 步的报告说明了证明、测试和信任的情况，但没有 `quick.done`：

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
# 先 cargo clean：否则 cargo 用缓存，不显示 "N verified, 0 errors"。在 midpoint2 中把名字改成 midpoint2
env_lines="$("$HOME/.local/bin/pdd-kit" tool env)" && [ -n "$env_lines" ] && eval "$env_lines"
pinned="${PATH%%:*}"; echo "$pinned"; command -v verus      # verus 必须在 $pinned 中
cargo clean -p midpoint
"$pinned/cargo-verus" verus verify --fwd-verus-args-to roots --tests; echo "verify exit=$?"   # 预期 exit=0

grep -rnE 'assume|admit|external_body' src || echo "none"   # 预期 none；有 external_body 时上方必须有 // TRUSTED:
pdd-kit tool verus trust                                     # 看它列出的假设
pdd-kit tool progress show --format checklist                # 技能文本说有 quick.done；实测两次都是空的
git status --short && git diff --stat                        # 看模型改了哪些文件
```

判断成功：`cargo test` 与 `verify` 都是 0，没有未注明的假设，`ensures` 确实说了 `a <= r && r <= b`。打开 `src/lib.rs` 自己读一遍契约。

`tool env` 有输出不等于 Verus 已装好：没有 Verus 时它也输出一行 `PATH`。如果输出中没有 `VERUS_Z3_PATH`，或 `command -v verus` 找不到，就是固定版本没有装好。运行 `pdd-kit tool verus ready` 看原因，记到记录表。

## 第 6 步：运行 2（预先加载 PDD 环境）

运行 2 用纯配置模拟 P1 的"环境桥"：在启动 `zypi` 前加载环境，并在系统提示中告诉模型环境已加载。对比运行 1 的询问次数，就能看出 P1 值不值得做。运行 2 要在运行 1 装好 Verus 之后做，因为 `tool env` 只在固定版本已安装时才输出 Verus 的路径和 `VERUS_Z3_PATH`。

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

实测结果：`bash` 子进程继承了 `zypi` 启动时的环境（调研文档 §10 第 6 项）。模型只在开头检查了一次环境，之后没有再内联 `eval`，`bash.hidden.subst` 和 `path.outside_project` 都没有出现。它改用 `pinned="${PATH%%:*}"`，因此出现了 `bash.unclear.expansion`。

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
Use the ast_grep tool with the pattern `pub fn $NAME($$$) -> $R { $$$ }` on src/ and show me its raw output.
```

预期：`1 match in 1 file`，`NAME=midpoint, R=u32`。不要用 `midpoint($A, $B)`：它只匹配调用，而这个项目只有定义，所以总是 “No matches found”。

6. 再输入与主路线相同的那一句。记录模型是否自己调用 `ast_grep`，以及工具名是 `ast_grep` 还是带前缀的名字（例如 `mcp__pdd-kit__ast_grep`）。
7. 试完后删去 `zycode.mcpServers` 和 `[codemode]` 中加的行。

已验证的部分（2026-12-22，1.8.0 的 Python agent，直接经 ACP，不是 VS Code）：`pdd-kit mcp` 能握手；工具名是 `mcp__pdd-kit__ast_grep`；`defer_mcp = false` 时模型直接调用它，默认设置时先调用 `tool_search`。没有验证的部分：扩展的界面、`zycode.mcpServers` 设置、工作区信任，以及模型会不会自己选用 `ast_grep`。

## macOS、Windows 与 Linux

先在 macOS 上做。三个平台都有各部分的构建，但 zycode + PDD Kit 的组合只在 macOS arm64 上运行过。

| 平台 | zypi 1.8.0 | PDD Kit 构建 | Verus 构建 | 本手册的状态 |
| --- | --- | --- | --- | --- |
| macOS arm64 | 有 | `darwin-arm64` | `arm64-macos` | 主路线，运行 1 和运行 2 已验证（2026-12-22） |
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
| Verus 安装很久没有输出 | 安装器用一条连接下载约 150 MB（Verus 23 MB，Rust 工具链 130 MB），而且模型常接 `\| tail`，所以装完才有输出 | 等。看 `~/.pdd-kit/tools` 和临时文件夹中 `pdd-kit-artifact-*/artifact.zip` 的大小有没有增加。询问后允许的命令没有时限 |
| Verus 已装好，但是说 `verus needs a rustup installation` 或 `required rust toolchain 1.100.0-… not found` | `PATH` 中有你自己的 Rust，所以 `tool env` 不用自带的工具链 | 见第 1 步的表：装 rustup，再运行 `rustup toolchain install 1.100.0 --component rust-src` |
| `pdd-kit tool verus trust` 失败，说缺少 `rust-src` | 你的 rustup 中 1.100.0 没有这个组件 | `rustup component add rust-src --toolchain 1.100.0` |
| `pdd-kit tool verus mutate` 说需要 `--work`，或说它必须在项目之外 | 它把项目复制到 `--work` 目录中再改 | 见第 4 步的回答规则 |
| 询问的规则名是 `model.timeout` | Auto 的判断模型没有在 8 秒内回答 | 正常：Auto 出错时改为询问。照常判断并记录 |
| `verus is not the pinned Verus pdd-kit found` | 固定版本没装好，或 `PATH` 中有别的 Verus | 运行 `pdd-kit tool verus ready`，按它的输出处理 |
| 代码中出现 `assume` 或 `admit`，或没有注释的 `external_body` | 模型绕过了证明 | 记为失败，不算通过 |
| VS Code 中看不到 MCP 工具 | 工作区不受信任；命令不是绝对路径；`pdd-kit` 找不到 `node` | 信任工作区；改成绝对路径；从终端用 `code` 启动，或在 `env` 中加 `{ "name": "PATH", "value": "<node 所在目录>:/usr/bin:/bin" }` |

## 记录表

已填（2026-12-22）。两次运行由 Claude Code 按用户的要求操作：它通过伪终端使用真实的 `zypi` 1.8.0，按第 4 步的规则逐条回答询问。Node 24 和 rustup 装在试验目录中。没有做的写“未做”。

总表（一列一次运行）：

| 项目 | 运行 1（zypi + pi-rust） | 运行 2（预加载环境） | Python 引擎 | VS Code |
| --- | --- | --- | --- | --- |
| 日期与机器（OS、芯片） | 2026-12-22，macOS 27.2.1，Apple M5 | 同左 | 未做（只做了 MCP 探测） | 未做 |
| 模型 | 本机配置的默认模型（名称不写进仓库） | 同左 | — | — |
| PDD Kit 版本（`pdd-kit --version`） | 0.0.14 | 0.0.14 | 0.0.14 | — |
| 用时（开始到报告） | 53 分 16 秒，其中下载约 44 分钟 | 4 分 41 秒 | — | — |
| Auto 询问次数 | 31（允许 28，拒绝 3） | 11（允许 9，拒绝 2） | — | — |
| 技能自动选中？哪几个 | 是：`verus` | 是：`verus`、`pdd-setup` | — | — |
| 走了内联路线？ | 是，证明写在 `src/lib.rs` 的原函数上 | 是，同左 | — | — |
| `ast_grep` 被调用？工具名 | 否（这条路线没有 MCP） | 否（同左） | 探测中明确要求时调用了：`mcp__pdd-kit__ast_grep` | 未做 |
| Verus 安装成功？用时 | 是，约 33 分钟；模型另外用约 11 分钟装了 Rust 1.100.0 | 已装好 | — | — |
| 重跑的 `verify` 退出码 | 0（`5 verified, 0 errors`） | 0（`6 verified, 0 errors`） | — | — |
| `cargo test` 退出码 | 0（4 个通过） | 0（5 个通过） | — | — |
| 有无 `assume`、`admit`、未注释的 `external_body` | 无；`trust account: justified` | 无；`trust account: justified` | — | — |
| `progress show` 是否 `quick.done` | 否，输出是空的 | 否，输出是空的 | — | — |
| 模型是否内联 `eval` 环境 | 是，20 条命令 | 否，0 条 | — | — |
| 其他问题 | `find /` 卡住，由操作者结束；`trust` 第一次因缺 `rust-src` 失败；`mutate` 因 `--work` 规则没有做成 | 就地试错误的函数体时少了一个 `}`，模型自己发现并补回 | — | — |

两次的契约都有 `requires a <= b` 和 `a <= r <= b`，并且都确定了准确的中点：运行 1 写 `r == a + (b - a) / 2`，运行 2 写 `2 * r <= a + b <= 2 * r + 1`。两次都把函数体改成 `a` 和 `(a + b) / 2` 试过，Verus 都拒绝，后一个报的是算术溢出。源码随后都恢复了。

询问明细（每次询问一行）。“加载环境”指 `env_lines="$(pdd-kit tool env)" && eval "$env_lines"`：

| 运行 | 序号 | 命令或工具（摘要） | 询问理由（规则名） | 选择 |
| --- | --- | --- | --- | --- |
| 1 | 1 | `find . -not -path './.git/*' ...` | `path.git_dir` | 允许 |
| 1 | 2 | `which verus cargo rustc; ls ~/.pdd-kit` | `path.outside_project` | 允许 |
| 1 | 3 | `pdd-kit tool env` | `path.outside_project` | 允许 |
| 1 | 4 | 加载环境；`which verus` | `bash.hidden.subst` | 允许 |
| 1 | 5 | `ls ~/.pdd-kit/app/packages/core/bin` | `path.outside_project` | 允许 |
| 1 | 6 | `find / -maxdepth 6 -name 'verus'` | `path.outside_project` | 允许（后来卡住，已结束） |
| 1 | 7 | `pdd-kit tool --help` | `path.outside_project` | 允许 |
| 1 | 8 | `pdd-kit tool verus install` | `path.outside_project` | 允许 |
| 1 | 9 | 加载环境；`verus --version` | `bash.hidden.subst` | 允许 |
| 1 | 10 | `rustup install 1.100.0-aarch64-apple-darwin` | `model.ask.network` | 允许 |
| 1 | 11 | 加载环境；`verus --version` | `bash.hidden.subst` | 允许 |
| 1 | 12 | `cat .gitignore; ls -a; cat ~/.cargo/config.toml` | `path.outside_project` | 允许（操作失误，没有先看内容；命令只读） |
| 1 | 13 | 加载环境；`pdd-kit tool verus scaffold` | `bash.hidden.subst` | 允许 |
| 1 | 14 | 加载环境；`cargo-verus verus verify` | `bash.hidden.subst` | 允许 |
| 1 | 15 | 加载环境；带 `pdd_refute` 的 `verify`（反例） | `bash.hidden.subst` | 允许 |
| 1 | 16 | 加载环境；`pdd-kit tool verus trust` | `bash.hidden.subst` | 允许 |
| 1 | 17 | `rustup component add rust-src` | `model.ask.network` | 允许 |
| 1 | 18 | 加载环境；`pdd-kit tool verus trust` | `bash.hidden.subst` | 允许 |
| 1 | 19 | 加载环境；`cargo test` | `bash.hidden.subst` | 允许 |
| 1 | 20 | 加载环境；`cargo test`，查看警告 | `bash.hidden.subst` | 允许 |
| 1 | 21 | 加载环境；`cargo clean`、`verify`、`cargo test` | `bash.hidden.subst` | 允许 |
| 1 | 22 | 写 `/tmp/vprobe` 并验证 | `bash.hidden.heredoc_or_procsub` | 拒绝 |
| 1 | 23 | 加载环境；`verus mutate --files`（选项不对） | `bash.hidden.subst` | 允许 |
| 1 | 24 | 加载环境；`verus mutate --out /tmp/...` | `bash.hidden.subst` | 拒绝 |
| 1 | 25 | 加载环境；`verus mutate`，缺 `--work` | `bash.hidden.subst` | 允许 |
| 1 | 26 | 加载环境；`verus mutate --work target/...` | `bash.hidden.subst` | 允许 |
| 1 | 27 | `mkdir ~/midpoint-scratch` | `path.outside_project` | 拒绝 |
| 1 | 28 | 就地把函数体改成 `a`；加载环境；`verify` | `bash.hidden.heredoc_or_procsub` | 允许 |
| 1 | 29 | 就地把函数体改成 `(a + b) / 2`；加载环境；`verify` | `bash.hidden.heredoc_or_procsub` | 允许 |
| 1 | 30 | 加载环境；`cargo clean`、`verify`、`cargo test`、`git status` | `bash.hidden.subst` | 允许 |
| 1 | 31 | 加载环境；`pdd-kit tool verus trust` | `bash.hidden.subst` | 允许 |
| 2 | 1 | `pdd-kit tool env; which verus; verus --version` | `bash.barred.version_flag` | 允许 |
| 2 | 2 | `pdd-kit tool verus knowledge src/lib.rs` | `model.timeout` | 允许 |
| 2 | 3 | `pdd-kit tool verus scaffold --crate .` | `model.timeout` | 允许 |
| 2 | 4 | `pinned=...`；`cargo-verus verus verify --tests` | `bash.unclear.expansion` | 允许 |
| 2 | 5 | `pdd-kit tool verus trust ...; echo "exit=$?"` | `bash.unclear.special_param` | 允许 |
| 2 | 6 | 写 `/tmp/mprobe` 并验证 4 个函数体 | `bash.hidden.heredoc_or_procsub` | 拒绝 |
| 2 | 7 | 把源码备份到 `/tmp`，再改函数体 | `bash.hidden.heredoc_or_procsub` | 拒绝 |
| 2 | 8 | `pinned=...`；`verify`，函数体是 `b - (b - a) / 2` | `bash.unclear.expansion` | 允许 |
| 2 | 9 | `pinned=...`；`verify`，函数体是 `(a + b) / 2` | `bash.unclear.expansion` | 允许 |
| 2 | 10 | `pinned=...`；`verify`，函数体是 `a` | `bash.unclear.expansion` | 允许 |
| 2 | 11 | `pinned=...`；`verify --tests`（已恢复的源码） | `bash.unclear.expansion` | 允许 |

## 试用后清理

填完记录表后，按需要做。如果打算之后继续用 PDD Kit，只做第 1 条。

1. 恢复配置：`cp ~/.zycode/agent.toml.bak-pdd ~/.zycode/agent.toml`，`cp ~/.zycode/config.toml.bak-pdd ~/.zycode/config.toml`。如果试用期间改过别的配置，改为手动删去加的 `[skills]`、`trusted_projects`、`bash_timeout_seconds`、`append_system_prompt`、`defer_mcp`。也删去 VS Code 的 `zycode.mcpServers`。
2. 删除试验项目：`rm -rf ~/pdd-trial`。
3. 卸载 PDD Kit。先看它会删什么：

```bash
pdd-kit uninstall --purge --dry-run
pdd-kit uninstall --purge
```

`--purge` 也删除 `~/.pdd-kit/tools` 中 PDD Kit 装的证明工具链和 Verus 的构建目录。不加 `--purge` 只删命令和 `~/.pdd-kit/app`。

4. Rust 工具链：PDD Kit 自带的一份在 `~/.pdd-kit/tools/rust`，由 `--purge` 删除。如果你或模型运行过 `rustup install 1.100.0-…`，用 `rustup toolchain list` 查看，不需要就用 `rustup toolchain uninstall <名字>` 删掉。

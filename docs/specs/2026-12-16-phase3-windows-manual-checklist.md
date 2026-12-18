# Phase 3：Windows 手工检查清单（`zypi` 进程内 `pi-rust`）

路线图 §5.2 的 Windows 门禁有两部分。自动的部分是 `tui-ci.yml` 的 `windows` 任务：它在 ConPTY 下跑 `scripts/tui_pty/portable_smoke.py`（启动、一轮、权限问题、Ctrl-C、Ctrl-Q、结束进程、退出码）。下面是 ConPTY 测不到、只有人能看的部分。每次发布前，在一台真实的 Windows 机器上做一次。

## 准备

1. 用这次发布的 `zypi-windows-x86_64.exe`（或 `cd tui && cargo build -p pi-pager-bin` 的 `zypi.exe`）。
2. 用 Windows Terminal（Windows 11 的默认终端）。另做一次 PowerShell 7 与 `cmd.exe`。
3. 不设 `ZYCODE_AGENT_TRANSPORT`、`ZYCODE_ENGINE`、`PI_PYTHON`、`PI_AGENT_COMMAND`。这样 `pi-rust` 在 `zypi` 进程里运行（默认）。
4. 有一个可用的模型（`%USERPROFILE%\.zycode\agent.toml`）。也可以设 `PI_USE_MOCK=1` 用 mock 模型，但第 5 项要真实模型。

## 检查项

每项记下：结果（通过 / 不通过）、终端、Windows 版本、`zypi --version`。不通过时附截图。

| # | 项目 | 怎样做 | 通过的条件 |
|---|---|---|---|
| 1 | 中文输入法 | 用微软拼音输入“你好，世界”，按 Enter 发送 | 候选窗口在光标旁边；上屏的字完整，没有重复或丢字；发送的消息与输入的一样 |
| 2 | 输入法中途取消 | 输入拼音，不选字，按 Esc | 拼音消失；`zypi` 不发送消息，也不取消正在运行的一轮 |
| 3 | 真彩色 | 运行 `/theme`，在两个主题之间切换；看代码块与 diff | 颜色平滑，没有被降到 16 色；背景色与终端一致 |
| 4 | 改变窗口大小 | 一轮正在输出时，拖动窗口边缘，变窄再变宽；再最大化与还原 | 输出重新排版；没有残留的行或错位的边框；输入框留在底部 |
| 5 | 长输出中改变大小 | 让模型写一段长代码，输出中改变窗口大小 | 同第 4 项；输出结束后可以向上滚动看到全部 |
| 6 | 复制 | 用鼠标选中回答中的一段文字，按 Ctrl+Shift+C（或右键） | 剪贴板里是选中的文字，没有边框字符 |
| 7 | 粘贴 | 复制多行中文与代码，在输入框按 Ctrl+V | 全部粘贴进输入框，不会一行一行地发送；中文不乱码 |
| 8 | 粘贴大段文字 | 粘贴 2000 行以上的文字 | `zypi` 不卡住；显示为一个粘贴块 |
| 9 | 权限问题 | 让模型写一个文件；在问题出现时按 Enter | 问题出现在工具调用之后；文件写入 |
| 10 | Ctrl-C | 让模型运行 `sleep 60`（Git Bash）或 `ping -n 60 127.0.0.1`；按 Ctrl-C | 这一轮结束；任务管理器里没有留下 `sleep` 或 `ping`；`zypi` 继续运行 |
| 11 | 关闭窗口 | 一轮运行一个长命令时，点窗口的关闭按钮 | 任务管理器里没有留下 `zypi.exe` 与命令的进程 |
| 12 | 退出码 | 运行 `/exit`，再在 PowerShell 里看 `$LASTEXITCODE` | 值是 0 |
| 13 | 再次打开会话 | `zypi --continue` | 显示上一个会话的对话；新的一轮有回答 |

## 已知的限制

- 硬结束 `zypi`（任务管理器的“结束任务”）：bash 工具的进程在一个 Job Object 里，Job 设了 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。`zypi` 死后 Job 的句柄关闭，工具的进程随之结束。`portable_smoke.py` 的 `hard-kill` 自动检查这一点。Linux 与 macOS 上没有这样的机制，见 Phase 3 spec §6.3.4。
- Ctrl+V 粘贴（第 7、8 项）：Windows 上 `zypi` 收不到 bracketed paste，只收到一个一个的按键，所以按按键的时间间隔猜粘贴（`tui/crates/codegen/pi-pager/src/app/event_loop.rs`：等下一个按键 2 ms，之后每个 10 ms）。粘贴的按键中间停顿超过 10 ms，而停顿正好在一个 Enter 之前时，这个 Enter 发送消息。所以多行文字有时分成几次发送；大段文字（约 2,500 行）作为消息发送。Alt+V 不受影响：`zypi` 自己读剪贴板，显示一个粘贴块。这段代码与 1.6.0 一样。原因是读代码得出的，没有测试确认。修不修、怎样修，由用户定。
- 背景色（第 3 项）：`zypi` 画自己主题的不透明背景。终端配置用壁纸或亚克力时，界面周围有一圈壁纸的颜色。

## 第一次的结果（2026-12-18）

用户在自己的 Windows 机器上做了第一次。完整的记录在一个临时 PR 里，用户读后关闭了它；这里只记结论。

- 环境：Windows 10 Enterprise 21H1（19043.2251），Windows Terminal 1.25.3131.0（配置有壁纸与亚克力），Windows PowerShell 5.1（第 10–13 项另用 PowerShell 7.7.1），微软拼音。`zypi 1.6.0 (7e454d03744c)`：`main` 的 `7e454d0`（含 #221），由 `release.yml` 的手动运行构建，没有发布。
- 做法：一个 AI 助手用屏幕控制工具发键盘与鼠标事件。用户在运行中不碰键盘与鼠标。真实模型用于第 1、5、7 项等要真实回答的项，其余用 mock 模型。
- 通过：1、2、4、5、6、9、10、11、12、13。第 5 项的证据弱：拉宽窗口时输出正好结束。
- 部分通过：第 3 项。颜色通过（没有降到 16 色或 256 色）；背景与这个终端配置不一致（见"已知的限制"）。
- 不稳定：第 7 项。第一轮 10 次粘贴中 1 次分开发送（前 4 行发出，第 5 行留在输入框）；第二轮 5 次中 0 次。
- 不通过：第 8 项用 Ctrl+V（约 25 秒后作为 2 条消息发出，214 行与 2286 行）。用 Alt+V 通过（立即显示 `[Pasted: 202 KB]`，不卡）。
- 没有做：Windows 11；`cmd.exe`；PowerShell 7 的第 1–9 项；没有壁纸与亚克力的终端配置；右键复制；第 10 项的 `ping`；真人输入与粘贴。
- 下一次的方法：由工具启动终端时，先删掉 `NO_COLOR`、`FORCE_COLOR` 与 `TERM`（正常的 Windows Terminal 没有它们）；`ZYCODE_HOME` 与 `PI_HOME` 指向同一个临时目录；mock 模型只在一个进程的第一轮调用工具，所以每次工具调用都重新启动 `zypi`。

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

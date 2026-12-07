# Handoff：手工测试 WeCom 网关的断线重连（2026-12-07）

本文给要在**真实企业微信**上验证这次修复的人用。自动测试已经通过。本文列出自动测试做不到的手工检查。

- 分支：`fix/wecom-adapter-reconnect`。
- 修复的说明：`CHANGELOG.md` 的 `[Unreleased]` 条目 "Chat gateway, WeCom: the bot no longer goes deaf when its connection ends"。
- 代码：`packages/pi-chat-gateway/pi_chat_gateway/platforms/wecom.py`（`WeComAdapter._supervise`）。
- 状态：手工测试**还没有做**（2026-12-07）。

术语：**网关** = `zycode-chat run` 进程。**机器人** = 企业微信智能机器人。**终端 A** 运行网关，**终端 B** 运行其他命令。

用时：自动测试约 3 分钟。手工用例 T0 到 T4 约 40 分钟。T5 和 T6 可选。

## 1. 背景

旧版有三种情况：网关进程还在运行，但机器人收不到消息。

| 情况 | 旧版 | 新版 | 用例 |
|---|---|---|---|
| ① 服务器正常关闭连接（关闭码 1000 或 1001） | SDK 不发事件，也不重连 | 网关每 2 秒检查一次，发现后重连 | 只有自动测试（真实平台无法触发） |
| ② 网络短时中断，SDK 的第一次重连失败 | 没人监听 `error` 事件，接收循环结束，不再重连 | 网关自己重连。等待 1、2、4、8、16、30、30… 秒 | T2、T4 |
| ③ Bot ID 或 Secret 错误 | 只记一次日志，之后没有动作 | 记 ERROR 并提示重跑 `setup`。每 60 秒再试一次，不退出 | T1 |

另有两项保护：

- 另一个连接顶替本连接时，网关不再重连，避免互相顶替（T3）。
- 一个无法处理的帧只写日志，不会断开连接（自动测试）。

**自动测试已经验证的**：用假 SDK 客户端，以及真实 SDK 加本机假服务器（`packages/pi-chat-gateway/tests/test_chat_wecom_server.py`），测了上表三种情况、顶替、`stop` 和异常帧。

**还没有验证的**：

- 真实平台断开连接时的关闭码和心跳超时。
- 平台接受 Bot ID 和 Secret 之后的长期运行。

T0、T2 和 T6 用来验证这几点。

## 2. 准备（做一次）

**警告**：一个机器人同一时间只能有一个连接。开始前，停止所有 `zycode-chat run`，包括其他电脑和 WSL 里的。

**2.1 检查代码和网络。** 先 `cd` 到仓库根目录（有 `pyproject.toml` 的那一层），再执行：

```powershell
.venv\Scripts\python.exe -c "import pi_chat_gateway.platforms.wecom as m; print(m.__file__); print(hasattr(m.WeComAdapter, '_supervise'))"
Test-NetConnection openws.work.weixin.qq.com -Port 443
```

预期：

- 第一行是仓库里的路径：`...\packages\pi-chat-gateway\pi_chat_gateway\platforms\wecom.py`。
- 第二行是 `True`。
- 最后一条命令显示 `TcpTestSucceeded : True`。

如果第一行是 `site-packages` 里的路径，网关不是 editable 安装。按根目录 `AGENTS.md` 的 "Venv recovery" 重装。

**2.2 企业微信后台。** 本指引最少需要四项：

1. 一个智能机器人，API 模式，长连接方式。
2. 它的 Bot ID 和 Secret。
3. 「可见范围」包含你的测试账号。
4. 你的测试账号先给机器人发过一条消息。

完整步骤见 `packages/pi-chat-gateway/README.md` 的 WeCom 一节。`zycode-chat setup` 结束时也会打印这些步骤。

**2.3 设置变量。** 每个新终端都要执行一次。先 `cd` 到仓库根目录，再执行：

```powershell
$zc = "$PWD\.venv\Scripts\zycode-chat.exe"
$t = "$HOME\zychat-test"        # 测试文件夹；下面所有路径都在它里面
$env:ZYCODE_HOME = "$t\home"    # 配置、会话、日志都放这里；不动你真实的 home
$env:PI_USE_MOCK = "1"          # agent 用模拟模型：固定回答 "Hello from mock"；不需要 API Key
```

`ZYCODE_HOME` 的优先级高于 `PI_HOME`。所以即使环境里已有 `PI_HOME`，测试也不会碰你真实的 home。

**2.4 建测试文件夹。**

```powershell
New-Item -ItemType Directory -Force "$t\project", "$t\home" | Out-Null
Write-Output "$t\project"       # 下一步要粘贴这个完整路径
```

**2.5 配置机器人。**

```powershell
& $zc setup
```

按提示输入：

- Project name：回车。
- Project folder (absolute)：上一步打印的完整路径。
- Platform：`wecom`
- Bot ID：粘贴。
- Secret：粘贴（输入时不显示）。

预期输出含这三行（路径是你的测试文件夹；Windows 上第二行含 `WinVaultKeyring`）：

```text
wrote <测试文件夹>\home\chat.toml
stored the credentials in Windows WinVaultKeyring (service zycode-chat, account wecom@<测试文件夹>\home)
the credentials are checked when `zycode-chat run` connects
```

`setup` 不连接企业微信，因为连接会顶掉正在运行的网关。所以 Secret 要到 T0 才会被验证。

## 3. 自动测试

先 `cd` 到仓库根目录，再执行：

```powershell
# 3.1 WeCom 测试，约 7 秒
.venv\Scripts\python.exe -m pytest packages/pi-chat-gateway/tests/test_chat_wecom.py packages/pi-chat-gateway/tests/test_chat_wecom_server.py -q
# 3.2 整个网关包，约 65 秒
.venv\Scripts\python.exe -m pytest packages/pi-chat-gateway/tests -q
# 3.3 代码检查
.venv\Scripts\ruff.exe check .
.venv\Scripts\ruff.exe format --check .
# 3.4 WSL，约 95 秒
wsl bash -l -c "cd /mnt/d/work/pi-python && /tmp/wsl-venv/bin/pytest packages/pi-chat-gateway/tests -q"
```

预期（2026-12-07 的数字；以 `0 failed` 为准）：

| 命令 | 预期 |
|---|---|
| 3.1 | `37 passed` |
| 3.2 | `174 passed, 4 skipped` |
| 3.3 | `All checks passed!` 和 `... files already formatted` |
| 3.4 | `178 passed` |

3.4 的路径 `/mnt/d/work/pi-python` 和 `/tmp/wsl-venv` 是作者机器上的。换一台机器时，改成你自己的路径。

## 4. 手工用例

控制台和日志文件显示相同的行。日志文件是 `$t\home\chat\logs\gateway.log`。日志文件是追加写入的。每个用例开始前，先停止网关，再删除这个文件，这样不会和旧的行混在一起。

### T0 冒烟（约 10 分钟）

1. 终端 A 运行 `& $zc run`。
   预期：几秒内出现 `wecom: connected to WeCom`。
2. 终端 B（先执行 2.3 的变量）运行 `& $zc pair`。
   预期：输出 `/pair 配对码`。配对码 10 分钟内有效。
3. 在企业微信里单聊机器人，发送 `/pair 配对码`。
   预期回复：`已配对：你是这个机器人的所有者。`
4. 发送 `/help`。
   预期：机器人回复命令列表（含 `/new`、`/project`、`/resume`、`/stop`）。
5. 发送 `你好`。
   预期：几秒后，机器人回复一张卡片，内容含 `Hello from mock`。
6. 终端 B 运行 `& $zc status`。
   预期含：`platform wecom (wecom): owner ... (tenant ...)`
7. 终端 A 按 Ctrl+C，然后运行 `$LASTEXITCODE`。
   预期：网关退出，退出码是 `130`，日志里没有 `Traceback`。

**判定**：步骤 1 到 7 都符合预期，才算通过。

### T1 错误的 Secret（情况 ③，约 5 分钟）

1. 停止网关。
2. 运行 `& $zc setup`。配置已存在，`setup` 只问 Bot ID 和 Secret。Bot ID 填真实值，Secret 填 `wrong-secret`。
3. 运行 `& $zc run`。
   预期：几秒内有两条日志：
   - SDK 的一行，含 `Authentication failed` 和 `(code: 853000)`。
   - 网关的一行 ERROR：

   ```text
   wecom: WeCom refused the Bot ID or the Secret (code 853000). Run `zycode-chat setup` again with the right values, then restart the gateway. Trying again in 60 s.
   ```

4. 等 2 分钟。预期：同样的 ERROR 约每 60 秒出现一次。进程不退出。没有 `Traceback`。
5. 按 Ctrl+C。再运行 `& $zc setup`，填正确的 Secret。再运行 `& $zc run`。
   预期：出现 `connected to WeCom`。

**判定**：步骤 3 到 5 都符合预期，才算通过。

### T2 断网后恢复（情况 ②，约 10 分钟）

**警告**：方法 A 会让整台电脑断网。要避免这点，用方法 B。

1. 运行 `& $zc run`，等到 `connected to WeCom`。
2. 断网：
   - **方法 A**：关闭 Wi-Fi，或拔掉网线。
   - **方法 B**（只挡企业微信，用管理员 PowerShell）：

   ```powershell
   $ips = (Resolve-DnsName openws.work.weixin.qq.com -Type A -DnsOnly).IPAddress
   $ips
   New-NetFirewallRule -DisplayName "zychat-test-block" -Direction Outbound -Action Block -RemoteAddress $ips
   ```

   方法 B 加规则后，如果 30 秒内连接没有断，改用方法 A。DNS 返回的地址可能变化。如果规则存在时网关重新连上了，也改用方法 A。
3. 等 3 分钟以上。SDK 要约 1 到 2 分钟才发现静默的断线。
4. 预期日志：

   ```text
   WARNING ... wecom: the WeCom connection is down (...); connecting again in 1 s
   WARNING ... wecom: the WeCom connection is down (...); connecting again in 2 s
   ... 4 s, 8 s, 16 s, 30 s, 30 s ...
   ```

5. 恢复网络。方法 B 用 `Remove-NetFirewallRule -DisplayName "zychat-test-block"`。
6. 预期：最多 30 秒后出现 `wecom: connected to WeCom again`。
7. 在企业微信发 `/help`。预期：机器人回复。

**判定**：

- **通过**：断网期间只有 WARNING 行，没有 `Traceback`。等待时间逐步变长，最长 30 秒。恢复后自动重连。机器人再次回复。
- **失败**：恢复后 2 分钟内没有 `connected to WeCom again`，或机器人不回复。

**可选对照（旧版）**：工作区必须干净。运行 `git switch main`，重做 T2，再运行 `git switch fix/wecom-adapter-reconnect`。旧版的预期表现：恢复网络后机器人一直沉默。`.venv` 是 editable 安装，所以切分支就换了代码。旧版的这个现象只在假服务器上复现过。

### T3 另一个连接顶替（约 5 分钟）

1. 终端 A 的网关在 `home` 下运行，已连接。
2. 终端 B 用第二个 home，连接同一个机器人。先 `cd` 到仓库根目录，再执行：

   ```powershell
   $zc = "$PWD\.venv\Scripts\zycode-chat.exe"
   $t = "$HOME\zychat-test"
   $env:ZYCODE_HOME = "$t\home2"
   $env:PI_USE_MOCK = "1"
   & $zc setup   # Project folder 填 "$t\project" 的完整路径；平台 wecom；同一个 Bot ID 和 Secret
   & $zc run
   ```

3. 预期：终端 B 出现 `connected to WeCom`。终端 A 几秒内出现一行 ERROR：

   ```text
   wecom: another connection of this bot took over; this gateway stops using it (one gateway per bot). Stop the other one and restart this one.
   ```

4. 等 2 分钟。预期：终端 A 没有 `connecting again`，也没有 `connected to WeCom again`。进程仍在运行。
5. 两个终端都按 Ctrl+C。

**判定**：

- **通过**：终端 A 只有那一行 ERROR，且不重连。
- **失败**：两边日志里反复出现 `connected to WeCom` 或 `took over`。

### T4 启动时没有网络（情况 ②，约 5 分钟）

1. 停止网关。断网（同 T2）。
2. 运行 `& $zc run`。
3. 预期：网关不退出，也不卡住。20 秒内出现两行 WARNING（顺序可能不同）：

   ```text
   wecom: the WeCom connection is down (...); connecting again in 1 s
   wecom: not connected to WeCom yet; the gateway keeps trying
   ```

   之后等待时间逐步变长。
4. 等 1 分钟，恢复网络。
5. 预期：最多 30 秒后出现 `wecom: connected to WeCom`。这是第一次连接，所以没有 `again`。
6. 发 `/help`。预期：机器人回复。

### T5 真实模型回归（可选，约 15 分钟）

**警告**：T5 会在你真实的 home 里新建 `chat.toml`，并把凭据存进凭据管理器。真实 home 是 `~\.zycode`；只有旧的 `~\.pi-python` 时，是它（规则见 `packages/pi-chat-gateway/README.md` 的 Set up 一节）。不想这样，就跳过 T5。

目的：确认修复没有破坏正常对话、流式卡片和审批。

1. 停止网关。清除变量：

   ```powershell
   Remove-Item Env:ZYCODE_HOME, Env:PI_HOME, Env:PI_USE_MOCK -ErrorAction SilentlyContinue
   ```

2. 依次运行 `& $zc setup`、`& $zc run`、`& $zc pair`，再按 T0 配对。agent 使用你在 `agent.toml` 里配置的真实模型。
3. 发送：`用 bash 运行 echo hello，再告诉我输出`
4. 预期：
   - 机器人发一张卡片，内容逐步更新。
   - agent 要运行 `bash` 时，机器人发一张 `需要审批` 卡片，带「允许一次」和「拒绝」按钮。
   - 点「允许一次」。卡片几秒内原地变成 `审批：已允许`。
   - 最后的卡片显示 agent 的回答，含 `hello`。
5. 再发一次同样的请求，点「拒绝」。预期：卡片变成 `审批：已拒绝`，命令不运行。

### T6 长时间运行（可选，至少 2 小时，最好过夜）

1. 用 `home` 运行网关（T0 的设置）。
2. 不要操作。每小时发一次 `/help`。
3. 结束后查看：

   ```powershell
   Select-String -Path "$t\home\chat\logs\gateway.log" -Pattern "wecom:" | Select-Object -Last 40
   ```

4. 预期：没有 `is down` 行，除非网络真的中断了。每一条 `is down` 之后都应有 `connected to WeCom again`。机器人回复每一条 `/help`。
5. 把所有 `is down` 行（含括号里的原因）贴到 PR 评论里。真实平台怎样断开（关闭码、心跳超时）还没有验证过，这些行是最有价值的数据。

## 5. 日志对照表

| `wecom:` 之后的文字 | 级别 | 意思 | 要做什么 |
|---|---|---|---|
| `connected to WeCom` | INFO | 第一次连上 | 无 |
| `connected to WeCom again` | INFO | 断开后重新连上 | 无 |
| `the WeCom connection is down (原因); connecting again in N s` | WARNING | 连接断了，N 秒后重试 | 断网期间正常。无故出现时，记下时间和原因 |
| `not connected to WeCom yet; the gateway keeps trying` | WARNING | 启动时第一次连接没成功 | 看相邻一行的原因 |
| `WeCom refused the Bot ID or the Secret (code N)...` | ERROR | 平台拒绝凭据 | 重跑 `setup`，再重启 |
| `another connection of this bot took over...` | ERROR | 被另一个连接顶替 | 停掉另一个网关，重启本网关 |
| `handling a frame failed`（带 traceback） | ERROR | 一个帧处理失败，连接保持 | 把 traceback 贴到 PR 评论里 |
| `the WeCom connection failed`（带 traceback） | WARNING | 适配器内部异常，会自动重试 | 把 traceback 贴到 PR 评论里 |

筛选命令：

```powershell
Select-String -Path "$t\home\chat\logs\gateway.log" -Pattern "connected to WeCom|connection is down|refused|took over|failed"
```

## 6. 出问题时

**机器人没有反应**，按顺序检查：

1. 没配对。运行 `& $zc status`，应显示 `owner ...`。
2. 另一个网关占着连接。看日志里有没有 `took over`。
3. 「可见范围」不含你的账号。
4. 机器人不是「长连接」模式。

**其他常见情况**：

- `/pair` 回复「配对码不对或已过期」：配对码 10 分钟有效。再运行 `& $zc pair`。
- 日志里没有 `connected to WeCom`，也没有 ERROR：运行 `Test-NetConnection openws.work.weixin.qq.com -Port 443`。公司代理可能拦截 WebSocket。
- Secret 正确，仍报 `853000`：重新复制 Bot ID 和 Secret，注意首尾空格。也可以在后台重置 Secret。
- 需要更多细节：用 `& $zc run -v` 运行。

**报告问题时贴出**：

1. 用例编号和你做的步骤。
2. 相关时间段的日志。网关会清除凭据，但贴出前仍要检查一遍。
3. 机器人在企业微信里的表现（截图）。

## 7. 清理

先停止所有网关。再 `cd` 到仓库根目录，执行：

```powershell
foreach ($h in "home", "home2") {
  $env:ZYCODE_HOME = "$t\$h"
  .venv\Scripts\python.exe -c "from pi_agent_core.home import pi_home; from pi_chat_gateway import credential_store as s; print(pi_home(), s.delete(pi_home(), 'wecom'))"
}
Remove-Item Env:ZYCODE_HOME, Env:PI_USE_MOCK -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $t
cmdkey /list | Select-String zycode
```

- 输出 `True`：删除了一条凭据。输出 `False`：本来就没有。
- 最后一行应没有输出。
- 只在用过方法 B 时，用管理员 PowerShell 运行：`Remove-NetFirewallRule -DisplayName "zychat-test-block"`
- 只在做过 T5，并且 T5 之前真实 home 里没有网关配置时，再运行：

  ```powershell
  Remove-Item Env:ZYCODE_HOME, Env:PI_HOME, Env:PI_USE_MOCK -ErrorAction SilentlyContinue
  .venv\Scripts\python.exe -c "from pi_agent_core.home import pi_home; from pi_chat_gateway import credential_store as s; print(pi_home(), s.delete(pi_home(), 'wecom'))"
  ```

  T5 新建的 `chat.toml` 和 `chat\` 文件夹（只含网关的日志和状态）也在这个 home 里，可以删除。

## 8. 测试之后

| 用例 | 内容 | 结果 | 备注 |
|---|---|---|---|
| 自动 | 3.1 到 3.4 | | |
| T0 | 冒烟 | | |
| T1 | 错误的 Secret | | |
| T2 | 断网后恢复 | | |
| T3 | 顶替 | | |
| T4 | 启动时没有网络 | | |
| T5 | 真实模型（可选） | | |
| T6 | 长时间运行（可选） | | |

1. 把上面的结果表贴到 PR 评论里。失败的用例，附上日志。
2. 全部通过时，把 PR 从 Draft 改为 Ready for review。
3. 同时更新两处，写明在真实平台上试了什么、什么时候试的：
   - `packages/pi-chat-gateway/README.md` 的 "Not verified" 里 "WeCom, the connection" 一条。
   - `CHANGELOG.md` 里同一个条目末尾的 **Not verified**。
4. 推送前运行 ruff：`.venv\Scripts\ruff.exe check .` 和 `.venv\Scripts\ruff.exe format --check .`（规则见 `.cursor/rules/pre-push-ruff.mdc`）。

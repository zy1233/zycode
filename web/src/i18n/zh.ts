import { links, release, snippets } from '~/data/site';
import type { Messages } from './types';

export const zh: Messages = {
  lang: 'zh-Hans',
  hreflang: 'zh-Hans',
  ogLocale: 'zh_CN',
  meta: {
    title: 'zycode — 可审计的编程智能体',
    description:
      'zycode 是开源的编程智能体，可用于终端和编辑器。它使用标准的 ACP 协议，遵循书面的事件契约，界面层不接触模型。',
    ogAlt: 'zycode：可审计的编程智能体',
  },
  skip: '跳到正文',
  nav: {
    label: '主导航',
    why: '理念',
    contract: '契约',
    how: '架构',
    features: '功能',
    apps: '应用',
    install: '安装',
    status: '状态',
    blog: '博客',
  },
  ui: {
    github: 'GitHub',
    pypi: 'PyPI',
    x: 'X',
    copy: '复制',
    copied: '已复制',
    replay: '重播演示',
    themeToDark: '切换到深色主题',
    themeToLight: '切换到浅色主题',
    langSwitchLabel: '用英文阅读本页',
    langSwitchText: 'EN',
    home: 'zycode，首页',
    newTab: '在新标签页打开',
  },
  hero: {
    badge: `${release.version} 稳定版`,
    badgeNote: '开源 · MIT 与 Apache-2.0',
    titleBefore: '一个',
    titleEm: '可审计',
    titleAfter: '的编程智能体。',
    lead: 'zycode 的智能体循环小而清晰，并有书面契约。每一轮对话、每一次工具调用，都是可以记录和测试的事件。你可以在终端里用它，也可以在任何支持 ACP 的编辑器里用它。',
    ctaPrimary: '开始使用',
    ctaSecondary: '在 GitHub 查看',
    installLabel: '安装智能体',
    installCommand: 'pip install pi-agent-cli-lc',
    note: '目前项目以 `zypi`（终端界面）和 `pi-agent-cli-lc`（智能体）的名称发布。',
  },
  terminal: {
    label: 'zypi 会话的示意图。智能体读了三个文件，改了一个文件，并运行了测试。',
    title: 'zypi',
    tag: '稳定版',
    prompt: '结账测试在舍入处失败。找出原因并修复。',
    tagFree: '只读 · 不询问',
    tagAsked: '已询问 · 你已允许',
    say1: '总价用的是 `float`。`round(2.675, 2)` 的结果是 2.67，因为 2.675 没有精确的 `float` 表示。改用 `Decimal` 和 `ROUND_HALF_UP`。',
    say2: '完成。结账测试已通过。',
    caption: '示意图，不是录屏。',
  },
  principles: {
    eyebrow: '理念',
    title: '为被检查而造，而不是要你盲信。',
    lead: '编程智能体会改你的文件、跑你的命令。zycode 让每一步都看得见、有界限、能测试。',
    cards: {
      contract: {
        title: '书面的事件契约',
        body: '每次运行都按相同的顺序发出相同的事件。测试把这个顺序固定下来。你可以记录这些事件，并在其上构建。',
      },
      protocol: {
        title: '一个协议，任何客户端',
        body: '智能体通过 stdio 使用 Agent Client Protocol（ACP），没有厂商私有调用。终端界面、Zed 和其他 ACP 客户端启动的是同一个进程。',
      },
      noClient: {
        title: '界面里没有模型客户端',
        body: '`zypi` 没有模型客户端、工具执行器和 MCP 客户端，这些工作都由 Python 智能体完成。对一次真实对话轮次的审计，没有发现 `zypi` 连接机器以外的地址。',
      },
      permission: {
        title: '按声明授权',
        body: '在 `ask` 模式下，除非工具声明自己无害，否则智能体在调用前都会询问。没有任何声明的工具也会被询问。',
      },
      trust: {
        title: '先信任项目',
        body: '项目可以自带扩展、工作流、提示词和技能。只有你信任该项目之后，智能体才会加载它们。这些文件一旦变化，智能体会再次询问。',
      },
      models: {
        title: '任何模型，同一个循环',
        body: 'LangChain 只是通向模型的边界。循环、工具和事件都在我们自己的代码里。可以用 OpenAI、Anthropic、DeepSeek，或任何兼容 OpenAI 的网关。',
      },
    },
  },
  contract: {
    eyebrow: '契约',
    title: '每次运行，同样的事件。',
    lead: '核心循环忠实移植自 pi 项目的智能体循环。它的事件协议就是契约，由测试强制执行。',
    listTitle: '一轮带工具调用的对话',
    notes: {
      agentStart: '运行开始。',
      turnStart: '一轮开始。',
      userMsg: '用户消息。',
      asstStart: '助手消息开始。',
      update: '重复出现。携带文本、思考和工具调用的增量。',
      asstEnd: '助手消息结束。',
      toolStart: '每次工具调用一个事件。',
      toolEnd: '按完成顺序触发。',
      toolResult: '`toolResult` 消息。按来源顺序保存。',
      turnEnd: '这一轮结束。循环可以开始下一轮。',
      agentEnd: '运行结束。',
    },
    rulesTitle: '测试强制执行的四条规则',
    rules: {
      parallel: {
        title: '并行工具',
        body: '`tool_execution_end` 按完成顺序触发。`toolResult` 消息按来源顺序保存。',
      },
      terminate: {
        title: '终止',
        body: '只有当所有已完成的工具结果都设置了 `terminate=True` 时，循环才会跳过下一次模型调用。',
      },
      noRaise: {
        title: '不抛出异常',
        body: '`StreamFn`（调用模型的流式函数）从不抛出异常。失败会变成 `error` 事件，`stop_reason` 为 `error` 或 `aborted`。',
      },
      usage: {
        title: '用量',
        body: '令牌用量取各字段已报告快照的最大值，而不是求和。',
      },
    },
  },
  architecture: {
    eyebrow: '架构',
    title: '部件小，边界清楚。',
    lead: '每一层只做一件事。你可以替换界面、模型提供方或扩展，而不用改循环。',
    layers: {
      zypi: { title: 'zypi', body: '终端界面。负责绘制屏幕，并使用 ACP 通信。' },
      editors: { title: 'Zed 与其他 ACP 客户端', body: '编辑器。启动的是同一个智能体进程。' },
      cli: {
        title: 'pi_agent_cli',
        body: 'ACP 智能体。系统提示词引擎、权限、项目信任和无界面模式。',
      },
      harness: {
        title: 'pi_agent_harness',
        body: '会话、压缩、技能、提示词模板和本地执行环境。',
      },
      core: {
        title: 'pi_agent_core',
        body: '智能体循环、事件协议、工具执行和编程工具。',
      },
      models: {
        title: 'LangChain 流式适配层',
        body: 'OpenAI、Anthropic、DeepSeek，或任何兼容 OpenAI 的网关。',
      },
      extensions: { title: '扩展', body: '使用扩展 API 的 Python 包。' },
    },
    linkAcp: '经 stdio 的 ACP',
    linkModels: 'HTTPS',
    extensionsList: ['联网访问', '目标规划', '工作流', '代码模式', 'MCP', '计算机操作'],
    licenseNote:
      'Python 包使用 MIT 许可。`zypi` 是 grok-build 的分支，已删除所有 `x.ai` 厂商扩展，保持 Apache-2.0 许可。',
  },
  features: {
    eyebrow: '功能',
    title: '今天就能用到的。',
    lead: '这份清单只写代码现在能做的事，不写计划。',
    items: {
      tools: {
        title: '七个编程工具',
        body: '`read`、`edit`、`write`、`bash`、`grep`、`find` 和 `ls`。智能体截断输出时，会有提示告诉模型如何读取其余部分。',
      },
      sessions: {
        title: '可以恢复的会话',
        body: '在界面里用 `/new` 和 `/resume`，或在命令行用 `zypi --continue`。压缩功能让长会话保持在上下文窗口之内。',
      },
      headless: {
        title: '无界面模式',
        body: '在脚本和 CI 里运行 `python -m pi_agent_cli -p "提示词"`。模型调用失败时，它向 stderr 输出错误，并以状态码 1 退出。',
      },
      context: {
        title: '技能与上下文文件',
        body: '智能体会读取 `AGENTS.md` 和 `CLAUDE.md` 上下文文件，并把你的技能列在系统提示词里。',
      },
      extensions: {
        title: '用 Python 写扩展',
        body: '联网搜索与抓取、目标规划、工作流和 MCP 都是独立的包。你也可以用扩展 API 自己写。',
      },
      sandbox: {
        title: '子进程里的工作流',
        body: '工作流脚本在带操作系统限制的子进程里运行。边界是这些限制，审计钩子只是减速带。',
      },
      limits: {
        title: '可以设置的限制',
        body: '可以设置 `max_turns`、每个工具的超时，以及首个令牌之前的重试。每次模型调用前后都会运行钩子。',
      },
      thinking: {
        title: '思考与成本',
        body: '推理参数会映射到各个提供方。思考内容以事件形式流出。智能体会统计每次运行的令牌用量和成本。',
      },
    },
  },
  apps: {
    eyebrow: '应用',
    title: '现在有桌面应用，未来做移动端应用。',
    lead: '桌面应用通过每用户一个守护进程运行同一个智能体；移动端应用已列入计划，还没有代码。',
    desktop: {
      name: 'zycode 桌面应用',
      badge: `早期 · ${release.version}`,
      body: '基于 `longbridge/nsh` 构建。每个安装包里都包含应用本身、`zycode-daemon`（每个用户一个守护进程，用来运行智能体会话）以及同版本的 `zycode-agent`，并与终端和编辑器里的智能体共用同一个主目录。',
      features: [
        '多工作区与 git worktree 侧边栏，支持会话切换。',
        '流式对话，支持轮次中途 `steer` 插话与不落盘的 `/btw` 侧边问答。',
        '审批中心，展示完整参数负载，支持单次允许、始终允许与拒绝。',
        'Diff 审阅器，在项目获得信任前不会执行任何 `git` 子进程。',
        '设置面板，包含项目信任管理、初始化向导（选择 `ask`、`auto` 或 `always-approve`；未信任工作区仍从 `ask` 启动），以及移交 `code`、`cursor` 或 `zed` 打开。',
      ],
      downloadsTitle: `下载（v${release.version}）`,
      platforms: {
        macos: 'macOS（Apple 芯片）',
        windows: 'Windows x86_64（安装程序）',
        linux: 'Linux x86_64（GTK 4.14+）',
      },
      download: '下载',
      notes: [
        '未签名（macOS 构建为 ad hoc 签名）：macOS 和 Windows 首次打开会弹出警告。',
        '中日韩输入法尚未在真实桌面上验收。',
        '目前为 Alpha 版本：内容可能调整，欢迎反馈问题；暂不支持自动更新。',
      ],
      source: '源码与构建命令',
    },
    mobile: {
      name: 'zycode 移动端',
      badge: '计划中',
      body: '路线图 Phase 4 规划基于同一套 `longbridge/nsh` 工程构建移动端应用：先做 Android，再做 iOS。它在你自己的网络里直接连接守护进程；远程中继还没有发布。',
      points: [
        '规划支持跨端审批：在手机上查看并批准或拒绝工具调用。',
        '规划支持通过守护进程远程跟进运行中的智能体会话。',
        '规划与桌面端共用同一套 `apps/zycode-app` 代码库与 Rust 客户端核心。',
      ],
      note: '暂无时间表，部分设计决策尚未敲定，目前没有代码，也没有可下载的包。',
      roadmap: '查看路线图',
    },
  },
  install: {
    eyebrow: '安装',
    title: '装好，然后选一个模型。',
    lead: '终端安装包和 VS Code 扩展都已内置智能体；桌面应用（早期版）见上方「应用」部分；其余方式使用 Python 包。',
    tabListLabel: '安装方式',
    tabs: {
      tui: {
        label: '终端界面',
        heading: '终端界面（zypi）',
        codeLabel: 'bash',
        code: `# 1. 下载安装包：终端界面和智能体在同一个压缩包里（Linux x86_64，无需 Python）
curl -L -o zycode.tar.gz ${links.repo}/releases/download/${release.tag}/zycode-linux-x86_64-${release.version}.tar.gz
sudo mkdir -p /usr/local/lib/zycode
sudo tar -xzf zycode.tar.gz -C /usr/local/lib/zycode
sudo ln -sf /usr/local/lib/zycode/zypi /usr/local/bin/zypi

# 2. 选择提供方、模型和密钥
zypi --setup

# 3. 在你的项目目录里启动
zypi`,
        notes: [
          '安装包里包含 `zypi`、`zycode-agent` 和 `_internal/`（自 1.4.0 起，`_internal/` 必须留在 `zycode-agent` 旁边；`zypi` 会跟随软链接找到它；请先删除旧版 `/usr/local/bin/zycode-agent`）。',
          `ARM 上的 Linux 使用文件 \`zycode-linux-aarch64-${release.version}.tar.gz\`。Apple 芯片的 macOS 使用 \`zycode-darwin-aarch64-${release.version}.tar.gz\`。macOS 的文件由 CI 构建，还没有人实际运行过，也没有签名。`,
          'Linux 二进制需要 glibc 2.39 或更高版本（Ubuntu 24.04 或更新）。',
          '已经用 pip 装了智能体（`pip install pi-agent-cli-lc`）？那就只下载 `zypi`（文件 `zypi-linux-x86_64`），并在启动前运行 `export PI_PYTHON=python3`。只有设置了 `PI_PYTHON`，`zypi` 才会去启动 `python -m pi_agent_cli`。',
          'Windows x86_64 从 1.3.0 起有自己的安装包：`zycode-windows-x86_64-<版本>.zip`，里面是 `zypi.exe`、`zycode-agent.exe` 与 `_internal/`（自 1.4.0 起；请全部解压到同一个文件夹里）。CI 会在 Windows 上构建它并跑单元测试，还没有人在真实的 Windows 终端里运行过，也没有签名。更早的版本请从源码构建 `zypi`，或在 WSL2 中运行。',
        ],
      },
      vscode: {
        label: 'VS Code',
        heading: 'VS Code 扩展',
        codeLabel: 'bash',
        code: `# 或在“扩展”视图搜索 zycode
code --install-extension ${links.vscodeExtensionId}`,
        notes: [
          `扩展 \`${links.vscodeExtensionId}\` 把 zycode 智能体放进 VS Code 的聊天视图。它自带智能体程序，所以不必先安装 Python 智能体。请从 [Visual Studio Marketplace](${links.vscodeMarketplace}) 安装。VSCodium 和其他使用 Open VSX 的编辑器，请从 [Open VSX](${links.openVsx}) 安装。`,
          '扩展已在两个注册表上发布，覆盖五个平台：`linux-x64`、`linux-arm64`、`darwin-arm64`、`darwin-x64` 和 `win32-x64`。',
          '对每个非只读的工具调用，聊天视图都会提问。它有用于 `write` 和 `edit` 的 **Show diff** 按钮、新手引导、Past chats 视图、模式菜单（Ask、Auto、Always approve 和 Plan）以及 Thinking 菜单。可选预览功能：VS Code Agents 窗口（`zycode.agentsWindow.enabled`，默认关闭，自 1.18.0 起内置 `zycode-daemon`）与计算机操作（`zycode.computerUse.*`，默认关闭）。',
          'Auto 不是沙箱。它管住调用写入或运行的内容，不管调用读取或发送的内容。需要边界时，请使用容器或虚拟机。',
          '内置的智能体没有代码签名，并且只有 OpenAI 格式的提供方。项目所有者在 Windows 上测试了 1.0.0 的安装，以及从 0.1.0 到 1.0.0 的更新（2026-11-12）。2026-11-17，他在 Windows 上用真实模型运行了 1.4.0：max 等级可用；在 agent.toml 中设置 context_window 后，Context 行会显示。Windows 上的其余流程（在终端中进行首次运行设置、未签名的智能体在其他机器上或在杀毒软件下的表现）、所有 macOS 流程，以及 Linux 上真实 VS Code 中的使用，都尚未验证。',
        ],
      },
      zed: {
        label: 'Zed',
        heading: 'Zed（自定义智能体）',
        codeLabel: 'settings.json',
        code: snippets.zed,
        notes: [
          '先安装 [uv](https://docs.astral.sh/uv/)。智能体还不在 Zed 的 ACP 注册表里，所以要作为自定义智能体添加。',
          '先在终端里运行一次 `--setup`，或把模型写进 `~/.zycode/agent.toml`（已有安装仍用 `~/.pi-python`）。',
          '使用 OpenAI 或 Anthropic 时，把 `[deepseek]` 换成 `[openai]` 或 `[anthropic]`。',
        ],
      },
      headless: {
        label: '无界面',
        heading: '无界面（脚本与 CI）',
        codeLabel: 'bash',
        code: `pip install pi-agent-cli-lc

# 一条提示词，没有界面
python -m pi_agent_cli -p "Explain this codebase" --cwd /path/to/project

# 不需要模型和密钥：脚本化的测试替身
PI_USE_MOCK=1 python -m pi_agent_cli -p "hello" --cwd .`,
        notes: [
          '模型调用失败时，会向 stderr 输出 `error: <原因>`，并以状态码 1 退出。',
          '无界面运行从不提问。它会使用你之前对项目信任问题给出的答案。',
        ],
      },
      python: {
        label: 'Python 库',
        heading: 'Python 库',
        codeLabel: 'python',
        code: snippets.python,
        notes: [
          '用 `pip install "pi-agent-core-lc[openai]"` 安装。其他提供方使用 `[anthropic]` 或 `[deepseek]`。',
          '整个测试套件不需要 API 密钥，因为它使用模拟的流。',
        ],
      },
    },
  },
  status: {
    eyebrow: '状态',
    title: '如实的状态。',
    lead: `zycode ${release.version} 正式稳定。下表说明各个组件的当前状态。`,
    columns: { component: '组件', level: '状态', role: '作用', source: '获取方式' },
    levels: { stable: '稳定', beta: '测试', alpha: '早期' },
    where: {
      pypi: 'PyPI',
      releases: 'GitHub Releases',
      marketplace: 'VS Code Marketplace',
      openVsx: 'Open VSX',
      direct: 'dl.zycode.dev（最新版）',
      crates: 'crates.io（zycode-pi，自 1.5.0 起）',
    },
    descriptions: {
      core: '智能体循环、事件、工具、LangChain 适配器',
      harness: '会话、压缩、技能、执行环境',
      cli: 'ACP 智能体与无界面模式',
      zypi: '终端界面（预编译版：Linux x86_64、Linux aarch64 与 macOS arm64；Windows x86_64 从 1.3.0 起提供，1.7.0 前在 Windows 10 上做过手工检查；自 1.6.0 起默认运行 pi-rust，ZYCODE_ENGINE=python 运行 Python 版 agent；自 1.7.0 起 pi-rust 在 zypi 进程内运行）',
      vscode: 'VS Code 扩展。已在两个注册表上发布，覆盖五个平台。项目所有者在 Windows 上测试了 1.0.0 的安装，以及从 0.1.0 到 1.0.0 的更新（2026-11-12）。2026-11-17，他在 Windows 上用真实模型运行了 1.4.0（max 等级和 Context 行）。Windows 上的其余流程、macOS 和 Linux 尚未验证。',
      webAccess: '联网搜索与抓取',
      goalX: '目标规划',
      workflows: '工作流',
      mcp: '编辑器传入的 MCP 服务器',
      codemode: '代码编排工具调用与按需延迟工具发现',
      computerUse: '可选的 cua-driver 桌面自动化（自 1.4.0 起，默认关闭）。macOS、Windows 与 Linux 上针对真实 cua-driver 的实机 GUI 自动化尚未验收。',
      chatGateway: '在飞书 / Lark、Slack 或企业微信中使用智能体（自 1.3.0 起）。Slack 尚未在真实的工作区中运行过。企业微信的连接与卡片显示在真实租户上试过（Windows）。自 1.6.0 起，chat.toml 里写 backend = "daemon" 时，会话经 zycode-daemon 运行（只在 Linux 上测过，没有用真实租户与真实 agent）。',
      desktop: '桌面应用，内含 daemon 与智能体（自 1.3.0 起：Linux x86_64、macOS arm64、Windows x86_64）。未签名。中日韩输入法尚未在真实桌面上验收。',
      daemon: '每个用户一个进程，为桌面应用运行智能体会话（自 1.3.0 起：Linux x86_64 与 aarch64、macOS arm64、Windows x86_64；自 1.4.0 起增加 macOS x86_64 与可选的 VS Code Agents 窗口 AHP 端点）',
      piRust: 'Rust 版智能体，stdio ACP（自 1.3.0 起，平台与 daemon 相同，自 1.4.0 起含 macOS x86_64）。自 1.5.0 起有 Auto 模式、技能、MCP、web_search、fetch_url 与 /goal，只在 Linux 上验证。暂无 workflow 与 codemode。自 1.6.0 起是 zypi 的默认引擎；自 1.11.0 起也是桌面应用的默认引擎，并可在 VS Code 扩展的设置里选用。',
    },
    next: '下一步：见[路线图](https://github.com/zy1233/zycode/blob/main/README.zh-CN.md#路线图)，没有日期。部分基础工作已列入计划；Windows x86_64 预编译版 `zypi` 已在仓库中完成，从 1.3.0 起发布；共享守护进程与桌面应用、Rust 引擎 `pi-rust` 自 1.3.0 起以 alpha 版发布；已定（2026-12-09）默认引擎仍是 Python 版 agent，守护进程可运行两种引擎；已定（2026-12-11）自 1.6.0 起 `zypi` 的默认引擎换成 `pi-rust`（2026-12-24 已定桌面应用自 1.11.0 起也换；VS Code 待定）；自 1.7.0 起 `zypi` 在自己的进程内运行 `pi-rust`（第 3 阶段，已完成）；两者的第一轮部分对比已在仓库中，完整对比尚未完成；移动端应用已列入计划，先做 Android（2026-12-22 决定），还没有代码。不做 `zypi` 的 macOS x86_64 版本，`zypi` 也没有自动更新。',
  },
  evidence: {
    eyebrow: '证据',
    title: '我们公开测试方法，也公开出过的错。',
    lead: 'zycode、pi 和 MiniMax Code 用同一个模型做同样的 24 道题，每题 4 次。没有证明 zycode 更省，pi 通过得最多。',
    tableTitle: '每个程序运行 96 次',
    columns: { program: '程序', passed: '通过', cost: '每次通过的花费' },
    tableNote: ['24 题 × 4 次', 'Muse Ember 1.1', '2026-12-28'],
    readTitle: '如何理解这些数字',
    points: [
      '花费：没有证明有差别。zycode 每次通过的花费是 MiniMax Code 的 1.03 倍（95% 区间 0.85 到 1.24），是 pi 的 0.91 倍（0.77 到 1.11）。两个区间都包含 1。',
      '通过率：pi 比 zycode 高 7.3 个百分点（95% 区间 0.0 到 14.6）。这是迹象，不是证明。zycode 和 MiniMax Code 分不出高低。',
      'zycode 是我们开发的，测试也是我们自己跑的。有 3 条规则是看到结果之后才定的。报告列出了其他算法，没有一种能证明 zycode 更省。',
      '这次只有 1 个模型、1 家服务商和 24 道题。换一个模型，顺序可能会变。zycode 用的是 Rust 引擎 `pi-rust`。',
      '这不是排行榜成绩。[早先的 30 题测试](https://github.com/zy1233/zycode/blob/main/docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md)用了另一个引擎和另一个模型，结果不能和这张表比较。',
    ],
    ctaPost: '阅读博客文章',
    ctaReport: '完整报告',
  },
  open: {
    eyebrow: '开源',
    title: '可读，可运行，可修改。',
    body: 'Python 包使用 MIT 许可。`zypi` 是 `xai-org/grok-build` 的分支，保持 Apache-2.0 许可。',
    unofficial:
      'zycode 基于 pi 项目的 `pi-agent-core` 移植而来。这是一个非官方项目，与 pi 项目及其维护者没有隶属关系，也没有得到他们的认可或维护。',
    ctaStar: '在 GitHub 加星',
    ctaIssue: '提交 issue',
    ctaChangelog: '查看更新日志',
  },
  footer: {
    tagline: '一个可以审计的编程智能体。',
    groups: { project: '项目', docs: '文档', more: '相关' },
    links: {
      github: 'GitHub 源码',
      blog: '博客',
      releases: '发布页',
      changelog: '更新日志',
      issues: 'Issues',
      design: '设计文档',
      tuiGuide: '终端界面指南',
      windows: 'Windows 说明',
      benchmark: '基准报告',
      acp: 'Agent Client Protocol',
      pi: 'pi 项目',
    },
    legal: '以 MIT 与 Apache-2.0 许可开源。',
    built: '使用 Astro 构建，托管在 Cloudflare。',
  },
  blog: {
    metaTitle: '博客 — zycode',
    metaDescription: 'zycode 的工程笔记、版本更新、架构设计与基准测试复盘。',
    eyebrow: '博客',
    title: '工程笔记与版本更新。',
    lead: '记录编程智能体架构、ACP 协议、版本发布与评测复盘。支持中英文文章。',
    rss: 'RSS 订阅',
    rssTitle: 'zycode 博客 RSS 订阅源',
    filterLabel: '按语言筛选文章',
    filterAll: '全部',
    filterEn: 'English',
    filterZh: '中文',
    langBadgeEn: 'EN',
    langBadgeZh: '中文',
    draftBadge: '草稿',
    emptyAll: '暂未发布文章。',
    emptyFiltered: '该语言下暂无文章。',
    countAnnouncement: '当前显示 {count} 篇文章。',
    readMinutes: '约 {min} 分钟阅读',
    updatedLabel: '更新于',
    readOtherLang: 'Read in English',
    backToBlog: '全部文章',
    breadcrumbLabel: '面包屑',
    breadcrumbHome: '首页',
    breadcrumbBlog: '博客',
    prevPost: '上一篇',
    nextPost: '下一篇',
    postNavLabel: '更多文章',
  },
  notFound: {
    title: '找不到页面',
    body: '这个地址没有对应的页面。This address has no page.',
    back: '返回首页',
  },
};

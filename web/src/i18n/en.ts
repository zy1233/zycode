import { links, release, snippets } from '~/data/site';
import type { Messages } from './types';

export const en: Messages = {
  lang: 'en',
  hreflang: 'en',
  ogLocale: 'en_US',
  meta: {
    title: 'zycode — a coding agent you can audit',
    description:
      'zycode is an open-source coding agent for your terminal and your editor. It speaks ACP, follows a written event contract, and keeps model access out of the UI.',
    ogAlt: 'zycode: a coding agent you can audit',
  },
  skip: 'Skip to content',
  nav: {
    label: 'Main',
    why: 'Why',
    contract: 'Contract',
    how: 'Architecture',
    features: 'Features',
    apps: 'Apps',
    install: 'Install',
    status: 'Status',
    blog: 'Blog',
  },
  ui: {
    github: 'GitHub',
    pypi: 'PyPI',
    x: 'X',
    copy: 'Copy',
    copied: 'Copied',
    replay: 'Replay the demo',
    themeToDark: 'Switch to the dark theme',
    themeToLight: 'Switch to the light theme',
    langSwitchLabel: 'Read this page in Chinese',
    langSwitchText: '中文',
    home: 'zycode, home page',
    newTab: 'opens in a new tab',
  },
  hero: {
    badge: `${release.version} stable`,
    badgeNote: 'Open source · MIT and Apache-2.0',
    titleBefore: 'A coding agent you can\u00a0',
    titleEm: 'audit',
    titleAfter: '.',
    lead: 'zycode runs a small agent loop with a written contract. Every turn and every tool call is an event that you can log and test. Use it in your terminal, or in any editor that speaks ACP.',
    ctaPrimary: 'Get started',
    ctaSecondary: 'View on GitHub',
    installLabel: 'Install the agent',
    installCommand: 'pip install pi-agent-cli-lc',
    note: 'Today the project ships as `zypi` (the terminal UI) and `pi-agent-cli-lc` (the agent).',
  },
  terminal: {
    label: 'An illustration of a zypi session. The agent reads three files, edits one, and runs the tests.',
    title: 'zypi',
    tag: 'stable',
    prompt: 'The checkout test fails on rounding. Find the cause and fix it.',
    tagFree: 'read-only · no prompt',
    tagAsked: 'asked · you allowed',
    say1: 'The totals use `float`. `round(2.675, 2)` gives 2.67, because 2.675 has no exact `float` form. Use `Decimal` with `ROUND_HALF_UP`.',
    say2: 'Done. The checkout tests pass.',
    caption: 'Illustration. This is not a recording.',
  },
  principles: {
    eyebrow: 'Why',
    title: 'Built to be checked, not trusted.',
    lead: 'A coding agent changes your files and runs your commands. zycode makes each of these steps visible, limited and testable.',
    cards: {
      contract: {
        title: 'A written event contract',
        body: 'Each run emits the same events in the same order. Tests keep that order fixed. You can log the events and build on them.',
      },
      protocol: {
        title: 'One protocol, any client',
        body: 'The agent speaks the Agent Client Protocol (ACP) over stdio, with no vendor-specific calls. The terminal UI, Zed and other ACP clients start the same process.',
      },
      noClient: {
        title: 'A UI with no model client',
        body: '`zypi` has no model client, no tool runner and no MCP client. The Python agent does that work. An audit of one real turn found no connection from `zypi` to an address outside the machine.',
      },
      permission: {
        title: 'Permission by declaration',
        body: 'In `ask` mode, the agent asks before a tool call unless the tool declares that it is harmless. A tool that declares nothing is asked about.',
      },
      trust: {
        title: 'Project trust',
        body: 'A project can ship extensions, workflows, prompts and skills. The agent loads them only after you trust the project. It asks again when one of those files changes.',
      },
      models: {
        title: 'Any model, one loop',
        body: 'LangChain is only the boundary to the model. The loop, the tools and the events stay in our code. Use OpenAI, Anthropic, DeepSeek or an OpenAI-compatible gateway.',
      },
    },
  },
  contract: {
    eyebrow: 'Contract',
    title: 'The same events, every run.',
    lead: 'The core loop is a faithful port of the agent loop of the pi project. Its event protocol is a contract, and tests enforce it.',
    listTitle: 'One turn with a tool call',
    notes: {
      agentStart: 'The run starts.',
      turnStart: 'A turn starts.',
      userMsg: 'The user message.',
      asstStart: 'The assistant message starts.',
      update: 'Repeats. Carries text, thinking and tool-call deltas.',
      asstEnd: 'The assistant message ends.',
      toolStart: 'One event for each tool call.',
      toolEnd: 'Fires in completion order.',
      toolResult: 'The `toolResult` messages. Saved in source order.',
      turnEnd: 'The turn ends. The loop can start another turn.',
      agentEnd: 'The run ends.',
    },
    rulesTitle: 'Four rules that tests enforce',
    rules: {
      parallel: {
        title: 'Parallel tools',
        body: '`tool_execution_end` fires in completion order. `toolResult` messages are saved in source order.',
      },
      terminate: {
        title: 'Terminate',
        body: 'The loop skips the next model call only when all finalized tool results set `terminate=True`.',
      },
      noRaise: {
        title: 'No raised errors',
        body: 'The stream function never raises. A failure becomes an `error` event, with `stop_reason` set to `error` or `aborted`.',
      },
      usage: {
        title: 'Usage',
        body: 'Token usage is the per-field maximum of the reported snapshots, not their sum.',
      },
    },
  },
  architecture: {
    eyebrow: 'Architecture',
    title: 'Small parts with clear borders.',
    lead: 'Each layer has one job. You can replace the UI, the model provider or an extension without a change to the loop.',
    layers: {
      zypi: { title: 'zypi', body: 'The terminal UI. It draws the screen and talks ACP.' },
      editors: { title: 'Zed and other ACP clients', body: 'Editors. They start the same agent process.' },
      cli: {
        title: 'pi_agent_cli',
        body: 'The ACP agent. System prompt engine, permissions, project trust and headless mode.',
      },
      harness: {
        title: 'pi_agent_harness',
        body: 'Sessions, compaction, skills, prompt templates and the local execution environment.',
      },
      core: {
        title: 'pi_agent_core',
        body: 'The agent loop, the event protocol, tool execution and the coding tools.',
      },
      models: {
        title: 'LangChain stream function',
        body: 'OpenAI, Anthropic, DeepSeek or any OpenAI-compatible gateway.',
      },
      extensions: { title: 'Extensions', body: 'Python packages that use the extension API.' },
    },
    linkAcp: 'ACP over stdio',
    linkModels: 'HTTPS',
    extensionsList: ['web access', 'goal planning', 'workflows', 'code mode', 'MCP', 'computer use'],
    licenseNote:
      'The Python packages use the MIT license. `zypi` is a fork of grok-build with all `x.ai` vendor extensions removed. It keeps the Apache-2.0 license.',
  },
  features: {
    eyebrow: 'Features',
    title: 'What you get today.',
    lead: 'This list shows what the code does now. It does not show plans.',
    items: {
      tools: {
        title: 'Seven coding tools',
        body: '`read`, `edit`, `write`, `bash`, `grep`, `find` and `ls`. When the agent cuts an output, a notice tells the model how to read the rest.',
      },
      sessions: {
        title: 'Sessions that you can resume',
        body: 'Use `/new` and `/resume` in the UI, or `zypi --continue` on the command line. Compaction keeps a long session inside the context window.',
      },
      headless: {
        title: 'Headless mode',
        body: 'Run `python -m pi_agent_cli -p "prompt"` in scripts and CI. If the model call fails, it prints the error to stderr and exits with status 1.',
      },
      context: {
        title: 'Skills and context files',
        body: 'The agent reads `AGENTS.md` and `CLAUDE.md` context files. It lists your skills in the system prompt.',
      },
      extensions: {
        title: 'Extensions in Python',
        body: 'Web search and fetch, goal planning, workflows and MCP ship as separate packages. You can write your own with the extension API.',
      },
      sandbox: {
        title: 'Workflows in a child process',
        body: 'Workflow scripts run in a child process with operating-system limits. The limits are the boundary. The audit hook is only a speed bump.',
      },
      limits: {
        title: 'Limits that you can set',
        body: 'Set `max_turns`, a timeout for each tool, and retries before the first token. Hooks run before and after each model call.',
      },
      thinking: {
        title: 'Thinking and cost',
        body: 'Reasoning parameters map to each provider. Thinking streams as events. The agent tracks token usage and cost for each run.',
      },
    },
  },
  apps: {
    eyebrow: 'Apps',
    title: 'A desktop app now. A mobile app later.',
    lead: 'The desktop app runs the same agent through one daemon per user. A mobile app is planned, with no code yet.',
    desktop: {
      name: 'zycode Desktop',
      badge: `Alpha · ${release.version}`,
      body: 'Built with `longbridge/nsh`. Each download holds the app, `zycode-daemon` (one daemon per user running the agent sessions), and the `zycode-agent` of the same release. It uses the same home directory as the terminal and editor agent.',
      features: [
        'Multi-workspace and git worktree sidebar with session switcher.',
        'Streaming chat with mid-turn `steer` and ephemeral `/btw` side drawer.',
        'Approval center showing full payloads with Allow once, Allow always, and Reject.',
        'Diff reviewer that runs no `git` subprocess until the project is trusted.',
        'Settings with project trust manager, setup wizard (`ask`, `auto`, or `always-approve`; untrusted workspaces still start in `ask`), and handoff to `code`, `cursor`, or `zed`.',
      ],
      downloadsTitle: `Downloads (v${release.version})`,
      platforms: {
        macos: 'macOS (Apple silicon)',
        windows: 'Windows x86_64 (installer)',
        linux: 'Linux x86_64 (GTK 4.14+)',
      },
      download: 'Download',
      notes: [
        'Not signed (the macOS build is signed ad hoc): macOS and Windows show a warning the first time.',
        'CJK input on a real desktop is not signed off.',
        'Alpha release: expect changes, and report what you find. There is no automatic update.',
      ],
      source: 'Source and build commands',
    },
    mobile: {
      name: 'zycode Mobile',
      badge: 'Planned',
      body: 'Phase 4 plans a mobile app from the same `longbridge/nsh` project: Android first, then iOS. It connects to your daemon directly on your own network. A remote relay is still a proposal.',
      points: [
        'The plan proposes cross-device approval so you can approve or reject tool calls from your phone.',
        'The plan proposes following a running session remotely through the daemon.',
        'The plan proposes building on the same `apps/zycode-app` codebase and Rust client core as the desktop app.',
      ],
      note: 'No date. Some design decisions are still open. There is no code and nothing to download yet.',
      roadmap: 'Read the roadmap',
    },
  },
  install: {
    eyebrow: 'Install',
    title: 'Install it, then pick a model.',
    lead: 'The terminal bundle and the VS Code extension have the agent inside. For the desktop app (alpha), see the Apps section above. The other ways use the Python package.',
    tabListLabel: 'Ways to install',
    tabs: {
      tui: {
        label: 'Terminal UI',
        heading: 'Terminal UI (zypi)',
        codeLabel: 'bash',
        code: `# 1. Download the bundle: the terminal UI and the agent in one archive (Linux x86_64, no Python needed)
curl -L -o zycode.tar.gz ${links.repo}/releases/download/${release.tag}/zycode-linux-x86_64-${release.version}.tar.gz
sudo mkdir -p /usr/local/lib/zycode
sudo tar -xzf zycode.tar.gz -C /usr/local/lib/zycode
sudo ln -sf /usr/local/lib/zycode/zypi /usr/local/bin/zypi

# 2. Choose a provider, a model and a key
zypi --setup

# 3. Start it in your project
zypi`,
        notes: [
          'The bundle holds `zypi`, `zycode-agent`, and `_internal/` (from 1.4.0, keep `_internal/` next to `zycode-agent`; `zypi` follows the symlink to find it; remove any older `/usr/local/bin/zycode-agent` first).',
          `For Linux on ARM, use the file \`zycode-linux-aarch64-${release.version}.tar.gz\`. For macOS with Apple silicon, use \`zycode-darwin-aarch64-${release.version}.tar.gz\`. CI builds the macOS file. A person has not run it yet. It is not signed.`,
          'The Linux binary needs glibc 2.39 or newer (Ubuntu 24.04 or later).',
          'Do you already have the agent from pip (`pip install pi-agent-cli-lc`)? Then download only `zypi` (the file `zypi-linux-x86_64`), and run `export PI_PYTHON=python3` before you start it. `zypi` starts `python -m pi_agent_cli` only when you set `PI_PYTHON`.',
          'Windows x86_64 gets its own bundle from 1.3.0: `zycode-windows-x86_64-<version>.zip` with `zypi.exe`, `zycode-agent.exe`, and `_internal/` from 1.4.0 (unpack all into one folder). CI builds it and runs its unit tests on Windows. A person has not run it in a real Windows terminal yet. It is not signed. For an earlier release, build `zypi` from source or run it in WSL2.',
        ],
      },
      vscode: {
        label: 'VS Code',
        heading: 'VS Code extension',
        codeLabel: 'bash',
        code: `# Or search for zycode in Extensions
code --install-extension ${links.vscodeExtensionId}`,
        notes: [
          `The extension \`${links.vscodeExtensionId}\` puts the zycode agent in a chat view in VS Code. It has the agent program inside, so you do not install the Python agent first. Install it from the [Visual Studio Marketplace](${links.vscodeMarketplace}). For VSCodium and other editors that use Open VSX, install it from [Open VSX](${links.openVsx}).`,
          'The extension is published on both registries for five platforms: `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64` and `win32-x64`.',
          'The chat view asks a question for each tool call that is not read-only. It has a **Show diff** button for `write` and `edit`, a getting-started guide, a Past chats view, a mode menu (Ask, Auto, Always approve and Plan) and a Thinking menu. Optional opt-in previews: VS Code Agents window (`zycode.agentsWindow.enabled`, off by default, bundles `zycode-daemon` from 1.18.0) and computer use (`zycode.computerUse.*`, off by default).',
          'Auto is not a sandbox. It guards what a call writes or runs. It does not guard what a call reads or sends. Use a container or a virtual machine if you need a boundary.',
          'The bundled agent is not code-signed, and it has only the OpenAI-format provider. The project owner tested the install of 1.0.0 and the update from 0.1.0 to 1.0.0 on Windows (2026-11-12). On 2026-11-17 he ran 1.4.0 on Windows with a real model: the max level is usable, and the Context row shows after context_window is set in agent.toml. The rest of the Windows flow (the first-run setup in a terminal, the unsigned agent on other machines or under an antivirus), all macOS flows, and Linux in a real VS Code are not verified.',
        ],
      },
      zed: {
        label: 'Zed',
        heading: 'Zed (custom agent)',
        codeLabel: 'settings.json',
        code: snippets.zed,
        notes: [
          'Install [uv](https://docs.astral.sh/uv/) first. The agent is not in the Zed ACP registry, so add it as a custom agent.',
          'Run `--setup` once in a terminal, or put the model in `~/.zycode/agent.toml` (an existing install keeps `~/.pi-python`).',
          'Use `[openai]` or `[anthropic]` instead of `[deepseek]` for those providers.',
        ],
      },
      headless: {
        label: 'Headless',
        heading: 'Headless (scripts and CI)',
        codeLabel: 'bash',
        code: `pip install pi-agent-cli-lc

# One prompt, no UI
python -m pi_agent_cli -p "Explain this codebase" --cwd /path/to/project

# No model, no key: a scripted test double
PI_USE_MOCK=1 python -m pi_agent_cli -p "hello" --cwd .`,
        notes: [
          'A failed model call prints `error: <reason>` to stderr and exits with status 1.',
          'Headless runs never ask a question. They use an answer that you gave before about project trust.',
        ],
      },
      python: {
        label: 'Python library',
        heading: 'Python library',
        codeLabel: 'python',
        code: snippets.python,
        notes: [
          'Install with `pip install "pi-agent-core-lc[openai]"`. Use `[anthropic]` or `[deepseek]` for other providers.',
          'The whole test suite runs without an API key, because it uses a mock stream.',
        ],
      },
    },
  },
  status: {
    eyebrow: 'Status',
    title: 'The status, as it is.',
    lead: `zycode ${release.version} is stable. This table shows the status of every component.`,
    columns: { component: 'Component', level: 'Status', role: 'What it does', source: 'Get it from' },
    levels: { stable: 'Stable', beta: 'Beta', alpha: 'Alpha' },
    where: {
      pypi: 'PyPI',
      releases: 'GitHub Releases',
      marketplace: 'VS Code Marketplace',
      openVsx: 'Open VSX',
      direct: 'dl.zycode.dev (latest)',
      crates: 'crates.io (zycode-pi, from 1.5.0)',
    },
    descriptions: {
      core: 'Agent loop, events, tools, LangChain adapter',
      harness: 'Sessions, compaction, skills, execution environment',
      cli: 'ACP agent and headless mode',
      zypi: 'Terminal UI (prebuilt for Linux x86_64, Linux aarch64, and macOS arm64; Windows x86_64 from 1.3.0, checked by hand on Windows 10 for 1.7.0; from 1.6.0 it runs pi-rust by default, and ZYCODE_ENGINE=python runs the Python agent; from 1.7.0 pi-rust runs inside the zypi process)',
      vscode: 'VS Code extension. It is published on both registries for five platforms. The project owner tested the install of 1.0.0 and the update from 0.1.0 to 1.0.0 on Windows (2026-11-12). On 2026-11-17 he ran 1.4.0 on Windows with a real model (the max level and the Context row). The rest of the Windows flow, macOS and Linux are not verified.',
      webAccess: 'Web search and fetch',
      goalX: 'Goal planning',
      workflows: 'Workflows',
      mcp: 'MCP servers that the editor passes',
      codemode: 'Programmatic tool orchestration and deferred tool discovery',
      computerUse: 'Optional desktop automation via cua-driver (from 1.4.0, off by default). Live GUI automation against real cua-driver on macOS, Windows, and Linux has not been signed off.',
      chatGateway: 'Use the agent from Feishu / Lark, Slack or WeCom (from 1.3.0). Slack has not run against a live workspace. The connection and the cards of WeCom were tried on a live tenant (Windows). From 1.6.0, backend = "daemon" in chat.toml runs the chats through zycode-daemon (tested on Linux only, without a live tenant or a real agent).',
      desktop: 'Desktop app with the daemon and the agent inside (from 1.3.0: Linux x86_64, macOS arm64, Windows x86_64). Not signed. CJK input is not signed off on a real desktop.',
      daemon: 'One process per user that runs the agent sessions for the desktop app (from 1.3.0: Linux x86_64 and aarch64, macOS arm64, Windows x86_64; macOS x86_64 and opt-in AHP endpoint for the VS Code Agents window from 1.4.0)',
      piRust: 'The agent in Rust, over stdio ACP (from 1.3.0, same platforms as the daemon including macOS x86_64 from 1.4.0). From 1.5.0 it has Auto mode, skills, MCP, web_search, fetch_url and /goal, verified on Linux only. No workflow or codemode yet. From 1.6.0, the default engine of zypi; from the next release, also of the desktop app, and in the VS Code extension as an option.',
    },
    next: 'Next: see the [roadmap](https://github.com/zy1233/zycode#roadmap). It has no dates. Some base work is planned. A prebuilt `zypi` for Windows x86_64 is done in the repository and ships from 1.3.0. A shared daemon with a desktop app, and the Rust engine `pi-rust`, ship as alpha from 1.3.0. It is decided (2026-12-09) that the Python agent stays the default engine and that the daemon can run either engine, and decided (2026-12-11) that `zypi` takes `pi-rust` as its default engine from 1.6.0 (decided on 2026-12-24 for the desktop app too, from 1.11.0; VS Code is not decided); from 1.7.0 `zypi` runs `pi-rust` inside its own process (Phase 3, done); a first, partial comparison of the two is in the repository, and the full comparison is not done. A mobile app is planned, Android first (decided 2026-12-22), with no code yet. There is no macOS x86_64 build of `zypi`, and `zypi` has no automatic update.',
  },
  evidence: {
    eyebrow: 'Evidence',
    title: 'We publish how we test, and what went wrong.',
    lead: 'zycode, pi and MiniMax Code did the same 24 tasks with the same model, four times each. The test does not show that zycode is cheaper, and pi passed most often.',
    tableTitle: '96 runs for each program',
    columns: { program: 'Program', passed: 'Passed', cost: 'Cost for each pass' },
    tableNote: ['24 tasks × 4 runs', 'Muse Ember 1.1', '2026-12-28'],
    readTitle: 'How to read these numbers',
    points: [
      'Cost: no difference is shown. The cost for each pass of zycode is 1.03 times that of MiniMax Code (95% interval 0.85 to 1.24) and 0.91 times that of pi (0.77 to 1.11). Both intervals include 1.',
      'Pass rate: pi is 7.3 points ahead of zycode (95% interval 0.0 to 14.6). That is a sign, not a proof. zycode and MiniMax Code cannot be told apart.',
      'We develop zycode, and we ran this test ourselves. Three rules came after we had seen results. The report shows the other ways to count, and none of them shows that zycode is cheaper.',
      'This is one model, one provider and 24 tasks. With another model, the order can change. zycode ran with its Rust engine, `pi-rust`.',
      'This is not a leaderboard entry. An [earlier test of 30 tasks](https://github.com/zy1233/zycode/blob/main/docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md) used another engine and another model, so you cannot compare its result with this table.',
    ],
    ctaPost: 'Read the blog post',
    ctaReport: 'Full report (in Chinese)',
  },
  open: {
    eyebrow: 'Open source',
    title: 'Read it. Run it. Change it.',
    body: 'The Python packages use the MIT license. `zypi` is a fork of `xai-org/grok-build` and keeps the Apache-2.0 license.',
    unofficial:
      'zycode builds on a port of `pi-agent-core` from the pi project. This is an unofficial project. It is not affiliated with, endorsed by or maintained by the pi project or its maintainers.',
    ctaStar: 'Star on GitHub',
    ctaIssue: 'Open an issue',
    ctaChangelog: 'Read the changelog',
  },
  footer: {
    tagline: 'A coding agent you can audit.',
    groups: { project: 'Project', docs: 'Documents', more: 'Related' },
    links: {
      github: 'Source on GitHub',
      blog: 'Blog',
      releases: 'Releases',
      changelog: 'Changelog',
      issues: 'Issues',
      design: 'Design',
      tuiGuide: 'Terminal UI guide',
      windows: 'Windows notes',
      benchmark: 'Benchmark report',
      acp: 'Agent Client Protocol',
      pi: 'The pi project',
    },
    legal: 'Open source under the MIT and Apache-2.0 licenses.',
    built: 'Built with Astro. Hosted on Cloudflare.',
  },
  blog: {
    metaTitle: 'Blog — zycode',
    metaDescription: 'Engineering notes, release updates, architecture decisions, and benchmark reports from zycode.',
    eyebrow: 'Blog',
    title: 'Engineering notes and releases.',
    lead: 'Articles on coding agent architecture, ACP, releases, and evaluation. Published in English and Chinese.',
    rss: 'RSS feed',
    rssTitle: 'zycode blog RSS feed',
    filterLabel: 'Filter articles by language',
    filterAll: 'All',
    filterEn: 'English',
    filterZh: '中文',
    langBadgeEn: 'EN',
    langBadgeZh: '中文',
    draftBadge: 'Draft',
    emptyAll: 'No articles published yet.',
    emptyFiltered: 'No articles match this language filter.',
    countAnnouncement: 'Showing {count} articles.',
    readMinutes: '{min} min read',
    updatedLabel: 'Updated',
    readOtherLang: '阅读中文版',
    backToBlog: 'All articles',
    breadcrumbLabel: 'Breadcrumbs',
    breadcrumbHome: 'Home',
    breadcrumbBlog: 'Blog',
    prevPost: 'Older',
    nextPost: 'Newer',
    postNavLabel: 'More articles',
  },
  notFound: {
    title: 'Page not found',
    body: 'This address has no page. 这个地址没有对应的页面。',
    back: 'Back to the home page',
  },
};

import type { DesktopPlatformId, Level, PackageId, WhereId } from '~/i18n/types';

/** The GitHub repository. Every link to the source starts here. */
export const repo = 'https://github.com/zy1233/zycode';

/**
 * The release that the install text names. Change it with each release.
 * README.md and docs/TUI-AND-CODE-AGENT.md name the same release in their download commands.
 * The download commands name a tag, not "latest", because the file name holds the version:
 * after the next release, "latest" would point to a release that has no file of that name.
 */
export const release = { version: '1.12.0', tag: 'v1.12.0' } as const;

/**
 * Base URL for packaged app installers on GitHub Releases (fallback when DESKTOP_DOWNLOAD_BASE="").
 */
export const downloadBase = `${repo}/releases/download/${release.tag}`;

/**
 * Standalone Cloudflare R2 custom domain for the 3 latest desktop installers.
 * Override with DESKTOP_DOWNLOAD_BASE="" at build time to fall back to GitHub Releases.
 */
const desktopR2Base = (process.env.DESKTOP_DOWNLOAD_BASE ?? 'https://dl.zycode.dev').replace(/\/+$/, '');

export interface DesktopDownload {
  id: DesktopPlatformId;
  /** Versioned filename shown in the UI and used on GitHub Releases. */
  file: string;
  /** Versionless R2 object key (latest-only overwrite). */
  r2File: string;
  href: string;
}

const desktopSpecs: { id: DesktopPlatformId; file: string; r2File: string }[] = [
  {
    id: 'macos',
    file: `zycode-desktop-macos-arm64-${release.version}.tar.gz`,
    r2File: 'zycode-desktop-macos-arm64.tar.gz',
  },
  {
    id: 'windows',
    file: `zycode-desktop-windows-x86_64-${release.version}-setup.exe`,
    r2File: 'zycode-desktop-windows-x86_64-setup.exe',
  },
  {
    id: 'linux',
    file: `zycode-desktop-linux-x86_64-${release.version}.tar.gz`,
    r2File: 'zycode-desktop-linux-x86_64.tar.gz',
  },
];

export const desktopDownloads: DesktopDownload[] = desktopSpecs.map((item) => ({
  ...item,
  href: desktopR2Base ? `${desktopR2Base}/${item.r2File}` : `${downloadBase}/${item.file}`,
}));

/** Links that do not change with the language. */
export const links = {
  repo,
  /** The PyPI page of the main package. The install command on the page uses this package. */
  pypi: 'https://pypi.org/project/pi-agent-cli-lc/',
  /** The X account of the project. */
  x: 'https://x.com/zycodey1',
  releases: `${repo}/releases`,
  issues: `${repo}/issues`,
  changelog: `${repo}/blob/main/CHANGELOG.md`,
  design: `${repo}/blob/main/docs/DESIGN.md`,
  tuiGuide: `${repo}/blob/main/docs/TUI-AND-CODE-AGENT.md`,
  windows: `${repo}/blob/main/docs/WINDOWS.md`,
  benchmark: `${repo}/blob/main/docs/benchmarks/HARNESS-COMPARE-2026-12-28.md`,
  acp: 'https://agentclientprotocol.com',
  pi: 'https://github.com/earendil-works/pi',
  grokBuild: 'https://github.com/xai-org/grok-build',
  /** The VS Code extension: its id, and its pages on the two registries. */
  vscodeExtensionId: 'zycode.zycode',
  vscodeMarketplace: 'https://marketplace.visualstudio.com/items?itemName=zycode.zycode',
  openVsx: 'https://open-vsx.org/extension/zycode/zycode',
  appSource: `${repo}/blob/main/apps/zycode-app/README.md`,
  roadmap: `${repo}#roadmap`,
} as const;

export interface PackageInfo {
  id: PackageId;
  /** The name on PyPI, or the name of the binary. */
  name: string;
  level: Level;
  /** Where to get it. Most rows have one place; the extension has two registries. */
  sources: { where: WhereId; href: string }[];
}

/**
 * The components and their status. Keep this list equal to the table "Status" in
 * README.md. The text for each row is in the message files, under status.descriptions.
 */
export const packages: PackageInfo[] = [
  { id: 'core', name: 'pi-agent-core-lc', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-agent-core-lc/' }] },
  { id: 'harness', name: 'pi-agent-harness-lc', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-agent-harness-lc/' }] },
  { id: 'cli', name: 'pi-agent-cli-lc', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-agent-cli-lc/' }] },
  { id: 'zypi', name: 'zypi', level: 'stable', sources: [{ where: 'releases', href: links.releases }] },
  {
    id: 'vscode',
    name: 'zycode.zycode',
    level: 'stable',
    sources: [
      { where: 'marketplace', href: links.vscodeMarketplace },
      { where: 'openVsx', href: links.openVsx },
    ],
  },
  { id: 'webAccess', name: 'pi-web-access-py', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-web-access-py/' }] },
  { id: 'goalX', name: 'pi-goal-x-py', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-goal-x-py/' }] },
  { id: 'workflows', name: 'pi-dynamic-workflows-py', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-dynamic-workflows-py/' }] },
  { id: 'mcp', name: 'pi-mcp-py', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-mcp-py/' }] },
  { id: 'codemode', name: 'pi-codemode-py', level: 'stable', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-codemode-py/' }] },
  { id: 'computerUse', name: 'pi-computer-use-py', level: 'alpha', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-computer-use-py/' }] },
  { id: 'chatGateway', name: 'pi-chat-gateway-py', level: 'alpha', sources: [{ where: 'pypi', href: 'https://pypi.org/project/pi-chat-gateway-py/' }] },
  {
    id: 'desktop',
    name: 'zycode (desktop app)',
    level: 'alpha',
    sources: [
      { where: 'direct', href: '#apps' },
      { where: 'releases', href: links.releases },
    ],
  },
  { id: 'daemon', name: 'zycode-daemon', level: 'alpha', sources: [{ where: 'releases', href: links.releases }] },
  {
    id: 'piRust',
    name: 'pi-rust',
    level: 'alpha',
    sources: [
      { where: 'releases', href: links.releases },
      { where: 'crates', href: 'https://crates.io/crates/zycode-pi' },
    ],
  },
];

/** Code that is the same in every language. */
export const snippets = {
  zed: `{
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
}`,
  python: `import asyncio
from pi_agent_core import Agent, Model
from pi_agent_core.adapters import langchain_stream


async def main():
    agent = Agent(
        initial_state={
            "system_prompt": "You are a helpful assistant.",
            "model": Model(provider="openai", model_id="gpt-4o-mini"),
        },
        stream_fn=langchain_stream,
    )
    agent.subscribe(lambda event, signal: print(event.type))
    await agent.prompt("Hello!")
    await agent.wait_for_idle()


asyncio.run(main())`,
} as const;

/**
 * The results in the section "Evidence". They must be equal to the table in
 * docs/benchmarks/HARNESS-COMPARE-2026-12-28.md and in the README.
 */
export const benchmarkResults = [
  { name: 'zycode', version: '1.10.0', passed: '83 / 96', rate: '86.5%', cost: '$0.0130' },
  { name: 'pi', version: '1.12.0', passed: '90 / 96', rate: '93.8%', cost: '$0.0143' },
  { name: 'MiniMax Code', version: '0.9.2', passed: '81 / 96', rate: '84.4%', cost: '$0.0126' },
] as const;

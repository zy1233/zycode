# zycode

English | [简体中文](README.zh-CN.md)

[![CI](https://github.com/zy1233/zycode/actions/workflows/ci.yml/badge.svg)](https://github.com/zy1233/zycode/actions/workflows/ci.yml)
[![PyPI](https://img.shields.io/pypi/v/pi-agent-cli-lc)](https://pypi.org/project/pi-agent-cli-lc/)
[![Python](https://img.shields.io/pypi/pyversions/pi-agent-cli-lc)](https://pypi.org/project/pi-agent-cli-lc/)
[![crates.io](https://img.shields.io/crates/v/zycode-pi)](https://crates.io/crates/zycode-pi)
[![License](https://img.shields.io/pypi/l/pi-agent-cli-lc)](https://github.com/zy1233/zycode/blob/main/LICENSE)

**zycode** is an open-source coding agent for your terminal and your editor. It speaks the standard [Agent Client Protocol (ACP)](https://agentclientprotocol.com) over stdio, runs in the terminal (`zypi`), in VS Code (`zycode.zycode`), in Zed, or headlessly (`-p`), and comes with two agent engines: a modular Python agent runtime and the Rust agent `pi-rust` (on crates.io as [`zycode-pi`](https://crates.io/crates/zycode-pi)), which `zypi` runs by default from 1.6.0 and the desktop app from 1.11.0.

Website: [zycode.dev](https://zycode.dev) ([中文](https://zycode.dev/zh/))

[![Watch the 30-second introduction to zycode](docs/assets/zycode-intro-en-poster.png)](docs/assets/zycode-intro-en.mp4)

The video is an illustration, not a recording. It shows the default `ask` mode.

> Unofficial project: this repository is not affiliated with, endorsed by, or maintained by the official [pi](https://github.com/earendil-works/pi) project or its maintainers. It is also not affiliated with, endorsed by, or sponsored by any maker of an AI model (for example OpenAI, Anthropic, Google, DeepSeek, xAI, Moonshot AI or Alibaba Cloud). Model and company names only say which models you can connect to. They belong to their owners.

## Overview

```text
  zypi (Rust TUI)  /  VS Code (zycode.zycode)  /  Zed & other ACP clients
                                │
                         ACP over stdio
                                ▼
             zycode-agent / pi-agent-cli-lc (ACP & headless CLI)
                                │
                                ▼
             pi-agent-harness-lc (sessions, compaction, skills)
                                │
                                ▼
             pi-agent-core-lc (agent loop, events, coding tools)
                                │
                                ▼
             LangChain StreamFn adapter (OpenAI / Anthropic / DeepSeek / gateways)
```

- **Clients**:
  - `zypi` (`tui/`): full-screen Rust terminal UI — vendored fork of [grok-build](https://github.com/xai-org/grok-build) (Apache-2.0) with all `x.ai/*` vendor extensions removed. `zypi` has no model client, tool runner, or MCP client; it talks to the agent over ACP.
  - `zycode.zycode` ([`vscode/`](vscode/README.md)): VS Code / Open VSX extension with a chat view and the `zycode-agent` binary bundled inside.
  - Any ACP editor or client (such as [Zed](#in-zed-custom-agent) or [DeepSeek Harness](docs/DEEPSEEK-HARNESS.md)).
- **Coding Agent (`pi-agent-cli-lc`)** ([`packages/pi-agent-cli/`](packages/pi-agent-cli/README.md)): standard ACP stdio agent and headless `-p` CLI, also packaged as the standalone `zycode-agent` executable.
- **Extensions**: optional Python packages for web search/fetch ([`pi-web-access-py`](packages/pi-web-access/README.md)), goal planning ([`pi-goal-x-py`](packages/pi-goal-x/README.md)), subagent workflows and the `task` tool ([`pi-dynamic-workflows-py`](packages/pi-dynamic-workflows/README.md)), code mode ([`pi-codemode-py`](packages/pi-codemode/README.md)), client-passed MCP servers ([`pi-mcp-py`](packages/pi-mcp/README.md)), and desktop computer use ([`pi-computer-use-py`](packages/pi-computer-use/README.md)).
- **Underlying Python SDK**: built on a faithful Python port of `pi-agent-core` with LangChain used strictly as a `StreamFn` boundary adapter. Full SDK documentation lives in [`pi_agent_core/README.md`](pi_agent_core/README.md) (agent loop, events, built-in coding tools, LangChain/MCP tool adapter, structured output, guardrails) and [`packages/pi-agent-harness/README.md`](packages/pi-agent-harness/README.md) (`AgentHarness`, session tree storage, compaction, custom messages, skills, `LocalExecutionEnv`).

## Status

| Component | Status | Distribution |
|-----------|--------|--------------|
| `zypi` (Rust TUI) | **Stable** | [GitHub Releases](https://github.com/zy1233/zycode/releases) (Linux x86_64 and aarch64, macOS arm64; Windows x86_64 from 1.3.0: built and unit-tested in CI; for 1.7.0 the owner ran the [manual checklist](docs/specs/2026-12-16-phase3-windows-manual-checklist.md) on Windows 10, with two known issues; from 1.6.0, an interactive session runs `pi-rust` by default, and `ZYCODE_ENGINE=python` runs the Python agent; from 1.7.0, `pi-rust` runs inside the `zypi` process) |
| `zycode.zycode` (VS Code extension) | **Stable** | [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=zycode.zycode) and [Open VSX](https://open-vsx.org/extension/zycode/zycode) (five platforms; the project owner tested the install of 1.0.0 and the update from 0.1.0 to 1.0.0 on Windows on 2026-11-12, and 1.4.0 with a real model on Windows on 2026-11-17 (the `max` level and the Context row); the rest of the Windows flow, macOS and Linux in a real VS Code are not verified) |
| `pi-agent-cli-lc` | **Stable** | [PyPI](https://pypi.org/project/pi-agent-cli-lc/) |
| `pi-agent-core-lc` | **Stable** | [PyPI](https://pypi.org/project/pi-agent-core-lc/) |
| `pi-agent-harness-lc` | **Stable** | [PyPI](https://pypi.org/project/pi-agent-harness-lc/) |
| `pi-web-access-py` | **Stable** | [PyPI](https://pypi.org/project/pi-web-access-py/) |
| `pi-goal-x-py` | **Stable** | [PyPI](https://pypi.org/project/pi-goal-x-py/) |
| `pi-dynamic-workflows-py` | **Stable** | [PyPI](https://pypi.org/project/pi-dynamic-workflows-py/) |
| `pi-mcp-py` | **Stable** | [PyPI](https://pypi.org/project/pi-mcp-py/) (from 0.6.0) |
| `pi-codemode-py` | **Stable** | [PyPI](https://pypi.org/project/pi-codemode-py/) (from 1.1.0) |
| `pi-computer-use-py` | **Alpha** | [PyPI](https://pypi.org/project/pi-computer-use-py/) (from 1.4.0; optional desktop automation via `cua-driver`, off by default; live GUI automation against real `cua-driver` on macOS, Windows, and Linux has not been signed off) |
| `pi-chat-gateway-py` (`zycode-chat`) | **Alpha** | [PyPI](https://pypi.org/project/pi-chat-gateway-py/) (from 1.3.0; Feishu / Lark, Slack and WeCom; Slack has not run against a live workspace; the connection and the cards of WeCom were tried on a live tenant, on Windows; from 1.6.0, `backend = "daemon"` in `chat.toml` runs the chats through `zycode-daemon`, tested on Linux only, without a live tenant or a real agent) |
| `zycode` desktop app (with `zycode-daemon`) | **Alpha** | [zycode.dev](https://zycode.dev/#apps) (`dl.zycode.dev`, latest) · [GitHub Releases](https://github.com/zy1233/zycode/releases) (from 1.3.0: Linux x86_64, macOS arm64, Windows x86_64 installer; not signed; CJK input on a real desktop is not signed off) |
| `zycode-daemon` | **Alpha** | [GitHub Releases](https://github.com/zy1233/zycode/releases) (from 1.3.0: Linux x86_64 and aarch64, macOS arm64, Windows x86_64; macOS x86_64 and opt-in AHP endpoint for the VS Code Agents window from 1.4.0) |
| `pi-rust` (Rust ACP agent) | **Alpha** | [GitHub Releases](https://github.com/zy1233/zycode/releases) · [crates.io](https://crates.io/crates/zycode-pi) (`zycode-pi`, from 1.5.0) (from 1.3.0: Linux x86_64 and aarch64, macOS arm64, Windows x86_64; macOS x86_64 from 1.4.0; from 1.5.0 it has Auto mode, skills, MCP, `web_search`, `fetch_url` and `/goal`, verified on Linux only; no `workflow` yet; `codemode` after 1.12.0; from 1.6.0, the default engine of `zypi`; from 1.11.0, also of the desktop app, and in the VS Code extension as an option) |

## Features

- **Standard ACP coding agent & headless CLI (`pi-agent-cli-lc`)**
  - Runs as a stdio ACP server for `zypi`, VS Code, Zed, and other ACP clients — no vendor-specific RPCs.
  - Headless one-shot mode (`python -m pi_agent_cli -p "prompt"`) for scripting and CI; exits with status 1 and prints `error: <reason>` to stderr when a model call fails.
  - First-run interactive setup (`--setup` or `zypi --setup`) writes model settings to `~/.zycode/agent.toml` and stores API keys in `~/.zycode/local.env` (never in TOML).
  - Home directory (config, sessions, extensions, workflows): `$ZYCODE_HOME`, else `$PI_HOME`; with neither set, `~/.zycode` if it exists, else `~/.pi-python` if it exists (an existing install keeps its folder), else `~/.zycode`. `zycode migrate-home` (`--dry-run` to see the list first) copies `~/.pi-python` into `~/.zycode` and keeps the old folder as a backup. In this README, `~/.zycode` names the home directory.
  - Session commands (`/new`, `/resume`, `/quit`), `@` directory listing, context compaction, and model switching (`/model`).
  - pi-aligned system prompt engine with tool contributions, `AGENTS.md` / `CLAUDE.md` context files, `<available_skills>`, and optional `<git_status>` snapshot (trusted projects only; `--no-git-context` or `[git] enabled = false` turns it off).
- **Full-screen Terminal UI (`zypi`)**
  - Interactive Rust TUI with session history, markdown rendering, Mermaid diagrams, and Shift+Tab permission-mode switching.
  - Standalone release bundles (`zycode-<target>-<version>.tar.gz`) ship `zypi` and `zycode-agent` together with zero Python dependencies required; from 1.6.0 they also ship `pi-rust`.
  - Engine: from 1.6.0, an interactive session runs the Rust agent `pi-rust` by default (owner's decision, 2026-12-11). `ZYCODE_ENGINE=python`, or `engine = "python"` in `[agent]` of `agent.toml`, runs the Python agent; `pi-rust` has no `workflow` and no Python extensions, and its `codemode` (after 1.12.0, on by default, `/codemode off` turns it off) runs JavaScript, not Python. `zypi -p` and `zypi --setup` always run the Python agent. From 1.7.0, `pi-rust` runs inside the `zypi` process; `ZYCODE_AGENT_TRANSPORT=acp`, or `transport = "acp"` in `[agent]`, starts the `pi-rust` program over ACP as in 1.6.0. See [Where the agent comes from](tui/crates/codegen/pi-pager/docs/user-guide/01-getting-started.md#where-the-agent-comes-from).
  - See [TUI & Code-Agent Guide](docs/TUI-AND-CODE-AGENT.md) for full setup and usage.
- **VS Code extension (`zycode.zycode`)**
  - Chat view with tool approval cards, **Show diff** for `write`/`edit`, **Past chats** view, getting-started walkthrough, mode menu (**Ask**, **Auto**, **Always approve**), **Thinking** menu, and **Context** usage row (when `context_window` is set in `agent.toml`).
  - Optional Agents window preview (`zycode.agentsWindow.enabled`, off by default, bundles `zycode-daemon` from `1.18.0`) and optional computer use settings (`zycode.computerUse.*`, off by default).
  - Bundles `zycode-agent` for five platforms; see [`vscode/README.md`](vscode/README.md).
- **Built-in coding tools & Python extensions**
  - Seven built-in coding tools: `read`, `edit`, `write`, `bash`, `grep`, `find`, and `ls`, with pi-faithful truncation limits and paging notices (see [`pi_agent_core/README.md`](pi_agent_core/README.md#built-in-coding-tools)).
  - Optional extensions: web search/fetch (`pi-web-access-py`), goal planning (`pi-goal-x-py`), sandboxed subagent workflows and the one-job `task` tool (`pi-dynamic-workflows-py`), code mode & deferred tool discovery (`pi-codemode-py`), MCP server bridge (`pi-mcp-py`, connects `stdio`/`http`/`sse` servers passed by an ACP client as `mcp__<server>__<tool>`), and desktop computer use (`pi-computer-use-py`, alpha, via `cua-driver`, off by default).
  - Extensions that fail to load are skipped and reported at session start rather than failing silently.
  - **`workflow` on macOS:** the script process has no kernel limit on memory or process count (measured in CI on `macos-15` and `macos-15-intel`), so only the audit hook stands in the way; Linux and Windows enforce kernel limits. Keep `ask` (or `auto`, which also asks before every `workflow` call) on macOS. Details: [`packages/pi-dynamic-workflows/README.md#macos-weaker-limits`](packages/pi-dynamic-workflows/README.md#macos-weaker-limits).
- **Three permission modes (`ask`, `auto`, `always-approve`)**
  - **`ask` (default):** asks before any tool call unless the tool declares itself harmless (`ToolAnnotations`: `readOnlyHint`, or neither destructive nor open-world). Undeclared tools always ask.
  - **`auto`:** runs read-only and clearly in-scope calls by rules and checks undecided `bash` calls with a model step (fails closed to `ask`; `[auto] classifier = "rules"` disables the model step).
  - **`always-approve`:** runs tool calls without prompting (also used by headless `-p` runs).
  - **Plan mode (`plan`)** is on top of these three: the agent reads and plans, and it writes no code until you approve the plan. Turn it on with `Shift+Tab` in `zypi`, the mode menu in VS Code or the desktop app, or `/plan`; the agent can turn it on by itself for a large change. It is not a sandbox: a shell command that you allow can still write files. See [`docs/specs/2026-12-23-plan-mode.md`](docs/specs/2026-12-23-plan-mode.md).
  - **Auto is not a sandbox.** Auto guards what a call writes or runs; it does not guard what a call reads or sends (`read`, `grep`, `find`, `ls`, `fetch_url`, `web_search`, and recursive reads in `bash` run without asking). Use a sandbox (`zypi --sandbox`, a container, or a VM) if you need an isolation boundary.
- **Project trust**
  - Project-supplied extensions (`<project>/.pi-python/extensions`), saved workflows (`<project>/.pi-python/workflows`), `.pi/SYSTEM.md`, `.pi/APPEND_SYSTEM.md`, project-relative skills, the `<git_status>` snapshot (which runs `git` in the repository), and `workflow` `isolation` worktrees load only for trusted projects.
  - Interactive ACP clients prompt once per directory and store a SHA-256 fingerprint of gated files in `~/.zycode/agent/trust.json`, asking again if any gated file changes. Configure statically via `[extensions] trusted_projects` or `default_project_trust` (`ask` / `never` / `always`) in `~/.zycode/agent.toml`, or `--trust-project-extensions` / `PI_TRUST_PROJECT_EXTENSIONS=1`. Headless `-p` runs never ask but honour saved trust.

## Install

### Terminal UI (`zypi`)

Download the standalone bundle (contains both `zypi` and `zycode-agent`; no Python required) or the standalone `zypi` binary for Linux (`x86_64`, `aarch64`) or macOS (`arm64`) from [GitHub Releases](https://github.com/zy1233/zycode/releases):

```bash
# Option 1: Standalone bundle (zypi + zycode-agent; no Python required)
# Linux x86_64 shown. Other targets: zycode-linux-aarch64-1.12.0.tar.gz, zycode-darwin-aarch64-1.12.0.tar.gz.
curl -L -o zycode.tar.gz https://github.com/zy1233/zycode/releases/download/v1.12.0/zycode-linux-x86_64-1.12.0.tar.gz
sudo mkdir -p /usr/local/lib/zycode
sudo tar -xzf zycode.tar.gz -C /usr/local/lib/zycode
sudo ln -sf /usr/local/lib/zycode/zypi /usr/local/bin/zypi

# Set up model and API key in your terminal, then start:
zypi --setup
zypi
```

The bundle file name holds the version, so the URL names the tag (`v1.12.0`), not `latest`. From 1.4.0, `zycode-agent` is a one-folder build and needs `_internal/` next to it (`zypi` follows the symlink to find `zycode-agent`; remove any older `/usr/local/bin/zycode-agent` first). From 1.6.0, the bundle also has `pi-rust`, which an interactive `zypi` runs by default; from 1.7.0, `zypi` runs it in its own process and starts the `pi-rust` program only with `ZYCODE_AGENT_TRANSPORT=acp`. `zypi -p` and `zypi --setup` still run `zycode-agent`. From 1.10.0, the bundle also has `zycode-daemon`, which `zypi attach` starts; with an earlier bundle, download `zycode-daemon-<target>` from the same release and put it next to `zypi` with the name `zycode-daemon`.

```bash
# Option 2: zypi binary alone with the Python pip package
curl -L -o zypi https://github.com/zy1233/zycode/releases/latest/download/zypi-linux-x86_64
chmod +x zypi
sudo mv zypi /usr/local/bin/

# Tell zypi which Python has pi-agent-cli-lc installed:
export PI_PYTHON=python3
zypi --setup
```

With `PI_PYTHON` set (and no `ZYCODE_ENGINE` or `[agent].engine`), `zypi` keeps running the Python agent. Without it, `zypi` from 1.6.0 looks for `pi-rust` next to itself or on `PATH` (`cargo binstall zycode-pi`).

On Windows x86_64, from 1.3.0: download `zycode-windows-x86_64-<version>.zip` from [GitHub Releases](https://github.com/zy1233/zycode/releases), unpack `zypi.exe`, `zycode-agent.exe`, `_internal/` (from 1.4.0) and `pi-rust.exe` (from 1.6.0) into one folder, and run `zypi.exe --setup`, then `zypi.exe`. CI builds it and runs its unit tests on Windows; nobody has run it in a real Windows terminal yet, so report what you find. Release 1.2.0 has no Windows `zypi`: build it from source or use WSL2.

Or build `zypi` from source (requires Rust toolchain; it builds on Linux, macOS and native Windows):

```bash
cd tui && cargo build --profile release-dist -p pi-pager-bin
# binary at target/release-dist/zypi
```

See [TUI & Code-Agent Guide](docs/TUI-AND-CODE-AGENT.md) and [Windows notes](docs/WINDOWS.md) for platform details (glibc 2.39+ on Linux, unsigned macOS and Windows builds, WSL2 setup).

### VS Code extension

The extension `zycode.zycode` ([`vscode/README.md`](vscode/README.md)) puts the zycode agent in a chat view in VS Code with the agent binary bundled inside (no separate Python install needed). It is unofficial and not affiliated with pi, Microsoft, or any model vendor. The mascot avatars in the chat are community illustrations, not the logos of any company.

- **VS Code:** install from the [Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=zycode.zycode), or run `code --install-extension zycode.zycode`.
- **VSCodium / Open VSX:** install from [Open VSX](https://open-vsx.org/extension/zycode/zycode).
- **Platforms:** `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, and `win32-x64`.
- **Limits:** the bundled agent is not code-signed and includes only the OpenAI-format provider (for Anthropic or DeepSeek providers, install `pi-agent-cli-lc` and set `zycode.agentPath`). The project owner tested installing 1.0.0 and updating from 0.1.0 to 1.0.0 on Windows (2026-11-12), and ran 1.4.0 with agent 1.0.0 and a real model on Windows (2026-11-17: `max` thinking level and the Context row after setting `context_window` in `agent.toml`). The rest of the Windows flow, all macOS flows, and Linux in a real VS Code are not verified. Release record: [`vscode/RELEASING.md`](vscode/RELEASING.md).

### In Zed (custom agent)

Because the agent speaks ACP over stdio, [Zed](https://zed.dev) can run it as a custom agent. Install [uv](https://docs.astral.sh/uv/), then add this entry to Zed's `settings.json`:

```json
{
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
}
```

- `--with` installs the LangChain provider package (`[openai]` or `[anthropic]` for those providers).
- First run: Zed offers the terminal login "Set up model and API key" (runs `--setup` in a terminal to write `~/.zycode/agent.toml` and `~/.zycode/local.env`), or run `uvx --from pi-agent-cli-lc --with "pi-agent-core-lc[deepseek]" pi-agent-cli --setup` directly in a shell. (The Zed login dialog was verified with a scripted ACP client, not yet inside Zed itself.)
- To configure manually, start from [`packages/pi-agent-cli/agent.example.toml`](packages/pi-agent-cli/agent.example.toml) and supply the API key via environment variables or `~/.zycode/local.env` (never inside `agent.toml`).
- To run from a local checkout, set `command` to your venv Python and `args` to `["-m", "pi_agent_cli"]`.

### Headless CLI & Python packages (PyPI)

```bash
# Install the coding agent CLI + a provider:
pip install pi-agent-cli-lc
pip install "pi-agent-core-lc[openai]"     # or [anthropic], [deepseek]

# First-run interactive configuration:
python -m pi_agent_cli --setup

# Headless one-shot prompt (for scripts & CI):
python -m pi_agent_cli -p "Explain this codebase" --cwd /path/to/project

# Optional extensions:
pip install pi-web-access-py          # web search & URL fetch
pip install pi-goal-x-py              # goal-driven planning (/goal)
pip install pi-dynamic-workflows-py   # subagent workflow orchestration
pip install pi-mcp-py                 # MCP servers passed by an ACP editor
pip install pi-computer-use-py        # desktop computer use via cua-driver (alpha; off by default)
pip install "pi-chat-gateway-py[feishu]"  # use the agent from Feishu / Lark (alpha; or [slack], [wecom])
```

Using the underlying Python agent loop or harness as a library? See [`pi_agent_core/README.md`](pi_agent_core/README.md) and [`packages/pi-agent-harness/README.md`](packages/pi-agent-harness/README.md).

<details>
<summary>Development install (editable)</summary>

```bash
pip install -e ".[dev]"
pip install -e "./packages/pi-agent-harness"
pip install -e "./packages/pi-agent-cli"
pip install -e "./packages/pi-web-access"
pip install -e "./packages/pi-goal-x"
pip install -e "./packages/pi-dynamic-workflows"
pip install -e "./packages/pi-mcp"
pip install -e "./packages/pi-computer-use"
```

</details>

### Desktop app, daemon and `pi-rust` (alpha)

From 1.3.0, each release also has these files. They are alpha: expect changes, and report what you find.

- **Desktop app**: `zycode-desktop-linux-x86_64-<version>.tar.gz`, `zycode-desktop-macos-arm64-<version>.tar.gz` and `zycode-desktop-windows-x86_64-<version>-setup.exe`. Each one holds the app, `zycode-daemon` and the `zycode-agent` of the same release; from 1.11.0 also `pi-rust`, which runs the sessions of the app by default (owner's decision, 2026-12-24). `ZYCODE_ENGINE=python`, or `engine = "python"` in `[agent]` of `agent.toml`, goes back to the Python agent, which has what `pi-rust` has not: `workflow`, `codemode`, computer use and Python extensions. The latest builds are also available directly from [`zycode.dev`](https://zycode.dev/#apps) (`dl.zycode.dev`). The files are not signed: macOS and Windows show a warning the first time. From 1.12.0, the close button hides the window to the system tray, and the app goes on; **Settings > Window Close Behavior** changes this to quit. The app uses the same home directory as the agent. Source and commands: [`apps/zycode-app/README.md`](apps/zycode-app/README.md).
- **`zycode-daemon`**: `zycode-daemon-<target>` (`.exe` on Windows; includes `macos-x86_64` from 1.4.0). One daemon per user runs the agent sessions for the desktop app, keeps a warm-standby agent process ready, and from 1.4.0 serves an opt-in AHP endpoint for the VS Code Agents window. It starts `zycode-agent` from its own folder, else `python -m pi_agent_cli` (`PI_PYTHON`); `ZYCODE_AGENT_BIN` names another agent program. From 1.5.0 it can also run `pi-rust`: `--engine rust` makes it the default engine, and `zycode/session/create` and `zycode/session/load` take an `engine`: from 1.11.0 the desktop app sends `rust` (see above); VS Code has no control for it yet.
- **`pi-rust`**: `pi-rust-<target>` (`.exe` on Windows; includes `macos-x86_64` from 1.4.0), the Rust port of the agent (stdio ACP, like `zycode-agent`). It reads the same `agent.toml`, `local.env` and session files. From 1.5.0 it is also on crates.io as `zycode-pi` (`pi-rust` is the name of another crate there): `cargo binstall zycode-pi` downloads the program of the release, and `cargo install zycode-pi --locked` builds it (Rust 1.96 or later). Both commands were run against crates.io on Linux x86_64 (2026-12-10); on Windows and macOS they are not verified. From 1.5.0 it has Auto mode, project trust, skills, MCP, automatic compaction and `/compact`, X9 steer and X10 `/btw`, `web_search` and `fetch_url`, and `/goal` (1.4.0 had none of these, and handled `auto` as `ask`). They have run on Linux only; Windows, macOS and a live model API are not verified. It has no `workflow` yet; `task` and `advisor` (off by default) are there from 1.8.0. After 1.12.0 it has code mode, on by default (owner's decision, 2027-01-01): the model can write one JavaScript script that calls its tools, and each call gets the same permission check as a direct call. It is not a sandbox. `/codemode off`, or `enabled = false` in `[codemode]` of the home `agent.toml`, turns it off; the Python agent reads the same table ([design](docs/specs/2027-01-01-rust-code-mode.md)). From 1.6.0 it is the default engine of an interactive `zypi` (owner's decision, 2026-12-11; and from 1.11.0 of the desktop app, decided on 2026-12-24; the VS Code extension will have both engines, the setting `zycode.engine` picks one, and the default stays the Python agent, decided on 2026-12-24): `zypi` starts it next to itself or from `PATH`, and `ZYCODE_ENGINE=python` goes back to the Python agent. CI runs the stdio contract of `zypi`'s client against it; a person has not used it in `zypi` yet. The differences from the Python agent are in [`docs/specs/2026-12-03-pi-rust-v1-plan.md`](docs/specs/2026-12-03-pi-rust-v1-plan.md) §6.

### Other ACP clients (DeepSeek Harness)

zycode can also run inside [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) (`dsh`) as a delegated ACP subagent (`@deepseek-ai/dsh-subagent-acp`) or as a full session via the third-party community plugin (`@zaimokuza/dsh-acp-adapter`). See [docs/DEEPSEEK-HARNESS.md](docs/DEEPSEEK-HARNESS.md) for setup, permission/trust caveats, and verification scope.

## Benchmark

**zycode, pi and MiniMax Code: same tasks, same model (2026-12-28).** 24 tasks of the FrontierHarness Arena Lite set, 4 attempts for each, with one model (Muse Ember 1.1). We ran the test ourselves.

| Program | Passed | Cost for each pass |
| --- | ---: | ---: |
| zycode 1.10.0 (`pi-rust`) | 83 / 96 (86.5%) | $0.0130 |
| pi 1.12.0 | 90 / 96 (93.8%) | $0.0143 |
| MiniMax Code 0.9.2 | 81 / 96 (84.4%) | $0.0126 |

- **Cost:** the test does not show that zycode is cheaper. The cost for each pass is 1.03 times that of MiniMax Code (95% interval 0.85 to 1.24) and 0.91 times that of pi (0.77 to 1.11). Both intervals include 1.
- **Pass rate:** pi passed most often. Its lead over zycode is 7.3 points (95% interval 0.0 to 14.6), at the edge of what this test can show. zycode and MiniMax Code cannot be told apart.

Rules, the result of each task, failures, limits and what we will look at in zycode: [HARNESS-COMPARE-2026-12-28.md](docs/benchmarks/HARNESS-COMPARE-2026-12-28.md) (in Chinese).

**Earlier test: FrontierHarness 30** (21 Terminal-Bench + 9 DeepSWE tasks), with the Python engine and another model than official Pi, so the numbers cannot be compared with the table above: [FRONTIER-HARNESS-30-EVAL-REPORT.md](docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md).

## Development & Testing

```bash
# Python tests (no API keys required; real_llm tests are excluded by default)
uv run --extra dev --extra harness python -m pytest
ruff check . && ruff format --check .

# Rust TUI check (Linux / WSL2)
cd tui && cargo check -p pi-pager-bin

# VS Code extension check
cd vscode && npm run check
```

For real-LLM regression tests, the weekly provider matrix, and smoke scripts, see [`pi_agent_core/README.md#testing`](pi_agent_core/README.md#testing). For contributor conventions, see [`AGENTS.md`](AGENTS.md); the invariants are tests (see [the audit of agent text](docs/AUDIT/AUDIT-AGENT-TEXT-2026-12-04.md) §2.1).

## Documentation

| Document | Contents |
|----------|----------|
| [**TUI & Code-Agent Guide**](docs/TUI-AND-CODE-AGENT.md) | Installation, configuration, and usage for `zypi` TUI and `pi-agent-cli-lc` |
| [**VS Code extension**](vscode/README.md) | `zycode.zycode` features, permissions, thinking menu, settings, and limits |
| [**ACP CLI package**](packages/pi-agent-cli/README.md) | `pi-agent-cli-lc` entry points, headless flags, config, and setup |
| [**Core runtime & coding tools**](pi_agent_core/README.md) | `pi-agent-core-lc`: agent loop, LangChain adapter, structured output, guardrails, coding tools, events, pi concept mapping |
| [**AgentHarness runtime**](packages/pi-agent-harness/README.md) | `pi-agent-harness-lc`: sessions, compaction, custom messages, skills, `LocalExecutionEnv` |
| [**Use zycode from another computer**](docs/REMOTE-ACCESS.md) | `zypi attach --remote` over Tailscale, WireGuard or your local network: setup, pairing, limits. From 1.11.0, off by default |
| [**PDD Kit**](docs/PDD-KIT.md) | Plan, write and prove code with PDD Kit: install, `agent.toml`, Plan mode, reviewer sub-agents, limits |
| [**MCP Apps**](docs/MCP-APPS.md) | The pages of MCP tools in the desktop app and in VS Code (off by default): how to turn them on, what a page can do, limits |
| [**DeepSeek Harness guide**](docs/DEEPSEEK-HARNESS.md) | Running zycode in DeepSeek Harness (subagent and community ACP adapter) |
| [Windows notes](docs/WINDOWS.md) | Windows setup, WSL2 TUI build, spawn/config notes |
| [Comparison with pi and MiniMax Code](docs/benchmarks/HARNESS-COMPARE-2026-12-28.md) | 24 Arena tasks, same model: pass rate, cost, failures, limits (2026-12-28) |
| [Benchmark report](docs/benchmarks/FRONTIER-HARNESS-30-EVAL-REPORT.md) | FrontierHarness 30-task evaluation & Pi comparison |
| [Architecture & specs](docs/DESIGN.md) | Project-wide architecture; detailed phase specs in `docs/specs/` and audits in `docs/AUDIT/` |
| [AGENTS.md](AGENTS.md) | Project overview, module map, commands, and the rules that no check catches (the others are tests in `scripts/tests/test_repo_policy.py`) |

## Roadmap

Core runtime, `AgentHarness`, coding tools, ACP CLI, `zypi` TUI, and extension packages are released at `1.12.0`, and the VS Code extension `1.36.0` (with agent and daemon `1.12.0`) is stable on VS Code Marketplace and Open VSX (see [`CHANGELOG.md`](CHANGELOG.md) and [`vscode/CHANGELOG.md`](vscode/CHANGELOG.md) for the full history).

The plan is in [`docs/specs/2026-11-25-zycode-refactor-and-roadmap.md`](docs/specs/2026-11-25-zycode-refactor-and-roadmap.md) (in Chinese). No step has a date. The Python agent stays maintained until the Phase 2 comparison decides what comes next.

| Step | What | State |
|------|------|-------|
| Pre-Refactor | Mid-turn **steer** (send one more message while a turn runs) and the **`/btw`** side chat (ask a side question that the chat does not save) | **Released** (2026-11-27): agent and `zypi` `1.2.0`, VS Code extension `1.14.0` |
| Phase 0 | The repository is now `zy1233/zycode`. Publishing to PyPI, Open VSX, the Marketplace, and the site worked after the rename | **Done** (2026-11-27) |
| Phase 0 | The config directory `~/.zycode` with a fallback to `~/.pi-python` and the command `zycode migrate-home` (audit RM-7), and golden tests in `tests/conformance/` | **Released** in 1.3.0 |
| Phase 0 | PyPI Trusted Publishing for the ten packages | Planned |
| Phase 1 | A shared daemon and a desktop app that run the Python agent | **Alpha** released in 1.3.0 |
| Phase 2 | A Rust engine (`pi-rust`) and a published comparison with the Python agent. The result decides if the Rust engine becomes the default | `pi-rust` v1 **alpha** released in 1.3.0; in 1.5.0 it has most of the Python agent and is on crates.io. **Decided** (2026-12-09): route B, the Python agent stays the default engine and `zycode-daemon` can run either engine. **Decided** (2026-12-11): `zypi` takes `pi-rust` as its default engine (a separate ACP process in 1.6.0; inside `zypi` from 1.7.0, see Phase 3), released in 1.6.0. **Decided** (2026-12-24): the desktop app takes `pi-rust` too, from 1.11.0. **Decided** (2026-12-24): the VS Code extension holds both engines, a setting picks one, and the Python agent stays its default. A first, partial comparison is in [`docs/benchmarks/PI-RUST-V1-RM5-2026-12-08.md`](docs/benchmarks/PI-RUST-V1-RM5-2026-12-08.md); the full comparison is not done |
| Phase 0 | A prebuilt `zypi` for Windows x86_64 (audit RM-15): it builds on native Windows, CI runs its unit tests there, and the Release workflow builds it | **Done** in the repository (2026-12-01); first shipped in 1.3.0 |
| Phase 3 | `zypi` calls the Rust engine in its own process (no ACP child process) | **Done** (2026-12-18), released in 1.7.0. The ACP child process stays as a switch (`ZYCODE_AGENT_TRANSPORT=acp`). `zypi attach` moved to Phase 4, and a native `/tree` is not done. Decisions, plan and gate results: [`docs/specs/2026-12-15-phase3-in-process-pi-rust.md`](docs/specs/2026-12-15-phase3-in-process-pi-rust.md) |
| Phase 4 | A remote relay and a mobile app, and `zypi attach` (from Phase 3) | `zypi attach` released in 1.8.0. **Decided** (2026-12-22): build the mobile app, Android first, and `zypi attach --remote`. `zypi attach --remote` is released in 1.11.0, off by default ([how to use it](docs/REMOTE-ACCESS.md)); nobody has tried it on two real computers yet. The mobile app has no code yet. The remote relay has code ([`relay/`](relay/README.md)), but it is not released, and nobody has run it at Cloudflare yet. Plan (a draft, in Chinese): [`docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md`](docs/specs/2026-12-22-phase4-remote-and-mobile-plan.md) |

**Planned** means that the scope is clear. **Proposed** means that the plan is written, but its design decisions are not made, and the [audit of the plan](docs/AUDIT/AUDIT-ROADMAP-2026-11-27.md) lists open design issues. There is no macOS `x86_64` build of `zypi` and none is planned, and `zypi` has no automatic update.

## License

Python packages (`pi-agent-core-lc`, `pi-agent-harness-lc`, `pi-agent-cli-lc`, and extension packages) and the VS Code extension (`vscode/`) are **MIT**.

The `tui/` directory is a vendored fork of [xai-org/grok-build](https://github.com/xai-org/grok-build) and remains **Apache License 2.0**. See `tui/LICENSE`, `tui/NOTICE`, and `tui/THIRD-PARTY-NOTICES`. `tui/` is not included in Python sdists or wheels.

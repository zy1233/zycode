# Windows notes (Phase 4)

This document covers running **pi-python** on Windows: Python ACP agent, headless mode, and building the Rust TUI.

## Layout

| Component | Role on Windows |
|---|---|
| `python -m pi_agent_cli` | ACP agent (stdio) and headless `-p` |
| `zypi` (Rust TUI) | Full-screen client; spawns the Python agent |
| `~/.zycode` | Config and sessions (`%USERPROFILE%\.zycode`; an install that has only `%USERPROFILE%\.pi-python` keeps it; `ZYCODE_HOME` or `PI_HOME` overrides) |

Python packages ship on PyPI / editable install. The TUI lives under `tui/` and is **not** included in Python wheels.

## Python agent (recommended first step)

1. Create a venv and install editable packages:

```powershell
uv venv --python 3.12 .venv
uv pip install --python .venv -e ".[dev]" -e "./packages/pi-agent-harness" -e "./packages/pi-agent-cli"
```

2. Copy the example config:

```powershell
New-Item -ItemType Directory -Force $env:USERPROFILE\.zycode
Copy-Item packages\pi-agent-cli\agent.example.toml $env:USERPROFILE\.zycode\agent.toml
# Leave config.toml empty (TUI/grok) or use packages\pi-agent-cli\config.toml.example
```

3. Set your API key via environment variable (name must match `api_key_env` in config):

```powershell
$env:REAL_LLM_API_KEY = 'sk-...'
```

4. Run headless (no TUI):

```powershell
$env:PI_USE_MOCK = '1'   # omit for real LLM
.venv\Scripts\python.exe -m pi_agent_cli -p "hello" --cwd .
```

### Config (`%USERPROFILE%\.zycode\`)

- **`agent.toml`** — Python ACP agent (`[model]`, `permission`, `[skills]`, `[agent].command`). Copy from `packages/pi-agent-cli/agent.example.toml`.
- **`config.toml`** — Rust TUI only. Keep empty or use `packages/pi-agent-cli/config.toml.example`. Do **not** put the agent's settings here: a top-level `permission = "ask"` stops the TUI at start (it expects a `[permission]` table).

Override the home directory with `ZYCODE_HOME` (or `PI_HOME`). An existing `%USERPROFILE%\.pi-python` stays in use until you run `zycode migrate-home`, which copies it to `%USERPROFILE%\.zycode` and keeps the old folder.

**Secrets (WSL + TUI):** put API keys in `%USERPROFILE%\.zycode\local.env` (see `packages/pi-agent-cli/local.env.example`). The Rust TUI spawns Windows `python.exe`; WSL shell env vars are **not** forwarded — `local.env` is loaded by `pi_agent_cli` on startup.

**Paths (WSL + TUI):** the TUI passes session `cwd` as `/mnt/d/work/...`. The Python agent (Windows) converts these to `D:\work\...` before running tools. Without this, files land under `D:\mnt\d\...` and bash/ls fail with "Working directory does not exist".

### Spawn overrides (TUI → Python)

Priority:

1. `PI_AGENT_COMMAND` — full command string, e.g. `D:\work\pi-python\.venv\Scripts\python.exe -m pi_agent_cli`
2. `[agent].command` in `agent.toml`
3. The engine of an interactive session: `ZYCODE_ENGINE` (`rust` or `python`), else `[agent].engine` in `agent.toml`, else `python` when `PI_PYTHON` is set and not empty, else `rust` (from 1.6.0).
   - `rust`: from 1.7.0, `pi-rust` runs inside the `zypi` process, and no program is started. With `ZYCODE_AGENT_TRANSPORT=acp` (or `transport = "acp"` in `[agent]`), and in 1.6.0: `ZYCODE_RUST_AGENT_BIN`, else `pi-rust.exe` next to the `zypi` file, then on `PATH`.
   - `python`: `PI_PYTHON` + default args `-m pi_agent_cli` (only when it is set and not empty), else `zycode-agent.exe` next to the `zypi` file, then on `PATH`. There is no fall-back to `python`.

`zypi -p` and `zypi --setup` skip the engine choice and use the Python agent (steps 1 and 2, then the `python` rule).

On Windows, **prefer pointing at your venv** — the Store `python` stub is unreliable.

## Bash tool on Windows

The `bash` coding tool runs **Git Bash** (`bash.exe` on `PATH`). Install [Git for Windows](https://gitforwindows.org/) for shell tool support. The tool looks for `Git\bin\bash.exe` in `%ProgramFiles%` and `%ProgramFiles(x86)%`, then for `bash` on `PATH`. If it finds no bash, it falls back to `cmd /c`, so the command runs in `cmd.exe` and not in bash.

## Rust TUI (`zypi`)

### Native Windows

From 1.3.0, each release has `zypi-windows-x86_64.exe` and the bundle `zycode-windows-x86_64-<version>.zip` (`zypi.exe`, `zycode-agent.exe`, `_internal/` from 1.4.0, and `pi-rust.exe` from 1.6.0). Unpack the bundle into one folder and run `zypi.exe --setup`, then `zypi.exe` in your project; `zypi.exe` starts the `pi-rust.exe` next to it from 1.6.0 (`zycode-agent.exe` up to 1.5.0, with `ZYCODE_ENGINE=python`, or the agent that `PI_AGENT_COMMAND` or `PI_PYTHON` names, see above). `pi-rust` has not been run on Windows by a person yet. Neither file is code-signed, so SmartScreen may ask before the first start.

What is checked (audit RM-15, 2026-12-01): the workspace builds with `cargo build` on native Windows (`windows-2025` runner, MSVC); `TUI CI` builds `zypi.exe` on every pull request that touches `tui/`, runs `zypi.exe --version`, and runs the 6,291 unit tests of `pi-pager-render` and `pi-pager`; 60 of them are skipped on Windows only, each with its reason in the code (most use Unix path fixtures, nine test the bash-mode Tab completion, which is off on Windows). What is **not** checked: nobody has run `zypi.exe` in a real Windows terminal yet, link and path handling with Windows paths has no unit test, and the integration tests of `pi-pager` do not run on Windows. The tests assume a modern console (Windows Terminal, the default on Windows 11); in the old console host, `zypi` replaces some symbols with ASCII (`GROK_FORCE_LEGACY_CONSOLE=0` or `1` overrides the detection).

To build it yourself (Rust from `tui/rust-toolchain.toml`, `protoc` on `PATH`, Visual Studio Build Tools):

```powershell
git config --global core.longpaths true
cd tui
cargo build --profile release-dist -p pi-pager-bin
# binary: tui\target\release-dist\zypi.exe
```

### WSL2

Upstream grok-build treated Windows native `cargo build` as best-effort, and before 2026-12-01 it did not build here. WSL2 still works:

```bash
cd /mnt/d/work/pi-python/tui
# Fix CRLF on vendored bin/* if cloned from Windows:
sed -i 's/\r$//' bin/*
cargo install dotslash   # once, if bin/protoc needs it
CARGO_TARGET_DIR=$HOME/grok-build-target cargo build -p pi-pager-bin --release
# binary: $HOME/grok-build-target/release/zypi
```

Build the target dir on the Linux filesystem (`~/grok-build-target`), not under `/mnt/d`, for acceptable compile times.

Before running the TUI from WSL against a Windows venv, put this in `%USERPROFILE%\.zycode\agent.toml` (Windows `D:/` paths are auto-translated to `/mnt/d/…` when the Linux `zypi` binary runs under WSL):

```toml
[agent]
command = "D:/work/pi-python/.venv/Scripts/python.exe -m pi_agent_cli"
```

Use forward slashes in TOML paths to avoid escape issues.

### WSL checkout gotchas

- Git clone on Windows can leave **CRLF** in `tui/bin/*`; Linux shebangs break (`dotslash\r`). Run `sed -i 's/\r$//' bin/*` before `cargo check`.
- HTTP proxy: point WSL at the host LAN IP (e.g. `172.x.x.x:10809`), not the WSL gateway address, if Clash/firewall drops inbound proxy traffic.

## Editors (ACP stdio)

Zed / Neovim / other ACP clients can spawn the agent directly:

```json
"agent_servers": {
  "pi": {
    "command": "D:\\work\\pi-python\\.venv\\Scripts\\python.exe",
    "args": ["-m", "pi_agent_cli"]
  }
}
```

Set `ZYCODE_HOME` (or `PI_HOME`), or place config under `%USERPROFILE%\.zycode`.

## What is not supported on Windows (Phase 4)

- No xAI login / `x.ai/*` RPCs
- No grok auto-update or marketplace from the forked TUI
- Release 1.2.0 and earlier have no Windows `zypi`; it ships from 1.3.0 (see [Native Windows](#native-windows))

## Foundation benchmark (pelican on a bicycle)

After the TUI or headless agent works, run the SVG smoke test (same Python agent path):

```powershell
. $env:USERPROFILE\.zycode\local.env.ps1
d:\work\pi-python\.venv-tui\Scripts\python.exe d:\work\pi-python\scripts\smoke_pelican.py
```

See [docs/benchmarks/PELCAN-BICYCLE.md](benchmarks/PELCAN-BICYCLE.md).

See `docs/specs/2026-08-25-phase4-coding-agent-cli-design.md` for the full Phase 4 design.

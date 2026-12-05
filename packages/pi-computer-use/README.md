# pi-computer-use-py

Cross-platform background computer use extension for `pi-python` / `zycode`, powered by [`cua-driver`](https://github.com/trycua/cua/tree/main/libs/cua-driver).

## Overview

`pi-computer-use-py` runs `cua-driver mcp` over stdio as a session-scoped child process and exposes its desktop observation and input tools under `cua_*` names with audited permissions, sequential mutation execution, and automatic context screenshot eviction.

## Installing `cua-driver`

Install the Python extension in your `zycode` environment:

```bash
pip install pi-computer-use-py
```

And install `cua-driver` using one of:

- **macOS / Linux official installer**:
  ```bash
  /bin/bash -c "$(curl -fsSL https://cua.ai/driver/install.sh)"
  ```
- **Windows (PowerShell)**:
  ```powershell
  irm https://cua.ai/driver/install.ps1 | iex
  ```
- **Bundled Python wheel** (optional extra):
  ```bash
  pip install "pi-computer-use-py[bundled]"
  ```

### Platform Prerequisites

- **macOS**: Grant Accessibility and Screen Recording to `CuaDriver.app` (`cua-driver permissions grant`). By default `pi-computer-use` proxies through `CuaDriver.app` so macOS TCC permissions stick to `com.trycua.driver`.
- **Windows**: Run in an interactive console or RDP session (Session 0 SSH requires `cua-driver` autostart).
- **Linux**: Requires an active graphical session (`DISPLAY` for X11/XWayland, or `WAYLAND_DISPLAY` with `native_wayland = true` for opt-in native Wayland) and AT-SPI2.

## Configuration (`~/.pi-python/agent.toml`)

Computer use is **disabled by default** (`enabled = false`) and configured strictly from the user's home `agent.toml` (never from project files):

```toml
[computer_use]
enabled = true
permission_mode = "standard" # "standard" | "bounded"
exposure = "curated"         # "curated" | "deferred" | "all"
max_screenshots_in_context = 4
save_screenshots = false
```

See [`packages/pi-agent-cli/agent.example.toml`](https://github.com/zy1233/zycode/blob/main/packages/pi-agent-cli/agent.example.toml) for every `[computer_use]` option (`command`, `socket`, `direct`, `capability_manifest`, `approve_capability_manifest`, `text_only`, `overlay`, `native_wayland`, `telemetry`, `startup_timeout_seconds`, `call_timeout_seconds`).

## Slash Command

- `/computer-use` or `/computer-use status` — show enabled state, resolved binary/version, connection status, permission profile, and tool counts
- `/computer-use on` / `/computer-use off` — toggle computer use live for the current session
- `/computer-use reconnect` — restart the `cua-driver` child process
- `/computer-use doctor` — run `health_report` (or `cua-driver doctor`) diagnostics
- `/computer-use exposure <curated|deferred|all>` — change active vs deferred tool exposure live

## Permission & Safety Boundaries

- **Audited tool hints & readable targets**: Only read-only observation/diagnostic tools (`cua_list_apps`, `cua_get_window_state`, `cua_get_desktop_state`, `cua_verify_state`, etc.) and session/cursor bookkeeping skip approval in `ask`/`auto` modes (like `read`). All GUI input tools (`cua_click`, `cua_type_text`, `cua_hotkey`, `cua_run_steps`, `cua_run_script`, etc.), `cua_clipboard_read`, and any unknown/future tool always prompt in `ask` and `auto`. When an action targets an `element_token` from a prior snapshot, the ACP approval prompt resolves it to the readable element line (for example `AXButton "Seven"`).
- **When `bounded` mode takes effect**: `cua-driver` only reads `CUA_DRIVER_PERMISSION_MODE` and capability manifest environment variables when `cua-driver mcp` owns its runtime — that is, non-socket mode on Linux/Windows, or `direct = true` on macOS. In default macOS mode (`direct = false`), `cua-driver mcp` proxies to the already-running `CuaDriver.app` daemon, which ignores child environment variables; `--socket` behaves the same way. `pi-computer-use` therefore fails closed and refuses `permission_mode = "bounded"` whenever `socket` is set or on macOS when `direct = false`. Note that `direct = true` on macOS attributes Accessibility and Screen Recording grants to the host process running `zycode` rather than `CuaDriver.app`.
- **Screenshots, session logs, and ACP updates**: Observation tools (including full-desktop snapshots) send captured screenshots to your configured model provider unless `text_only = true` (or the model does not support images). Within an active session, `max_screenshots_in_context` (default `4`) caps how many recent screenshots stay in the LLM context. Session JSONL files on disk and ACP `tool_call_update` frames always replace computer-use screenshot payloads with compact text placeholders instead of storing or streaming raw PNG bytes. `save_screenshots = true` controls only optional `0600` PNG copies written under `<home>/cache/computer-use/<session>/` (up to 20 recent files).
- **Minimal child environment**: Only allowlisted desktop/display/proxy environment variables are passed to `cua-driver`; LLM provider API keys are never forwarded.
- **Telemetry**: Upstream PostHog telemetry in `cua-driver` is disabled by default (`CUA_DRIVER_RS_TELEMETRY_ENABLED=0`) unless `telemetry = true` is explicitly configured.

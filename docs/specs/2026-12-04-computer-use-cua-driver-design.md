# Computer Use via `cua-driver` (`pi-computer-use-py`)

Date: 2026-12-04

## 1. Research Summary: `cua-driver` (`trycua/cua`)

[`cua-driver`](https://github.com/trycua/cua/tree/main/libs/cua-driver) (MIT-licensed Rust runtime under `libs/cua-driver/`, PyPI `cua-driver` 0.68.0 / upstream nightly 0.73.x) provides cross-platform background desktop automation across macOS, Windows, and Linux.

Key architectural characteristics discovered during research:

1. **Background-first accessibility + pixel model**:
   - **macOS**: Accessibility API (`AXPerformAction`, `AXSetAttribute`) + scoped CoreGraphics/SkyLight events + ScreenCaptureKit per-window capture. Permissions (`Accessibility` and `Screen Recording`) are attributed by macOS TCC to `CuaDriver.app` (`com.trycua.driver`), so `cua-driver mcp` proxies to the `CuaDriver.app` daemon by default unless `--direct` or `--socket` is explicitly chosen.
   - **Windows**: UI Automation + Win32 window messages to the target `HWND` without stealing foreground focus. Must run inside an interactive console/RDP session (Windows Session 0 SSH cannot see the desktop without a user-session autostart daemon, and UIPI blocks lower-integrity drivers from injecting input into elevated windows).
   - **Linux**: X11/EWMH, XTest, and AT-SPI2; Wayland uses compositor-specific backends (Sway, niri, GNOME/Mutter helper, experimental Hyprland plugin) and keeps native Wayland opt-in via `CUA_DRIVER_RS_ENABLE_WAYLAND=1` (otherwise using XWayland routes).
2. **Observation + action ladder**:
   - `get_window_state(pid, window_id)` returns the accessibility tree (with snapshot-bound `element_token` handles) and window-local screenshot together (`include_screenshot: false` re-indexes cheaply). `get_desktop_state` captures the full primary display.
   - Action tools (`click`, `type_text`, `press_key`, `hotkey`, `scroll`, `drag`, `set_value`) take an exact `target` (`{kind: "window", pid, window_id}` or `{kind: "desktop", display_id: "primary"}`) and default to `delivery_mode: "background"`. Responses report `effect` (`confirmed`, `unverifiable`, `suspected_noop`, `partial`, `refused`) and optional `escalation` hints (`px`, `page`, `foreground`).
   - `run_steps` executes up to 64 actions in one call with optional trailing `observe`, and `run_script` runs a sandboxed QuickJS flow with no filesystem/network/env access.
   - Optional `cua-perception` extension bundles OmniParser (AGPL-3.0-only) and PP-OCR; `zycode` never bundles or auto-installs it.
3. **Wire surfaces and launch security**:
   - Supports stdio MCP (`cua-driver mcp [--socket PATH | --direct] [--text-only] [--no-overlay]`), CLI one-shot calls (`cua-driver call <tool>`), and UniFFI Python/TypeScript bindings (`CuaDriver.create()`).
   - Upstream PostHog telemetry is enabled by default unless `CUA_DRIVER_RS_TELEMETRY_ENABLED=0` is set.
   - Permission profile (`CUA_DRIVER_PERMISSION_MODE`) and capability manifest (`CUA_DRIVER_CAPABILITY_MANIFEST_FILE`, `CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED`) are immutable launch settings read from the daemon/MCP startup environment. CLI flags `--permission-mode` / `--capability-manifest` are rejected on `cua-driver mcp` (exit 64).

## 2. Why an Optional MCP Extension (`packages/pi-computer-use`)

- **Respects repository boundaries**: Core, harness, and CLI hold no MCP client (`scripts/tests/test_repo_policy.py`). Implementing computer use as an optional entry-point extension (`pi_agent.extensions`: `pi-computer-use = "pi_computer_use:activate"`) mirrors `packages/pi-mcp` and `packages/pi-codemode`.
- **Clean binary distribution & licensing**: Keeps `pi-agent-core-lc` pure Python without forcing heavy native UniFFI wheels onto headless server users or frozen `zycode-agent` builds. Users may install `cua-driver` via the official OS installer, Cua Spaces, or `pip install "pi-computer-use-py[bundled]"`.
- **Same-process transport lifecycle**: Communicating with `cua-driver mcp` over stdio reuses `mcp>=1.30,<2` and `anyio>=4.5` (already pinned in `packaging/agent/constraints.txt`), preserves macOS `CuaDriver.app` TCC attribution by default, avoids per-call subprocess overhead, and keeps the driver's implicit session cache (`snapshot_id` / `element_token`) alive for the session.

## 3. Design Overview

### 3.1 Configuration (`~/.pi-python/agent.toml`, `[computer_use]`)

Disabled by default (`enabled = false`). Configured strictly from the user's home `agent.toml` (never from project files, honoring Invariant 9) via `ComputerUseConfig` in `packages/pi-agent-cli/pi_agent_cli/config.py`, and forwarded to `pi-computer-use` in `factory.py`:

- Binary discovery precedence: `[computer_use].command` -> `PI_CUA_DRIVER_CMD` -> `CUA_DRIVER_BIN` -> `PATH` (`cua-driver`) -> optional `cua_driver.get_binary_path()`.
- Launch modes:
  - `permission_mode = "standard" | "bounded"` (`"unrestricted"` is intentionally not exposed). `bounded` fails closed at validation/startup unless both an absolute/`~` `capability_manifest` file exists and `approve_capability_manifest = true`.
  - `socket` and `direct` are mutually exclusive (`validate_launch_policy` fails closed).
  - `text_only`: auto-derived from `not model.supports_images` when unset, passing `--text-only` to `cua-driver mcp` for text-only endpoints.
  - `overlay`: auto-disabled (`--no-overlay`) on macOS `--direct`, headless Linux, and Linux X11 (where fullscreen overlay windows can wedge input on unclean exit), and kept enabled on Wayland, Windows, and macOS daemon mode unless explicitly overridden.
  - `native_wayland`: sets `CUA_DRIVER_RS_ENABLE_WAYLAND=1` only on Linux when `WAYLAND_DISPLAY` is present.
  - `telemetry`: defaults to `false`, forcing `CUA_DRIVER_RS_TELEMETRY_ENABLED=0` on every invocation.

### 3.2 Audited Permission Matrix & Sequential Execution (`policy.py`)

Following Invariant 8, `pi-computer-use` does **not** trust raw MCP annotations returned by external servers for mutations or sensitive reads. All discovered tools are registered as `cua_<tool>` (truncated safely to 64 chars) with audited hints:

| Category | Representative Tools | Annotations | `execution_mode` | `ask` / `auto` Behavior |
|---|---|---|---|---|
| Read-only observation & diagnostics | `list_apps`, `list_windows`, `get_window_state`, `get_desktop_state`, `get_screen_size`, `get_cursor_position`, `verify_state`, `zoom`, `parse_visual_regions`, `get_browser_state`, `page`, `get_guide`, `health_report`, `check_permissions`, `check_for_update`, `get_session`, `list_sessions`, `get_agent_cursor_state`, `get_recording_state`, `get_config`, `debug_window_info` | `readOnlyHint: True`, `destructiveHint: False`, `openWorldHint: False` | `None` | Runs without prompt |
| Session / overlay cursor bookkeeping | `start_session`, `end_session`, `set_agent_cursor_enabled`, `set_agent_cursor_motion`, `set_agent_cursor_theme`, `set_agent_cursor_badge` | `readOnlyHint: False`, `destructiveHint: False`, `openWorldHint: False` | `"sequential"` | Runs without prompt |
| Sensitive clipboard reads | `clipboard_read` | `readOnlyHint: False`, `destructiveHint: False`, `openWorldHint: True` | `"sequential"` | Always prompts |
| GUI / browser / window / process mutations | `click`, `double_click`, `right_click`, `drag`, `scroll`, `move_cursor`, `type_text`, `press_key`, `hotkey`, `set_value`, `invoke_menu`, `launch_app`, `kill_app`, `bring_to_front`, `set_window_frame`, `clipboard_write`, `run_steps`, `run_script`, `browser_*`, `set_recording`, `replay_trajectory`, `set_config`, `agent_display` | `readOnlyHint: False`, `destructiveHint: True`, `openWorldHint: True` | `"sequential"` | Always prompts |
| Unknown / future tools | Any uncatalogued tool name | `None` (no exemption) | `"sequential"` | Always prompts (fail closed) |

Because `cua-driver` shares one physical desktop, keyboard focus, and snapshot cache, every mutating, bookkeeping, and unknown tool declares `execution_mode="sequential"` so `agent_loop.py` serializes GUI actions deterministically.

### 3.3 Exposure, Context Eviction, and Token Estimation

- **Exposure (`curated` | `deferred` | `all`)**:
  - When `codemode` or `tool_search` is active, `curated` (default) exposes the 12 core tools (`list_apps`, `list_windows`, `get_window_state`, `get_desktop_state`, `click`, `type_text`, `press_key`, `hotkey`, `scroll`, `run_steps`, `verify_state`, `get_guide`) directly and defers the remaining `cua_*` tools (grouped under `cua_*` in `<deferred_tools>`).
  - If neither `codemode` nor `tool_search` is active, tools are never hidden in deferred state so they stay reachable.
- **Screenshot context eviction (`context.py`)**:
  - On the `context` hook, `prune_computer_use_screenshots` keeps only the newest `max_screenshots_in_context` (default 4) `cua_*` tool-result screenshots in shallow-copied `ToolResultMessage`s and replaces older ones with `[Earlier computer-use screenshot omitted to save context; capture a fresh snapshot if needed.]`. User attachments and `read` tool images are never touched.
- **Compaction image-token estimation (`pi_agent_harness/compaction/utils.py`)**:
  - Fixed `_estimate_content_tokens` to count image blocks as a flat `IMAGE_TOKEN_ESTIMATE = 1200` tokens instead of `estimate_tokens(base64_data)`, preventing multi-hundred-kilobyte base64 screenshots from falsely inflating context estimates and triggering premature compaction.

### 3.4 Child Environment Isolation & Lifecycle

- `build_child_env` forwards only an explicit OS/desktop/display/proxy allowlist and never forwards LLM provider API keys (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `DEEPSEEK_API_KEY`, `REAL_LLM_API_KEY`, etc.).
- `CuaDriverConnection` opens `mcp.client.stdio.stdio_client` and `ClientSession` inside a dedicated `asyncio` task (satisfying `anyio` cancel-scope task affinity), writes child stderr to `<home>/logs/computer-use/cua-driver.log` (`0600` on POSIX), auto-reconnects on pre-send transport errors up to `MAX_AUTO_RECONNECTS`, and **never** blindly replays a call lost mid-flight.
- `/computer-use [status|on|off|reconnect|doctor|exposure <curated|deferred|all>]` controls the driver live and persists session toggles via `pi.append_entry("pi.computer_use_state", ...)`.

## 4. Verification Scope

- **Verified locally (Linux)**:
  - Unit and integration tests using a real MCP stdio server (`packages/pi-computer-use/tests/fake_cua_driver.py` speaking `mcp.server.lowlevel.Server` over `stdio_server`) covering binary resolution, child env secret filtering, overlay heuristics, bounded fail-closed validation, audited permissions in `ask` / `auto` / `always-approve` over `PiAcpAgent`, `ImageContent` & `structuredContent` handling, screenshot persistence (`0600`), screenshot context eviction, crash auto-reconnect, `/computer-use` commands, `curated` vs `deferred` vs `all` exposure with `pi-codemode`, compaction `IMAGE_TOKEN_ESTIMATE`, `ruff check`, `ruff format --check`, and repository policy/constraints tests.
- **Not verified in this headless Linux VM**:
  - Live GUI automation against a real `cua-driver` binary on macOS (`CuaDriver.app` TCC grants), Windows (UIAutomation / interactive console), or Linux X11/Wayland desktop sessions.

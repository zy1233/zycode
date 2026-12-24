# MCP Apps: the pages of MCP tools

An MCP server can send an interactive page with the result of a tool, for example a chart or a form. This is the MCP extension `io.modelcontextprotocol/ui` (version 2026-01-26). The zycode desktop app and the VS Code extension show such a page in the chat.

**MCP Apps are off by default.** Both engines have them: the Python agent (`zycode-agent`) and the Rust agent (`pi-rust`).

## 1. Turn it on

1. Add the MCP server. For the desktop app: in its settings, or in `~/.zycode/mcp.json`. For VS Code: in the setting `zycode.mcpServers`.
2. Add this to `~/.zycode/agent.toml`:

   ```toml
   [mcp_apps]
   enabled = true
   ```

3. Start a new session (in VS Code: **zycode: Restart agent**). A tool whose server has a page for it then shows a button that opens the page: under the message in the desktop app, on the card of the tool call in VS Code.

A page opens only when you press the button. It runs code that the MCP server wrote, so turn this on for servers that you trust.

## 2. Where it works

| Client | Pages |
|--------|-------|
| Desktop app on macOS and Windows | In the chat (WebView) |
| Desktop app on Linux | In the chat with WebKitGTK 6.0. In your browser where that is missing, or where the system does not let it start its sandbox (Ubuntu 24.04 can do this) |
| VS Code, the chat view of the extension, in a local window | In the card of the tool call |
| VS Code in a remote window (SSH, WSL, a container) | In the card, only when VS Code forwards the port of the agent to the same port on your computer. Otherwise the card says why there is no page |
| VS Code in the browser | Not shown. The card says why |
| `zypi`, the Agents window, the chat gateway, a remote device | Not shown. The text result shows as before |

## 3. What a page can do

- It can call the tools of **its own MCP server** only. Each call has the same permission check as a call of the model: a permission card names the server, and Plan mode and Project Trust apply.
- It can read the resources of its own server.
- It can ask to open an `http` or `https` link. The app or VS Code shows the full address and asks you first.
- It can load from, and connect to, only the addresses that its server declared. An address that it did not declare is blocked.
- It cannot use the camera, the microphone or your location, open a new window, read the files of your project, or read the chat.
- It cannot put text into the chat or into the context of the model (`ui/message` and `ui/update-model-context` are refused).

## 4. How it works

Both engines do the same. The engine keeps the arguments and the raw result of a call that has a page (at most 32 calls and 4 MiB for each result). When you open the page, the engine reads its HTML from the MCP server (at most 2 MiB, 20 seconds) and starts two listeners on `127.0.0.1`:

| Listener | What it serves |
|----------|----------------|
| Host page | Our page. It holds the frame, speaks the MCP Apps protocol with the page in it, and passes tool calls to the engine |
| App page | The HTML of the MCP server, on another origin |

- Each listener has its own key of 256 random bits in its address, and checks the `Host` of each request. Calls also need the `Origin` of the host page.
- The policy that the server declared goes out as a `Content-Security-Policy` header, so the HTML cannot loosen it.
- In VS Code, the host page is itself in a frame of the chat view. It then allows the views of VS Code (`vscode-webview:`), and no website, to hold it. The chat view takes a message only from the frame that it opened, from its origin and with its key.
- The host page allows its frame to show the app's origin only. This stops an app that navigates its own frame to another address to get around its policy (GHSA-h9j8-vj8g-v3gg).
- A page ends when you close it, when its session closes, or when more than 16 pages of a session are open (the oldest one ends).

The messages between engine, daemon and client are item X17 of [`docs/specs/2026-11-05-acp-extension-registry.md`](specs/2026-11-05-acp-extension-registry.md). The code:

- `pi-rust`: `crates/zycode-mcp/src/apps.rs`, `crates/zycode-acp/src/mcp_apps.rs` (with `mcp_apps.html` and `mcp_apps.js`).
- Python agent: `packages/pi-mcp/pi_mcp/apps.py`, `packages/pi-agent-cli/pi_agent_cli/mcp_apps.py`. The two files in `data/` are copies of the page files of `pi-rust`, and a test keeps them equal.
- Desktop app: `apps/zycode-app/src/ade/mcpApps.ts` and `McpAppView.tsx`.
- VS Code: `vscode/src/core/mcp-app.ts`, `chat-controller.ts` and `vscode/src/webview/main.ts`.

## 5. Known limits

- A page can be opened while its session is open. After you open a chat again, its older calls show text only.
- The tool calls that a page makes are not written to the chat, and the model does not see them.
- If you close a page while one of its calls waits for your permission, the permission card stays until you answer it.
- In the desktop app, the button shows when the message is finished, not while the turn runs.
- A page that you scroll far away can load again when you come back.
- On Windows, the desktop app draws a page above the app, so it can cover an open menu.
- In VS Code, a page closes when VS Code builds the chat view again (for example after you move it).
- With the Python agent, a tool that has a page is always given to the model as its own tool. It does not go through `codemode`, because a call from `codemode` has no card.

## 6. Decisions

- 已定，桌面 App 默认用 Rust 引擎，先做 App 和 Rust 引擎的内嵌 WebView（用户，2026-12-24）。
- 已定，Python 引擎也支持 MCP Apps（用户，2026-12-24）。
- 已定，VS Code 插件把两个引擎都带上，在设置里选；默认仍用 Python（用户，2026-12-24）。
- Not decided by the owner yet, and written this way so that work can start: off by default; the calls of a page use the permission rules of the model; the browser on Linux when WebKitGTK is missing; the button that opens a page. `zypi` comes later.

## 7. What was tested

All on Linux, 2026-12-24, with a fake model and a test MCP server:

- **Both engines and the daemon:** the listeners and their checks, the permission check, a refusal and the close, in automatic tests.
- **The desktop app:** the type check and all its headless tests. Also once by script in a real window (GTK 4, WebKitGTK 2.52): the page showed in the chat, a permission card named the page's server, a second turn did not load the page again, and a refused link stayed closed.
- **The VS Code chat view:** the tests of the extension. Also by script in WebKitGTK, with the built chat view in the frames that VS Code uses (`vscode-file:` > `vscode-webview:` > `vscode-webview:`), the real controller and each real engine: the page showed in the card with its height and theme, its tool call got a permission card, and a link opened only after the question. The hostile page below got nothing out, and its messages did not pass as messages of the extension. VS Code itself did not run.
- **The box around a page:** in WebKitGTK, a hostile page tried to send data to another address with `fetch`, a beacon, a WebSocket, an image, a script and a frame, and to leave its frame with a link, a form, a refresh, a new window, a `blob:` page and the top page. No request arrived. As a control, the same navigation in a frame without our host page did arrive.

**Not tested:** VS Code itself (it uses Chromium), its remote windows, a VSIX with both engines, the packaged Python agent (the tests ran it from the source), Chromium and WebView2 (Windows), WKWebView (macOS), WebRTC as a way out, the browser fallback in a real browser, and a real MCP server with pages.

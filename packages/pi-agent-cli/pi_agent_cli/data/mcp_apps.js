// The host page of one MCP App (`mcp_apps.rs`). It frames the page of the MCP server, which is on
// another origin, and speaks the MCP Apps protocol (2026-01-26) with it over `postMessage`. The
// app's page is untrusted: this script takes messages from its window and origin only, answers a
// short list of methods, and sends tool calls to the engine, which checks them again.
"use strict";
(() => {
  const config = JSON.parse(document.getElementById("config").textContent);
  const frame = document.getElementById("app");
  // What shows this page and hears from it: the frame's parent in VS Code (`embedded`; only a
  // web view of VS Code may frame this page then), or the web view of the desktop app (NSH).
  // `null`: a browser tab.
  const native = config.embedded
    ? { postMessage: (text) => window.parent.postMessage(text, "*") }
    : window.nsh && typeof window.nsh.postMessage === "function"
      ? window.nsh
      : null;
  const MIN_HEIGHT = 40;
  const MAX_HEIGHT = 4000;

  let context = { ...config.hostContext };
  let started = false;
  let nextLink = 1;
  const links = new Map();

  // `key` lets the desktop app and VS Code tell these messages from those that another frame could
  // post.
  const tellNative = (message) => {
    if (native) native.postMessage(JSON.stringify({ key: config.key, ...message }));
  };
  const send = (message) =>
    frame.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, config.appOrigin);
  const answer = (id, result) => send({ id, result });
  const refuse = (id, code, message) => send({ id, error: { code, message } });

  const askEngine = async (method, params) => {
    const response = await fetch(config.rpcPath, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ method, params }),
    });
    if (!response.ok) throw new Error(`the engine answered ${response.status}`);
    return response.json();
  };

  const webUrl = (text) => {
    try {
      const url = new URL(String(text));
      return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
    } catch {
      return null;
    }
  };

  // The user decides about each link: the desktop app or VS Code asks, or the browser does here.
  const openLink = (id, params) => {
    const url = webUrl(params && params.url);
    if (!url) return refuse(id, -32602, "url must be an http or https address");
    if (native) {
      const link = nextLink++;
      links.set(link, id);
      return tellNative({ type: "open-link", link, url });
    }
    if (!window.confirm(url)) return refuse(id, -32000, "The user did not open the link");
    window.open(url, "_blank", "noopener,noreferrer");
    return answer(id, {});
  };

  const forward = async (id, method, params) => {
    try {
      const reply = await askEngine(method, params);
      if (reply.error) refuse(id, reply.error.code, reply.error.message);
      else answer(id, reply.result);
    } catch (error) {
      refuse(id, -32603, String((error && error.message) || error));
    }
  };

  const onRequest = (id, method, params) => {
    switch (method) {
      case "ui/initialize":
        return answer(id, {
          protocolVersion: config.protocolVersion,
          hostInfo: config.hostInfo,
          hostCapabilities: { openLinks: {}, serverTools: {}, serverResources: {}, logging: {} },
          hostContext: context,
        });
      case "ping":
        return answer(id, {});
      case "ui/request-display-mode":
        return answer(id, { mode: "inline" });
      case "ui/open-link":
        return openLink(id, params);
      case "tools/call":
      case "resources/read":
        return forward(id, method, params);
      default:
        return refuse(id, -32601, `This host does not support ${String(method)}`);
    }
  };

  const onNotification = (method, params) => {
    if (method === "ui/notifications/initialized" && !started) {
      started = true;
      send({ method: "ui/notifications/tool-input", params: { arguments: config.arguments } });
      send({ method: "ui/notifications/tool-result", params: config.result });
    } else if (method === "ui/notifications/size-changed") {
      const wanted = Number(params && params.height);
      if (!Number.isFinite(wanted)) return;
      const height = Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, Math.ceil(wanted)));
      if (native) tellNative({ type: "size", height });
      else frame.style.height = `${height}px`;
    }
  };

  window.addEventListener("message", (event) => {
    if (event.source !== frame.contentWindow || event.origin !== config.appOrigin) return;
    const message = event.data;
    if (!message || message.jsonrpc !== "2.0" || typeof message.method !== "string") return;
    const { id } = message;
    if (typeof id === "string" || typeof id === "number") {
      onRequest(id, message.method, message.params);
    } else if (id === undefined) {
      onNotification(message.method, message.params);
    }
  });

  // What the desktop app calls, and VS Code asks for with a message.
  const host = Object.freeze({
    setTheme(theme) {
      if (theme !== "light" && theme !== "dark") return;
      context = { ...context, theme };
      if (started) send({ method: "ui/notifications/host-context-changed", params: { theme } });
    },
    linkAnswer(link, opened) {
      const id = links.get(link);
      if (id === undefined) return;
      links.delete(link);
      if (opened) answer(id, {});
      else refuse(id, -32000, "The user did not open the link");
    },
  });
  window.zycodeAppHost = host;
  if (config.embedded) {
    window.addEventListener("message", (event) => {
      const message = event.data;
      if (event.source !== window.parent || !message || message.key !== config.key) return;
      if (message.type === "theme") host.setTheme(message.theme);
      else if (message.type === "link-answer") host.linkAnswer(message.link, message.opened === true);
    });
  }

  frame.src = config.appUrl;
})();

// The pages of MCP tools (MCP Apps, ACP extension X17): which ones are open, and what the host
// page of the engine (`crates/zycode-acp/src/mcp_apps.js`) tells this app. A page is code of an
// MCP server, so it opens only when the user presses the button, and a link in it opens only
// after a second yes. `McpAppView.tsx` draws it.
import { signal } from "nsh";
import type { CommittedMessage, McpAppRef, ToolCallRecord } from "./types";

/** The answer of `zycode/session/mcp_app_open`. */
export interface OpenedMcpApp {
  app_id: string;
  url: string;
  prefers_border?: boolean | null;
}

export interface McpAppsBackend {
  open(request: {
    sessionId: string;
    toolCallId: string;
    theme: "light" | "dark";
    locale: string;
    browser: boolean;
  }): Promise<OpenedMcpApp>;
  close(sessionId: string, appId: string): Promise<void>;
  /** Whether this computer can show a page inside the app (`WebView.available()`). */
  webViewAvailable(): Promise<boolean>;
  openUrl(url: string): Promise<void>;
}

export interface McpAppPage {
  sessionId: string;
  phase: "opening" | "open" | "browser" | "error";
  /** The engine's id and address of the page (`open` and `browser`). */
  appId?: string;
  url?: string;
  /** The height that the page asked for, in points. */
  height: number;
  border: boolean;
  /** The page can no longer be opened (`gone`), or another reason. */
  error?: { gone: boolean; text: string };
  /** A link that the page wants to open: the user decides. */
  link?: { id: number; url: string };
}

export const DEFAULT_PAGE_HEIGHT = 320;
export const MIN_PAGE_HEIGHT = 40;
/** A page that is higher scrolls inside its frame. */
export const MAX_PAGE_HEIGHT = 720;

/** `http://127.0.0.1:<port>/<key>/` in its parts; `null` for any other address. */
export function pageAddress(url: string): { key: string } | null {
  const match = /^http:\/\/127\.0\.0\.1:\d{1,5}\/([0-9a-f]{32,})\/$/.exec(url);
  return match ? { key: match[1] } : null;
}

/** What the host page may tell the app; `null`: not one of its messages. */
export type PageMessage =
  | { type: "size"; height: number }
  | { type: "open-link"; link: number; url: string };

/**
 * Read a message of the web view. Any script in it could post one, also in a frame on some
 * platforms, so only a message with the key of the page counts. The page of the MCP server does
 * not know the key.
 */
export function readPageMessage(data: string, url: string): PageMessage | null {
  const address = pageAddress(url);
  let message: Record<string, unknown>;
  try {
    message = JSON.parse(data) as Record<string, unknown>;
  } catch {
    return null;
  }
  if (!address || typeof message !== "object" || message === null || message.key !== address.key) {
    return null;
  }
  if (message.type === "size" && typeof message.height === "number" && Number.isFinite(message.height)) {
    const height = Math.min(MAX_PAGE_HEIGHT, Math.max(MIN_PAGE_HEIGHT, Math.ceil(message.height)));
    return { type: "size", height };
  }
  if (
    message.type === "open-link" &&
    typeof message.link === "number" &&
    typeof message.url === "string" &&
    /^https?:\/\//.test(message.url)
  ) {
    return { type: "open-link", link: message.link, url: message.url };
  }
  return null;
}

/**
 * The finished calls of a message that have a page. A page is offered once the message is
 * committed: the card of a running turn is built again with each event.
 */
export function callsWithPage(message: CommittedMessage): ToolCallRecord[] {
  return (message.tool_calls ?? []).filter((tc) => tc.mcp_app && tc.status === "completed");
}

/** A tool call id is unique in its session only. */
export function pageId(sessionId: string, toolCallId: string): string {
  return `${sessionId} ${toolCallId}`;
}

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^\[code=[^\]]*\]\s*/, "");
}

export function createMcpApps(backend: McpAppsBackend) {
  /** By `pageId`: a row that leaves the list and comes back keeps its page. */
  const pages = signal<Record<string, McpAppPage>>({});

  const page = (id: string): McpAppPage | undefined => pages()[id];
  const put = (id: string, next: McpAppPage) =>
    pages.update((all) => ({ ...all, [id]: next }));
  const change = (id: string, part: Partial<McpAppPage>) => {
    const now = pages()[id];
    if (now) put(id, { ...now, ...part });
  };

  const open = async (
    sessionId: string,
    toolCallId: string,
    app: McpAppRef,
    look: { theme: "light" | "dark"; locale: string },
  ) => {
    const id = pageId(sessionId, toolCallId);
    const now = page(id);
    if (now && now.phase !== "error" && now.phase !== "browser") return;
    const opening: McpAppPage = {
      sessionId,
      phase: "opening",
      height: DEFAULT_PAGE_HEIGHT,
      border: true,
    };
    put(id, opening);
    // Closed (or the session ended) while the engine worked: the page that comes is closed too.
    const stillWanted = () => page(id) === opening;
    try {
      const inApp = await backend.webViewAvailable().catch(() => false);
      const opened = await backend.open({ sessionId, toolCallId, ...look, browser: !inApp });
      if (!stillWanted()) {
        await backend.close(sessionId, opened.app_id).catch(() => {});
        return;
      }
      if (!pageAddress(opened.url)) {
        await backend.close(sessionId, opened.app_id).catch(() => {});
        throw new Error(`unexpected address for the page of ${app.server}`);
      }
      if (!inApp) await backend.openUrl(opened.url);
      put(id, {
        ...opening,
        phase: inApp ? "open" : "browser",
        appId: opened.app_id,
        url: opened.url,
        border: opened.prefers_border !== false,
      });
    } catch (err) {
      if (!stillWanted()) return;
      const raw = err instanceof Error ? err.message : String(err);
      change(id, {
        phase: "error",
        error: { gone: raw.includes("reason=app_gone"), text: errorText(err) },
      });
    }
  };

  const close = async (id: string) => {
    const now = page(id);
    if (!now) return;
    pages.update((all) => {
      const next = { ...all };
      delete next[id];
      return next;
    });
    if (now.appId) await backend.close(now.sessionId, now.appId).catch(() => {});
  };

  /** The engine ended the pages itself: its session closed, or the daemon connection ended. */
  const forget = (sessionId?: string) => {
    pages.update((all) =>
      sessionId === undefined
        ? {}
        : Object.fromEntries(Object.entries(all).filter(([, p]) => p.sessionId !== sessionId)),
    );
  };

  /** Take a message of the web view. Returns the id of a link to refuse at once, or `null`. */
  const onMessage = (id: string, data: string): number | null => {
    const now = page(id);
    if (!now?.url) return null;
    const message = readPageMessage(data, now.url);
    if (message?.type === "size") {
      if (message.height !== now.height) change(id, { height: message.height });
    } else if (message?.type === "open-link") {
      // One question at a time: a page cannot stack them over the one that the user reads.
      if (now.link) return message.link;
      change(id, { link: { id: message.link, url: message.url } });
    }
    return null;
  };

  /** The web view could not show the page. */
  const onError = (id: string, text: string) => {
    const now = page(id);
    if (now?.phase !== "open") return;
    if (now.appId) void backend.close(now.sessionId, now.appId).catch(() => {});
    change(id, {
      phase: "error",
      appId: undefined,
      url: undefined,
      link: undefined,
      error: { gone: false, text },
    });
  };

  /** The user's answer about the link. Returns whether it opened, for the page. */
  const answerLink = async (id: string, yes: boolean): Promise<{ id: number; opened: boolean } | null> => {
    const link = page(id)?.link;
    if (!link) return null;
    change(id, { link: undefined });
    if (!yes) return { id: link.id, opened: false };
    try {
      await backend.openUrl(link.url);
      return { id: link.id, opened: true };
    } catch {
      return { id: link.id, opened: false };
    }
  };

  return { page, open, close, forget, onMessage, onError, answerLink };
}

export type McpApps = ReturnType<typeof createMcpApps>;

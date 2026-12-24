/**
 * MCP Apps: the page of an MCP tool, in the chat (ACP extension X17, docs/MCP-APPS.md).
 *
 * The agent names the page of a finished call in `_meta["pi/mcpApp"]`. When the user opens it, the
 * agent serves it on 127.0.0.1 and gives its address. The chat view shows that address in a frame.
 * The page inside comes from the MCP server and is untrusted; the page around it is the agent's,
 * and it is the only one that this extension listens to.
 */

/** A call that has a page. */
export interface AppRef {
  server: string;
  tool: string;
}

/** An open page: `url` is the agent's page, `appUrl` the page of the MCP server inside it. */
export interface AppPage {
  appId: string;
  url: string;
  appUrl: string;
  prefersBorder?: boolean;
}

/** How the view shows the page. */
export interface AppLook {
  theme: "light" | "dark";
  locale?: string;
}

export const MIN_APP_HEIGHT = 40;
export const MAX_APP_HEIGHT = 4000;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** `_meta["pi/mcpApp"]` of an update of a tool call. */
export function readAppRef(meta: unknown): AppRef | undefined {
  const app = isRecord(meta) ? meta["pi/mcpApp"] : undefined;
  if (!isRecord(app) || typeof app.server !== "string" || typeof app.tool !== "string") return undefined;
  return { server: app.server, tool: app.tool };
}

/**
 * The key in the address of a page: `http://127.0.0.1:<port>/<key>/`. `undefined` for any other
 * address: the view frames nothing else, whatever the agent answers.
 */
export function pageKey(url: string): string | undefined {
  return /^http:\/\/127\.0\.0\.1:\d{1,5}\/([0-9a-f]{32,})\/$/.exec(url)?.[1];
}

/** The answer to `pi/session/mcp_app_open`, or `undefined` when it is not one. */
export function parseOpenedApp(raw: unknown): AppPage | undefined {
  if (!isRecord(raw) || typeof raw.appId !== "string" || typeof raw.url !== "string" || typeof raw.appUrl !== "string") return undefined;
  if (pageKey(raw.url) === undefined || pageKey(raw.appUrl) === undefined) return undefined;
  return {
    appId: raw.appId,
    url: raw.url,
    appUrl: raw.appUrl,
    ...(typeof raw.prefersBorder === "boolean" ? { prefersBorder: raw.prefersBorder } : {}),
  };
}

/** Whether a forwarded address (`asExternalUri`) reaches `url` when the view asks for `url` itself. */
export function sameLocalPage(url: string, forwarded: string): boolean {
  try {
    const wanted = new URL(url);
    const got = new URL(forwarded);
    return got.protocol === "http:" && ["127.0.0.1", "localhost"].includes(got.hostname) && got.port === wanted.port;
  } catch {
    return false;
  }
}

/** What the agent's page tells the view that frames it (`mcp_apps.js`). */
export type PageMessage = { type: "size"; height: number } | { type: "open-link"; link: number; url: string };

/** Reads one message of a page. `key` is the key of that page: a message without it is not from it. */
export function parsePageMessage(data: unknown, key: string): PageMessage | undefined {
  if (typeof data !== "string" || data.length > 10_000) return undefined;
  let message: unknown;
  try {
    message = JSON.parse(data);
  } catch {
    return undefined;
  }
  if (!isRecord(message) || message.key !== key) return undefined;
  if (message.type === "size" && typeof message.height === "number" && Number.isFinite(message.height)) {
    return { type: "size", height: Math.min(MAX_APP_HEIGHT, Math.max(MIN_APP_HEIGHT, Math.ceil(message.height))) };
  }
  if (message.type === "open-link" && typeof message.link === "number" && Number.isSafeInteger(message.link) && typeof message.url === "string") {
    return { type: "open-link", link: message.link, url: message.url };
  }
  return undefined;
}

/** Why a page did not open, from the error of the agent. */
export function appFailure(error: unknown): string {
  const data = isRecord(error) || error instanceof Error ? (error as { data?: unknown }).data : undefined;
  if (isRecord(data) && data.reason === "app_gone") {
    return "The page of this call is gone. The agent keeps the pages of the last calls while it runs; ask it to run the tool again.";
  }
  return `The page could not be opened: ${error instanceof Error ? error.message : String(error)}`;
}

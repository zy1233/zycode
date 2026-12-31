import { DurableObject } from "cloudflare:workers";

import {
  ACK,
  BURST,
  Close,
  DATA,
  MAX_DEVICES,
  MAX_MESSAGE,
  MAX_WAIT,
  OPEN,
  PER_SECOND,
  refuse,
  WINDOW,
} from "./protocol";

/**
 * What the room knows about a connection.
 *
 * It is on the WebSocket (`serializeAttachment`) and nowhere else: a room without traffic leaves
 * the memory, and its connections stay. A field of the class would be empty after that.
 */
interface Link {
  /** The line of the desk, the desk's connection for one device, or that device. */
  kind: "line" | "desk" | "device";
  /** The device. */
  id: string;
  /** When it came. */
  since: number;
  /** The other side is there. */
  open: boolean;
  /** Bytes that it sent and the other side did not take yet. */
  waits: number;
  /** Messages that it may send now, and when that was counted. */
  budget: number;
  counted: number;
}

const linkOf = (ws: WebSocket) => ws.deserializeAttachment() as Link;

/**
 * The room of one desk and its devices. It passes messages on, and keeps none.
 *
 * It cannot read them: they are the encrypted channel between the two sides.
 */
export class Room extends DurableObject<Env> {
  /** The Worker checked the token, so the path says who this is. */
  override fetch(request: Request): Response {
    const { pathname } = new URL(request.url);
    if (pathname === "/v1/device") return this.device();
    if (pathname === "/v1/desk") return this.line();
    return this.desk(pathname.slice("/v1/desk/".length));
  }

  /** The desk says that it is there, and hears which devices wait. */
  private line(): Response {
    // The network of the desk changed, and the old connection does not know it yet.
    for (const old of this.open("line")) old.close(Close.replaced);
    const [response, line] = this.accept("line", "");
    for (const ws of this.open("device")) {
      const { id, open } = linkOf(ws);
      if (!open) line.send(`device ${id}`);
    }
    return response;
  }

  private device(): Response {
    const [line] = this.open("line");
    if (!line) return refuse("desk-offline");
    let devices = this.open("device");
    if (devices.length >= MAX_DEVICES) {
      const now = Date.now();
      for (const ws of devices) {
        const { open, since } = linkOf(ws);
        if (!open && now - since > MAX_WAIT) ws.close(Close.gone);
      }
      devices = this.open("device");
    }
    if (devices.length >= MAX_DEVICES) return refuse("room-full");
    const id = crypto.randomUUID();
    const [response] = this.accept("device", id);
    line.send(`device ${id}`);
    return response;
  }

  /** The desk's connection for the device `id`. */
  private desk(id: string): Response {
    const [device] = this.open(`device:${id}`);
    const link = device && linkOf(device);
    if (!device || !link || link.open) return refuse("device-gone");
    device.serializeAttachment({ ...link, open: true } satisfies Link);
    const [response] = this.accept("desk", id);
    device.send(OPEN);
    return response;
  }

  private accept(kind: Link["kind"], id: string): [Response, WebSocket] {
    const { 0: client, 1: server } = new WebSocketPair();
    this.ctx.acceptWebSocket(server, [kind, `${kind}:${id}`]);
    const now = Date.now();
    const link: Link = {
      kind,
      id,
      since: now,
      open: kind === "desk",
      waits: 0,
      budget: BURST,
      counted: now,
    };
    server.serializeAttachment(link);
    return [new Response(null, { status: 101, webSocket: client }), server];
  }

  /** The connections with this tag that did not begin to close. */
  private open(tag: string): WebSocket[] {
    return this.ctx.getWebSockets(tag).filter((ws) => ws.readyState === WebSocket.OPEN);
  }

  private other({ kind, id }: Link): WebSocket | undefined {
    return this.open(kind === "desk" ? `device:${id}` : `desk:${id}`)[0];
  }

  override webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): void {
    // A message can still arrive after this side closed the connection.
    if (ws.readyState !== WebSocket.OPEN) return;
    const code = this.pass(ws, message);
    if (code !== undefined) this.end(ws, code);
  }

  /** The result is a code when the sender does not keep the rules. */
  private pass(ws: WebSocket, message: string | ArrayBuffer): number | undefined {
    const link = linkOf(ws);
    const now = Date.now();
    const earned = (Math.max(0, now - link.counted) / 1000) * PER_SECOND;
    link.budget = Math.min(BURST, link.budget + earned) - 1;
    link.counted = now;
    if (link.budget < 0) return Close.rules;
    if (link.kind === "line") {
      // Nothing that the desk says here has a meaning yet.
      ws.serializeAttachment(link);
      return;
    }
    if (typeof message === "string") return Close.text;
    if (message.byteLength > MAX_MESSAGE) return Close.tooLong;
    if (!link.open) return Close.rules;
    const other = this.other(link);
    if (!other) return Close.done;

    // The room cannot slow a sender down, and it would hold what a slow phone did not take. So
    // the two sides stop by themselves at `WINDOW`, and the room counts.
    const bytes = new DataView(message);
    const kind = bytes.byteLength > 0 ? bytes.getUint8(0) : undefined;
    if (kind === DATA) {
      link.waits += bytes.byteLength - 1;
      if (link.waits > WINDOW) return Close.rules;
    } else if (kind === ACK && bytes.byteLength === 5) {
      const theirs = linkOf(other);
      theirs.waits -= bytes.getUint32(1);
      if (theirs.waits < 0) return Close.rules;
      other.serializeAttachment(theirs);
    } else {
      return Close.rules;
    }
    ws.serializeAttachment(link);
    other.send(message);
  }

  /** The two sides of a stream end together. */
  private end(ws: WebSocket, code: number): void {
    ws.close(code);
    const link = linkOf(ws);
    if (link.kind !== "line") this.other(link)?.close(Close.done);
  }

  // The runtime answers the close of the other side (`web_socket_auto_reply_to_close`).
  override webSocketClose(ws: WebSocket): void {
    this.end(ws, Close.done);
  }

  override webSocketError(ws: WebSocket): void {
    this.end(ws, Close.done);
  }
}

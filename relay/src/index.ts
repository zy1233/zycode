// The relay for paired devices of zycode: README.md.

import { refuse } from "./protocol";
import { bearer, isAllowed, roomOfDesk, roomOfDevice } from "./token";

export { Room } from "./room";

export default {
  async fetch(request, env): Promise<Response> {
    const { pathname } = new URL(request.url);
    const upgrade = request.headers.get("Upgrade")?.toLowerCase() === "websocket";
    if (pathname === "/" && !upgrade) {
      // For the person who put it here and opens the address to see if it runs.
      return new Response("This is a relay for zycode. It runs.\n");
    }
    const token = bearer(request);
    if (token === null) return refuse("no-token");

    let room;
    if (pathname === "/v1/device") room = await roomOfDevice(token);
    else if (/^\/v1\/desk(\/[A-Za-z0-9_-]{1,64})?$/.test(pathname)) room = await roomOfDesk(token);
    else return refuse("no-such-page");

    if (!upgrade) return refuse("no-websocket");
    if (!isAllowed(room, env.ROOMS)) return refuse("room-not-allowed");
    // The room does not get the token: it has no use for it.
    const headers = { Upgrade: "websocket" };
    return env.ROOM.getByName(room).fetch(new Request(request.url, { headers }));
  },
} satisfies ExportedHandler<Env>;

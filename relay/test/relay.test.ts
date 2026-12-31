// What the tests of the Rust side cannot see (crates/zycode-daemon/tests/relay.rs runs with this
// relay too): the room leaves the memory, it writes nothing, and its owner says who may use it.

import { evictDurableObject, runInDurableObject } from "cloudflare:test";
import { env, exports } from "cloudflare:workers";
import { afterEach, expect, it, vi } from "vitest";

import worker from "../src/index";
import { BURST, MAX_DEVICES, MAX_MESSAGE, MAX_WAIT, WINDOW } from "../src/protocol";
import { deviceToken, isAllowed, roomOfDesk, roomOfDevice } from "../src/token";

afterEach(() => {
  vi.useRealTimers();
});

const text64 = (bytes: Uint8Array) => bytes.toBase64({ alphabet: "base64url", omitPadding: true });
const newToken = () => text64(crypto.getRandomValues(new Uint8Array(32)));

function request(path: string, token?: string, upgrade = true) {
  const headers = new Headers();
  if (upgrade) headers.set("Upgrade", "websocket");
  if (token !== undefined) headers.set("Authorization", `Bearer ${token}`);
  const url = `https://relay.example.com${path}`;
  return new Request<unknown, IncomingRequestCfProperties>(url, { headers });
}

/** A side of a stream: a WebSocket whose messages wait here. */
class Side {
  private readonly got: (string | number[])[] = [];
  private readonly waiting: (() => void)[] = [];

  constructor(readonly socket: WebSocket) {
    socket.binaryType = "arraybuffer";
    socket.accept();
    const add = (event: string | number[]) => {
      this.got.push(event);
      for (const wake of this.waiting.splice(0)) wake();
    };
    socket.addEventListener("message", ({ data }) => {
      add(typeof data === "string" ? data : [...new Uint8Array(data as ArrayBuffer)]);
    });
    socket.addEventListener("close", ({ code }) => add(`closed ${code}`));
  }

  async next(): Promise<string | number[]> {
    while (this.got.length === 0) {
      await new Promise<void>((resolve) => this.waiting.push(resolve));
    }
    return this.got.shift()!;
  }

  /** How it ended. What came before is dropped. */
  async end(): Promise<string> {
    for (;;) {
      const event = await this.next();
      if (typeof event === "string" && event.startsWith("closed")) return event;
    }
  }

  data(...bytes: number[]): void {
    this.socket.send(new Uint8Array([0, ...bytes]));
  }

  /** `count` bytes of the stream in full messages. */
  much(count: number): void {
    for (let left = count; left > 0; left -= MAX_MESSAGE - 1) {
      this.socket.send(new Uint8Array(Math.min(left, MAX_MESSAGE - 1) + 1));
    }
  }

  ack(count: number): void {
    const message = new Uint8Array([1, 0, 0, 0, 0]);
    new DataView(message.buffer).setUint32(1, count);
    this.socket.send(message);
  }
}

async function open(path: string, token: string): Promise<Side | string> {
  const response = await exports.default.fetch(request(path, token));
  if (response.webSocket) return new Side(response.webSocket);
  return `${response.status} ${response.headers.get("zycode-relay-reason")}`;
}

async function side(path: string, token: string): Promise<Side> {
  const opened = await open(path, token);
  if (typeof opened === "string") throw new Error(`${path}: ${opened}`);
  return opened;
}

/** A desk with its line, and a device that is connected to it. */
async function connected() {
  const desk = newToken();
  const line = await side("/v1/desk", desk);
  const device = await side("/v1/device", await deviceToken(desk));
  const [, id] = String(await line.next()).split(" ");
  const forDevice = await side(`/v1/desk/${id}`, desk);
  expect(await device.next()).toBe("open");
  const stub = env.ROOM.getByName(await roomOfDesk(desk));
  return { desk, line, device, forDevice, stub };
}

// The values are the ones of crates/zycode-remote/src/relay/address.rs. They come from
// `printf 'zycode relay device v1\0' | cat - <32 bytes of 7> | sha256sum`, and the same with
// `room` and the result.
it("computes the room as the Rust side does", async () => {
  const desk = text64(new Uint8Array(32).fill(7));
  const device = await deviceToken(desk);
  expect(device).toBe("ENeUGd80EJvoXu_vXwejS5aDzdxJ5PDh06ntoCsbGko");
  expect(await roomOfDevice(device)).toBe("so28CnwNd5v-DeJulEEk7_AGfpjLNDrWclDS9JfzpMw");
  expect(await roomOfDesk(desk)).toBe(await roomOfDevice(device));
});

it("keeps the connections and the count when the room leaves the memory", async () => {
  const { line, device, forDevice, stub } = await connected();
  device.much(WINDOW - 10);
  let got = 0;
  while (got < WINDOW - 10) got += (await forDevice.next()).length - 1;
  await evictDurableObject(stub);

  forDevice.data(1, 2, 3);
  expect(await device.next()).toEqual([0, 1, 2, 3]);
  device.data(4);
  expect(await forDevice.next()).toEqual([0, 4]);
  await evictDurableObject(stub);

  // A room that forgot the count would let the device send a second window.
  device.data(...Array<number>(10).fill(5));
  expect(await device.end()).toBe("closed 1008");
  expect(await forDevice.end()).toBe("closed 1000");

  // The line is there too: the next device is named on it.
  await evictDurableObject(stub);
  const again = await stub.fetch(request("/v1/device"));
  expect(again.status).toBe(101);
  expect(await line.next()).toMatch(/^device /);
});

it("lets a side send more when the other side took some", async () => {
  const { device, forDevice } = await connected();
  device.much(WINDOW);
  let got = 0;
  while (got < WINDOW) got += (await forDevice.next()).length - 1;
  forDevice.ack(3);
  expect(await device.next()).toEqual([1, 0, 0, 0, 3]);
  device.data(1, 2, 3);
  expect(await forDevice.next()).toEqual([0, 1, 2, 3]);
  // To say that it took more than there was would open the window for ever.
  forDevice.ack(WINDOW + 1);
  expect(await forDevice.end()).toBe("closed 1008");
  expect(await device.end()).toBe("closed 1000");
});

it("writes nothing down", async () => {
  const { device, forDevice, stub } = await connected();
  device.data(1);
  await forDevice.next();
  await runInDurableObject(stub, async (_room, state) => {
    expect((await state.storage.list()).size).toBe(0);
    expect(await state.storage.getAlarm()).toBeNull();
    const tables = state.storage.sql.exec("SELECT name FROM sqlite_master").toArray();
    expect(tables.filter(({ name }) => !String(name).startsWith("_cf_"))).toEqual([]);
  });
});

it("serves the rooms that its owner allows", async () => {
  const [mine, other] = [newToken(), newToken()];
  const room = await roomOfDesk(mine);
  const ask = async (rooms: string, path: string, token: string) => {
    const response = await worker.fetch(request(path, token), { ...env, ROOMS: rooms as "" });
    response.webSocket?.accept();
    return `${response.status} ${response.headers.get("zycode-relay-reason") ?? ""}`.trim();
  };
  const no = "403 room-not-allowed";
  expect(await ask("", "/v1/desk", mine), "nobody, before the owner decides").toBe(no);
  expect(await ask(` ${room} ,\n x`, "/v1/desk", mine)).toBe("101");
  expect(await ask(room, "/v1/device", await deviceToken(mine))).toBe("101");
  expect(await ask(room, "/v1/desk", other)).toBe(no);
  expect(await ask(room, "/v1/device", await deviceToken(other))).toBe(no);
  expect(await ask("*", "/v1/desk", other)).toBe("101");
  for (const rooms of ["", " ", ",", room.slice(1), `${room}x`, room.toLowerCase()]) {
    expect(isAllowed(room, rooms), rooms).toBe(false);
  }
});

it("answers a program that opens no WebSocket", async () => {
  const get = async (path: string, token?: string) => {
    const response = await exports.default.fetch(request(path, token, false));
    return [response.status, await response.text()];
  };
  expect(await get("/")).toEqual([200, "This is a relay for zycode. It runs.\n"]);
  expect(await get("/v1/desk")).toEqual([401, "no-token\n"]);
  expect(await get("/v1/desk", newToken())).toEqual([426, "no-websocket\n"]);
  // The last character of a token has 2 bits without a meaning. Two texts for one token would be
  // a way around a list.
  expect(await get("/v1/desk", `${"A".repeat(42)}B`)).toEqual([401, "no-token\n"]);
});

it("closes a side that breaks the rules, and the other side with it", async () => {
  const bad: [string | Uint8Array, number][] = [
    ["hello", 1003],
    [new Uint8Array(), 1008],
    [new Uint8Array([9, 1]), 1008],
    [new Uint8Array([1, 0, 0]), 1008],
    [new Uint8Array(MAX_MESSAGE + 1), 1009],
  ];
  for (const [message, code] of bad) {
    for (const deskIsBad of [true, false]) {
      const { device, forDevice } = await connected();
      const [one, two] = deskIsBad ? [forDevice, device] : [device, forDevice];
      one.socket.send(message);
      const what = `${typeof message === "string" ? message : message.slice(0, 4)}`;
      expect(await one.end(), what).toBe(`closed ${code}`);
      expect(await two.end(), what).toBe("closed 1000");
    }
  }
});

it("closes a side that sends too many messages", async () => {
  const { device, forDevice } = await connected();
  for (let i = 0; i < 2 * BURST; i++) device.data();
  expect(await device.end()).toBe("closed 1008");
  expect(await forDevice.end()).toBe("closed 1000");
});

it("gives the place of a device that waits too long to a new one", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  const desk = newToken();
  const token = await deviceToken(desk);
  const line = await side("/v1/desk", desk);
  const connectedDevice = await side("/v1/device", token);
  const [, id] = String(await line.next()).split(" ");
  await side(`/v1/desk/${id}`, desk);
  const waiting = [];
  for (let i = 1; i < MAX_DEVICES; i++) waiting.push(await side("/v1/device", token));
  expect(await open("/v1/device", token)).toBe("429 room-full");
  vi.setSystemTime(Date.now() + MAX_WAIT + 1);
  expect(await open("/v1/device", token)).toBeInstanceOf(Side);
  for (const device of waiting) expect(await device.end()).toBe("closed 1001");
  expect(connectedDevice.socket.readyState).toBe(WebSocket.OPEN);
});

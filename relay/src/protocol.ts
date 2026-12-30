// The rules between the relay and the two sides (design §12 of
// docs/specs/2026-12-22-phase4-remote-protocol-design.md). The other side of them is
// crates/zycode-remote/src/relay/. A change here is a change there, and in the relay of the Rust
// tests (test_relay.rs). crates/zycode-daemon/tests/relay.rs runs with both relays.

/** The most bytes of the stream in one message, and the byte that says what the message is. */
export const MAX_MESSAGE = 64 * 1024 + 1;
/** The most bytes that one side sends before the other side took some of them. */
export const WINDOW = 1024 * 1024;
/** The most devices in a room at the same time. */
export const MAX_DEVICES = 16;
/** A device that waited this long for the desk loses its place when the room is full. */
export const MAX_WAIT = 30_000;
/** Messages that a connection may send at once, and then each second. */
export const BURST = 4000;
export const PER_SECOND = 400;

/** The first byte of a message between the two sides. */
export const DATA = 0;
/** Then 4 bytes, big endian: how many bytes of the stream this side took. */
export const ACK = 1;
/** What the relay says to a device when the desk is there. */
export const OPEN = "open";

export const Close = {
  /** The other side ended the stream. */
  done: 1000,
  /** The device went away before the desk came. */
  gone: 1001,
  /** Text, where only bytes are allowed. */
  text: 1003,
  /** The side does not keep the rules. */
  rules: 1008,
  tooLong: 1009,
  /** A newer line of the desk took the room. */
  replaced: 4001,
} as const;

/** An answer that is no WebSocket, with its reason in a header that both sides can read. */
const REFUSALS = {
  "no-token": 401,
  "room-not-allowed": 403,
  "no-such-page": 404,
  "device-gone": 404,
  "no-websocket": 426,
  "room-full": 429,
  "desk-offline": 503,
} as const;

export function refuse(reason: keyof typeof REFUSALS): Response {
  return new Response(`${reason}\n`, {
    status: REFUSALS[reason],
    headers: { "zycode-relay-reason": reason },
  });
}

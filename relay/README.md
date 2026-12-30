# zycode relay

A paired device reaches your computer directly, over Tailscale, WireGuard or your local network
([`docs/REMOTE-ACCESS.md`](../docs/REMOTE-ACCESS.md)). This relay is the way for a device that
cannot: both sides connect to it, and it passes the bytes on. Your computer opens no port.

It is a Cloudflare Worker with one Durable Object for each computer (a "room").

> **State:** a draft. Nobody has run it at Cloudflare yet. There was no independent security audit.

- **It cannot read a session.** The encrypted channel goes from the device to the computer, and the
  relay has no key of it.
- **It stores nothing**, and writes no log of the requests. It sees the IP addresses, the times and
  the sizes, and so does Cloudflare.
- **It serves only the rooms that you allow**: `ROOMS` in `wrangler.jsonc`. The list is empty at
  first, so nobody can use a new relay.

The design is in
[`docs/specs/2026-12-22-phase4-remote-protocol-design.md`](../docs/specs/2026-12-22-phase4-remote-protocol-design.md)
§12 (in Chinese).

## Commands

Run all commands in this folder. You need Node.js 22.23.4 or later.

| Command | What it does |
| --- | --- |
| `npm install` | Installs the packages. |
| `npm run check` | Makes `worker-configuration.d.ts` from `wrangler.jsonc`, and checks the types. |
| `npm test` | Runs the tests in the Workers runtime on your computer. |
| `npm run dev` | Starts the relay at `http://localhost:8787`, for every room. |
| `npm run deploy:dry` | Shows what a deployment would send. It sends nothing. |

The other half of the tests is in Rust: the code of the computer and of a device, against this
relay. Start `npm run dev`, and in another terminal:

```bash
cd ../crates
ZYCODE_TEST_RELAY=ws://127.0.0.1:8787 cargo test -p zycode-daemon --test relay
```

## Files

| File | What is in it |
| --- | --- |
| `src/index.ts` | The Worker: checks the token, and finds the room. |
| `src/token.ts` | From a token to a room, and the list `ROOMS`. |
| `src/room.ts` | The Durable Object: who is connected, and the limits. |
| `src/protocol.ts` | The numbers and words that both sides know. |

The two sides are in `crates/zycode-remote/src/relay/`. A change of the rules is a change in both
folders.

# zycode relay

A paired device reaches your computer directly, over Tailscale, WireGuard or your local network
([`docs/REMOTE-ACCESS.md`](../docs/REMOTE-ACCESS.md)). This relay is the way for a device that
cannot: both sides connect to it, and it passes the bytes on. Your computer opens no port.

It is a Cloudflare Worker with one Durable Object for each computer (a "room"). You put it into
your own Cloudflare account. The project runs no relay for you.

> **State:** not released. Nobody has run it at Cloudflare yet, and nobody has done the steps below.
> There was no independent security audit.

- **It cannot read a session.** The encrypted channel goes from the device to the computer, and the
  relay has no key of it.
- **It stores nothing**, and writes no log of the requests. It sees the IP addresses, the times and
  the sizes, and so does Cloudflare.
- **It serves only the rooms that you allow**: `ROOMS` in `wrangler.jsonc`. The list is empty at
  first, so nobody can use a new relay.

The design is in
[`docs/specs/2026-12-22-phase4-remote-protocol-design.md`](../docs/specs/2026-12-22-phase4-remote-protocol-design.md)
§12 (in Chinese).

## Put it into your account

You need a [Cloudflare account](https://dash.cloudflare.com/sign-up), Node.js 22.23.4 or later, this
folder, and a computer with remote access
([`docs/REMOTE-ACCESS.md`](../docs/REMOTE-ACCESS.md)). That page has the commands to start the
daemon again. The computer and the devices need a zycode that is newer than 1.12.0: an older daemon
does not know `relay`, and turns remote access off.

**Use the Free plan of Workers.** Then too many requests stop the relay until 00:00 UTC. With a paid
plan, they can cost you money. Every request to the address counts, also one that the relay refuses,
so do not publish the address.

1. In this folder, install the packages and log in. The browser opens, and Cloudflare asks if
   Wrangler may work with your account:

   ```bash
   npm install
   npx wrangler login
   ```

2. Deploy the relay. Nobody can use it yet:

   ```bash
   npm run deploy
   ```

   If your account has no `workers.dev` name, Wrangler asks for one. At the end, it shows the address:
   `https://zycode-relay.<your name>.workers.dev`.

3. On your computer, write the address into `~/.zycode/agent.toml`, with `wss` for `https`. A `listen`
   that is there can stay:

   ```toml
   [daemon.remote]
   relay = "wss://zycode-relay.your-name.workers.dev"
   ```

   Start the daemon again.

4. Look at the state:

   ```bash
   zycode daemon devices
   ```

   It says `the owner of the relay did not allow the room …`, with the name of your room. The name is
   no secret: it opens nothing.

5. Deploy again, with this name:

   ```bash
   npm run deploy -- --var ROOMS:<room>
   ```

   For more than one computer, put a comma between the names. **Each deployment needs the whole list.**
   Without `--var`, the list is empty again, and nobody can use the relay.

6. After about a minute, `zycode daemon devices` says `on, through the relay`.

7. Pair each device again, also one that is paired already: the pairing link tells it about the relay.

### Look after it

| Task | What to do |
| --- | --- |
| A device is lost | `zycode daemon revoke <device>` on the computer. The device cannot open a session any more. It can still knock at the relay, and hold one of its 16 places |
| Keep a lost device away from the relay too | Stop the daemon, delete `~/.zycode/daemon/relay.token`, and start the daemon. The room has a new name then: do steps 4 to 7 again |
| Use no relay any more | Remove `relay` from `agent.toml`, and start the daemon again |
| Remove the relay from your account | `npx wrangler delete` in this folder |

### If it does not work

| Message | What to do |
| --- | --- |
| `the owner of the relay did not allow the room …` | Step 5, with all your rooms |
| `the relay … cannot be reached` | Open the `https` address in a browser. It must say "This is a relay for zycode". Some networks block `workers.dev`, and a company network can read TLS connections: the relay does not work there |
| `it answered HTTP …` | Something else is at this address, or the free requests of today are used up |
| `the computer is not connected to the relay` | The computer is off, asleep or offline. Or its `relay.token` is new: then pair the device again |

## Commands

Contributors use these.

Run all commands in this folder. You need Node.js 22.23.4 or later.

| Command | What it does |
| --- | --- |
| `npm install` | Installs the packages. |
| `npm run check` | Makes `worker-configuration.d.ts` from `wrangler.jsonc`, and checks the types. |
| `npm test` | Runs the tests in the Workers runtime on your computer. |
| `npm run dev` | Starts the relay at `http://localhost:8787`, for every room. |
| `npm run deploy:dry` | Shows what a deployment would send. It sends nothing. |
| `npm run deploy` | Sends the relay to your Cloudflare account. |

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

// The "Remote access" card of Settings (src/ade/remoteAccess.ts, src/ade/RemoteAccessCard.tsx)
// over a stand-in daemon. The real daemon and its calls have their tests in
// crates/zycode-client/tests/remote_access.rs.
import { describe, expect, open, test } from "nsh/test";
import type { LayoutTreeNode } from "nsh/test";
import { drawQr, qrSide } from "./src/ade/QrCode";
import type { RemoteHarnessParams } from "./src/ade/RemoteAccessHarness";

const PHONE = {
  id: "d1",
  name: "Phone",
  created_at_ms: 1000,
  last_seen_at_ms: 1000,
  connected: false,
};
const ON = { devices: [PHONE], listen: "100.64.0.10:47800" };
const LINK = "zycode://pair?v=1&harness";
/** Not a real QR code: the drawing does not look at what it says. */
const QR = ["1101", "0100", "0000", "0011"];

async function card(params: RemoteHarnessParams) {
  const app = await open("./src/ade/RemoteAccessHarness.tsx", {
    width: 1100,
    height: 900,
    platform: "linux" as const,
    host: { params: params as unknown as Record<string, unknown> },
  });
  const shows = (part: string) => app.texts().some((text) => text.includes(part));
  // The card asks the daemon every two seconds.
  const until = (part: string) => app.waitUntil(() => shows(part), { timeout: 8000 });
  return { app, shows, until };
}

describe("Remote access", () => {
  test("off: the card says how to turn it on, and makes no link", async () => {
    const { app, until, shows } = await card({ shown: { devices: [] } });
    await until("Off. To turn it on");
    expect(shows('listen = "100.64.0.10:47800"')).toBe(true);
    await app.press("id:settings-remote-pair-btn").catch(() => {});
    expect(shows("calls: pair")).toBe(false);
  });

  test("a problem shows its reason and no example", async () => {
    const { until, shows } = await card({
      shown: { devices: [], problem: "100.64.0.10:47800: no such address" },
    });
    await until("Not listening: 100.64.0.10:47800: no such address");
    expect(shows("listen = ")).toBe(false);
  });

  test("the relay alone is enough to make a link", async () => {
    const relay = "wss://relay.example.com";
    const { app, until, shows } = await card({ shown: { devices: [], relay } });
    await until(`Devices connect to ${relay}.`);
    expect(shows("listen = ")).toBe(false);
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
  });

  test("each way that does not work shows its reason", async () => {
    const relay_problem = "the owner of the relay did not allow the room R1";
    const { app, until, shows } = await card({ shown: { ...ON, relay_problem } });
    await until("Devices connect to 100.64.0.10:47800.");
    expect(shows(`No way through the relay: ${relay_problem}`)).toBe(true);
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
  });

  test("no way works: no link, and no example", async () => {
    const { app, until, shows } = await card({ shown: { devices: [], relay_problem: "gone" } });
    await until("No way through the relay: gone");
    expect(shows("listen = ")).toBe(false);
    await app.press("id:settings-remote-pair-btn").catch(() => {});
    expect(shows("calls: pair")).toBe(false);
  });

  test("pair: the link shows until a new device is there", async () => {
    const { app, until, shows } = await card({ shown: ON });
    await until("Devices connect to 100.64.0.10:47800.");
    expect(shows(LINK)).toBe(false);
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    expect(shows("Treat it as a password.")).toBe(true);
    await app.press("id:settings-remote-copy-btn");
    await until(`copy ${LINK}`);

    await app.press("id:harness-new-device");
    await until("Tablet is paired.");
    expect(app.shows("id:settings-remote-link")).toBe(false);
    expect(shows("Connected now")).toBe(true);
  });

  test("a phone can scan the link", async () => {
    const { app, until } = await card({ shown: ON, qr: QR });
    await until("Devices connect to");
    expect(app.shows("id:settings-remote-qr")).toBe(false);
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    const all = (nodes: LayoutTreeNode[]): LayoutTreeNode[] =>
      nodes.flatMap((node) => [node, ...all(node.children)]);
    const code = all(app.layoutTree()).find((node) => node.testID === "settings-remote-qr");
    expect([code?.type, code?.frame.width, code?.frame.height]).toEqual([
      "canvas",
      qrSide(QR),
      qrSide(QR),
    ]);
  });

  test("an older daemon makes no QR code: the link alone", async () => {
    const { app, until } = await card({ shown: ON });
    await until("Devices connect to");
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    expect(app.shows("id:settings-remote-qr")).toBe(false);
  });

  // The headless test draws nothing, so this paper takes the place of the screen.
  test("the drawing has each square of the code and a white border of four", () => {
    const side = qrSide(QR);
    const paper = Array.from({ length: side }, () => Array<string>(side).fill("?"));
    const cx = {
      fillStyle: "",
      fillRect(x: number, y: number, width: number, height: number) {
        for (let row = y; row < y + height; row++) {
          for (let at = x; at < x + width; at++) paper[row]![at] = this.fillStyle;
        }
      },
    };
    drawQr(cx, QR);
    const empty = "0".repeat(QR.length + 8);
    const border = [empty, empty, empty, empty];
    const wanted = [...border, ...QR.map((row) => `0000${row}0000`), ...border];
    const point = side / wanted.length;
    const color = (square: string) => (square === "1" ? "#000000" : "#ffffff");
    const wrong = paper.flatMap((line, y) =>
      line.flatMap((shown, x) => {
        const square = wanted[Math.floor(y / point)]![Math.floor(x / point)]!;
        return shown === color(square) ? [] : [`${x},${y}: ${shown}`];
      }),
    );
    expect(wrong).toEqual([]);
  });

  test("a device that pairs again also ends the pairing", async () => {
    const { app, until } = await card({ shown: ON });
    await until("Devices connect to");
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    await app.press("id:harness-same-device");
    await until("Phone is paired.");
    expect(app.shows("id:settings-remote-link")).toBe(false);
  });

  test("a link that expired goes away and the card says so", async () => {
    const { app, until } = await card({ shown: ON, linkMs: 0 });
    await until("Devices connect to");
    await app.press("id:settings-remote-pair-btn");
    await until("The pairing link expired.");
    expect(app.shows("id:settings-remote-link")).toBe(false);
  });

  test("a new daemon does not know the link of the old one", async () => {
    const { app, until } = await card({ shown: ON });
    await until("Devices connect to");
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    await app.press("id:harness-new-epoch");
    await app.waitUntil(() => !app.shows("id:settings-remote-link"), { timeout: 5000 });
  });

  test("revoke takes two presses", async () => {
    const { app, until, shows } = await card({ shown: ON });
    await until("Phone");
    await app.press("id:settings-remote-revoke-d1");
    await until("Press again to revoke");
    expect(shows("revoke d1")).toBe(false);
    await app.press("id:settings-remote-revoke-d1");
    await until("revoke d1");
    await until("Phone has no access any more.");
    expect(shows("No device is paired.")).toBe(true);
  });

  test("no link: the answer of the daemon shows", async () => {
    const { app, until } = await card({ shown: ON, pairError: "remote access is not listening" });
    await until("Devices connect to");
    await app.press("id:settings-remote-pair-btn");
    await until("⚠ remote access is not listening");
    expect(app.shows("id:settings-remote-link")).toBe(false);
  });

  test("with no daemon the card shows no device and no link", async () => {
    const { app, until, shows } = await card({ shown: ON });
    await until("Phone");
    await app.press("id:settings-remote-pair-btn");
    await until(LINK);
    await app.press("id:harness-disconnect");
    await until("Daemon disconnected.");
    expect(shows("Phone")).toBe(false);
    expect(app.shows("id:settings-remote-link")).toBe(false);
  });
});

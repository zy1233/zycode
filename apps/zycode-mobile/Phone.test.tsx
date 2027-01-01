// The pages of the phone app, over a stand-in phone (src/Harness.tsx). The real one is
// `zycode_client::phone`, with its tests in crates/zycode-client/tests/phone.rs.
import { describe, expect, open, test } from "nsh/test";
import { summary } from "./src/frames";
import type { HarnessParams } from "./src/Harness";
import { mobileDotClass, mobileMoodText, mobileRingClass } from "./src/MobileAvatar";
import type { Approval, Listed, Row } from "./src/types";

const LINK = "zycode://pair?v=1&computer=desk";
const SESSION: Listed = { id: "s1", title: "Fix the parser", cwd: "/home/ana/app", busy: true };
const ASKED: Approval = {
  request_id: "r1",
  tool: "bash",
  summary: "Run a command",
  detail: "cargo test",
  options: [
    { id: "allow-once", name: "Allow once", kind: "allow_once" },
    { id: "reject-once", name: "Reject", kind: "reject_once" },
  ],
};

interface Device {
  urlScheme?: string;
  height?: number;
  keyboardHeight?: number;
  safeArea?: { top: number; right: number; bottom: number; left: number };
}

async function phone(params: HarnessParams = {}, options: Device = {}) {
  const app = await open("./src/Harness.tsx", {
    width: 390,
    height: 800,
    platform: "android" as const,
    host: { params: params as unknown as Record<string, unknown> },
    ...options,
  });
  const shows = (part: string) => app.texts().some((text) => text.includes(part));
  const until = (part: string) => app.waitUntil(() => shows(part), { timeout: 5000 });
  const calls = () => {
    const line = app.texts().find((text) => text.startsWith("calls: ")) ?? "";
    return line.slice("calls: ".length).split(", ").filter(Boolean);
  };
  return { app, shows, until, calls };
}

/** Opens the session of `desk`. */
async function session(params: HarnessParams = {}, options: Device = {}) {
  const screen = await phone({ computers: ["desk"], sessions: [SESSION], ...params }, options);
  await screen.until("desk");
  await screen.app.press("id:computer-desk");
  await screen.until(SESSION.title);
  await screen.app.press("id:session-s1");
  await screen.until("mock-model");
  return screen;
}

describe("pairing", () => {
  test("a photo of the code: the user sees the computer, and then pairs", async () => {
    const { app, until, shows, calls } = await phone({ photo: LINK });
    await until("No computer is paired.");
    await app.press("id:scan");
    await until("Pair with desk?");
    expect(calls()).toEqual(["scan"]);
    await app.press("id:pair");
    await until("The computer has no sessions.");
    expect(calls()).toEqual(["scan", `pair ${LINK}`, "sessions desk"]);
    await app.back();
    await until("Pair a Device");
    expect(shows("desk")).toBe(true);
  });

  test("a link from outside pairs nothing by itself", async () => {
    const { app, until, calls } = await phone({}, { urlScheme: LINK });
    await until("Pair with desk?");
    expect(calls()).toEqual([]);
    await app.press("id:cancel");
    await until("No computer is paired.");
    expect(calls()).toEqual([]);
  });

  test("a pasted link, with a space at its end", async () => {
    const { app, until } = await phone({ clipboard: `${LINK} \n` });
    await until("No computer is paired.");
    await app.press("id:paste");
    await until("Pair with desk?");
  });

  test("another text is no pairing link, and there is nothing to confirm", async () => {
    const { app, until, shows } = await phone({ clipboard: "https://example.com" });
    await until("No computer is paired.");
    await app.press("id:paste");
    await until("this is not a pairing link");
    expect(shows("Pair with")).toBe(false);
    await expect(app.press("id:pair")).rejects.toMatchObject({ code: "ERR_NSH_TEST_NOT_FOUND" });
  });

  test("a photo without a code, no camera, and a closed camera", async () => {
    const empty = await phone({ photo: "" });
    await empty.until("No computer is paired.");
    await empty.app.press("id:scan");
    await empty.until("The photo has no pairing code");

    const none = await phone({ fails: { scan: "no-camera" } });
    await none.until("No computer is paired.");
    await none.app.press("id:scan");
    await none.until("The app cannot open a camera.");

    const closed = await phone({ photo: null });
    await closed.until("No computer is paired.");
    await closed.app.press("id:scan");
    await closed.app.waitUntil(() => closed.calls().includes("scan"));
    expect(closed.shows("The photo has no pairing code")).toBe(false);
  });

  test("a pairing that fails shows why, and the user can try again", async () => {
    const { app, until, calls } = await phone({ photo: LINK, fails: { pair: "x" } });
    await until("No computer is paired.");
    await app.press("id:scan");
    await until("Pair with desk?");
    await app.press("id:pair");
    await until("pair failed");
    await app.press("id:pair");
    await app.waitUntil(() => calls().filter((call) => call.startsWith("pair")).length === 2);
  });
});

describe("a computer", () => {
  test("a new session opens in the folder of another one", async () => {
    const { app, until, calls } = await phone({ computers: ["desk"], sessions: [SESSION] });
    await until("desk");
    await app.press("id:computer-desk");
    await until("The agent works");
    await app.press("id:new-session");
    await app.press("id:start-/home/ana/app");
    await until("mock-model");
    expect(calls().slice(0, 3)).toEqual([
      "sessions desk",
      "start /home/ana/app",
      "watch desk s-new",
    ]);
  });

  test("the user confirms before the phone deletes a key", async () => {
    const { app, until, calls } = await phone({ computers: ["desk"] });
    await until("desk");
    await app.press("id:computer-desk");
    await until("The computer has no sessions.");
    await app.press("id:forget");
    await until("The phone deletes its key");
    expect(calls()).toEqual(["sessions desk"]);
    await app.press("id:forget-yes");
    await until("No computer is paired.");
  });

  test("no connection: the reason, and a button to try again", async () => {
    const { app, until, calls } = await phone({
      computers: ["desk"],
      fails: { sessions: "x" },
    });
    await until("desk");
    await app.press("id:computer-desk");
    await until("sessions failed");
    await app.press("id:again");
    await app.waitUntil(() => calls().length === 2);
  });
});

describe("a session", () => {
  const rows: Row[] = [
    { id: "a", kind: "user", text: "Fix it" },
    { id: "b", kind: "assistant", text: "I read **the file**." },
    { id: "c", kind: "tool", text: "bash cargo test", tool: { status: "running", output: "line 1" } },
  ];

  test("a change keeps the first rows and the last ones", async () => {
    const { app, until, shows } = await session({
      rows,
      changes: [
        { head: 1, tail: 1, rows: [{ id: "b", kind: "assistant", text: "I read two files." }] },
        { head: 2, tail: 0, rows: [] },
      ],
    });
    await until("I read the file.");
    await app.press("id:change-0");
    await until("I read two files.");
    expect(shows("I read the file.")).toBe(false);
    expect(shows("Fix it")).toBe(true);
    expect(shows("bash cargo test")).toBe(true);
    await app.press("id:change-1");
    await app.waitUntil(() => !shows("bash cargo test"));
    expect(shows("I read two files.")).toBe(true);
  });

  test("the user opens the output of a tool", async () => {
    const { app, until, shows } = await session({ rows });
    await until("bash cargo test");
    expect(shows("line 1")).toBe(false);
    await app.press("text:bash cargo test");
    await until("line 1");
  });

  test("the page sends once, and then the field is empty", async () => {
    const { app, calls } = await session();
    await app.type("id:composer", "Fix\nthe test ");
    expect(calls().filter((call) => call.startsWith("send"))).toEqual([]);
    await app.press("id:send");
    await app.waitUntil(() => calls().includes('send "Fix\\nthe test"'));
    await expect(app.press("id:send")).rejects.toMatchObject({ code: "ERR_NSH_TEST_DISABLED" });
  });

  test("a text that did not arrive stays in the field", async () => {
    const { app, until, calls } = await session({ fails: { send: "x" } });
    await app.type("id:composer", "Fix it");
    await app.press("id:send");
    await until("send failed");
    await app.press("id:send");
    await app.waitUntil(() => calls().filter((call) => call === 'send "Fix it"').length === 2);
  });

  // S6 of the plan.
  test("the Enter key sends nothing: not while an input method composes, and not after it", async () => {
    const { app, calls } = await session();
    const sent = () => calls().filter((call) => call.startsWith("send"));
    await app.type("id:composer", "修复 ");
    await app.compose("id:composer", "ceshi");
    await app.keyboard.press("enter"); // The field takes the letters.
    await app.keyboard.press("enter"); // A new line.
    await app.compose("id:composer", "ba");
    expect(sent()).toEqual([]);
    await app.press("id:send");
    await app.waitUntil(() => sent().length > 0);
    expect(sent()).toEqual(['send "修复 ceshi\\nba"']);
  });

  test("the button sends a first word that the keyboard still composes", async () => {
    const { app, calls } = await session();
    await app.compose("id:composer", "Hello");
    await app.press("id:send");
    await app.waitUntil(() => calls().includes('send "Hello"'));
  });

  test("the user stops the turn", async () => {
    const { app, calls } = await session({ status: { busy: true } });
    await app.press("id:stop");
    await app.waitUntil(() => calls().includes("stop"));
  });

  test("back closes the session, and the list is there again", async () => {
    const { app, until, calls } = await session();
    await app.back();
    await until(SESSION.title);
    expect(calls().includes("close")).toBe(true);
  });

  test("the app connects when the user looks at it again", async () => {
    const { app, calls } = await session();
    const before = calls().filter((call) => call === "wake").length;
    await app.setLifecycle("background");
    await app.setLifecycle("active");
    await app.waitUntil(() => calls().filter((call) => call === "wake").length === before + 1);
  });

  test("no connection: the page says why", async () => {
    const { until } = await phone({
      computers: ["desk"],
      sessions: [SESSION],
      status: { link: { state: "offline", why: "the computer is off", retry: true } },
    }).then(async (screen) => {
      await screen.until("desk");
      await screen.app.press("id:computer-desk");
      await screen.until(SESSION.title);
      await screen.app.press("id:session-s1");
      return screen;
    });
    await until("No connection. The app tries again.");
    await until("the computer is off");
  });
});

describe("a question of the agent", () => {
  const asked = { status: { approvals: [ASKED] } };

  test("the page shows the command, and sends the answer of the user", async () => {
    const { app, until, calls } = await session(asked);
    await until("The agent asks: bash");
    await until("cargo test");
    await app.press("id:answer-allow-once");
    await app.waitUntil(() => calls().includes("answer r1 allow-once (Allow once: bash)"));
  });

  test("the buttons stay above the keyboard, also with a long command", async () => {
    const [height, keyboard, bar] = [640, 311, 48];
    const bottoms = async (keyboardHeight: number) => {
      const { app, until } = await session(
        { status: { approvals: [{ ...ASKED, detail: "make all\n".repeat(50) }] } },
        { height, keyboardHeight, safeArea: { top: 24, right: 0, bottom: bar, left: 0 } },
      );
      await until("The agent asks: bash");
      return ["composer", "answer-allow-once", "answer-reject-once"].map((id) => {
        const nodes = app.layoutTree();
        for (const node of nodes) nodes.push(...node.children);
        const node = nodes.find((node) => node.testID === id);
        if (!node) throw new Error(`${id} is not on the screen`);
        return node.frame.y + node.frame.height;
      });
    };
    const closed = await bottoms(0);
    const [composer, allow, reject] = await bottoms(keyboard);
    // The keyboard covers the bar of the system: the field moves by the rest only.
    expect(closed[0] - composer).toBe(keyboard - bar);
    expect(Math.max(allow, reject)).toBeLessThan(composer - 48);
  });

  for (const [code, words] of [
    ["cancelled", "You did not confirm"],
    ["no-screen-lock", "This phone has no screen lock"],
    ["gone", "The question does not wait any more."],
    ["other", "answer failed"],
  ] as const) {
    test(`no answer (${code}): the page says why, and the question stays`, async () => {
      const { app, until, shows } = await session({ ...asked, fails: { answer: code } });
      await until("The agent asks: bash");
      await app.press("id:answer-reject-once");
      await until(words);
      expect(shows("The agent asks: bash")).toBe(true);
    });
  }

  test("somebody answered before", async () => {
    const { app, until } = await session({ ...asked, late: true });
    await until("The agent asks: bash");
    await app.press("id:answer-allow-once");
    await until("Somebody answered before you.");
  });

  test("the trust of a project has no answer here", async () => {
    const { until, shows } = await session({
      status: { approvals: [{ ...ASKED, options: [] }, ASKED] },
    });
    await until("You can answer this question only on the computer.");
    await until("1 more questions wait.");
    expect(shows("Allow once")).toBe(false);
  });
});

describe("the test of a long answer", () => {
  test("it shows the measured values after the run", async () => {
    const { app, until } = await phone({
      status: { busy: true },
      rows: [{ id: "a", kind: "assistant", text: "Step 1" }],
      changes: [
        {
          head: 1,
          tail: 0,
          rows: [],
          status: {
            link: { state: "online" },
            cwd: "",
            busy: false,
            model: null,
            permission_mode: "",
            error: null,
            approvals: [],
            companion: { mood: "idle", activity: "idle" },
          },
        },
      ],
    });
    await until("No computer is paired.");
    await app.press("id:rehearse");
    await until("Step 1");
    await until("The test runs");
    await app.press("id:change-0");
    await until("memory 50 MB");
    await app.press("id:run-again");
    await until("The test runs");
  });

  test("late frames count, and the usual gap is the rate of the display", () => {
    // 60 frames in a second. Two are late: one by 33 ms, one by 83 ms.
    const at = [0, 16, 32, 48, 64, 80, 113, 129, 145, 161, 244];
    expect(summary(at)).toEqual({ rate: 10_000 / 244, slow: 0.2, worst: 83 });
    expect(summary([5])).toEqual({ rate: 0, slow: 0, worst: 0 });
  });
});

describe("companion avatar", () => {
  test("maps zycode-client CompanionState to consistent offline, idle, and error indicators", () => {
    const offline = { mood: "idle" as const, activity: "offline" as const };
    expect(mobileDotClass(offline)).toBe("bg-muted-foreground/50");
    expect(mobileRingClass(offline)).toBe("border-border/70 bg-muted/40");
    expect(mobileMoodText(offline)).toBe("Offline");

    const onlineIdle = { mood: "idle" as const, activity: "idle" as const };
    expect(mobileDotClass(onlineIdle)).toBe("bg-ok");
    expect(mobileMoodText(onlineIdle)).toBe("Ready");

    const error = { mood: "error" as const, activity: "error" as const };
    expect(mobileDotClass(error)).toBe("bg-destructive");
    expect(mobileMoodText(error)).toBe("Hit a snag");
  });

  test("renders stateful companion avatar in SessionPage header", async () => {
    const { app } = await session({
      status: { busy: true, companion: { mood: "working", activity: "tool", tool_name: "bash" } },
    });
    await app.waitFor("id:session-avatar");
  });
});


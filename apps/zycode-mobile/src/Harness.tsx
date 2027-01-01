// A test entry: the app over a stand-in phone. `host.params` says what the computers have. The last
// line shows what the app asked for, and the buttons change the session on the screen.
import { host, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { Backend, Watch } from "./backend";
import { Phone } from "./Phone";
import type { Change, Listed, Row, Status } from "./types";

export interface HarnessParams {
  computers?: string[];
  sessions?: Listed[];
  /** What the camera reads. */
  photo?: string | null;
  clipboard?: string;
  /** What the session has at first. */
  rows?: Row[];
  status?: Partial<Status>;
  /** The changes that the buttons `change-0`, `change-1`, … make. */
  changes?: Change[];
  /** The code of the error of each call with this name. */
  fails?: Record<string, string>;
  /** Somebody else answered before. */
  late?: boolean;
}

const ONLINE: Status = {
  link: { state: "online" },
  cwd: "/home/ana/app",
  busy: false,
  model: "mock-model",
  permission_mode: "ask",
  error: null,
  approvals: [],
  companion: { mood: "idle", activity: "idle" },
};

function Harness() {
  const params = host.params as unknown as HarnessParams;
  const calls = signal<string[]>([]);
  const computers = [...(params.computers ?? [])];
  let deliver: ((change: Change | null) => void) | null = null;
  const waiting: (Change | null)[] = [];
  const say = (change: Change | null) => {
    if (deliver) deliver(change);
    else waiting.push(change);
    deliver = null;
  };

  /** Notes the call, and fails when the test wants it. */
  const call = (name: string, ...values: string[]) => {
    // Not at once: an effect of the app can make the call.
    queueMicrotask(() => calls.update((before) => [...before, [name, ...values].join(" ")]));
    const code = params.fails?.[name];
    if (code) throw Object.assign(new Error(`${name} failed`), { code });
  };
  const watch = (): Watch => {
    waiting.length = 0;
    say({ head: 0, tail: 0, rows: params.rows ?? [], status: { ...ONLINE, ...params.status } });
    return {
      next: () =>
        new Promise((resolve) => {
          const change = waiting.shift();
          if (change === undefined) deliver = resolve;
          else resolve(change);
        }),
      wake: () => call("wake"),
      send: async (text) => call("send", JSON.stringify(text)),
      stop: async () => call("stop"),
      answer: async (request, option, title) => {
        call("answer", request, option, `(${title})`);
        return !params.late;
      },
      close: () => {
        call("close");
        say(null);
      },
    };
  };
  const backend: Backend = {
    computers: async () => computers,
    computerOf: (link) => {
      const name = /^zycode:\/\/pair\?.*computer=(\w+)/.exec(link)?.[1];
      if (!name) throw new Error("this is not a pairing link");
      return name;
    },
    pair: async (link) => {
      call("pair", link);
      const name = backend.computerOf(link);
      computers.push(name);
      return name;
    },
    forget: async (computer) => {
      call("forget", computer);
      computers.splice(computers.indexOf(computer), 1);
    },
    sessions: async (computer) => {
      call("sessions", computer);
      return params.sessions ?? [];
    },
    start: async (_, cwd) => {
      call("start", cwd);
      return "s-new";
    },
    scan: async () => {
      call("scan");
      return params.photo ?? null;
    },
    paste: async () => params.clipboard ?? "",
    watch: (computer, session) => {
      call("watch", computer, session);
      return watch();
    },
    rehearse: watch,
    memory: () => 50 * 1024 * 1024,
  };

  return (
    <View class="flex-1">
      <Phone backend={backend} />
      {(params.changes ?? []).map((change, index) => (
        <Button testID={`change-${index}`} onPress={() => say(change)}>
          <Text>{`change ${index}`}</Text>
        </Button>
      ))}
      <Text testID="calls">{`calls: ${calls().join(", ")}`}</Text>
    </View>
  );
}

mount(() => <Harness />);

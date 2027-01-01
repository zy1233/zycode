// The state of a session on the screen, kept from the changes that the Rust side sends.
import { batch, cleanup, effect, lifecycle, signal, untracked } from "nsh";
import { reason, type Watch } from "./backend";
import type { Row, Status } from "./types";

const FIRST: Status = {
  link: { state: "connecting" },
  cwd: "",
  busy: false,
  model: null,
  permission_mode: "",
  error: null,
  approvals: [],
  companion: { mood: "thinking", activity: "connecting" },
};

const SOON = 10_000;

/** Follows `watch` until the component goes, and closes it then. */
export function follow(watch: Watch) {
  const rows = signal<readonly Row[]>([]);
  const status = signal<Status>(FIRST);
  /** How long the last connection took, in milliseconds. */
  const took = signal<number | null>(null);
  let open = true;
  /** When the user began to wait for the connection. */
  let since = Date.now();
  /** When the user last came to the app. */
  let came = since;

  const show = (next: Status) => {
    const [was, is] = [status().link.state, next.link.state];
    if (is === "online" && was !== "online") took.set(Date.now() - since);
    if (is !== "online" && was === "online") {
      // A phone that slept notices the loss only after the user came: count that time too.
      const now = Date.now();
      since = now - came < SOON ? came : now;
    }
    status.set(next);
  };
  const run = async () => {
    for (;;) {
      const change = await watch.next();
      if (change === null || !open) return;
      batch(() => {
        const old = rows();
        const kept = old.length - change.tail;
        if (change.rows.length > 0 || change.head < kept) {
          rows.set([...old.slice(0, change.head), ...change.rows, ...old.slice(kept)]);
        }
        if (change.status) show(change.status);
      });
    }
  };
  run().catch((error) => {
    if (open) {
      show({
        ...status(),
        link: { state: "offline", why: reason(error), retry: false },
        companion: { mood: "idle", activity: "offline" },
      });
    }
  });

  effect(() => {
    if (lifecycle() !== "active") return;
    came = Date.now();
    if (untracked(status).link.state !== "online") since = came;
    watch.wake();
  });
  cleanup(() => {
    open = false;
    watch.close();
  });
  return { rows, status, took };
}

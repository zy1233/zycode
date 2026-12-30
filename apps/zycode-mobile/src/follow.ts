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
};

/** Follows `watch` until the component goes, and closes it then. */
export function follow(watch: Watch) {
  const rows = signal<readonly Row[]>([]);
  const status = signal<Status>(FIRST);
  /** How long the last connection took, in milliseconds. */
  const took = signal<number | null>(null);
  let open = true;
  let since = Date.now();

  const show = (next: Status) => {
    const [was, is] = [status().link.state, next.link.state];
    if (is === "online" && was !== "online") took.set(Date.now() - since);
    if (is !== "online" && was === "online") since = Date.now();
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
    if (open) show({ ...status(), link: { state: "offline", why: reason(error), retry: false } });
  });

  effect(() => {
    if (lifecycle() !== "active") return;
    if (untracked(status).link.state !== "online") since = Date.now();
    watch.wake();
  });
  cleanup(() => {
    open = false;
    watch.close();
  });
  return { rows, status, took };
}

// What the companion window shows: one state for all sessions. The rules are in Rust
// (`zycode_protocol::companion`); this file collects the signals and remembers which turns ended
// while the user did not look.

import { batch, cleanup, computed, effect, signal, untracked } from "nsh";
import {
  type CompanionOverview,
  type CompanionSessionInput,
  companionInput,
  deriveCompanionOverview,
} from "./avatarModel";
import type { AdeStore } from "./store";

/** How long a turn that ended stays on the companion after the user has its chat on the screen. */
export const SEEN_AFTER_MS = 8000;

export interface CompanionFeed {
  overview: () => CompanionOverview;
  /** The user has seen how the last turn of this session ended. */
  markSeen: (sessionId: string) => void;
}

function folderName(path: string | undefined): string {
  return (path ?? "").split(/[\\/]/).filter(Boolean).pop() ?? "";
}

/** `watched`: the session whose chat is on the screen in a window that has the focus, or null. */
export function createCompanionFeed(store: AdeStore, watched: () => string | null): CompanionFeed {
  const endedUnseen = signal<ReadonlySet<string>>(new Set());

  const change = (apply: (set: Set<string>) => void) => {
    const before = untracked(endedUnseen);
    const next = new Set(before);
    apply(next);
    if (next.size !== before.size || [...next].some((id) => !before.has(id))) {
      endedUnseen.set(next);
    }
  };

  const markSeen = (sessionId: string) => change((set) => set.delete(sessionId));

  let busyBefore = new Set<string>();
  effect(() => {
    const snaps = store.snapshots();
    const busyNow = new Set<string>();
    const ended: string[] = [];
    for (const [id, snap] of Object.entries(snaps)) {
      const meta = snap.session_meta;
      if (meta.status !== "idle") busyNow.add(id);
      // A turn that the user stopped is no news for the user.
      else if (busyBefore.has(id) && meta.last_stop_reason !== "cancelled") ended.push(id);
    }
    busyBefore = busyNow;
    queueMicrotask(() =>
      batch(() =>
        change((set) => {
          for (const id of ended) set.add(id);
          for (const id of [...set]) if (!snaps[id] || busyNow.has(id)) set.delete(id);
        }),
      ),
    );
  });

  effect(() => {
    const id = watched();
    if (!id || !endedUnseen().has(id)) return;
    const timer = setTimeout(() => markSeen(id), SEEN_AFTER_MS);
    cleanup(() => clearTimeout(timer));
  });

  const overview = computed<CompanionOverview>(() => {
    const link = store.connected() ? "online" : store.connecting() ? "connecting" : "offline";
    if (link !== "online") return deriveCompanionOverview(link, []);
    const questions = new Map<string, number>();
    for (const q of store.allPendingQuestions()) {
      questions.set(q.session_id, (questions.get(q.session_id) ?? 0) + 1);
    }
    const swarms = store.runningSwarmRuns();
    const unseen = endedUnseen();
    const sessions = Object.entries(store.snapshots()).map(
      ([id, snapshot]): CompanionSessionInput => {
        const meta = snapshot.session_meta;
        return {
          session_id: id,
          label: folderName(meta.worktree_path || meta.workspace_root || meta.cwd),
          ended_unseen: unseen.has(id),
          ...companionInput({
            link,
            snapshot,
            pendingApprovalsCount: snapshot.pending_approvals.length,
            pendingQuestionsCount: questions.get(id) ?? 0,
            runningSwarms: swarms.filter((run) => run.sessionId === id),
            sessionError: null,
            recentlyCompleted: false,
          }),
        };
      },
    );
    return deriveCompanionOverview(link, sessions);
  });

  return { overview, markSeen };
}

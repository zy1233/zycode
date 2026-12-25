// The project trust of a session, and the registered workspace of a path (src/ade/store.ts,
// src/ade/historyGroups.ts).
import { describe, expect, test } from "nsh/test";
import { deepestWorkspaceFor, normalizePathForPlatform } from "./src/ade/historyGroups";
import { createAdeStore } from "./src/ade/store";
import type { ConfigSummary, SessionStateSnapshot } from "./src/ade/types";

const ROOT = "/work/repo";
const WORKTREE = "/work/repo-feature";
const NOT_USED = "default always-approve not used";

/** A store as after the start: the repository is trusted, its worktree is not. */
function storeWithTrustedRoot() {
  const store = createAdeStore();
  store.workspaces.set([{ path: ROOT, trusted: true, registered_at_ms: 1 }]);
  store.activeWorkspacePath.set(ROOT);
  return store;
}

function openSession(store: ReturnType<typeof createAdeStore>, cwd: string) {
  const snap = {
    session_meta: { session_id: "s1", cwd, workspace_root: ROOT, permission_mode: "ask" },
    committed_messages: [],
  } as unknown as SessionStateSnapshot;
  store.snapshots.set({ s1: snap });
  store.activeSessionId.set("s1");
}

describe("the trust of a session is the trust of its own folder", () => {
  // The daemon refuses always-approve (`untrusted_project`) by the folder of the session. The
  // content of a worktree is another branch, so the trust of the main folder does not count.
  test("always-approve is offered in the trusted folder only", () => {
    const store = storeWithTrustedRoot();
    openSession(store, ROOT);
    expect(store.activeSessionWorkspaceTrusted()).toBe(true);
    openSession(store, WORKTREE);
    expect(store.activeSessionWorkspaceTrusted()).toBe(false);
  });

  test("a default of always-approve is not used in a worktree with no trust", async () => {
    const store = storeWithTrustedRoot();
    store.configSummary.set({ permission: "always-approve" } as ConfigSummary);
    store.connected.set(true);
    const asks = () => store.activityLog().some((line) => line.includes(NOT_USED));

    // No daemon is there: the request fails after the app chose the mode.
    await store.createSession(ROOT, null, { workspaceRoot: ROOT });
    expect(asks()).toBe(false);
    await store.createSession(WORKTREE, null, { workspaceRoot: ROOT, worktreePath: WORKTREE });
    expect(asks()).toBe(true);
  });
});

describe("the registered workspace of a path", () => {
  const find = (path: string, roots: string[], os: string) =>
    deepestWorkspaceFor(
      path,
      roots.map((root) => ({ path: root, trusted: true, registered_at_ms: 1 })),
      (p) => normalizePathForPlatform(p, os),
    )?.path ?? null;

  test("is the deepest one, with the separators of each platform", () => {
    expect(find("/work/repo/a/b", ["/work/repo", "/work/repo/a"], "linux")).toBe("/work/repo/a");
    expect(find("/work/repo-two", ["/work/repo"], "linux")).toBeNull();
    expect(find("C:\\Work\\Repo\\src", ["C:\\Work\\Repo"], "windows")).toBe("C:\\Work\\Repo");
    expect(find("c:/work/repo/src", ["C:\\Work\\Repo"], "windows")).toBe("C:\\Work\\Repo");
    expect(find("C:\\Work\\RepoTwo", ["C:\\Work\\Repo"], "windows")).toBeNull();
    expect(find("", ["/work/repo"], "linux")).toBeNull();
  });
});

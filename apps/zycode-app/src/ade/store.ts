// Reactive ADE store backed by ext/zycode-nshm (crates/zycode-client + crates/zycode-protocol).
// Keeps UI state synchronized with zycode-daemon using RM-1 gap:true snapshots and rAF coalescing.

import { batch, platform, setColorScheme, signal, Storage } from "nsh";
import { AlertDialog } from "nsh/base";
import { ZycodeEnv, ZycodeNativeClient } from "zycode-nshm";
import type {
  AdeTab,
  ApprovalRespondResponse,
  AttachPayload,
  BtwResponse,
  BtwTurn,
  ComputerUseConfig,
  ComputerUseConfigResult,
  ConfigSummary,
  CreateSessionResponse,
  DaemonStatusResponse,
  DrainAndRestartResponse,
  GitStatusSummary,
  HandshakeResponse,
  HomeMigrationReport,
  HomeSummary,
  InitialConfigRequest,
  InitialConfigResult,
  LoadSessionResponse,
  NativeEventMessage,
  PendingApproval,
  PersistedSessionSummary,
  ResolvedApprovalLog,
  SessionMeta,
  SessionStateSnapshot,
  SteerResponse,
  WorkspaceRecord,
  WorktreeInfo,
} from "./types";

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  return String(err);
}

export function isUntrustedError(err: unknown): boolean {
  const msg = errorMessage(err);
  return msg.includes("reason=untrusted_project") || msg.includes("-32010");
}

function nextClientId(prefix: string): string {
  return `${prefix}-${Date.now()}-${Math.floor(Math.random() * 100_000)}`;
}

export type ColorSchemePref = "system" | "light" | "dark";

export interface ConnectParams {
  home?: string;
  mockEngine?: boolean;
  piUseMock?: boolean;
  idleTimeoutSecs?: number;
}

export function createAdeStore() {
  const native = new ZycodeNativeClient();

  const activeTab = signal<AdeTab>("chat");
  const connected = signal(false);
  const connecting = signal(false);
  const connectionError = signal<string | null>(null);
  const daemonEpoch = signal("");
  const daemonEngine = signal("");
  const daemonStatus = signal<DaemonStatusResponse | null>(null);

  const homeOverride = signal("");
  const mockMode = signal(false);
  const homeInfo = signal<HomeSummary | null>(null);
  const configSummary = signal<ConfigSummary | null>(null);

  const workspaces = signal<WorkspaceRecord[]>([]);
  const activeWorkspacePath = signal("");
  const worktrees = signal<WorktreeInfo[]>([]);
  const gitStatus = signal<GitStatusSummary | null>(null);
  const gitDiff = signal("");
  const diffStaged = signal(false);
  const diffTrustBlocked = signal(false);
  const diffError = signal<string | null>(null);

  const sessions = signal<SessionMeta[]>([]);
  const historySessions = signal<PersistedSessionSummary[]>([]);
  const activeSessionId = signal("");
  const snapshots = signal<Record<string, SessionStateSnapshot>>({});
  const creatingSession = signal(false);
  const loadingSessionId = signal<string | null>(null);
  let pendingCreateSession: Promise<string | null> | null = null;

  const resolvedApprovals = signal<ResolvedApprovalLog[]>([]);
  const btwOpen = signal(false);
  const btwTurns = signal<BtwTurn[]>([]);
  const btwBusy = signal(false);
  const lastSteerStatus = signal<string | null>(null);
  const sessionError = signal<string | null>(null);
  const handoffMessage = signal<string | null>(null);
  const activityLog = signal<string[]>([]);

  const setupWizardOpen = signal(false);
  const setupWizardDismissed = signal(false);
  const bannerDismissed = signal(false);
  const setupMessage = signal<string | null>(null);
  const setupError = signal<string | null>(null);
  const computerUseMessage = signal<string | null>(null);
  const computerUseError = signal<string | null>(null);
  const minimizeToTray = signal(false);
  const colorSchemePref = signal<ColorSchemePref>("system");

  const pushLog = (line: string) => {
    activityLog.update((prev) => [...prev.slice(-24), line]);
  };

  // Frame-coalesced snapshot updates so high-rate streaming deltas never thrash layout.
  const pendingSnapshots = new Map<string, SessionStateSnapshot>();
  let flushScheduled = false;

  const flushSnapshots = () => {
    flushScheduled = false;
    if (pendingSnapshots.size === 0) return;
    const entries = Array.from(pendingSnapshots.entries());
    pendingSnapshots.clear();
    batch(() => {
      snapshots.update((prev) => {
        const next = { ...prev };
        for (const [sid, snap] of entries) {
          next[sid] = snap;
        }
        return next;
      });
      sessions.update((prev) =>
        prev.map((meta) => {
          const updated = entries.find(([sid]) => sid === meta.session_id)?.[1];
          return updated ? updated.session_meta : meta;
        }),
      );
    });
  };

  const scheduleSnapshot = (sid: string, snap: SessionStateSnapshot, immediate: boolean) => {
    pendingSnapshots.set(sid, snap);
    if (immediate) {
      flushSnapshots();
    } else if (!flushScheduled) {
      flushScheduled = true;
      requestAnimationFrame(flushSnapshots);
    }
  };

  native.onEvent((raw: string) => {
    let msg: NativeEventMessage;
    try {
      msg = JSON.parse(raw) as NativeEventMessage;
    } catch {
      return;
    }
    const ev = msg.envelope.event;
    if (ev.type === "btw_delta") {
      btwTurns.update((prev) =>
        prev.map((t) => (t.id === ev.btw_id ? { ...t, answer: t.answer + ev.delta } : t)),
      );
      return;
    }
    if (ev.type === "btw_done") {
      btwTurns.update((prev) =>
        prev.map((t) =>
          t.id === ev.btw_id
            ? {
                ...t,
                status: ev.error ? "error" : "done",
                error: ev.error,
              }
            : t,
        ),
      );
      return;
    }

    const immediate =
      ev.type === "approval_requested" ||
      ev.type === "approval_resolved" ||
      ev.type === "message_committed" ||
      ev.type === "turn_finished" ||
      ev.type === "session_status_changed" ||
      ev.type === "session_meta_updated" ||
      ev.type === "steer_queued" ||
      ev.type === "steer_announced" ||
      ev.type === "steer_cleared";

    scheduleSnapshot(msg.session_id, msg.snapshot, immediate);

    if (msg.kind === "gap") {
      // Automatic RM-1 gap recovery via authoritative snapshot attach.
      void reattachSession(msg.session_id);
    }
  });

  const refreshEnvInfo = (overridePath?: string) => {
    const chosen = overridePath !== undefined ? overridePath : homeOverride();
    try {
      homeInfo.set(JSON.parse(ZycodeEnv.resolveHomeInfo(chosen || null)) as HomeSummary);
    } catch (err) {
      pushLog(`home resolve error: ${errorMessage(err)}`);
    }
    try {
      configSummary.set(
        JSON.parse(ZycodeEnv.readConfigSummary(chosen || null)) as ConfigSummary,
      );
    } catch (err) {
      pushLog(`config summary error: ${errorMessage(err)}`);
    }
  };

  const reattachSession = async (sessionId: string) => {
    if (!connected()) return;
    try {
      const current = snapshots()[sessionId];
      const raw = await native.attachSession(
        sessionId,
        current?.daemon_epoch ?? null,
        current ? current.snapshot_seq : null,
      );
      const parsed = JSON.parse(raw) as AttachPayload;
      scheduleSnapshot(sessionId, parsed.snapshot, true);
    } catch (err) {
      pushLog(`attach ${sessionId} failed: ${errorMessage(err)}`);
    }
  };

  const refreshDaemonStatus = async () => {
    if (!connected()) return;
    try {
      const raw = await native.status();
      daemonStatus.set(JSON.parse(raw) as DaemonStatusResponse);
    } catch (err) {
      pushLog(`status error: ${errorMessage(err)}`);
    }
  };

  const refreshWorkspaces = async () => {
    if (!connected()) return;
    try {
      const raw = await native.workspaceList();
      const list = JSON.parse(raw) as WorkspaceRecord[];
      workspaces.set(list);
      if (!activeWorkspacePath() && list.length > 0) {
        activeWorkspacePath.set(list[0].path);
      }
    } catch (err) {
      pushLog(`workspace_list error: ${errorMessage(err)}`);
    }
  };

  const refreshSessions = async () => {
    if (!connected()) return;
    try {
      const raw = await native.listSessions();
      const list = JSON.parse(raw) as SessionMeta[];
      sessions.set(list);
      if (!activeSessionId() && list.length > 0) {
        activeSessionId.set(list[0].session_id);
        await reattachSession(list[0].session_id);
      }
    } catch (err) {
      pushLog(`session_list error: ${errorMessage(err)}`);
    }
  };

  const refreshSessionHistory = async (cwdFilter?: string) => {
    if (!connected()) return;
    try {
      const raw = await native.listSessionHistory(cwdFilter ?? null, 50);
      const list = JSON.parse(raw) as PersistedSessionSummary[];
      historySessions.set(list);
    } catch (err) {
      pushLog(`session_history error: ${errorMessage(err)}`);
    }
  };

  const refreshGitState = async (pathOverride?: string) => {
    const target = pathOverride ?? activeWorkspacePath();
    if (!connected() || !target) return;

    diffError.set(null);
    try {
      const statusRaw = await native.workspaceGitStatus(target);
      const parsedStatus = JSON.parse(statusRaw) as GitStatusSummary;
      const diffText = await native.workspaceGitDiff(target, diffStaged());
      const wtRaw = await native.workspaceWorktreeList(target);
      const wtList = JSON.parse(wtRaw) as WorktreeInfo[];
      batch(() => {
        diffTrustBlocked.set(false);
        gitStatus.set(parsedStatus);
        gitDiff.set(diffText);
        worktrees.set(wtList);
      });
    } catch (err) {
      if (isUntrustedError(err)) {
        batch(() => {
          diffTrustBlocked.set(true);
          gitStatus.set(null);
          gitDiff.set("");
          worktrees.set([]);
          diffError.set(
            "RM-3 Guard: Project is untrusted (0 git subprocesses spawned). Grant Project Trust to inspect Git status, diffs, and worktrees.",
          );
        });
      } else {
        batch(() => {
          diffTrustBlocked.set(false);
          diffError.set(errorMessage(err));
        });
      }
    }
  };

  const connectDaemon = async (params?: ConnectParams) => {
    if (connecting()) return;
    connecting.set(true);
    connectionError.set(null);
    const chosenHome = params?.home !== undefined ? params.home : homeOverride();
    const useMock = params?.mockEngine !== undefined ? params.mockEngine : mockMode();
    if (params?.home !== undefined) homeOverride.set(params.home);
    if (params?.mockEngine !== undefined) mockMode.set(params.mockEngine);

    try {
      const raw = await native.connect(
        chosenHome || null,
        null,
        useMock,
        "zycode-desktop-nsh",
        params?.idleTimeoutSecs ?? 1800,
        params?.piUseMock ?? false,
      );
      const hs = JSON.parse(raw) as HandshakeResponse;
      batch(() => {
        connected.set(true);
        daemonEpoch.set(hs.daemon_epoch);
        daemonEngine.set(hs.engine_default);
        connecting.set(false);
      });
      pushLog(`connected daemon epoch=${hs.daemon_epoch} engine=${hs.engine_default}`);
      refreshEnvInfo(chosenHome);
      await Promise.all([
        refreshDaemonStatus(),
        refreshWorkspaces(),
        refreshSessions(),
        refreshSessionHistory(),
      ]);
      if (activeWorkspacePath()) {
        await refreshGitState(activeWorkspacePath());
      }
    } catch (err) {
      batch(() => {
        connected.set(false);
        connecting.set(false);
        connectionError.set(errorMessage(err));
      });
      pushLog(`connect failed: ${errorMessage(err)}`);
    }
  };

  const disconnectDaemon = () => {
    native.disconnect();
    batch(() => {
      connected.set(false);
      daemonEpoch.set("");
      daemonEngine.set("");
      daemonStatus.set(null);
      historySessions.set([]);
    });
    pushLog("disconnected from daemon (daemon stays alive per RM-2)");
  };

  const drainAndRestartDaemon = async (force = false) => {
    if (!connected()) return null;
    try {
      const raw = await native.drainAndRestart(force);
      const resp = JSON.parse(raw) as DrainAndRestartResponse;
      pushLog(
        `drain_and_restart drained=${resp.drained} active_turns=${resp.active_turns} pending_approvals=${resp.pending_approvals}`,
      );
      if (resp.drained) {
        disconnectDaemon();
      }
      return resp;
    } catch (err) {
      pushLog(`drain_and_restart error: ${errorMessage(err)}`);
      return null;
    }
  };

  const registerWorkspace = async (path: string) => {
    const trimmed = path.trim();
    if (!trimmed || !connected()) return;
    try {
      const raw = await native.workspaceRegister(trimmed);
      const rec = JSON.parse(raw) as WorkspaceRecord;
      await refreshWorkspaces();
      activeWorkspacePath.set(rec.path);
      pushLog(`registered workspace ${rec.path} (trusted=${rec.trusted})`);
      await refreshGitState(rec.path);
    } catch (err) {
      pushLog(`register workspace error: ${errorMessage(err)}`);
    }
  };

  const removeWorkspace = async (path: string) => {
    if (!connected()) return;
    try {
      await native.workspaceRemove(path);
      await refreshWorkspaces();
      if (activeWorkspacePath() === path) {
        const remaining = workspaces();
        const nextPath = remaining[0]?.path ?? "";
        activeWorkspacePath.set(nextPath);
        if (nextPath) {
          await refreshGitState(nextPath);
        } else {
          gitStatus.set(null);
          gitDiff.set("");
          worktrees.set([]);
        }
      }
    } catch (err) {
      pushLog(`remove workspace error: ${errorMessage(err)}`);
    }
  };

  const selectWorkspace = async (path: string) => {
    activeWorkspacePath.set(path);
    await refreshGitState(path);
  };

  const setWorkspaceTrust = async (path: string, trusted: boolean) => {
    if (!connected()) return;
    try {
      await native.workspaceTrustSet(path, trusted);
      await refreshWorkspaces();
      refreshEnvInfo();
      pushLog(`project trust updated: ${path} -> trusted=${trusted}`);
      if (activeWorkspacePath() === path) {
        await refreshGitState(path);
      }
    } catch (err) {
      pushLog(`trust_set error: ${errorMessage(err)}`);
    }
  };

  const toggleDiffStaged = async () => {
    diffStaged.update((v) => !v);
    await refreshGitState();
  };

  const createWorktree = async (branch: string, worktreePath: string) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return;
    try {
      const raw = await native.workspaceWorktreeCreate(root, worktreePath, branch);
      const wt = JSON.parse(raw) as WorktreeInfo;
      pushLog(`created worktree ${wt.path} (branch=${wt.branch ?? branch})`);
      await refreshGitState(root);
    } catch (err) {
      pushLog(`worktree_create error: ${errorMessage(err)}`);
      if (isUntrustedError(err)) {
        diffTrustBlocked.set(true);
      }
    }
  };

  const removeWorktree = async (worktreePath: string, force = false) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return;
    try {
      await native.workspaceWorktreeRemove(root, worktreePath, force);
      pushLog(`removed worktree ${worktreePath}`);
      await refreshGitState(root);
    } catch (err) {
      pushLog(`worktree_remove error: ${errorMessage(err)}`);
    }
  };

  const createSession = async (cwdOverride?: string, permissionMode: string | null = null) => {
    if (!connected()) {
      sessionError.set("Connect to zycode-daemon before creating a session.");
      return null;
    }
    if (pendingCreateSession) {
      return pendingCreateSession;
    }
    sessionError.set(null);
    creatingSession.set(true);
    const cwd = cwdOverride ?? (activeWorkspacePath() || ZycodeEnv.currentDir());
    // agent.toml can make always-approve the default (the setup wizard offers it). A workspace
    // without Project Trust still starts in ask, as the Permission Mode menu requires.
    if (
      permissionMode === null &&
      configSummary()?.permission === "always-approve" &&
      !workspaceTrustedAt(cwd)
    ) {
      permissionMode = "ask";
      pushLog("default always-approve not used: the workspace has no Project Trust; session starts in ask");
    }
    const task = (async () => {
      try {
        const raw = await native.createSession(
          cwd,
          null,
          mockMode() ? "mock" : null,
          permissionMode,
        );
        const created = JSON.parse(raw) as CreateSessionResponse;
        await refreshSessions();
        activeSessionId.set(created.session_id);
        await reattachSession(created.session_id);
        await refreshDaemonStatus();
        pushLog(`created session ${created.session_id} (${created.engine})`);
        return created.session_id;
      } catch (err) {
        const msg = errorMessage(err);
        sessionError.set(msg);
        pushLog(`create_session error: ${msg}`);
        return null;
      } finally {
        creatingSession.set(false);
        pendingCreateSession = null;
      }
    })();
    pendingCreateSession = task;
    return task;
  };

  const openHistorySession = async (item: PersistedSessionSummary) => {
    if (!connected()) {
      sessionError.set("Connect to zycode-daemon before opening a saved session.");
      return null;
    }
    if (loadingSessionId() === item.session_id) {
      return item.session_id;
    }
    sessionError.set(null);
    loadingSessionId.set(item.session_id);
    try {
      const raw = await native.loadSession(item.session_id, item.cwd, null);
      const loaded = JSON.parse(raw) as LoadSessionResponse;
      await refreshSessions();
      activeSessionId.set(loaded.session_id);
      await reattachSession(loaded.session_id);
      await refreshDaemonStatus();
      setupWizardOpen.set(false);
      activeTab.set("chat");
      pushLog(
        `loaded history session ${loaded.session_id} (already_open=${loaded.already_open})`,
      );
      return loaded.session_id;
    } catch (err) {
      const msg = errorMessage(err);
      sessionError.set(msg);
      pushLog(`load_session error (${item.session_id}): ${msg}`);
      return null;
    } finally {
      loadingSessionId.set(null);
    }
  };

  const selectSession = async (sessionId: string) => {
    activeSessionId.set(sessionId);
    await reattachSession(sessionId);
  };

  const askBtw = async (question: string) => {
    const trimmed = question.trim();
    const sid = activeSessionId();
    if (!trimmed || !sid || !connected() || btwBusy()) return;

    const btwId = nextClientId("btw");
    const priorHistory = btwTurns()
      .filter((t) => t.status === "done")
      .flatMap((t) => [
        { role: "user", content: t.question },
        { role: "assistant", content: t.answer },
      ]);

    btwOpen.set(true);
    btwBusy.set(true);
    btwTurns.update((prev) => [
      ...prev,
      { id: btwId, question: trimmed, answer: "", status: "streaming" },
    ]);

    try {
      const raw = await native.askBtw(sid, btwId, trimmed, JSON.stringify(priorHistory));
      const resp = JSON.parse(raw) as BtwResponse;
      btwTurns.update((prev) =>
        prev.map((t) =>
          t.id === btwId
            ? {
                ...t,
                answer: resp.text || t.answer,
                status: resp.error ? "error" : "done",
                error: resp.error,
              }
            : t,
        ),
      );
    } catch (err) {
      const msg = errorMessage(err);
      btwTurns.update((prev) =>
        prev.map((t) => (t.id === btwId ? { ...t, status: "error", error: msg } : t)),
      );
    } finally {
      btwBusy.set(false);
    }
  };

  const sendPromptOrSteer = async (rawText: string) => {
    const trimmed = rawText.trim();
    if (!trimmed || !connected()) return;

    if (trimmed.startsWith("/btw ")) {
      await askBtw(trimmed.slice(5));
      return;
    }

    let sid = activeSessionId();
    if (!sid) {
      const created = await createSession();
      if (!created) return;
      sid = created;
    }

    const snap = snapshots()[sid];
    const isBusy = snap?.session_meta.status === "busy";
    if (isBusy) {
      const steerId = nextClientId("steer");
      try {
        const raw = await native.steer(sid, steerId, trimmed);
        const resp = JSON.parse(raw) as SteerResponse;
        if (resp.queued) {
          lastSteerStatus.set(`steer queued (${resp.steer_id})`);
          pushLog(`steer ${steerId}: queued=true`);
          return;
        }
        if (resp.reason === "idle") {
          // Turn finished between snapshot render and steer send: fall through and submit as normal prompt!
          pushLog(`steer ${steerId}: session became idle; submitting as prompt`);
        } else {
          lastSteerStatus.set(`steer rejected (${resp.reason ?? "unknown"})`);
          pushLog(`steer ${steerId}: queued=false reason=${resp.reason ?? "none"}`);
          return;
        }
      } catch (err) {
        lastSteerStatus.set(`steer error: ${errorMessage(err)}`);
        return;
      }
    }

    // Fire prompt asynchronously so the UI remains interactive for steer, /btw, cancel, and approvals!
    lastSteerStatus.set(null);
    sessionError.set(null);
    void (async () => {
      try {
        const stopReason = await native.prompt(sid, trimmed);
        pushLog(`turn finished (${sid}): ${stopReason}`);
        await Promise.all([refreshDaemonStatus(), refreshSessionHistory()]);
      } catch (err) {
        const msg = errorMessage(err);
        sessionError.set(msg);
        pushLog(`prompt error (${sid}): ${msg}`);
      }
    })();
  };

  const cancelActiveTurn = async () => {
    const sid = activeSessionId();
    if (!sid || !connected()) return;
    try {
      await native.cancel(sid);
      pushLog(`cancelled turn for ${sid}`);
    } catch (err) {
      pushLog(`cancel error: ${errorMessage(err)}`);
    }
  };

  const respondApproval = async (
    sessionId: string,
    requestId: string,
    toolName: string,
    decision: "allow_once" | "allow_always" | "reject",
  ) => {
    if (!connected()) return null;
    try {
      const raw = await native.respondApproval(sessionId, requestId, decision);
      const resp = JSON.parse(raw) as ApprovalRespondResponse;
      resolvedApprovals.update((prev) => [
        {
          request_id: resp.request_id,
          session_id: sessionId,
          tool_name: toolName,
          decision: resp.decision,
          claimed: resp.claimed,
          resolved_at_ms: Date.now(),
        },
        ...prev.slice(0, 29),
      ]);
      pushLog(`approval ${requestId}: decision=${resp.decision} claimed=${resp.claimed}`);
      await refreshDaemonStatus();
      return resp;
    } catch (err) {
      pushLog(`approval respond error: ${errorMessage(err)}`);
      return null;
    }
  };

  const openActiveWorkspaceInIde = (ide?: string) => {
    const target = activeWorkspacePath() || ZycodeEnv.currentDir();
    try {
      const msg = ZycodeEnv.openInIde(target, ide ?? null);
      handoffMessage.set(msg);
      pushLog(`handoff: ${msg}`);
    } catch (err) {
      const msg = errorMessage(err);
      handoffMessage.set(msg);
      pushLog(`handoff error: ${msg}`);
    }
  };

  const bootstrapSandboxDemo = async () => {
    try {
      const raw = ZycodeEnv.createE2eSandbox("ade");
      const sandbox = JSON.parse(raw) as { root: string; home: string; repo_path: string };
      await connectDaemon({ home: sandbox.home, mockEngine: true, idleTimeoutSecs: 120 });
      if (!connected()) return null;
      await registerWorkspace(sandbox.repo_path);
      await createSession(sandbox.repo_path, "ask");
      return sandbox;
    } catch (err) {
      connectionError.set(errorMessage(err));
      return null;
    }
  };

  const bootstrapPythonSandbox = async () => {
    try {
      const raw = ZycodeEnv.createE2eSandbox("py-ade");
      const sandbox = JSON.parse(raw) as { root: string; home: string; repo_path: string };
      await connectDaemon({
        home: sandbox.home,
        mockEngine: false,
        piUseMock: true,
        idleTimeoutSecs: 120,
      });
      if (!connected()) return null;
      await registerWorkspace(sandbox.repo_path);
      await createSession(sandbox.repo_path, "ask");
      return sandbox;
    } catch (err) {
      connectionError.set(errorMessage(err));
      return null;
    }
  };

  const pythonAvailable = Boolean(ZycodeEnv.discoverPythonAgent());

  const activeSnapshot = (): SessionStateSnapshot | null => {
    const sid = activeSessionId();
    return sid ? (snapshots()[sid] ?? null) : null;
  };

  const normalizePathForCompare = (p: string): string => {
    const trimmed = p.replace(/[\\/]+$/, "");
    if (platform.os === "windows") {
      return trimmed.replace(/\//g, "\\").toLowerCase();
    }
    return trimmed;
  };

  const workspaceTrustedAt = (cwd: string): boolean => {
    if (!cwd) return false;
    const target = normalizePathForCompare(cwd);
    const matched = workspaces().find((w) => normalizePathForCompare(w.path) === target);
    return matched?.trusted === true;
  };

  const activeSessionWorkspaceTrusted = (): boolean =>
    workspaceTrustedAt(activeSnapshot()?.session_meta.cwd || activeWorkspacePath());

  const activeWorkspace = (): WorkspaceRecord | null => {
    const target = activeWorkspacePath();
    return workspaces().find((w) => w.path === target) ?? null;
  };

  const allPendingApprovals = (): PendingApproval[] => {
    const map = snapshots();
    const out: PendingApproval[] = [];
    for (const snap of Object.values(map)) {
      for (const ap of snap.pending_approvals) {
        out.push(ap);
      }
    }
    out.sort((a, b) => a.requested_at_ms - b.requested_at_ms);
    return out;
  };

  const migrateLegacyHome = async (force = false) => {
    setupError.set(null);
    setupMessage.set(null);
    const wasConnected = connected();
    try {
      // Stop exclusive legacy daemon before switching active home to ~/.zycode so no stale daemon lingers.
      if (wasConnected) {
        await native.shutdownForAppExit(true);
        batch(() => {
          connected.set(false);
          daemonEpoch.set("");
          daemonEngine.set("");
          daemonStatus.set(null);
        });
      }
      const raw = ZycodeEnv.migrateLegacyHome(null, force);
      const report = JSON.parse(raw) as HomeMigrationReport;
      homeOverride.set("");
      refreshEnvInfo("");
      const summary = `Migrated ${report.copied.length} file(s) from ${report.source} to ${report.target} (skipped ${report.skipped_existing.length}).`;
      setupMessage.set(summary);
      pushLog(summary);
      if (configSummary()?.has_model) {
        setupWizardOpen.set(false);
        setupWizardDismissed.set(false);
      }
      if (wasConnected) {
        await connectDaemon({ home: "" });
      }
      return report;
    } catch (err) {
      const msg = errorMessage(err);
      setupError.set(msg);
      pushLog(`migrate-home error: ${msg}`);
      return null;
    }
  };

  const saveInitialConfig = async (req: InitialConfigRequest) => {
    setupError.set(null);
    setupMessage.set(null);
    try {
      const raw = ZycodeEnv.saveInitialConfig(JSON.stringify(req), homeOverride() || null);
      const saved = JSON.parse(raw) as InitialConfigResult;
      refreshEnvInfo();
      const summary = `Saved ${saved.config_path}${saved.wrote_api_key ? " and updated local.env" : ""}.`;
      setupMessage.set(summary);
      setupWizardOpen.set(false);
      setupWizardDismissed.set(false);
      pushLog(summary);
      if (!connected()) {
        await connectDaemon();
      }
      return saved;
    } catch (err) {
      const msg = errorMessage(err);
      setupError.set(msg);
      pushLog(`save config error: ${msg}`);
      return null;
    }
  };

  const saveComputerUseConfig = async (req: ComputerUseConfig) => {
    computerUseError.set(null);
    computerUseMessage.set(null);
    try {
      const raw = ZycodeEnv.saveComputerUseConfig(JSON.stringify(req), homeOverride() || null);
      const saved = JSON.parse(raw) as ComputerUseConfigResult;
      refreshEnvInfo();
      const summary = `Saved Computer Use settings to ${saved.config_path} (restart active sessions to apply).`;
      computerUseMessage.set(summary);
      pushLog(summary);
      return saved;
    } catch (err) {
      const msg = errorMessage(err);
      computerUseError.set(msg);
      pushLog(`save computer_use config error: ${msg}`);
      return null;
    }
  };

  const setActivePermissionMode = async (mode: string) => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    if (activeSnapshot()?.session_meta.permission_mode === mode) return;
    if (mode === "always-approve") {
      if (!activeSessionWorkspaceTrusted()) {
        const msg =
          "Cannot enable always-approve in an untrusted workspace. Grant Project Trust first.";
        sessionError.set(msg);
        pushLog(`set_permission_mode blocked: ${msg}`);
        return;
      }
      const confirm = await AlertDialog.show({
        title: "Enable Always-Approve Mode?",
        description:
          "In always-approve mode, shell commands, file writes, and file edits execute automatically without asking for confirmation in this session. Only enable this in a trusted workspace.",
        actions: [
          { id: "cancel", label: "Cancel", role: "cancel" },
          { id: "enable", label: "Enable Always-Approve", role: "destructive" },
        ],
        closeOnEscape: true,
        closeOnBackdropPress: false,
      });
      if (confirm.action !== "enable") {
        pushLog("always-approve confirmation cancelled");
        return;
      }
      if (!connected() || activeSessionId() !== sid || !activeSessionWorkspaceTrusted()) {
        return;
      }
    }
    sessionError.set(null);
    try {
      const applied = await native.setPermissionMode(sid, mode);
      await reattachSession(sid);
      await refreshSessions();
      pushLog(`permission mode -> ${applied}`);
    } catch (err) {
      const msg = errorMessage(err);
      sessionError.set(msg);
      pushLog(`set_permission_mode error: ${msg}`);
    }
  };

  const setActiveThinkingLevel = async (level: string) => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    try {
      const applied = await native.setThinkingLevel(sid, level);
      await reattachSession(sid);
      await refreshSessions();
      pushLog(`thinking level -> ${applied}`);
    } catch (err) {
      const msg = errorMessage(err);
      sessionError.set(msg);
      pushLog(`set_thinking_level error: ${msg}`);
    }
  };

  const shutdownDaemonForAppExit = async (force = true) => {
    try {
      const drained = await native.shutdownForAppExit(force);
      batch(() => {
        connected.set(false);
        daemonEpoch.set("");
        daemonEngine.set("");
        daemonStatus.set(null);
        historySessions.set([]);
      });
      return drained;
    } catch {
      return false;
    }
  };

  const shutdownDaemonSync = () => {
    try {
      return native.shutdownForAppExitSync();
    } catch {
      return false;
    }
  };

  const setAppearance = (pref: ColorSchemePref) => {
    colorSchemePref.set(pref);
    setColorScheme(pref);
    void Storage.setItem("zycode.colorScheme", pref).catch(() => {});
  };

  // Restore saved light/dark/system preference asynchronously; defaults to OS "system".
  void Storage.getItem("zycode.colorScheme")
    .then((saved) => {
      if (saved === "light" || saved === "dark" || saved === "system") {
        colorSchemePref.set(saved);
        setColorScheme(saved);
      }
    })
    .catch(() => {});

  // Populate RM-7 home summary immediately on startup (read-only, zero side effects).
  refreshEnvInfo();

  return {
    activeTab,
    connected,
    connecting,
    connectionError,
    daemonEpoch,
    daemonEngine,
    daemonStatus,
    homeOverride,
    mockMode,
    pythonAvailable,
    homeInfo,
    configSummary,
    workspaces,
    activeWorkspacePath,
    activeWorkspace,
    activeSessionWorkspaceTrusted,
    worktrees,
    gitStatus,
    gitDiff,
    diffStaged,
    diffTrustBlocked,
    diffError,
    sessions,
    historySessions,
    activeSessionId,
    snapshots,
    creatingSession,
    loadingSessionId,
    activeSnapshot,
    allPendingApprovals,
    resolvedApprovals,
    btwOpen,
    btwTurns,
    btwBusy,
    lastSteerStatus,
    sessionError,
    handoffMessage,
    activityLog,
    setupWizardOpen,
    setupWizardDismissed,
    bannerDismissed,
    setupMessage,
    setupError,
    computerUseMessage,
    computerUseError,
    minimizeToTray,
    colorSchemePref,
    setAppearance,
    refreshEnvInfo,
    connectDaemon,
    disconnectDaemon,
    refreshDaemonStatus,
    drainAndRestartDaemon,
    shutdownDaemonForAppExit,
    shutdownDaemonSync,
    migrateLegacyHome,
    saveInitialConfig,
    saveComputerUseConfig,
    setActivePermissionMode,
    setActiveThinkingLevel,
    registerWorkspace,
    removeWorkspace,
    selectWorkspace,
    setWorkspaceTrust,
    refreshGitState,
    toggleDiffStaged,
    createWorktree,
    removeWorktree,
    createSession,
    refreshSessionHistory,
    openHistorySession,
    selectSession,
    sendPromptOrSteer,
    cancelActiveTurn,
    askBtw,
    respondApproval,
    openActiveWorkspaceInIde,
    bootstrapSandboxDemo,
    bootstrapPythonSandbox,
  };
}

export type AdeStore = ReturnType<typeof createAdeStore>;

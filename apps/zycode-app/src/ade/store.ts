// Reactive ADE store backed by ext/zycode-nshm (crates/zycode-client + crates/zycode-protocol).
// Keeps UI state synchronized with zycode-daemon using RM-1 gap:true snapshots and rAF coalescing.

import {
  batch,
  Clipboard,
  computed,
  openUrl,
  platform,
  setColorScheme,
  signal,
  Storage,
  WebView,
} from "nsh";
import { AlertDialog } from "nsh/base";
import { ZycodeEnv, type ZycodeEnvModule, ZycodeNativeClient } from "zycode-nshm";
import {
  type AdoptCandidateRequest,
  type AvatarConfig,
  type AvatarFaceManifest,
  type AvatarMood,
  type AvatarResolvedMedia,
  type AvatarStateSnapshot,
  type AvatarStudioLaunchOptions,
  type AvatarStudioTab,
  BUILTIN_AVATAR_PRESETS,
  type CandidateBatchResult,
  DEFAULT_AVATAR_CONFIG,
  type GenerateCandidatesRequest,
  type GenerateMoodPosesRequest,
  type MoodPoseGenerationResult,
  parseChatAvatarIntent,
  presetIdFromActiveId,
  type ResolvedImageProvider,
} from "./avatarModel";
import {
  buildContextCard,
  type ContextCardView,
  type CountMode,
  parseContextArgument,
  parseContextBreakdown,
} from "./contextBreakdown";
import { deepestWorkspaceFor, normalizePathForPlatform } from "./historyGroups";
import { createDesktopIuiStore } from "./IntelligentUiView";
import { createMcpApps, type OpenedMcpApp } from "./mcpApps";
import { createRemoteAccess } from "./remoteAccess";
import {
  applyLocalePref,
  isLocalePref,
  LOCALE_STORAGE_KEY,
  type LocalePref,
  t,
} from "./i18n";
import {
  collectSwarmRuns,
  mergeStableActiveToolCalls,
  sameSwarmRunList,
  type SwarmRunView,
  type SwarmRunViewCache,
} from "./swarmModel";
import type {
  AdeTab,
  AgentConfigDocument,
  AgentConfigUpdateRequest,
  ApprovalRespondResponse,
  AttachPayload,
  BtwResponse,
  BtwTurn,
  CommittedMessage,
  ComputerUseConfig,
  ComputerUseConfigResult,
  ConfigGetResponse,
  ConfigSummary,
  CreateSessionResponse,
  DaemonStatusResponse,
  DrainAndRestartResponse,
  GitStatusSummary,
  HandshakeResponse,
  HistoryPageResponse,
  HomeMigrationReport,
  HomeSummary,
  InitialConfigRequest,
  InitialConfigResult,
  LoadSessionResponse,
  McpServerConfig,
  NativeEventMessage,
  NativeGapMessage,
  PairStartResponse,
  PendingApproval,
  PendingQuestion,
  PersistedSessionSummary,
  PromptAttachment,
  QuestionRespondResponse,
  RemoteDevicesResponse,
  ResolvedApprovalLog,
  SecretStatusEntry,
  SessionMeta,
  SessionStateSnapshot,
  SessionsChangedMessage,
  SkillInfo,
  SkillsConfigSummary,
  SkillsListResponse,
  SteerResponse,
  SubagentEvent,
  ToolCallRecord,
  WorkspaceCreatePrResponse,
  WorkspaceRecord,
  WorktreeInfo,
} from "./types";
import type { DaemonStopOutcome } from "./updater";

function errorMessage(err: unknown): string {
  if (err instanceof Error) return err.message;
  return String(err);
}

export function isUntrustedError(err: unknown): boolean {
  const msg = errorMessage(err);
  return msg.includes("reason=untrusted_project") || msg.includes("-32010");
}

function isProtocolMismatchError(err: unknown): boolean {
  const msg = errorMessage(err).toLowerCase();
  return (
    msg.includes("incompatible") ||
    msg.includes("protocol_version") ||
    msg.includes("protocol version")
  );
}

function nextClientId(prefix: string): string {
  return `${prefix}-${Date.now()}-${Math.floor(Math.random() * 100_000)}`;
}

export type ColorSchemePref = "system" | "light" | "dark";

export const MINIMIZE_TO_TRAY_STORAGE_KEY = "zycode.minimizeToTray";
export const TRAY_HIDE_NOTIFIED_STORAGE_KEY = "zycode.trayHideNotified";

/**
 * Decides what happens when the main window receives a close request.
 * System shutdown/logout (`"system"`) always quits; when keeping in tray is enabled,
 * hides to the tray if a tray host exists, otherwise minimizes so the window stays reachable
 * (e.g. stock GNOME without the AppIndicator extension).
 */
export function resolveWindowCloseAction(
  minimizeToTray: boolean,
  reason?: string,
  trayAvailable = true,
): "hide" | "minimize" | "quit" {
  if (reason === "system") return "quit";
  if (!minimizeToTray) return "quit";
  return trayAvailable ? "hide" : "minimize";
}

function probeSystemTrayAvailable(): boolean {
  try {
    const fn = (ZycodeEnv as { systemTrayAvailable?: () => boolean }).systemTrayAvailable;
    return typeof fn === "function" ? Boolean(fn()) : true;
  } catch {
    return true;
  }
}

export interface ConnectParams {
  home?: string;
  mockEngine?: boolean;
  piUseMock?: boolean;
  idleTimeoutSecs?: number;
}

/** The usage card of one session: loading, the card, or a line that says why there is none. */
export interface ContextCardState {
  sessionId: string;
  count: CountMode;
  loading: boolean;
  card?: ContextCardView;
  notice?: string;
}

export type AvatarEnvBridge = Pick<
  ZycodeEnvModule,
  | "avatarState"
  | "saveAvatarConfig"
  | "avatarMediaForMood"
  | "deleteAvatarFace"
  | "importAvatarMedia"
  | "pickAvatarMedia"
  | "generateAvatarCandidates"
  | "adoptAvatarCandidate"
  | "generateAvatarMoodPoses"
>;

export interface AdeStoreDeps {
  native?: Partial<ZycodeNativeClient>;
  avatarEnv?: Partial<AvatarEnvBridge>;
  homeOverride?: string;
}

export function createAdeStore(deps?: AdeStoreDeps) {
  const native = (
    deps?.native ? { onEvent: () => {}, ...deps.native } : new ZycodeNativeClient()
  ) as ZycodeNativeClient;
  const avatarEnv: AvatarEnvBridge = {
    avatarState: (home) =>
      deps?.avatarEnv?.avatarState ? deps.avatarEnv.avatarState(home) : ZycodeEnv.avatarState(home),
    saveAvatarConfig: (json, home) =>
      deps?.avatarEnv?.saveAvatarConfig
        ? deps.avatarEnv.saveAvatarConfig(json, home)
        : ZycodeEnv.saveAvatarConfig(json, home),
    avatarMediaForMood: (faceId, mood, home) =>
      deps?.avatarEnv?.avatarMediaForMood
        ? deps.avatarEnv.avatarMediaForMood(faceId, mood, home)
        : ZycodeEnv.avatarMediaForMood(faceId, mood, home),
    deleteAvatarFace: (faceId, home) =>
      deps?.avatarEnv?.deleteAvatarFace
        ? deps.avatarEnv.deleteAvatarFace(faceId, home)
        : ZycodeEnv.deleteAvatarFace(faceId, home),
    importAvatarMedia: (path, targetFaceId, mood, displayName, activate, home) =>
      deps?.avatarEnv?.importAvatarMedia
        ? deps.avatarEnv.importAvatarMedia(path, targetFaceId, mood, displayName, activate, home)
        : ZycodeEnv.importAvatarMedia(path, targetFaceId, mood, displayName, activate, home),
    pickAvatarMedia: () =>
      deps?.avatarEnv?.pickAvatarMedia
        ? deps.avatarEnv.pickAvatarMedia()
        : ZycodeEnv.pickAvatarMedia(),
    generateAvatarCandidates: (reqJson, home) =>
      deps?.avatarEnv?.generateAvatarCandidates
        ? deps.avatarEnv.generateAvatarCandidates(reqJson, home)
        : ZycodeEnv.generateAvatarCandidates(reqJson, home),
    adoptAvatarCandidate: (reqJson, home) =>
      deps?.avatarEnv?.adoptAvatarCandidate
        ? deps.avatarEnv.adoptAvatarCandidate(reqJson, home)
        : ZycodeEnv.adoptAvatarCandidate(reqJson, home),
    generateAvatarMoodPoses: (reqJson, home) =>
      deps?.avatarEnv?.generateAvatarMoodPoses
        ? deps.avatarEnv.generateAvatarMoodPoses(reqJson, home)
        : ZycodeEnv.generateAvatarMoodPoses(reqJson, home),
  };
  const mcpApps = createMcpApps({
    open: async (r) => {
      const raw = await native.openMcpApp(r.sessionId, r.toolCallId, r.theme, r.locale, r.browser);
      return JSON.parse(raw) as OpenedMcpApp;
    },
    close: async (sessionId, appId) => {
      await native.closeMcpApp(sessionId, appId);
    },
    webViewAvailable: () => WebView.available(),
    openUrl: async (url) => {
      await openUrl(url);
    },
  });
  const iui = createDesktopIuiStore();

  const activeTab = signal<AdeTab>("chat");
  const commandPaletteOpen = signal(false);
  const commandPaletteComposing = signal(false);
  const activeMenu = signal<string | null>(null);
  const btwComposing = signal(false);
  const SIDEBAR_COLLAPSED_KEY = "zycode.sidebarCollapsed";
  const SIDEBAR_WIDTH_KEY = "zycode.sidebarWidth";
  const DEFAULT_SIDEBAR_WIDTH = 260;
  const MIN_SIDEBAR_WIDTH = 200;
  const MAX_SIDEBAR_WIDTH = 420;
  const sidebarCollapsed = signal(false);
  const sidebarWidth = signal(DEFAULT_SIDEBAR_WIDTH);
  const connected = signal(false);
  const connecting = signal(false);
  const connectionError = signal<string | null>(null);
  const protocolMismatch = signal<string | null>(null);
  const lastConnectParams = signal<ConnectParams | undefined>(undefined);
  const daemonEpoch = signal("");
  const daemonEngine = signal("");
  const daemonStatus = signal<DaemonStatusResponse | null>(null);

  const homeOverride = signal(deps?.homeOverride ?? "");
  const mockMode = signal(false);
  const homeInfo = signal<HomeSummary | null>(null);
  const configSummary = signal<ConfigSummary | null>(null);

  const avatarConfig = signal<AvatarConfig>({ ...DEFAULT_AVATAR_CONFIG });
  const avatarFaces = signal<AvatarFaceManifest[]>([]);
  const avatarProvider = signal<ResolvedImageProvider | null>(null);
  const avatarMediaVersion = signal(0);
  const avatarStudioOpen = signal(false);
  const avatarStudioTab = signal<AvatarStudioTab>("presets");
  const avatarStudioPrompt = signal("");
  const avatarStudioEditMode = signal(false);
  const avatarStudioAutoGenerate = signal(false);
  const avatarStudioRequestSeq = signal(0);
  const avatarMediaCache = new Map<string, AvatarResolvedMedia | null>();

  const fullConfig = signal<AgentConfigDocument | null>(null);
  const secretStatuses = signal<SecretStatusEntry[]>([]);
  const mcpServers = signal<McpServerConfig[]>([]);
  const skillsList = signal<SkillInfo[]>([]);
  const skillsConfig = signal<SkillsConfigSummary>({
    include_builtin: true,
    paths: [],
    disabled: [],
  });
  const configActionMessage = signal<string | null>(null);
  const configActionError = signal<string | null>(null);

  const workspaces = signal<WorkspaceRecord[]>([]);
  const activeWorkspacePath = signal("");
  const worktrees = signal<WorktreeInfo[]>([]);
  const gitStatus = signal<GitStatusSummary | null>(null);
  const gitDiff = signal("");
  const diffStaged = signal(false);
  const diffTrustBlocked = signal(false);
  const diffError = signal<string | null>(null);
  const diffActionMessage = signal<string | null>(null);
  const diffPrResult = signal<WorkspaceCreatePrResponse | null>(null);

  const sessions = signal<SessionMeta[]>([]);
  const historySessions = signal<PersistedSessionSummary[]>([]);
  const activeSessionId = signal("");
  const snapshots = signal<Record<string, SessionStateSnapshot>>({});
  const olderMessages = signal<Record<string, CommittedMessage[]>>({});
  const historyPageMeta = signal<
    Record<string, { startIndex: number; hasMore: boolean; total: number }>
  >({});
  const loadingEarlier = signal(false);
  const creatingSession = signal(false);
  const loadingSessionId = signal<string | null>(null);
  let pendingCreateSession: Promise<string | null> | null = null;

  const resolvedApprovals = signal<ResolvedApprovalLog[]>([]);
  /** The agent's open form questions (`ask_user_question`), by session id, oldest first. */
  const pendingQuestions = signal<Record<string, PendingQuestion[]>>({});
  const btwOpen = signal(false);
  const btwTurns = signal<BtwTurn[]>([]);
  const btwBusy = signal(false);
  /** The detailed usage card (`/context`) of a session, or a line when there is none. */
  const contextCard = signal<ContextCardState | null>(null);
  const selectedSwarmRunId = signal<string | null>(null);
  const chatSwarmPanelOpen = signal(false);
  const swarmSideWidth = signal(420);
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
  const minimizeToTray = signal(true);
  const trayAvailable = signal(probeSystemTrayAvailable());
  const trayHideNotified = signal(false);
  const colorSchemePref = signal<ColorSchemePref>("system");
  const localePref = signal<LocalePref>("system");

  const pushLog = (line: string) => {
    activityLog.update((prev) => [...prev.slice(-24), line]);
  };

  // Frame-coalesced snapshot updates so high-rate streaming deltas never thrash layout.
  const pendingSnapshots = new Map<string, SessionStateSnapshot>();
  let flushScheduled = false;
  let gitRefreshTimer: ReturnType<typeof setTimeout> | null = null;

  const clearGitRefreshTimer = () => {
    if (gitRefreshTimer !== null) {
      clearTimeout(gitRefreshTimer);
      gitRefreshTimer = null;
    }
  };

  const scheduleTrustedGitRefresh = () => {
    const target = activeWorkspacePath();
    if (!connected() || !target || !workspaceTrustedAt(target)) return;
    clearGitRefreshTimer();
    gitRefreshTimer = setTimeout(() => {
      gitRefreshTimer = null;
      const currentTarget = activeWorkspacePath();
      if (connected() && currentTarget && workspaceTrustedAt(currentTarget)) {
        void refreshGitState(currentTarget);
      }
    }, 250);
  };

  const committedTranscripts = new Map<string, Map<string, SubagentEvent[]>>();

  const syncAndHydrateSnapshot = (
    sessionId: string,
    snap: SessionStateSnapshot,
    omitted: boolean,
  ): SessionStateSnapshot => {
    if (!omitted) {
      const nextMap = new Map<string, SubagentEvent[]>();
      for (const msg of snap.committed_messages) {
        for (const tc of msg.tool_calls ?? []) {
          if (tc.subagent_events && tc.subagent_events.length > 0) {
            nextMap.set(tc.tool_call_id, tc.subagent_events);
          }
        }
      }
      if (nextMap.size === 0) {
        committedTranscripts.delete(sessionId);
      } else {
        committedTranscripts.set(sessionId, nextMap);
      }
      return snap;
    }

    const cached = committedTranscripts.get(sessionId);
    if (!cached || cached.size === 0) return snap;

    let anyMsgChanged = false;
    const hydratedMessages = snap.committed_messages.map((msg) => {
      if (!msg.tool_calls || msg.tool_calls.length === 0) return msg;
      let anyTcChanged = false;
      const hydratedTcs = msg.tool_calls.map((tc) => {
        if (tc.subagent_events && tc.subagent_events.length > 0) return tc;
        const saved = cached.get(tc.tool_call_id);
        if (!saved || saved.length === 0) return tc;
        anyTcChanged = true;
        return { ...tc, subagent_events: saved };
      });
      if (!anyTcChanged) return msg;
      anyMsgChanged = true;
      return { ...msg, tool_calls: hydratedTcs };
    });
    return anyMsgChanged ? { ...snap, committed_messages: hydratedMessages } : snap;
  };

  const sameCommittedMessages = (a: CommittedMessage[], b: CommittedMessage[]): boolean => {
    if (a === b) return true;
    if (a.length !== b.length) return false;
    if (a.length === 0) return true;
    const lastA = a[a.length - 1];
    const lastB = b[b.length - 1];
    return (
      lastA.id === lastB.id &&
      lastA.text === lastB.text &&
      (lastA.thinking ?? "") === (lastB.thinking ?? "") &&
      (lastA.tool_calls?.length ?? 0) === (lastB.tool_calls?.length ?? 0) &&
      a[0].id === b[0].id
    );
  };

  const sameSessionMetaSummary = (a: SessionMeta, b: SessionMeta): boolean =>
    a.session_id === b.session_id &&
    a.status === b.status &&
    a.permission_mode === b.permission_mode &&
    a.thinking_level === b.thinking_level &&
    a.model === b.model &&
    a.cwd === b.cwd &&
    a.workspace_root === b.workspace_root &&
    a.worktree_path === b.worktree_path &&
    a.last_stop_reason === b.last_stop_reason;

  const flushSnapshots = () => {
    flushScheduled = false;
    if (pendingSnapshots.size === 0) return;
    const entries = Array.from(pendingSnapshots.entries());
    pendingSnapshots.clear();
    batch(() => {
      snapshots.update((prev) => {
        const next = { ...prev };
        for (const [sid, snap] of entries) {
          const prior = prev[sid];
          if (!prior) {
            next[sid] = snap;
            continue;
          }
          const committedMsgs = sameCommittedMessages(
            prior.committed_messages,
            snap.committed_messages,
          )
            ? prior.committed_messages
            : snap.committed_messages;
          const activeTcs = mergeStableActiveToolCalls(
            prior.active_tool_calls,
            snap.active_tool_calls,
          );
          next[sid] =
            committedMsgs === snap.committed_messages && activeTcs === snap.active_tool_calls
              ? snap
              : {
                  ...snap,
                  committed_messages: committedMsgs,
                  active_tool_calls: activeTcs,
                };
        }
        return next;
      });
      sessions.update((prev) => {
        let changed = false;
        const next = prev.map((meta) => {
          const updated = entries.find(([sid]) => sid === meta.session_id)?.[1];
          if (!updated || sameSessionMetaSummary(meta, updated.session_meta)) {
            return meta;
          }
          changed = true;
          return updated.session_meta;
        });
        return changed ? next : prev;
      });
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

  const ingestSnapshot = (sid: string, snap: SessionStateSnapshot) => {
    scheduleSnapshot(sid, snap, true);
  };

  // A session that another client opened or closed (the chat gateway, say): refresh both
  // lists. One refresh at a time; a change during one asks for one more after it.
  let listsRefreshing = false;
  let listsStale = false;
  const refreshListsForChange = async () => {
    if (listsRefreshing) {
      listsStale = true;
      return;
    }
    listsRefreshing = true;
    try {
      do {
        listsStale = false;
        await Promise.all([refreshSessions(false), refreshSessionHistory()]);
      } while (listsStale);
    } finally {
      listsRefreshing = false;
    }
  };

  native.onEvent((raw: string) => {
    let parsed: NativeEventMessage | NativeGapMessage | SessionsChangedMessage;
    try {
      parsed = JSON.parse(raw) as NativeEventMessage | NativeGapMessage | SessionsChangedMessage;
    } catch {
      return;
    }
    if (parsed.kind === "sessions_changed") {
      pushLog(`sessions changed: ${parsed.change} ${parsed.session_id}`);
      void refreshListsForChange();
      return;
    }
    if (parsed.kind === "gap") {
      pushLog(`events of ${parsed.session_id} are missing; attaching again`);
      void reattachSession(parsed.session_id);
      // The end of a tool call that changed files can be among them.
      scheduleTrustedGitRefresh();
      return;
    }
    const msg = parsed;
    const ev = msg.envelope.event;
    if (ev.type === "btw_delta") {
      btwTurns.update((prev) =>
        prev.map((t) => (t.id === ev.btw_id ? { ...t, answer: t.answer + ev.delta } : t)),
      );
      return;
    }
    if (ev.type === "question_requested") {
      addQuestion(ev.question);
      return;
    }
    if (ev.type === "question_resolved") {
      removeQuestion(msg.session_id, ev.request_id);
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
      ev.type === "context_usage_updated" ||
      ev.type === "turn_usage" ||
      ev.type === "tool_start" ||
      ev.type === "tool_blocks" ||
      ev.type === "tool_mcp_app" ||
      ev.type === "tool_end" ||
      ev.type === "steer_queued" ||
      ev.type === "steer_announced" ||
      ev.type === "steer_cleared";

    if (msg.session_id === activeSessionId()) {
      if (
        ev.type === "steer_announced" ||
        ev.type === "steer_cleared" ||
        ev.type === "turn_finished" ||
        (ev.type === "session_status_changed" && ev.status === "idle")
      ) {
        lastSteerStatus.set(null);
      }
    }

    if (
      ev.type === "turn_finished" ||
      (ev.type === "tool_end" && ((ev.diffs?.length ?? 0) > 0 || activeTab() === "diff"))
    ) {
      scheduleTrustedGitRefresh();
    }

    const hydrated = syncAndHydrateSnapshot(
      msg.session_id,
      msg.snapshot,
      Boolean(msg.committed_transcripts_omitted),
    );
    scheduleSnapshot(msg.session_id, hydrated, immediate);
  });

  const applyAvatarStateSnapshot = (snap: AvatarStateSnapshot) => {
    batch(() => {
      avatarConfig.set({
        ...DEFAULT_AVATAR_CONFIG,
        ...snap.config,
      });
      avatarFaces.set(Array.isArray(snap.faces) ? snap.faces : []);
      avatarProvider.set(snap.provider ?? null);
    });
  };

  const bumpAvatarMediaVersion = () => {
    avatarMediaCache.clear();
    avatarMediaVersion.update((v) => v + 1);
  };

  const refreshAvatarState = (overridePath?: string): AvatarStateSnapshot | null => {
    const chosen = overridePath !== undefined ? overridePath : homeOverride();
    try {
      const raw = avatarEnv.avatarState(chosen || null);
      const parsed = JSON.parse(raw) as AvatarStateSnapshot;
      applyAvatarStateSnapshot(parsed);
      return parsed;
    } catch (err) {
      pushLog(`avatar state error: ${errorMessage(err)}`);
      return null;
    }
  };

  const saveAvatarConfig = (next: AvatarConfig): { ok: boolean; error?: string } => {
    try {
      const raw = avatarEnv.saveAvatarConfig(JSON.stringify(next), homeOverride() || null);
      const parsed = JSON.parse(raw) as AvatarStateSnapshot;
      applyAvatarStateSnapshot(parsed);
      return { ok: true };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`save avatar config error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const selectAvatarId = (activeId: string): { ok: boolean; error?: string } => {
    const cur = avatarConfig();
    const nextPreset = presetIdFromActiveId(activeId);
    const curPreset = presetIdFromActiveId(cur.active_id);
    const defaultPresetNames = new Set(BUILTIN_AVATAR_PRESETS.map((p) => p.defaultName));
    let nextName = cur.name;
    if (nextPreset) {
      const presetMeta = BUILTIN_AVATAR_PRESETS.find((p) => p.id === nextPreset);
      if (presetMeta && (!cur.name.trim() || defaultPresetNames.has(cur.name.trim()))) {
        nextName = presetMeta.defaultName;
      }
    } else if (curPreset && defaultPresetNames.has(cur.name.trim())) {
      const face = avatarFaces().find((f) => f.id === activeId);
      if (face?.name.trim()) {
        nextName = face.name.trim();
      }
    }
    return saveAvatarConfig({
      ...cur,
      active_id: activeId,
      name: nextName,
    });
  };

  const deleteAvatarFace = (faceId: string): { ok: boolean; error?: string } => {
    try {
      const raw = avatarEnv.deleteAvatarFace(faceId, homeOverride() || null);
      const parsed = JSON.parse(raw) as AvatarStateSnapshot;
      bumpAvatarMediaVersion();
      applyAvatarStateSnapshot(parsed);
      return { ok: true };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`delete avatar face error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const resolveAvatarMedia = (faceId: string, mood: AvatarMood): AvatarResolvedMedia | null => {
    const cleanId = faceId.trim();
    if (!cleanId || cleanId.startsWith("preset:")) return null;
    const version = avatarMediaVersion();
    const home = homeOverride() || "";
    const cacheKey = `${version}:${home}:${cleanId}:${mood}`;
    if (avatarMediaCache.has(cacheKey)) {
      return avatarMediaCache.get(cacheKey) ?? null;
    }
    try {
      const raw = avatarEnv.avatarMediaForMood(cleanId, mood, home || null);
      const parsed = raw ? (JSON.parse(raw) as AvatarResolvedMedia) : null;
      avatarMediaCache.set(cacheKey, parsed);
      return parsed;
    } catch (err) {
      pushLog(`resolve avatar media error (${cleanId}/${mood}): ${errorMessage(err)}`);
      avatarMediaCache.set(cacheKey, null);
      return null;
    }
  };

  const importAvatarMedia = (
    path: string,
    opts?: {
      targetFaceId?: string | null;
      mood?: AvatarMood | null;
      displayName?: string | null;
      activate?: boolean;
    },
  ): { ok: boolean; face?: AvatarFaceManifest; error?: string } => {
    try {
      const raw = avatarEnv.importAvatarMedia(
        path,
        opts?.targetFaceId ?? null,
        opts?.mood ?? "idle",
        opts?.displayName ?? null,
        opts?.activate ?? true,
        homeOverride() || null,
      );
      const parsed = JSON.parse(raw) as {
        face: AvatarFaceManifest;
        state: AvatarStateSnapshot;
      };
      bumpAvatarMediaVersion();
      applyAvatarStateSnapshot(parsed.state);
      return { ok: true, face: parsed.face };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`import avatar media error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const pickAvatarMedia = async (): Promise<string | null> => {
    try {
      const picked = await avatarEnv.pickAvatarMedia();
      return picked && picked.trim().length > 0 ? picked : null;
    } catch (err) {
      pushLog(`pick avatar media error: ${errorMessage(err)}`);
      return null;
    }
  };

  const generateAvatarCandidates = async (
    req: GenerateCandidatesRequest,
  ): Promise<{ ok: boolean; batch?: CandidateBatchResult; error?: string }> => {
    try {
      const raw = await avatarEnv.generateAvatarCandidates(
        JSON.stringify(req),
        homeOverride() || null,
      );
      const parsed = JSON.parse(raw) as CandidateBatchResult;
      return { ok: true, batch: parsed };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`generate avatar candidates error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const adoptAvatarCandidate = (
    req: AdoptCandidateRequest,
  ): { ok: boolean; face?: AvatarFaceManifest; error?: string } => {
    try {
      const raw = avatarEnv.adoptAvatarCandidate(JSON.stringify(req), homeOverride() || null);
      const parsed = JSON.parse(raw) as {
        face: AvatarFaceManifest;
        state: AvatarStateSnapshot;
      };
      bumpAvatarMediaVersion();
      applyAvatarStateSnapshot(parsed.state);
      return { ok: true, face: parsed.face };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`adopt avatar candidate error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const generateAvatarMoodPoses = async (
    req: GenerateMoodPosesRequest,
  ): Promise<{ ok: boolean; result?: MoodPoseGenerationResult; error?: string }> => {
    try {
      const raw = await avatarEnv.generateAvatarMoodPoses(
        JSON.stringify(req),
        homeOverride() || null,
      );
      const parsed = JSON.parse(raw) as {
        result: MoodPoseGenerationResult;
        state: AvatarStateSnapshot;
      };
      bumpAvatarMediaVersion();
      applyAvatarStateSnapshot(parsed.state);
      return { ok: true, result: parsed.result };
    } catch (err) {
      const msg = errorMessage(err);
      pushLog(`generate avatar mood poses error: ${msg}`);
      return { ok: false, error: msg };
    }
  };

  const openAvatarStudio = (opts?: AvatarStudioLaunchOptions) => {
    refreshAvatarState();
    batch(() => {
      avatarStudioTab.set(opts?.tab ?? "presets");
      avatarStudioPrompt.set(opts?.prompt ?? "");
      avatarStudioEditMode.set(Boolean(opts?.editMode));
      avatarStudioAutoGenerate.set(Boolean(opts?.autoGenerate));
      avatarStudioRequestSeq.update((n) => n + 1);
      avatarStudioOpen.set(true);
    });
  };

  const closeAvatarStudio = () => {
    batch(() => {
      avatarStudioOpen.set(false);
      avatarStudioAutoGenerate.set(false);
    });
  };

  const refreshEnvInfo = (overridePath?: string) => {
    const chosen = overridePath !== undefined ? overridePath : homeOverride();
    try {
      homeInfo.set(JSON.parse(ZycodeEnv.resolveHomeInfo(chosen || null)) as HomeSummary);
    } catch (err) {
      pushLog(`home resolve error: ${errorMessage(err)}`);
    }
    try {
      const nextSummary = JSON.parse(ZycodeEnv.readConfigSummary(chosen || null)) as ConfigSummary;
      if (
        !nextSummary.has_api_key &&
        nextSummary.api_key_env &&
        secretStatuses().some((s) => s.env_name === nextSummary.api_key_env && s.configured)
      ) {
        nextSummary.has_api_key = true;
      }
      configSummary.set(nextSummary);
    } catch (err) {
      pushLog(`config summary error: ${errorMessage(err)}`);
    }
    refreshAvatarState(chosen);
  };

  const refreshFullConfig = async () => {
    if (!connected()) return null;
    try {
      const raw = await native.configGet();
      const resp = JSON.parse(raw) as ConfigGetResponse;
      const cur = configSummary();
      batch(() => {
        fullConfig.set(resp.document);
        secretStatuses.set(resp.secret_statuses);
        skillsConfig.set(resp.document.skills);
        if (cur) {
          configSummary.set({
            ...cur,
            ...resp.overview,
          });
        }
      });
      return resp;
    } catch (err) {
      pushLog(`config_get error: ${errorMessage(err)}`);
      return null;
    }
  };

  const refreshMcpServers = async () => {
    if (!connected()) return [] as McpServerConfig[];
    try {
      const raw = await native.configMcpList();
      const list = JSON.parse(raw) as McpServerConfig[];
      mcpServers.set(list);
      return list;
    } catch (err) {
      pushLog(`config_mcp_list error: ${errorMessage(err)}`);
      return [];
    }
  };

  const refreshSkills = async (cwdOverride?: string) => {
    if (!connected()) return;
    try {
      const targetCwd = cwdOverride ?? (activeWorkspacePath() || null);
      const raw = await native.configSkillsList(targetCwd);
      const parsed = JSON.parse(raw) as SkillsListResponse;
      batch(() => {
        skillsList.set(parsed.skills);
        skillsConfig.set(parsed.config);
      });
    } catch (err) {
      pushLog(`config_skills_list error: ${errorMessage(err)}`);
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
      if (parsed.snapshot) {
        const synced = syncAndHydrateSnapshot(sessionId, parsed.snapshot, false);
        scheduleSnapshot(sessionId, synced, true);
      }
      await refreshQuestions(sessionId);
    } catch (err) {
      pushLog(`attach ${sessionId} failed: ${errorMessage(err)}`);
    }
  };

  const addQuestion = (question: PendingQuestion) => {
    pendingQuestions.update((prev) => {
      const list = prev[question.session_id] ?? [];
      if (list.some((q) => q.request_id === question.request_id)) return prev;
      return { ...prev, [question.session_id]: [...list, question] };
    });
  };

  const removeQuestion = (sessionId: string, requestId: string) => {
    pendingQuestions.update((prev) => {
      const list = prev[sessionId];
      if (!list || !list.some((q) => q.request_id === requestId)) return prev;
      return { ...prev, [sessionId]: list.filter((q) => q.request_id !== requestId) };
    });
  };

  /** The open questions of a session: a question asked before this attach is in no event. */
  const refreshQuestions = async (sessionId: string) => {
    try {
      const raw = await native.listQuestions(sessionId);
      const list = JSON.parse(raw) as PendingQuestion[];
      pendingQuestions.update((prev) => ({ ...prev, [sessionId]: list }));
    } catch (err) {
      // An older daemon does not know the method: the app shows no questions.
      pushLog(`question list ${sessionId}: ${errorMessage(err)}`);
    }
  };

  /** Send the user's answer (an ACP result: `accept` with `content`, or `cancel`). */
  const respondQuestion = async (sessionId: string, requestId: string, result: unknown) => {
    if (!connected()) return null;
    try {
      const raw = await native.respondQuestion(sessionId, requestId, JSON.stringify(result));
      const resp = JSON.parse(raw) as QuestionRespondResponse;
      removeQuestion(sessionId, requestId);
      pushLog(`question ${requestId}: claimed=${resp.claimed}`);
      return resp;
    } catch (err) {
      pushLog(`question respond error: ${errorMessage(err)}`);
      return null;
    }
  };

  const activeQuestions = (): PendingQuestion[] => pendingQuestions()[activeSessionId()] ?? [];

  const refreshDaemonStatus = async () => {
    if (!connected()) return;
    try {
      const raw = await native.status();
      daemonStatus.set(JSON.parse(raw) as DaemonStatusResponse);
    } catch (err) {
      pushLog(`status error: ${errorMessage(err)}`);
    }
  };

  const remoteAccess = createRemoteAccess({
    devices: async () => JSON.parse(await native.remoteDevices()) as RemoteDevicesResponse,
    pairStart: async () => JSON.parse(await native.remotePairStart()) as PairStartResponse,
    revoke: (id) => native.remoteRevoke(id),
    epoch: () => daemonEpoch(),
  });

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

  /** `selectFirst`: with no active session, select the first one and attach it. A refresh for
   * `sessions_changed` does not: it runs beside `createSession`, which attaches its own session,
   * and two attaches of one session race (the bridge keeps one event pump per session). */
  const refreshSessions = async (selectFirst = true) => {
    if (!connected()) return;
    try {
      const raw = await native.listSessions();
      const list = JSON.parse(raw) as SessionMeta[];
      sessions.set(list);
      if (selectFirst && !activeSessionId() && list.length > 0) {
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

  let gitRefreshToken = 0;

  const clearGitState = () => {
    gitRefreshToken += 1;
    batch(() => {
      diffTrustBlocked.set(false);
      gitStatus.set(null);
      gitDiff.set("");
      worktrees.set([]);
      diffError.set(null);
    });
  };

  const refreshGitState = async (pathOverride?: string) => {
    const target = pathOverride ?? activeWorkspacePath();
    if (!connected() || !target) {
      if (!target) clearGitState();
      return;
    }

    const token = ++gitRefreshToken;
    diffError.set(null);
    try {
      const statusRaw = await native.workspaceGitStatus(target);
      const parsedStatus = JSON.parse(statusRaw) as GitStatusSummary;
      const diffText = await native.workspaceGitDiff(target, diffStaged());
      const wtRaw = await native.workspaceWorktreeList(target);
      const wtList = JSON.parse(wtRaw) as WorktreeInfo[];
      if (token !== gitRefreshToken) return;
      batch(() => {
        diffTrustBlocked.set(false);
        gitStatus.set(parsedStatus);
        gitDiff.set(diffText);
        worktrees.set(wtList);
      });
    } catch (err) {
      if (token !== gitRefreshToken) return;
      if (isUntrustedError(err)) {
        batch(() => {
          diffTrustBlocked.set(true);
          gitStatus.set(null);
          gitDiff.set("");
          worktrees.set([]);
          diffError.set(t("store.untrustedGitGuard"));
        });
      } else {
        batch(() => {
          diffTrustBlocked.set(false);
          gitStatus.set(null);
          gitDiff.set("");
          worktrees.set([]);
          diffError.set(errorMessage(err));
        });
      }
    }
  };

  const runConnect = async (params: ConnectParams | undefined, forceDrain: boolean) => {
    if (connecting()) return;
    connecting.set(true);
    connectionError.set(null);
    protocolMismatch.set(null);
    lastConnectParams.set(params);
    const chosenHome = params?.home !== undefined ? params.home : homeOverride();
    const useMock = params?.mockEngine !== undefined ? params.mockEngine : mockMode();
    if (params?.home !== undefined) homeOverride.set(params.home);
    if (params?.mockEngine !== undefined) mockMode.set(params.mockEngine);

    const prevEpoch = daemonEpoch();
    try {
      const fn = forceDrain ? native.connectForceDrain.bind(native) : native.connect.bind(native);
      const raw = await fn(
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
        // The pages of MCP tools belong to the daemon that the app was connected to.
        if (hs.daemon_epoch !== prevEpoch) {
          mcpApps.forget();
          iui.forget();
        }
        daemonEpoch.set(hs.daemon_epoch);
        daemonEngine.set(hs.engine_default);
        connecting.set(false);
        protocolMismatch.set(null);
      });
      pushLog(`connected daemon epoch=${hs.daemon_epoch} engine=${hs.engine_default}`);
      if (hs.rust_missing) {
        pushLog("this daemon has no pi-rust program: new sessions run on the Python engine");
      }
      refreshEnvInfo(chosenHome);
      await Promise.all([
        refreshDaemonStatus(),
        refreshWorkspaces(),
        refreshSessions(),
        refreshSessionHistory(),
        refreshFullConfig(),
        refreshMcpServers(),
        refreshSkills(),
      ]);
      const liveIds = new Set(sessions().map((s) => s.session_id));
      if (prevEpoch && prevEpoch !== hs.daemon_epoch) {
        batch(() => {
          // The questions of the old daemon ended with it.
          pendingQuestions.set({});
          snapshots.update((prev) => {
            const next: Record<string, SessionStateSnapshot> = {};
            for (const [sid, snap] of Object.entries(prev)) {
              if (liveIds.has(sid)) next[sid] = snap;
            }
            return next;
          });
          olderMessages.update((prev) => {
            const next: Record<string, CommittedMessage[]> = {};
            for (const [sid, msgs] of Object.entries(prev)) {
              if (liveIds.has(sid)) next[sid] = msgs;
            }
            return next;
          });
          historyPageMeta.update((prev) => {
            const next: typeof prev = {};
            for (const [sid, meta] of Object.entries(prev)) {
              if (liveIds.has(sid)) next[sid] = meta;
            }
            return next;
          });
        });
      }
      const curSid = activeSessionId();
      if (curSid && liveIds.has(curSid)) {
        await reattachSession(curSid);
      } else if (curSid && !liveIds.has(curSid)) {
        const nextSid = sessions()[0]?.session_id ?? "";
        activeSessionId.set(nextSid);
        if (nextSid) {
          await reattachSession(nextSid);
        }
      }
      if (activeWorkspacePath()) {
        await refreshGitState(activeWorkspacePath());
      }
    } catch (err) {
      const msg = errorMessage(err);
      batch(() => {
        connected.set(false);
        connecting.set(false);
        connectionError.set(msg);
        if (isProtocolMismatchError(err)) {
          protocolMismatch.set(msg);
        }
      });
      pushLog(`connect failed: ${msg}`);
    }
  };

  const connectDaemon = async (params?: ConnectParams) => {
    await runConnect(params, false);
  };

  const forceDrainAndReconnect = async () => {
    await runConnect(lastConnectParams(), true);
  };

  const disconnectDaemon = () => {
    clearGitRefreshTimer();
    committedTranscripts.clear();
    native.disconnect();
    batch(() => {
      connected.set(false);
      daemonEpoch.set("");
      daemonEngine.set("");
      mcpApps.forget();
      iui.forget();
      daemonStatus.set(null);
      lastSteerStatus.set(null);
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
      if (normalizePathForCompare(activeWorkspacePath()) !== normalizePathForCompare(rec.path)) {
        clearGitState();
      }
      activeWorkspacePath.set(rec.path);
      pushLog(`registered workspace ${rec.path} (trusted=${rec.trusted})`);
      await Promise.all([refreshGitState(rec.path), refreshSkills(rec.path)]);
    } catch (err) {
      pushLog(`register workspace error: ${errorMessage(err)}`);
    }
  };

  const removeWorkspace = async (path: string) => {
    if (!connected()) return;
    try {
      await native.workspaceRemove(path);
      await refreshWorkspaces();
      if (normalizePathForCompare(activeWorkspacePath()) === normalizePathForCompare(path)) {
        const remaining = workspaces();
        const nextPath = remaining[0]?.path ?? "";
        clearGitState();
        activeWorkspacePath.set(nextPath);
        if (nextPath) {
          await refreshGitState(nextPath);
        }
      }
    } catch (err) {
      pushLog(`remove workspace error: ${errorMessage(err)}`);
    }
  };

  const selectWorkspace = async (path: string) => {
    if (normalizePathForCompare(activeWorkspacePath()) !== normalizePathForCompare(path)) {
      clearGitState();
    }
    activeWorkspacePath.set(path);
    await Promise.all([refreshGitState(path), refreshSkills(path)]);
  };

  const setWorkspaceTrust = async (path: string, trusted: boolean) => {
    if (!connected()) return;
    try {
      await native.workspaceTrustSet(path, trusted);
      await refreshWorkspaces();
      refreshEnvInfo();
      pushLog(`project trust updated: ${path} -> trusted=${trusted}`);
      if (normalizePathForCompare(activeWorkspacePath()) === normalizePathForCompare(path)) {
        await Promise.all([refreshGitState(path), refreshSkills(path)]);
      }
    } catch (err) {
      pushLog(`trust_set error: ${errorMessage(err)}`);
    }
  };

  const setDiffStaged = async (staged: boolean) => {
    if (diffStaged() === staged) return;
    diffStaged.set(staged);
    await refreshGitState();
  };

  const toggleDiffStaged = async () => {
    await setDiffStaged(!diffStaged());
  };

  const stageFiles = async (paths: string[]) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return;
    diffActionMessage.set(null);
    try {
      await native.workspaceStage(root, JSON.stringify(paths));
      diffActionMessage.set(t("store.stagedMsg", { scope: paths.length === 0 ? t("store.stagedAll") : paths.join(", ") }));
      await refreshGitState(root);
    } catch (err) {
      diffError.set(errorMessage(err));
    }
  };

  const unstageFiles = async (paths: string[]) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return;
    diffActionMessage.set(null);
    try {
      await native.workspaceUnstage(root, JSON.stringify(paths));
      diffActionMessage.set(t("store.unstagedMsg", { scope: paths.length === 0 ? t("store.unstagedAll") : paths.join(", ") }));
      await refreshGitState(root);
    } catch (err) {
      diffError.set(errorMessage(err));
    }
  };

  const revertFiles = async (files: string[], includeUntracked = false) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return false;
    const scopeDesc =
      files.length > 0 ? files.join(", ") : t("dialogs.revert.allFiles");
    const confirm = await AlertDialog.show({
      title: t("dialogs.revert.title"),
      description: t("dialogs.revert.description", {
        scope: scopeDesc,
        untracked: includeUntracked ? t("dialogs.revert.inclUntracked") : "",
      }),
      actions: [
        { id: "cancel", label: t("common.cancel"), role: "cancel" },
        { id: "revert", label: t("dialogs.revert.confirm"), role: "destructive" },
      ],
      closeOnEscape: true,
      closeOnBackdropPress: false,
    });
    if (confirm.action !== "revert") return false;
    diffActionMessage.set(null);
    try {
      await native.workspaceRevert(root, JSON.stringify(files), includeUntracked);
      diffActionMessage.set(t("store.revertedMsg", { scope: scopeDesc }));
      await refreshGitState(root);
      return true;
    } catch (err) {
      diffError.set(errorMessage(err));
      return false;
    }
  };

  const commitWorkspace = async (message: string) => {
    const root = activeWorkspacePath();
    const trimmed = message.trim();
    if (!connected() || !root || !trimmed) return null;
    diffActionMessage.set(null);
    try {
      const out = await native.workspaceCommit(root, trimmed);
      diffActionMessage.set(out.trim() || t("store.committedFallback"));
      await refreshGitState(root);
      return out;
    } catch (err) {
      diffError.set(errorMessage(err));
      return null;
    }
  };

  const pushWorkspace = async (remote?: string, branch?: string) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return null;
    diffActionMessage.set(null);
    try {
      const out = await native.workspacePush(root, remote ?? null, branch ?? null);
      diffActionMessage.set(out.trim() || t("store.pushedFallback"));
      await refreshGitState(root);
      return out;
    } catch (err) {
      diffError.set(errorMessage(err));
      return null;
    }
  };

  const createPullRequest = async (
    title: string,
    body?: string,
    base?: string,
    draft?: boolean,
  ) => {
    const root = activeWorkspacePath();
    const trimmed = title.trim();
    if (!connected() || !root || !trimmed) return null;
    diffActionMessage.set(null);
    diffPrResult.set(null);
    try {
      const raw = await native.workspaceCreatePr(
        root,
        trimmed,
        body ?? null,
        base ?? null,
        draft ?? false,
      );
      const resp = JSON.parse(raw) as WorkspaceCreatePrResponse;
      diffPrResult.set(resp);
      diffActionMessage.set(
        resp.url ? t("store.createdPrUrl", { url: resp.url }) : resp.output || t("store.createdPrFallback"),
      );
      return resp;
    } catch (err) {
      diffError.set(errorMessage(err));
      return null;
    }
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

  const mergeWorktree = async (branch: string) => {
    const root = activeWorkspacePath();
    if (!connected() || !root || !branch.trim()) return null;
    try {
      const out = await native.workspaceWorktreeMerge(root, branch.trim());
      diffActionMessage.set(out.trim() || t("store.mergedBranch", { branch }));
      await refreshGitState(root);
      return out;
    } catch (err) {
      diffError.set(errorMessage(err));
      return null;
    }
  };

  const removeWorktree = async (worktreePath: string, force = false) => {
    const root = activeWorkspacePath();
    if (!connected() || !root) return;
    const wt = worktrees().find(
      (w) => normalizePathForCompare(w.path) === normalizePathForCompare(worktreePath),
    );
    const branchNote = wt?.branch
      ? t("dialogs.removeWorktree.branchKept", { branch: wt.branch })
      : t("dialogs.removeWorktree.branchKeptGeneric");
    const confirm = await AlertDialog.show({
      title: t("dialogs.removeWorktree.title"),
      description: t("dialogs.removeWorktree.description", {
        path: worktreePath,
        force: force ? t("dialogs.removeWorktree.forceNote") : "",
        branchNote,
      }),
      actions: [
        { id: "cancel", label: t("common.cancel"), role: "cancel" },
        { id: "remove", label: t("dialogs.removeWorktree.confirm"), role: "destructive" },
      ],
      closeOnEscape: true,
      closeOnBackdropPress: false,
    });
    if (confirm.action !== "remove") return;
    try {
      await native.workspaceWorktreeRemove(root, worktreePath, force);
      pushLog(`removed worktree ${worktreePath}`);
      await refreshGitState(root);
    } catch (err) {
      pushLog(`worktree_remove error: ${errorMessage(err)}`);
    }
  };

  const listWorkspaceFiles = async (query?: string, limit = 30): Promise<string[]> => {
    const root = activeSnapshot()?.session_meta.cwd || activeWorkspacePath();
    if (!connected() || !root) return [];
    try {
      const raw = await native.workspaceListFiles(root, query ?? null, limit);
      return JSON.parse(raw) as string[];
    } catch {
      return [];
    }
  };

  const findRegisteredWorkspaceForPath = (path: string): WorkspaceRecord | null =>
    deepestWorkspaceFor(path, workspaces(), normalizePathForCompare);

  const syncActiveWorkspaceForPath = (path?: string | null) => {
    if (!path) return;
    const matched = findRegisteredWorkspaceForPath(path);
    if (!matched) return;
    if (normalizePathForCompare(activeWorkspacePath()) !== normalizePathForCompare(matched.path)) {
      clearGitState();
      activeWorkspacePath.set(matched.path);
      void Promise.all([refreshGitState(matched.path), refreshSkills(matched.path)]);
    }
  };

  const createSession = async (
    cwdOverride?: string,
    permissionMode: string | null = null,
    options?: { workspaceRoot?: string; worktreePath?: string },
  ) => {
    if (!connected()) {
      sessionError.set(t("store.connectBeforeSession"));
      return null;
    }
    if (pendingCreateSession) {
      return pendingCreateSession;
    }
    lastSteerStatus.set(null);
    sessionError.set(null);
    creatingSession.set(true);
    const activeWsPath = activeWorkspacePath();
    const cwd = cwdOverride ?? (activeWsPath || ZycodeEnv.currentDir());
    const matchedWs = findRegisteredWorkspaceForPath(cwd);
    const workspaceRoot =
      options?.workspaceRoot ??
      (!cwdOverride && activeWsPath ? activeWsPath : (matchedWs?.path ?? undefined));
    // The daemon reads the trust of the folder of the session, so a worktree has its own.
    if (
      permissionMode === null &&
      configSummary()?.permission === "always-approve" &&
      !workspaceTrustedAt(cwd)
    ) {
      permissionMode = "ask";
      pushLog(
        "default always-approve not used: the workspace has no Project Trust; session starts in ask",
      );
    }
    const task = (async () => {
      try {
        const raw =
          workspaceRoot || options?.worktreePath
            ? await native.createSessionExt(
                cwd,
                null,
                mockMode() ? "mock" : null,
                permissionMode,
                workspaceRoot ?? null,
                options?.worktreePath ?? null,
              )
            : await native.createSession(
                cwd,
                null,
                mockMode() ? "mock" : null,
                permissionMode,
              );
        const created = JSON.parse(raw) as CreateSessionResponse;
        if (workspaceRoot) {
          syncActiveWorkspaceForPath(workspaceRoot);
        }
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

  const createSessionInWorkspace = async (workspacePath: string) => {
    await selectWorkspace(workspacePath);
    return createSession(workspacePath, null, {
      workspaceRoot: workspacePath,
    });
  };

  const createSessionInWorktree = async (worktreePath: string) => {
    const root = activeWorkspacePath();
    return createSession(worktreePath, null, {
      workspaceRoot: root || undefined,
      worktreePath,
    });
  };

  const closeSession = async (sessionId: string) => {
    if (!connected() || !sessionId) return false;
    try {
      const ok = await native.closeSession(sessionId);
      committedTranscripts.delete(sessionId);
      mcpApps.forget(sessionId);
      iui.forget(sessionId);
      await Promise.all([refreshSessions(), refreshDaemonStatus(), refreshSessionHistory()]);
      lastSteerStatus.set(null);
      batch(() => {
        snapshots.update((prev) => {
          const next = { ...prev };
          delete next[sessionId];
          return next;
        });
        olderMessages.update((prev) => {
          const next = { ...prev };
          delete next[sessionId];
          return next;
        });
        if (activeSessionId() === sessionId) {
          activeSessionId.set(sessions()[0]?.session_id ?? "");
        }
      });
      if (activeSessionId()) {
        await reattachSession(activeSessionId());
      }
      return ok;
    } catch (err) {
      sessionError.set(errorMessage(err));
      return false;
    }
  };

  const deleteSession = async (sessionId: string) => {
    if (!connected() || !sessionId) return false;
    const confirm = await AlertDialog.show({
      title: t("dialogs.deleteSession.title"),
      description: t("dialogs.deleteSession.description", { id: sessionId.slice(0, 12) }),
      actions: [
        { id: "cancel", label: t("common.cancel"), role: "cancel" },
        { id: "delete", label: t("dialogs.deleteSession.confirm"), role: "destructive" },
      ],
      closeOnEscape: true,
      closeOnBackdropPress: false,
    });
    if (confirm.action !== "delete") return false;
    try {
      const ok = await native.deleteSession(sessionId);
      committedTranscripts.delete(sessionId);
      iui.forget(sessionId);
      lastSteerStatus.set(null);
      await Promise.all([refreshSessions(), refreshSessionHistory(), refreshDaemonStatus()]);
      batch(() => {
        snapshots.update((prev) => {
          const next = { ...prev };
          delete next[sessionId];
          return next;
        });
        olderMessages.update((prev) => {
          const next = { ...prev };
          delete next[sessionId];
          return next;
        });
        if (activeSessionId() === sessionId) {
          activeSessionId.set(sessions()[0]?.session_id ?? "");
        }
      });
      return ok;
    } catch (err) {
      sessionError.set(errorMessage(err));
      return false;
    }
  };

  const openHistorySession = async (item: PersistedSessionSummary) => {
    if (!connected()) {
      sessionError.set(t("store.connectBeforeHistory"));
      return null;
    }
    if (loadingSessionId() === item.session_id) {
      return item.session_id;
    }
    lastSteerStatus.set(null);
    sessionError.set(null);
    loadingSessionId.set(item.session_id);
    try {
      const raw = await native.loadSession(item.session_id, item.cwd, null);
      const loaded = JSON.parse(raw) as LoadSessionResponse;
      if (!loaded.already_open) {
        iui.forget(loaded.session_id);
      }
      syncActiveWorkspaceForPath(item.cwd);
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
    lastSteerStatus.set(null);
    activeSessionId.set(sessionId);
    const meta =
      sessions().find((s) => s.session_id === sessionId) ?? snapshots()[sessionId]?.session_meta;
    syncActiveWorkspaceForPath(meta?.workspace_root || meta?.cwd);
    await reattachSession(sessionId);
    const attachedMeta = snapshots()[sessionId]?.session_meta;
    syncActiveWorkspaceForPath(attachedMeta?.workspace_root || attachedMeta?.cwd);
  };

  const loadEarlierHistory = async (limit = 100) => {
    const sid = activeSessionId();
    const snap = activeSnapshot();
    if (!connected() || !sid || !snap || loadingEarlier()) return;
    const meta = historyPageMeta()[sid];
    const beforeIndex = meta ? meta.startIndex : (snap.history_start_index ?? 0);
    if (beforeIndex <= 0) return;
    loadingEarlier.set(true);
    try {
      const raw = await native.historyPage(sid, beforeIndex, limit);
      const page = JSON.parse(raw) as HistoryPageResponse;
      batch(() => {
        olderMessages.update((prev) => {
          const existing = prev[sid] ?? [];
          const seen = new Set(existing.map((m) => m.id));
          const fresh = page.messages.filter((m) => !seen.has(m.id));
          return { ...prev, [sid]: [...fresh, ...existing] };
        });
        historyPageMeta.update((prev) => ({
          ...prev,
          [sid]: {
            startIndex: page.start_index,
            hasMore: page.has_more,
            total: page.total_messages,
          },
        }));
      });
    } catch (err) {
      sessionError.set(errorMessage(err));
    } finally {
      loadingEarlier.set(false);
    }
  };

  const compactActiveSession = async (instructions?: string) => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    sessionError.set(null);
    try {
      const stopReason = await native.compactSession(sid, instructions ?? null);
      pushLog(`compact finished (${sid}): ${stopReason}`);
      await refreshDaemonStatus();
    } catch (err) {
      sessionError.set(errorMessage(err));
    }
  };

  const setActiveModel = async (modelId: string) => {
    const sid = activeSessionId();
    if (!connected() || !sid || !modelId.trim()) return;
    sessionError.set(null);
    try {
      const applied = await native.setModel(sid, modelId);
      await reattachSession(sid);
      await refreshSessions();
      pushLog(`model -> ${applied}`);
    } catch (err) {
      sessionError.set(errorMessage(err));
    }
  };

  /**
   * Shows the detailed usage card of the active session (`/context`, `/context exact`, or a
   * press on the context meter). The daemon forwards it to the agent (ACP X13).
   */
  const showContext = async (count: CountMode = "local") => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    contextCard.set({ sessionId: sid, count, loading: true });
    let state: ContextCardState;
    try {
      const raw = await native.sessionContext(sid, count === "provider" ? "provider" : null);
      const parsed = parseContextBreakdown(JSON.parse(raw) as unknown);
      state = parsed
        ? { sessionId: sid, count, loading: false, card: buildContextCard(parsed, count) }
        : {
            sessionId: sid,
            count,
            loading: false,
            notice: t("context.unreadable"),
          };
    } catch (err) {
      const msg = errorMessage(err);
      state = {
        sessionId: sid,
        count,
        loading: false,
        notice: msg.includes("[code=-32601 ")
          ? t("context.unsupported")
          : t("context.readFailed", { error: msg }),
      };
    }
    // A later request, or a close, wins.
    const current = contextCard();
    if (current && current.sessionId === sid && current.count === count && current.loading) {
      contextCard.set(state);
    }
  };

  const closeContextCard = () => contextCard.set(null);

  let activeBtwId: string | null = null;

  const askBtw = async (question: string) => {
    const trimmed = question.trim();
    const sid = activeSessionId();
    if (!trimmed || !sid || !connected() || btwBusy()) return;

    const btwId = nextClientId("btw");
    activeBtwId = btwId;
    const priorHistory = btwTurns()
      .filter((t) => t.status === "done")
      .flatMap((t) => [
        { role: "user", content: t.question },
        { role: "assistant", content: t.answer },
      ]);

    chatSwarmPanelOpen.set(false);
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
      activeBtwId = null;
      btwBusy.set(false);
    }
  };

  const cancelBtw = async () => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    try {
      await native.cancelBtw(sid, activeBtwId);
      btwBusy.set(false);
    } catch (err) {
      pushLog(`btw cancel error: ${errorMessage(err)}`);
    }
  };

  const sendPromptOrSteer = async (rawText: string, attachments: PromptAttachment[] = []) => {
    const trimmed = rawText.trim();
    if (!trimmed && attachments.length === 0) return;

    const agentHasAvatar = (snapshots()[activeSessionId() ?? ""]?.session_meta.commands ?? []).some(
      (c) => c.name.replace(/^\//, "") === "avatar",
    );
    if (attachments.length === 0 && !agentHasAvatar) {
      const avatarIntent = parseChatAvatarIntent(trimmed);
      if (avatarIntent) {
        openAvatarStudio(avatarIntent);
        return;
      }
    }

    if (!connected()) return;

    if (trimmed.startsWith("/btw ") && attachments.length === 0) {
      await askBtw(trimmed.slice(5));
      return;
    }

    const contextCommand = /^\/context(?:\s+([\s\S]*))?$/.exec(trimmed);
    // An agent command of the same name wins.
    const agentHasContext = (snapshots()[activeSessionId() ?? ""]?.session_meta.commands ?? []).some(
      (c) => c.name.replace(/^\//, "") === "context",
    );
    if (contextCommand && attachments.length === 0 && !agentHasContext) {
      const mode = parseContextArgument(contextCommand[1] ?? "");
      if (typeof mode === "string") {
        await showContext(mode);
      } else {
        const sid = activeSessionId();
        if (sid) contextCard.set({ sessionId: sid, count: "local", loading: false, notice: mode.error });
      }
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
        const raw =
          attachments.length > 0
            ? await native.steerWithAttachments(sid, steerId, trimmed, JSON.stringify(attachments))
            : await native.steer(sid, steerId, trimmed);
        const resp = JSON.parse(raw) as SteerResponse;
        if (resp.queued) {
          lastSteerStatus.set(t("store.steerQueued", { id: resp.steer_id }));
          pushLog(`steer ${steerId}: queued=true`);
          return;
        }
        if (resp.reason === "idle") {
          pushLog(`steer ${steerId}: session became idle; submitting as prompt`);
        } else {
          lastSteerStatus.set(t("store.steerRejected", { reason: resp.reason ?? "unknown" }));
          pushLog(`steer ${steerId}: queued=false reason=${resp.reason ?? "none"}`);
          return;
        }
      } catch (err) {
        lastSteerStatus.set(t("store.steerError", { error: errorMessage(err) }));
        return;
      }
    }

    lastSteerStatus.set(null);
    sessionError.set(null);
    void (async () => {
      try {
        const stopReason =
          attachments.length > 0
            ? await native.promptWithAttachments(sid, trimmed, JSON.stringify(attachments))
            : await native.prompt(sid, trimmed);
        pushLog(`turn finished (${sid}): ${stopReason}`);
        await Promise.all([refreshDaemonStatus(), refreshSessionHistory()]);
      } catch (err) {
        const msg = errorMessage(err);
        sessionError.set(msg);
        pushLog(`prompt error (${sid}): ${msg}`);
      }
    })();
  };

  const cancelTurnForSession = async (sessionId: string) => {
    if (!sessionId || !connected()) return;
    try {
      await native.cancel(sessionId);
      pushLog(`cancelled turn for ${sessionId}`);
    } catch (err) {
      pushLog(`cancel error: ${errorMessage(err)}`);
    }
  };

  const cancelActiveTurn = async () => {
    await cancelTurnForSession(activeSessionId());
  };

  const runSwarmJob = async (job: string): Promise<boolean> => {
    const trimmed = job.trim();
    if (!trimmed || !connected()) return false;
    const active = activeSnapshot();
    if (active?.session_meta.status === "busy") return false;
    await sendPromptOrSteer(`/swarm ${trimmed}`);
    return true;
  };

  const sendSwarmMode = async (on: boolean): Promise<boolean> => {
    if (!connected()) return false;
    const active = activeSnapshot();
    if (active?.session_meta.status === "busy") return false;
    await sendPromptOrSteer(on ? "/swarm on" : "/swarm off");
    return true;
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
      if (
        toolName === "project_trust" &&
        (decision === "allow_always" || decision === ("trust-project" as string))
      ) {
        await refreshWorkspaces();
        if (activeWorkspacePath() && workspaceTrustedAt(activeWorkspacePath())) {
          await Promise.all([refreshGitState(), refreshSkills()]);
        }
      }
      return resp;
    } catch (err) {
      pushLog(`approval respond error: ${errorMessage(err)}`);
      return null;
    }
  };

  const openActiveWorkspaceInIde = (ide?: string, file?: string, line?: number) => {
    const target = activeWorkspacePath() || ZycodeEnv.currentDir();
    if (connected()) {
      void (async () => {
        try {
          await native.handoffOpen(target, "ide", ide ?? "code", file ?? null, line ?? null);
          const msg = t("store.handoffOpened", { target: file ?? target, ide: ide ?? "IDE" });
          handoffMessage.set(msg);
          pushLog(`handoff: ${msg}`);
        } catch (err) {
          handoffMessage.set(errorMessage(err));
        }
      })();
      return;
    }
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

  const openActiveWorkspaceTerminal = async () => {
    const target = activeWorkspacePath() || ZycodeEnv.currentDir();
    if (!connected()) {
      handoffMessage.set(t("store.connectBeforeTerminal"));
      return false;
    }
    try {
      const opened = await native.handoffOpen(target, "terminal", null, null, null);
      handoffMessage.set(
        opened ? t("store.terminalOpened", { target }) : t("store.terminalMissing", { target }),
      );
      return opened;
    } catch (err) {
      handoffMessage.set(errorMessage(err));
      return false;
    }
  };

  const copyTextToClipboard = async (text: string): Promise<boolean> => {
    try {
      const status = await Clipboard.writeText(text);
      if (status === "written" || status === "requested") {
        return true;
      }
    } catch {
      // Fallback to native helper on headless or unsupported test hosts.
    }
    try {
      return ZycodeEnv.copyToClipboard(text);
    } catch {
      return false;
    }
  };

  const readImageAttachment = (filePath: string): PromptAttachment => {
    return JSON.parse(ZycodeEnv.readImageFileBase64(filePath)) as PromptAttachment;
  };

  const pickImageAttachments = async (): Promise<{
    available: boolean;
    attachments: PromptAttachment[];
    errors: string[];
  }> => {
    try {
      const pickFn = (ZycodeEnv as { pickImageFiles?: () => Promise<string> }).pickImageFiles;
      if (typeof pickFn !== "function") {
        return { available: false, attachments: [], errors: [] };
      }
      const raw = await pickFn();
      const parsed = JSON.parse(raw) as
        | PromptAttachment[]
        | { attachments?: PromptAttachment[]; errors?: string[] };
      if (Array.isArray(parsed)) {
        return { available: true, attachments: parsed, errors: [] };
      }
      return {
        available: true,
        attachments: Array.isArray(parsed.attachments) ? parsed.attachments : [],
        errors: Array.isArray(parsed.errors) ? parsed.errors : [],
      };
    } catch (err) {
      const msg = errorMessage(err);
      if (msg.includes("file dialog unavailable")) {
        return { available: false, attachments: [], errors: [] };
      }
      return { available: true, attachments: [], errors: [msg] };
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

  const activeCommittedMessages = (): CommittedMessage[] => {
    const sid = activeSessionId();
    const snap = activeSnapshot();
    if (!sid || !snap) return [];
    const older = olderMessages()[sid] ?? [];
    if (older.length === 0) return snap.committed_messages;
    const seen = new Set(older.map((m) => m.id));
    return [...older, ...snap.committed_messages.filter((m) => !seen.has(m.id))];
  };

  const activeHasMoreHistory = (): boolean => {
    const sid = activeSessionId();
    const snap = activeSnapshot();
    if (!sid || !snap) return false;
    const meta = historyPageMeta()[sid];
    if (meta) return meta.hasMore;
    return Boolean(snap.has_more_history);
  };

  const normalizePathForCompare = (p: string): string =>
    normalizePathForPlatform(p, platform.os);

  const workspaceTrustedAt = (cwd: string): boolean => {
    if (!cwd) return false;
    const target = normalizePathForCompare(cwd);
    const matched = workspaces().find((w) => normalizePathForCompare(w.path) === target);
    return matched?.trusted === true;
  };

  const activeSessionWorkspaceTrusted = (): boolean =>
    workspaceTrustedAt(activeSnapshot()?.session_meta.cwd || activeWorkspacePath());

  const activeWorkspace = (): WorkspaceRecord | null => {
    const target = normalizePathForCompare(activeWorkspacePath());
    return workspaces().find((w) => normalizePathForCompare(w.path) === target) ?? null;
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

  /** The agent's open form questions of all sessions, oldest first. */
  const allPendingQuestions = (): PendingQuestion[] => {
    // A deleted session has no snapshot any more. Its questions wait for nobody.
    const map = snapshots();
    const out = Object.entries(pendingQuestions()).flatMap(([sid, list]) => (map[sid] ? list : []));
    out.sort((a, b) => a.requested_at_ms - b.requested_at_ms);
    return out;
  };

  /** Show the chat that holds a question: the given one, or the oldest when it is not open. */
  const openPendingQuestion = (requestId?: string) => {
    const open = allPendingQuestions();
    const question = open.find((q) => q.request_id === requestId) ?? open[0];
    if (!question) return;
    setupWizardOpen.set(false);
    activeTab.set("chat");
    if (activeSessionId() !== question.session_id) void selectSession(question.session_id);
  };

  const pendingApprovalCountForSession = (sessionId: string): number =>
    snapshots()[sessionId]?.pending_approvals.length ?? 0;

  const swarmRunViewCache: SwarmRunViewCache = new WeakMap();
  let prevAllSwarmRuns: SwarmRunView[] = [];
  const allSwarmRuns = computed<SwarmRunView[]>(() => {
    const next = collectSwarmRuns(
      snapshots(),
      olderMessages(),
      sessions(),
      historySessions(),
      activeSessionId(),
      swarmRunViewCache,
    );
    if (sameSwarmRunList(prevAllSwarmRuns, next)) {
      return prevAllSwarmRuns;
    }
    prevAllSwarmRuns = next;
    return next;
  });

  let prevRunningSwarmRuns: SwarmRunView[] = [];
  const runningSwarmRuns = computed<SwarmRunView[]>(() => {
    const next = allSwarmRuns().filter((r) => r.status === "running");
    if (sameSwarmRunList(prevRunningSwarmRuns, next)) {
      return prevRunningSwarmRuns;
    }
    prevRunningSwarmRuns = next;
    return next;
  });

  let prevActiveSessionSwarmRuns: SwarmRunView[] = [];
  const activeSessionSwarmRuns = computed<SwarmRunView[]>(() => {
    const sid = activeSessionId();
    const next = sid ? allSwarmRuns().filter((r) => r.sessionId === sid) : [];
    if (sameSwarmRunList(prevActiveSessionSwarmRuns, next)) {
      return prevActiveSessionSwarmRuns;
    }
    prevActiveSessionSwarmRuns = next;
    return next;
  });

  const openSwarmBoard = (sessionId?: string, toolCallId?: string) => {
    setupWizardOpen.set(false);
    if (sessionId && toolCallId) {
      selectedSwarmRunId.set(`${sessionId}:${toolCallId}`);
    }
    activeTab.set("swarm");
  };

  const openChatSwarmPanel = (sessionId?: string, toolCallId?: string) => {
    setupWizardOpen.set(false);
    if (sessionId && toolCallId) {
      selectedSwarmRunId.set(`${sessionId}:${toolCallId}`);
    }
    btwOpen.set(false);
    chatSwarmPanelOpen.set(true);
    activeTab.set("chat");
  };

  const toggleChatSwarmPanel = () => {
    const next = !chatSwarmPanelOpen();
    if (next) {
      btwOpen.set(false);
    }
    chatSwarmPanelOpen.set(next);
  };

  const migrateLegacyHome = async (force = false) => {
    setupError.set(null);
    setupMessage.set(null);
    const wasConnected = connected();
    try {
      if (wasConnected) {
        await native.shutdownForAppExit(true);
        batch(() => {
          connected.set(false);
          daemonEpoch.set("");
          daemonEngine.set("");
          mcpApps.forget(); iui.forget();
          daemonStatus.set(null);
        });
      }
      const raw = ZycodeEnv.migrateLegacyHome(null, force);
      const report = JSON.parse(raw) as HomeMigrationReport;
      homeOverride.set("");
      refreshEnvInfo("");
      const summary = t("store.migratedSummary", {
        copied: report.copied.length,
        source: report.source,
        target: report.target,
        skipped: report.skipped_existing.length,
      });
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
      const apiKeyTrimmed = (req.api_key ?? "").trim();
      const raw = ZycodeEnv.saveInitialConfig(
        JSON.stringify(
          connected() && apiKeyTrimmed ? { ...req, api_key: null } : req,
        ),
        homeOverride() || null,
      );
      const saved = JSON.parse(raw) as InitialConfigResult;
      let storedViaDaemon = false;
      if (connected() && apiKeyTrimmed && req.api_key_env.trim()) {
        await native.configSecretSet(req.api_key_env.trim(), apiKeyTrimmed);
        storedViaDaemon = true;
      }
      refreshEnvInfo();
      if (connected()) {
        await refreshFullConfig();
      }
      const summary = t("store.savedInitialConfig", {
        path: saved.config_path,
        creds: saved.wrote_api_key || storedViaDaemon ? t("store.savedInitialCreds") : "",
      });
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

  const updateAgentConfig = async (patch: AgentConfigUpdateRequest) => {
    if (!connected()) return null;
    configActionError.set(null);
    configActionMessage.set(null);
    try {
      const raw = await native.configUpdate(JSON.stringify(patch));
      const updated = JSON.parse(raw) as AgentConfigDocument;
      fullConfig.set(updated);
      skillsConfig.set(updated.skills);
      refreshEnvInfo();
      await refreshFullConfig();
      configActionMessage.set(t("store.updatedConfig", { path: updated.config_path }));
      return updated;
    } catch (err) {
      configActionError.set(errorMessage(err));
      return null;
    }
  };

  const setSecret = async (envName: string, value: string) => {
    if (!connected()) return false;
    configActionError.set(null);
    configActionMessage.set(null);
    try {
      const raw = await native.configSecretSet(envName, value);
      const parsed = JSON.parse(raw) as { env_name: string; backend: string };
      refreshEnvInfo();
      await refreshFullConfig();
      configActionMessage.set(t("store.storedSecret", { env: parsed.env_name, backend: parsed.backend }));
      return true;
    } catch (err) {
      configActionError.set(errorMessage(err));
      return false;
    }
  };

  const deleteSecret = async (envName: string) => {
    if (!connected()) return false;
    configActionError.set(null);
    configActionMessage.set(null);
    try {
      await native.configSecretDelete(envName);
      refreshEnvInfo();
      await refreshFullConfig();
      configActionMessage.set(t("store.deletedSecret", { env: envName }));
      return true;
    } catch (err) {
      configActionError.set(errorMessage(err));
      return false;
    }
  };

  const saveMcpServers = async (servers: McpServerConfig[]) => {
    if (!connected()) return null;
    configActionError.set(null);
    configActionMessage.set(null);
    try {
      const raw = await native.configMcpSave(JSON.stringify(servers));
      const saved = JSON.parse(raw) as McpServerConfig[];
      mcpServers.set(saved);
      await refreshFullConfig();
      configActionMessage.set(t("store.savedMcp", { count: saved.length }));
      return saved;
    } catch (err) {
      configActionError.set(errorMessage(err));
      return null;
    }
  };

  const updateSkillsConfig = async (nextSkills: SkillsConfigSummary) => {
    if (!connected()) return null;
    configActionError.set(null);
    configActionMessage.set(null);
    try {
      const raw = await native.configSkillsUpdate(JSON.stringify(nextSkills));
      const saved = JSON.parse(raw) as SkillsConfigSummary;
      skillsConfig.set(saved);
      refreshEnvInfo();
      await Promise.all([refreshFullConfig(), refreshSkills()]);
      configActionMessage.set(t("store.savedSkills"));
      return saved;
    } catch (err) {
      configActionError.set(errorMessage(err));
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
      const summary = t("store.savedComputerUse", { path: saved.config_path });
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

  const pendingPermissionMode = signal<{
    sessionId: string;
    mode: string;
    token: number;
  } | null>(null);
  let permissionModeToken = 0;

  const activePermissionMode = computed<string>(() => {
    const sid = activeSessionId();
    const pending = pendingPermissionMode();
    if (pending && pending.sessionId === sid) return pending.mode;
    return activeSnapshot()?.session_meta.permission_mode ?? configSummary()?.permission ?? "ask";
  });

  const setActivePermissionMode = async (mode: string) => {
    const sid = activeSessionId();
    if (!connected() || !sid) return;
    if (activePermissionMode() === mode && !pendingPermissionMode()) return;
    if (mode === "always-approve") {
      if (!activeSessionWorkspaceTrusted()) {
        const msg = t("store.alwaysApproveUntrusted");
        sessionError.set(msg);
        pushLog(`set_permission_mode blocked: ${msg}`);
        return;
      }
      const confirm = await AlertDialog.show({
        title: t("dialogs.enableAlwaysApprove.title"),
        description: t("dialogs.enableAlwaysApprove.description"),
        actions: [
          { id: "cancel", label: t("common.cancel"), role: "cancel" },
          { id: "enable", label: t("dialogs.enableAlwaysApprove.confirm"), role: "destructive" },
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
    const token = ++permissionModeToken;
    pendingPermissionMode.set({ sessionId: sid, mode, token });
    sessionError.set(null);
    try {
      const applied = await native.setPermissionMode(sid, mode);
      if (permissionModeToken !== token) return;
      await reattachSession(sid);
      await refreshSessions();
      if (permissionModeToken === token) {
        pendingPermissionMode.set(null);
      }
      pushLog(`permission mode -> ${applied}`);
    } catch (err) {
      if (permissionModeToken === token) {
        pendingPermissionMode.set(null);
        const msg = errorMessage(err);
        sessionError.set(msg);
        pushLog(`set_permission_mode error: ${msg}`);
      }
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

  const shutdownDaemonForAppExit = async (force = false) => {
    clearGitRefreshTimer();
    try {
      const drained = await native.shutdownForAppExit(force);
      batch(() => {
        connected.set(false);
        daemonEpoch.set("");
        daemonEngine.set("");
        mcpApps.forget(); iui.forget();
        daemonStatus.set(null);
        lastSteerStatus.set(null);
      });
      return drained;
    } catch {
      return false;
    }
  };

  /** Stops zycode-daemon before the app installs an update (see `updater.ts`). */
  const stopDaemonForUpdate = async (force: boolean): Promise<DaemonStopOutcome> => {
    clearGitRefreshTimer();
    const raw = await native.stopDaemonForUpdate(homeOverride() || null, force);
    const outcome = JSON.parse(raw) as DaemonStopOutcome;
    pushLog(
      `stop daemon for update: drained=${outcome.drained} exited=${outcome.exited} active_turns=${outcome.active_turns} pending_approvals=${outcome.pending_approvals}`,
    );
    if (outcome.drained) {
      batch(() => {
        connected.set(false);
        daemonEpoch.set("");
        daemonEngine.set("");
        mcpApps.forget(); iui.forget();
        daemonStatus.set(null);
        lastSteerStatus.set(null);
      });
    }
    return outcome;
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

  void Storage.getItem("zycode.colorScheme")
    .then((saved) => {
      if (saved === "light" || saved === "dark" || saved === "system") {
        colorSchemePref.set(saved);
        setColorScheme(saved);
      }
    })
    .catch(() => {});

  const setAppLocale = (pref: LocalePref) => {
    localePref.set(pref);
    applyLocalePref(pref);
    void Storage.setItem(LOCALE_STORAGE_KEY, pref).catch(() => {});
  };

  void Storage.getItem(LOCALE_STORAGE_KEY)
    .then((saved) => {
      if (isLocalePref(saved)) {
        localePref.set(saved);
        if (saved !== "system") {
          applyLocalePref(saved);
        }
      }
    })
    .catch(() => {});

  const setMinimizeToTray = (enabled: boolean) => {
    minimizeToTray.set(enabled);
    void Storage.setItem(MINIMIZE_TO_TRAY_STORAGE_KEY, enabled ? "true" : "false").catch(() => {});
  };

  const refreshTrayAvailable = (): boolean => {
    const available = probeSystemTrayAvailable();
    trayAvailable.set(available);
    return available;
  };

  const markTrayHideNotified = () => {
    trayHideNotified.set(true);
    void Storage.setItem(TRAY_HIDE_NOTIFIED_STORAGE_KEY, "true").catch(() => {});
  };

  void Storage.getItem(MINIMIZE_TO_TRAY_STORAGE_KEY)
    .then((saved) => {
      if (saved === "true") {
        minimizeToTray.set(true);
      } else if (saved === "false") {
        minimizeToTray.set(false);
      }
    })
    .catch(() => {});

  void Storage.getItem(TRAY_HIDE_NOTIFIED_STORAGE_KEY)
    .then((saved) => {
      if (saved === "true") {
        trayHideNotified.set(true);
      }
    })
    .catch(() => {});

  const setSidebarCollapsed = (collapsed: boolean) => {
    sidebarCollapsed.set(collapsed);
    void Storage.setItem(SIDEBAR_COLLAPSED_KEY, collapsed ? "true" : "false").catch(() => {});
  };

  const toggleSidebar = () => {
    setSidebarCollapsed(!sidebarCollapsed());
  };

  let sidebarWidthTimer: ReturnType<typeof setTimeout> | null = null;
  const setSidebarWidth = (width: number) => {
    const clamped = Math.max(MIN_SIDEBAR_WIDTH, Math.min(MAX_SIDEBAR_WIDTH, Math.round(width)));
    sidebarWidth.set(clamped);
    if (sidebarWidthTimer !== null) {
      clearTimeout(sidebarWidthTimer);
    }
    sidebarWidthTimer = setTimeout(() => {
      sidebarWidthTimer = null;
      void Storage.setItem(SIDEBAR_WIDTH_KEY, String(clamped)).catch(() => {});
    }, 200);
  };

  void Storage.getItem(SIDEBAR_COLLAPSED_KEY)
    .then((saved) => {
      if (saved === "true") {
        sidebarCollapsed.set(true);
      } else if (saved === "false") {
        sidebarCollapsed.set(false);
      }
    })
    .catch(() => {});

  void Storage.getItem(SIDEBAR_WIDTH_KEY)
    .then((saved) => {
      if (!saved) return;
      const parsed = Number(saved);
      if (Number.isFinite(parsed) && parsed > 0) {
        sidebarWidth.set(
          Math.max(MIN_SIDEBAR_WIDTH, Math.min(MAX_SIDEBAR_WIDTH, Math.round(parsed))),
        );
      }
    })
    .catch(() => {});

  refreshEnvInfo();

  return {
    activeTab,
    commandPaletteOpen,
    commandPaletteComposing,
    activeMenu,
    btwComposing,
    sidebarCollapsed,
    sidebarWidth,
    setSidebarCollapsed,
    toggleSidebar,
    setSidebarWidth,
    connected,
    connecting,
    connectionError,
    protocolMismatch,
    daemonEpoch,
    daemonEngine,
    daemonStatus,
    homeOverride,
    mockMode,
    pythonAvailable,
    homeInfo,
    configSummary,
    avatarConfig,
    avatarFaces,
    avatarProvider,
    avatarMediaVersion,
    avatarStudioOpen,
    avatarStudioTab,
    avatarStudioPrompt,
    avatarStudioEditMode,
    avatarStudioAutoGenerate,
    avatarStudioRequestSeq,
    refreshAvatarState,
    saveAvatarConfig,
    selectAvatarId,
    deleteAvatarFace,
    resolveAvatarMedia,
    importAvatarMedia,
    pickAvatarMedia,
    generateAvatarCandidates,
    adoptAvatarCandidate,
    generateAvatarMoodPoses,
    openAvatarStudio,
    closeAvatarStudio,
    fullConfig,
    secretStatuses,
    mcpServers,
    skillsList,
    skillsConfig,
    configActionMessage,
    configActionError,
    workspaces,
    activeWorkspacePath,
    normalizePathForCompare,
    activeWorkspace,
    activeSessionWorkspaceTrusted,
    worktrees,
    gitStatus,
    gitDiff,
    diffStaged,
    diffTrustBlocked,
    diffError,
    diffActionMessage,
    diffPrResult,
    sessions,
    historySessions,
    activeSessionId,
    snapshots,
    ingestSnapshot,
    loadingEarlier,
    creatingSession,
    loadingSessionId,
    activeSnapshot,
    activeCommittedMessages,
    activeHasMoreHistory,
    allPendingApprovals,
    allPendingQuestions,
    openPendingQuestion,
    pendingApprovalCountForSession,
    resolvedApprovals,
    btwOpen,
    btwTurns,
    btwBusy,
    contextCard,
    showContext,
    closeContextCard,
    selectedSwarmRunId,
    chatSwarmPanelOpen,
    swarmSideWidth,
    allSwarmRuns,
    runningSwarmRuns,
    activeSessionSwarmRuns,
    openSwarmBoard,
    openChatSwarmPanel,
    toggleChatSwarmPanel,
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
    mcpApps,
    iui,
    minimizeToTray,
    setMinimizeToTray,
    trayAvailable,
    refreshTrayAvailable,
    trayHideNotified,
    markTrayHideNotified,
    colorSchemePref,
    setAppearance,
    localePref,
    setAppLocale,
    refreshEnvInfo,
    refreshFullConfig,
    updateAgentConfig,
    setSecret,
    deleteSecret,
    refreshMcpServers,
    saveMcpServers,
    refreshSkills,
    updateSkillsConfig,
    connectDaemon,
    forceDrainAndReconnect,
    disconnectDaemon,
    refreshDaemonStatus,
    drainAndRestartDaemon,
    remoteAccess,
    shutdownDaemonForAppExit,
    stopDaemonForUpdate,
    shutdownDaemonSync,
    migrateLegacyHome,
    saveInitialConfig,
    saveComputerUseConfig,
    activePermissionMode,
    setActivePermissionMode,
    setActiveThinkingLevel,
    setActiveModel,
    registerWorkspace,
    removeWorkspace,
    selectWorkspace,
    setWorkspaceTrust,
    refreshGitState,
    setDiffStaged,
    toggleDiffStaged,
    stageFiles,
    unstageFiles,
    revertFiles,
    commitWorkspace,
    pushWorkspace,
    createPullRequest,
    createWorktree,
    mergeWorktree,
    removeWorktree,
    listWorkspaceFiles,
    createSession,
    createSessionInWorkspace,
    createSessionInWorktree,
    closeSession,
    deleteSession,
    refreshSessionHistory,
    openHistorySession,
    selectSession,
    loadEarlierHistory,
    compactActiveSession,
    sendPromptOrSteer,
    cancelTurnForSession,
    cancelActiveTurn,
    runSwarmJob,
    sendSwarmMode,
    askBtw,
    cancelBtw,
    respondApproval,
    pendingQuestions,
    activeQuestions,
    respondQuestion,
    openActiveWorkspaceInIde,
    openActiveWorkspaceTerminal,
    copyTextToClipboard,
    readImageAttachment,
    pickImageAttachments,
    bootstrapSandboxDemo,
    bootstrapPythonSandbox,
  };
}

export type AdeStore = ReturnType<typeof createAdeStore>;

import { appInfo, computed, Scroll, signal, Storage, Text, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import { ThemedInput } from "./ThemedInput";
import { groupHistoryByWorkspace, pathTail, relativeSubpath } from "./historyGroups";
import { stateLabel, t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import type { AdeStore } from "./store";
import { LivePulseDot } from "./swarmUi";
import { AppTooltip, formatShortcutHint } from "./tooltip";
import { GHOST_ICON_BTN_SM, KBD_PILL_CLASS } from "./uiStyles";
import type { AdeTab, SessionMeta } from "./types";

const COLLAPSED_HISTORY_KEY = "zycode.historyCollapsedGroups";

const PRIMARY_TABS: { id: AdeTab; icon: IconName; devOnly?: boolean }[] = [
  { id: "chat", icon: "message-square" },
  { id: "swarm", icon: "kanban" },
  { id: "diff", icon: "git-compare" },
  { id: "approvals", icon: "shield-check" },
  { id: "spike", icon: "flask-conical", devOnly: true },
];

export function Sidebar(props: { store: AdeStore; onNavigate?: () => void }) {
  const { store } = props;
  const isDev = appInfo().development;
  const searchQuery = signal("");
  const newWsPath = signal("");
  const newWtBranch = signal("");
  const newWtDir = signal("");
  const addWsOpen = signal(false);
  const addWtOpen = signal(false);
  const collapsedHistoryGroups = signal<Record<string, boolean>>({});

  void Storage.getItem(COLLAPSED_HISTORY_KEY)
    .then((raw) => {
      if (!raw) return;
      const parsed = JSON.parse(raw) as unknown;
      if (!Array.isArray(parsed)) return;
      const next: Record<string, boolean> = {};
      for (const item of parsed) {
        if (typeof item === "string" && item) {
          next[item] = true;
        }
      }
      collapsedHistoryGroups.set(next);
    })
    .catch(() => {});

  const toggleHistoryGroup = (key: string) => {
    const next = { ...collapsedHistoryGroups() };
    if (next[key]) {
      delete next[key];
    } else {
      next[key] = true;
    }
    collapsedHistoryGroups.set(next);
    void Storage.setItem(COLLAPSED_HISTORY_KEY, JSON.stringify(Object.keys(next))).catch(() => {});
  };

  const filteredSessions = computed<SessionMeta[]>(() => {
    const q = searchQuery().trim();
    const list = store.sessions();
    if (!q) return list;
    const snapshots = store.snapshots();
    const history = store.historySessions();
    return list.filter((sess) => {
      const snap = snapshots[sess.session_id];
      const firstUser = snap?.committed_messages.find((m) => m.role === "user")?.text;
      const histTitle = history.find((h) => h.session_id === sess.session_id)?.title;
      return matchesQuery([
        sess.session_id,
        sess.cwd,
        sess.workspace_root,
        sess.worktree_path,
        firstUser,
        histTitle,
      ]);
    });
  });

  const selectTab = (tab: AdeTab) => {
    store.setupWizardOpen.set(false);
    store.activeTab.set(tab);
    props.onNavigate?.();
  };

  const tabLabel = (id: AdeTab): string => {
    if (id === "approvals") {
      return t("sidebar.workbench.approvalsLabel", { count: pendingCount() });
    }
    return t(`tabs.${id}.label`);
  };

  const pendingCount = () => store.allPendingApprovals().length;
  const runningSwarms = () => store.runningSwarmRuns();
  const activeWs = () => store.activeWorkspace();
  const dirtyCount = () => {
    const gs = store.gitStatus();
    if (!gs) return 0;
    return gs.staged.length + gs.modified.length + gs.untracked.length;
  };

  const matchesQuery = (haystack: (string | undefined | null)[]): boolean => {
    const q = searchQuery().trim().toLowerCase();
    if (!q) return true;
    return haystack.some((v) => v && v.toLowerCase().includes(q));
  };

  const handleAddWorkspace = async () => {
    const p = newWsPath().trim();
    if (!p) return;
    await store.registerWorkspace(p);
    newWsPath.set("");
    addWsOpen.set(false);
  };

  const handleCreateWorktree = async () => {
    const branch = newWtBranch().trim();
    const dir = newWtDir().trim();
    if (!branch || !dir) return;
    await store.createWorktree(branch, dir);
    newWtBranch.set("");
    newWtDir.set("");
    addWtOpen.set(false);
  };

  const visibleTabs = PRIMARY_TABS.filter((tab) => isDev || !tab.devOnly);
  const newSessionHint = formatShortcutHint("mod+n");
  const settingsHint = formatShortcutHint("mod+,");
  const isSettingsActive = () => !store.setupWizardOpen() && store.activeTab() === "settings";

  return (
    <View class="flex-1 min-w-0 flex-col border-r border-sidebar-border bg-sidebar">
      {/* Top Primary Action Area: Prominent New Session + Search Filter */}
      <View class="px-3 pt-3 pb-2 gap-2">
        <Button
          testID="session-new-btn"
          accessibilityLabel={t("sidebar.sessions.newA11y")}
          tooltip={
            <AppTooltip
              label={
                store.creatingSession()
                  ? t("common.creating")
                  : t("sidebar.sessions.newA11y")
              }
              shortcut="mod+n"
            />
          }
          disabled={store.creatingSession()}
          onPress={() => {
            if (store.creatingSession()) return;
            void store.createSession();
            selectTab("chat");
          }}
          class="min-h-8 w-full flex-row items-center justify-between gap-2 rounded-xl border border-sidebar-border/80 bg-card px-3 py-1.5 shadow-sm hover:bg-sidebar-accent active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <View class="flex-row items-center gap-2 min-w-0">
            <AppIcon testID="icon-session-new" name="square-pen" size={14} class="tint-primary" />
            <Text class="text-xs font-semibold text-foreground line-clamp-1">
              {store.creatingSession() ? t("common.creating") : t("sidebar.sessions.newThread")}
            </Text>
          </View>
          {newSessionHint ? <Text class={KBD_PILL_CLASS}>{newSessionHint}</Text> : null}
        </Button>

        {/* Sleek Inline Search Input */}
        <View class="flex-row items-center gap-1.5 rounded-lg border border-sidebar-border/70 bg-card/70 px-2.5 py-1 focus-within:border-ring">
          <AppIcon name="search" size={12} class="tint-muted-foreground" />
          <ThemedInput
            testID="sidebar-search-input"
            accessibilityLabel={t("sidebar.search.ariaLabel")}
            value={searchQuery()}
            placeholder={t("sidebar.search.placeholder")}
            onChange={({ value }) => searchQuery.set(value)}
            class="flex-1 min-w-0 bg-transparent py-0.5 text-xs text-foreground"
          />
          {searchQuery().length > 0 ? (
            <Button
              accessibilityLabel={t("sidebar.search.clearA11y")}
              onPress={() => searchQuery.set("")}
              class="shrink-0 min-h-4 min-w-4 items-center justify-center rounded hover:bg-sidebar-accent"
            >
              <AppIcon name="x" size={11} class="tint-muted-foreground" />
            </Button>
          ) : null}
        </View>

        {/* Offline / Dev Sandbox Connect Strip (hidden once online with no error) */}
        {!store.connected() || store.connectionError() ? (
          <View class="rounded-xl border border-sidebar-border/80 bg-card/85 p-2.5 gap-2">
            {store.connectionError() ? (
              <View class="gap-1.5">
                <Text testID="daemon-conn-error" class="text-xs text-destructive">
                  {`⚠ ${store.connectionError()}`}
                </Text>
                {store.protocolMismatch() ? (
                  <Button
                    testID="sidebar-force-drain-reconnect-btn"
                    onPress={() => void store.forceDrainAndReconnect()}
                    class="self-start min-h-6 flex-row items-center justify-center gap-1 rounded-md bg-destructive px-2 py-0.5 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="rotate-cw" size={11} class="tint-destructive-foreground" />
                    <Text class="text-xs font-medium text-destructive-foreground">
                      {t("sidebar.daemon.restartIncompatible")}
                    </Text>
                  </Button>
                ) : null}
              </View>
            ) : null}
            {!store.connected() ? (
              <View class="flex-row flex-wrap gap-1.5">
                <Button
                  testID="ade-connect-btn"
                  onPress={() => void store.connectDaemon()}
                  class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="plug" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("sidebar.daemon.connect")}
                  </Text>
                </Button>
                {isDev ? (
                  <Button
                    testID="ade-sandbox-btn"
                    onPress={() => void store.bootstrapSandboxDemo()}
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-sidebar-border bg-background px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="play" size={11} class="tint-sidebar-foreground" />
                    <Text class="text-xs font-medium text-sidebar-foreground">
                      {t("sidebar.daemon.mockSandbox")}
                    </Text>
                  </Button>
                ) : null}
                {isDev && store.pythonAvailable ? (
                  <Button
                    testID="ade-py-sandbox-btn"
                    onPress={() => void store.bootstrapPythonSandbox()}
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-sidebar-border bg-background px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="play" size={11} class="tint-sidebar-foreground" />
                    <Text class="text-xs font-medium text-sidebar-foreground">
                      {t("sidebar.daemon.pythonSandbox")}
                    </Text>
                  </Button>
                ) : null}
              </View>
            ) : null}
          </View>
        ) : null}
      </View>

      <Scroll class="flex-1 bg-sidebar" contentClass="px-2.5 py-1.5 gap-4">
        {/* Primary Workbench Navigation */}
        <View role="tablist" class="gap-0.5">
          {visibleTabs.map((item) => {
            const isSelected = () => !store.setupWizardOpen() && store.activeTab() === item.id;
            return (
              <Button
                testID={`nav-ade-${item.id}`}
                role="tab"
                selected={isSelected()}
                onPress={() => selectTab(item.id)}
                class={
                  isSelected()
                    ? "min-h-8 flex-row items-center justify-between rounded-lg bg-sidebar-accent px-2.5 py-1.5 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-8 flex-row items-center justify-between rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-sidebar-accent/65 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <View class="flex-row items-center gap-2 min-w-0 flex-1">
                  <View
                    class={
                      isSelected()
                        ? "shrink-0 h-3.5 w-0.5 rounded-full bg-primary"
                        : "shrink-0 h-3.5 w-0.5 rounded-full bg-transparent"
                    }
                  />
                  <AppIcon
                    testID={`icon-nav-${item.id}`}
                    name={item.icon}
                    size={14}
                    class={
                      isSelected()
                        ? "tint-sidebar-accent-foreground"
                        : "tint-muted-foreground"
                    }
                  />
                  <Text
                    class={
                      isSelected()
                        ? "flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-sidebar-accent-foreground"
                        : "flex-1 min-w-0 line-clamp-1 text-xs font-medium text-sidebar-foreground"
                    }
                  >
                    {tabLabel(item.id)}
                  </Text>
                </View>
                <If when={item.id === "diff" && dirtyCount() > 0}>
                  <View class="shrink-0 rounded-full bg-sidebar-accent px-1.5 py-0.5">
                    <Text class="font-mono text-[11px] font-medium text-muted-foreground">
                      {`${dirtyCount()}`}
                    </Text>
                  </View>
                </If>
                <If when={item.id === "approvals" && pendingCount() > 0}>
                  <View class="shrink-0 rounded-full bg-destructive px-1.5 py-0.5">
                    <Text class="text-[11px] font-semibold text-destructive-foreground">
                      {`${pendingCount()}`}
                    </Text>
                  </View>
                </If>
                <If when={item.id === "swarm" && runningSwarms().length > 0}>
                  <View
                    testID="nav-ade-swarm-badge"
                    class="shrink-0 rounded-full bg-primary px-1.5 py-0.5"
                  >
                    <Text class="font-mono text-[11px] font-semibold text-primary-foreground">
                      {(() => {
                        const list = runningSwarms();
                        const first = list[0];
                        if (!first) return "";
                        return list.length === 1 && first.counts.total > 0
                          ? `${first.counts.done}/${first.counts.total}`
                          : `${list.length}`;
                      })()}
                    </Text>
                  </View>
                </If>
              </Button>
            );
          })}
        </View>

        {/* Active Sessions (Threads) */}
        <View class="gap-1">
          <View class="flex-row items-center justify-between px-2">
            <Text class="text-[11px] font-semibold text-muted-foreground">
              {t("sidebar.sessions.heading")}
            </Text>
            <If when={store.sessions().length > 0}>
              <Text class="font-mono text-[11px] text-muted-foreground">
                {String(store.sessions().length)}
              </Text>
            </If>
          </View>

          <If when={filteredSessions().length === 0}>
            <Text class="px-2 py-0.5 text-xs text-muted-foreground">
              {store.sessions().length > 0
                ? t("sidebar.sessions.noMatch")
                : t("sidebar.sessions.empty")}
            </Text>
          </If>
          <Each of={filteredSessions()} key={(sess: SessionMeta) => sess.session_id}>
            {(sess) => {
              const sessionId = sess().session_id;
              const selected = () => store.activeSessionId() === sessionId;
              const snap = () => store.snapshots()[sessionId];
              const firstUser = () =>
                snap()?.committed_messages.find((m) => m.role === "user")?.text;
              const histTitle = () =>
                store.historySessions().find((h) => h.session_id === sessionId)?.title;
              const label = () => firstUser()?.trim() || histTitle() || sessionId.slice(0, 18);
              const pendingHere = () => store.pendingApprovalCountForSession(sessionId);
              const wsLabel = () =>
                pathTail(sess().worktree_path || sess().workspace_root || sess().cwd);
              return (
                <View class="flex-row items-center gap-0.5 min-w-0">
                  <Button
                    testID={`session-item-${sessionId}`}
                    selected={selected()}
                    onPress={() => {
                      void store.selectSession(sessionId);
                      selectTab("chat");
                    }}
                    class={
                      selected()
                        ? "flex-1 min-w-0 rounded-xl bg-card px-2.5 py-2 items-start gap-0.5 shadow-sm focus-visible:ring-2 focus-visible:ring-ring"
                        : "flex-1 min-w-0 rounded-xl bg-transparent px-2.5 py-2 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <View class="w-full min-w-0 flex-row items-center gap-1.5">
                      <If when={sess().status === "busy"}>
                        <LivePulseDot
                          running={() => true}
                          activeClass="shrink-0 text-xs font-semibold text-primary"
                          idleClass="shrink-0 text-xs font-semibold text-primary"
                          glyph="●"
                        />
                      </If>
                      <If when={sess().status !== "busy"}>
                        <View
                          class={
                            selected()
                              ? "shrink-0 h-1.5 w-1.5 rounded-full bg-primary"
                              : "shrink-0 h-1.5 w-1.5 rounded-full bg-ok/75"
                          }
                        />
                      </If>
                      <Text
                        class={
                          selected()
                            ? "flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-foreground"
                            : "flex-1 min-w-0 line-clamp-1 text-xs font-medium text-sidebar-foreground"
                        }
                      >
                        {label()}
                      </Text>
                      <If when={pendingHere() > 0}>
                        <View class="shrink-0 rounded-full bg-destructive/15 px-1.5 py-0.5">
                          <Text class="text-[11px] font-semibold text-destructive">
                            {`! ${pendingHere()}`}
                          </Text>
                        </View>
                      </If>
                    </View>
                    <Text class="w-full min-w-0 line-clamp-1 pl-3 text-[11px] text-muted-foreground">
                      {t("sidebar.sessions.meta", {
                        ws: wsLabel(),
                        wt: sess().worktree_path ? " [wt]" : "",
                        status: stateLabel("session", sess().status),
                        mode: stateLabel("mode", sess().permission_mode),
                      })}
                    </Text>
                  </Button>
                  <Button
                    testID={`session-close-${sessionId}`}
                    accessibilityLabel={t("sidebar.sessions.closeA11y", { label: label() })}
                    tooltip={
                      <AppTooltip label={t("sidebar.sessions.closeA11y", { label: label() })} />
                    }
                    onPress={() => void store.closeSession(sessionId)}
                    class={GHOST_ICON_BTN_SM}
                  >
                    <AppIcon name="x" size={12} class="tint-muted-foreground" />
                  </Button>
                </View>
              );
            }}
          </Each>
        </View>

        {/* Workspaces & Worktrees (positioned above History Sessions) */}
        <View testID="workspaces-section" class="gap-1">
          <Collapsible
            open={addWsOpen()}
            reveal
            class="gap-1.5"
            content={
              <View class="flex-row gap-1.5 px-1 pt-0.5">
                <ThemedInput
                  testID="ws-path-input"
                  accessibilityLabel={t("sidebar.workspaces.pathA11y")}
                  value={newWsPath()}
                  placeholder={t("sidebar.workspaces.pathPlaceholder")}
                  onChange={({ value }) => newWsPath.set(value)}
                  onSubmit={() => void handleAddWorkspace()}
                  class="flex-1 min-w-0 rounded-lg border border-input bg-card px-2.5 py-1.5 text-xs text-foreground focus:border-ring"
                />
                <Button
                  testID="ws-add-btn"
                  accessibilityLabel={t("common.add")}
                  tooltip={<AppTooltip label={t("common.add")} />}
                  onPress={() => void handleAddWorkspace()}
                  class="shrink-0 min-h-7 min-w-7 items-center justify-center rounded-lg bg-primary px-1.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="plus" size={12} class="tint-primary-foreground" />
                </Button>
              </View>
            }
          >
            <View class="flex-row items-center justify-between px-2">
              <Text class="text-[11px] font-semibold text-muted-foreground">
                {t("sidebar.workspaces.heading")}
              </Text>
              <View
                testID="ws-toggle-add-btn"
                role="button"
                accessibilityLabel={t("sidebar.workspaces.addToggleA11y")}
                accessibilityState={{ expanded: addWsOpen() }}
                tooltip={
                  <AppTooltip
                    label={
                      addWsOpen()
                        ? t("sidebar.workspaces.closeBtn")
                        : t("sidebar.workspaces.addToggleA11y")
                    }
                  />
                }
                onPress={() => addWsOpen.update((v) => !v)}
                class={GHOST_ICON_BTN_SM}
              >
                <AppIcon
                  name={addWsOpen() ? "x" : "plus"}
                  size={12}
                  class="tint-muted-foreground"
                />
              </View>
            </View>
          </Collapsible>

          {(() => {
            const filteredWorkspaces = store
              .workspaces()
              .filter((ws) => matchesQuery([ws.path, pathTail(ws.path)]));
            if (filteredWorkspaces.length === 0) {
              return (
                <Text class="px-2 py-0.5 text-xs text-muted-foreground">
                  {store.workspaces().length > 0
                    ? t("sidebar.workspaces.noMatch")
                    : t("sidebar.workspaces.empty")}
                </Text>
              );
            }
            return filteredWorkspaces.map((ws) => {
              const selected = () =>
                store.normalizePathForCompare(store.activeWorkspacePath()) ===
                store.normalizePathForCompare(ws.path);
              const tail = pathTail(ws.path);
              return (
                <View class="gap-1">
                  <View class="flex-row items-center gap-0.5 min-w-0">
                    <Button
                      testID={`ws-item-${tail}`}
                      selected={selected()}
                      onPress={() => {
                        void store.selectWorkspace(ws.path);
                        props.onNavigate?.();
                      }}
                      class={
                        selected()
                          ? "flex-1 min-w-0 rounded-xl bg-card px-2.5 py-2 items-start gap-0.5 shadow-sm focus-visible:ring-2 focus-visible:ring-ring"
                          : "flex-1 min-w-0 rounded-xl bg-transparent px-2.5 py-2 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <View class="w-full min-w-0 flex-row items-center gap-1.5">
                        <AppIcon
                          name={selected() ? "folder-open" : "folder"}
                          size={12}
                          class={selected() ? "tint-primary" : "tint-muted-foreground"}
                        />
                        <Text class="flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-sidebar-foreground">
                          {tail}
                        </Text>
                      </View>
                      <Text
                        class={
                          ws.trusted
                            ? "w-full min-w-0 line-clamp-1 pl-4 text-[11px] text-ok"
                            : "w-full min-w-0 line-clamp-1 pl-4 text-[11px] text-warn"
                        }
                      >
                        {ws.trusted
                          ? t("sidebar.workspaces.trusted")
                          : t("sidebar.workspaces.untrusted")}
                      </Text>
                    </Button>
                    <Button
                      testID={`ws-new-session-${tail}`}
                      accessibilityLabel={t("sidebar.workspaces.newSessionA11y", { name: tail })}
                      tooltip={
                        <AppTooltip
                          label={t("sidebar.workspaces.newSessionA11y", { name: tail })}
                        />
                      }
                      disabled={store.creatingSession()}
                      onPress={() => {
                        if (store.creatingSession()) return;
                        void store.createSessionInWorkspace(ws.path);
                        selectTab("chat");
                      }}
                      class={`${GHOST_ICON_BTN_SM} disabled:opacity-50`}
                    >
                      <AppIcon name="plus" size={12} class="tint-muted-foreground" />
                    </Button>
                    <Button
                      testID={`ws-trust-toggle-${tail}`}
                      accessibilityLabel={
                        ws.trusted
                          ? t("sidebar.workspaces.revokeTrustA11y", { name: tail })
                          : t("sidebar.workspaces.grantTrustA11y", { name: tail })
                      }
                      tooltip={
                        <AppTooltip
                          label={
                            ws.trusted
                              ? t("sidebar.workspaces.revokeTrustA11y", { name: tail })
                              : t("sidebar.workspaces.grantTrustA11y", { name: tail })
                          }
                        />
                      }
                      onPress={() => void store.setWorkspaceTrust(ws.path, !ws.trusted)}
                      class={GHOST_ICON_BTN_SM}
                    >
                      <AppIcon
                        name={ws.trusted ? "lock" : "shield-check"}
                        size={12}
                        class={ws.trusted ? "tint-muted-foreground" : "tint-warn"}
                      />
                    </Button>
                  </View>
                </View>
              );
            });
          })()}

          {/* Active workspace worktrees (only shown when trusted) */}
          {activeWs()?.trusted ? (
            <View class="ml-1.5 rounded-xl border border-sidebar-border/65 bg-card/70 p-2.5 gap-1.5">
              <Collapsible
                open={addWtOpen()}
                reveal
                class="gap-2"
                content={
                  <View class="gap-1.5 pt-1">
                    <ThemedInput
                      testID="wt-branch-input"
                      accessibilityLabel={t("sidebar.workspaces.wtBranchA11y")}
                      value={newWtBranch()}
                      placeholder={t("sidebar.workspaces.wtBranchPlaceholder")}
                      onChange={({ value }) => newWtBranch.set(value)}
                      class="rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                    <ThemedInput
                      testID="wt-dir-input"
                      accessibilityLabel={t("sidebar.workspaces.wtDirA11y")}
                      value={newWtDir()}
                      placeholder={t("sidebar.workspaces.wtDirPlaceholder")}
                      onChange={({ value }) => newWtDir.set(value)}
                      class="rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                    <Button
                      testID="wt-create-btn"
                      onPress={() => void handleCreateWorktree()}
                      class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="git-branch" size={12} class="tint-secondary-foreground" />
                      <Text class="text-xs font-medium text-secondary-foreground">
                        {t("sidebar.workspaces.wtCreateBtn")}
                      </Text>
                    </Button>
                  </View>
                }
              >
                <View class="flex-row items-center justify-between gap-1">
                  <View class="flex-row items-center gap-1.5">
                    <AppIcon name="git-branch" size={11} class="tint-muted-foreground" />
                    <Text testID="worktree-count" class="text-[11px] font-semibold text-foreground">
                      {t("sidebar.workspaces.worktreesCount", { count: store.worktrees().length })}
                    </Text>
                  </View>
                  <View
                    testID="wt-toggle-add-btn"
                    role="button"
                    accessibilityLabel={t("sidebar.workspaces.worktreeToggleA11y")}
                    accessibilityState={{ expanded: addWtOpen() }}
                    tooltip={
                      <AppTooltip
                        label={
                          addWtOpen()
                            ? t("sidebar.workspaces.closeBtn")
                            : t("sidebar.workspaces.worktreeToggleA11y")
                        }
                      />
                    }
                    onPress={() => addWtOpen.update((v) => !v)}
                    class={GHOST_ICON_BTN_SM}
                  >
                    <AppIcon
                      name={addWtOpen() ? "x" : "plus"}
                      size={11}
                      class="tint-muted-foreground"
                    />
                  </View>
                </View>
              </Collapsible>

              {store.worktrees().map((wt) => {
                const tail = pathTail(wt.path);
                return (
                  <View class="flex-row items-center justify-between gap-1 min-w-0">
                    <Text class="flex-1 min-w-0 line-clamp-1 font-mono text-[11px] text-muted-foreground">
                      {`${wt.branch ?? t("sidebar.workspaces.wtDetached")} (${tail})${wt.is_main ? " *" : ""}`}
                    </Text>
                    <View class="shrink-0 flex-row items-center gap-0.5">
                      <Button
                        testID={`wt-session-${tail}`}
                        accessibilityLabel={t("sidebar.workspaces.wtChat")}
                        tooltip={<AppTooltip label={t("sidebar.workspaces.wtChat")} />}
                        onPress={() => {
                          void store.createSessionInWorktree(wt.path);
                          selectTab("chat");
                        }}
                        class={GHOST_ICON_BTN_SM}
                      >
                        <AppIcon name="message-square" size={11} class="tint-foreground" />
                      </Button>
                      {!wt.is_main && wt.branch ? (
                        <Button
                          testID={`wt-merge-${tail}`}
                          accessibilityLabel={t("sidebar.workspaces.wtMerge")}
                          tooltip={<AppTooltip label={t("sidebar.workspaces.wtMerge")} />}
                          onPress={() => void store.mergeWorktree(wt.branch!)}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="git-merge" size={11} class="tint-foreground" />
                        </Button>
                      ) : null}
                      {!wt.is_main ? (
                        <Button
                          accessibilityLabel={t("sidebar.workspaces.wtDrop")}
                          tooltip={<AppTooltip label={t("sidebar.workspaces.wtDrop")} />}
                          onPress={() => void store.removeWorktree(wt.path, true)}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="trash-2" size={11} class="tint-destructive" />
                        </Button>
                      ) : null}
                    </View>
                  </View>
                );
              })}
            </View>
          ) : null}
        </View>

        {/* Persisted Conversation History (<home>/sessions/*.jsonl), grouped & collapsible by workspace */}
        <View testID="history-sessions-section" class="gap-1">
          <View class="flex-row items-center justify-between px-2">
            <Text class="text-[11px] font-semibold text-muted-foreground">
              {store.connected()
                ? t("sidebar.history.heading", { count: store.historySessions().length })
                : t("sidebar.history.headingOffline", { count: store.historySessions().length })}
            </Text>
            <Button
              testID="history-refresh-btn"
              accessibilityLabel={t("sidebar.history.refreshA11y")}
              tooltip={<AppTooltip label={t("sidebar.history.refreshA11y")} />}
              onPress={() => void store.refreshSessionHistory()}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon
                testID="icon-history-refresh"
                name="refresh-cw"
                size={12}
                class="tint-muted-foreground"
              />
            </Button>
          </View>

          {(() => {
            const activeIds = new Set(store.sessions().map((s) => s.session_id));
            const closedHistory = store
              .historySessions()
              .filter(
                (h) =>
                  !activeIds.has(h.session_id) &&
                  matchesQuery([h.title, h.cwd, h.session_id]),
              );
            if (closedHistory.length === 0) {
              return (
                <Text class="px-2 py-0.5 text-xs text-muted-foreground">
                  {store.historySessions().length > 0
                    ? searchQuery().trim()
                      ? t("sidebar.history.noMatch")
                      : t("sidebar.history.allOpen")
                    : t("sidebar.history.empty")}
                </Text>
              );
            }
            const groups = groupHistoryByWorkspace(
              closedHistory,
              store.workspaces(),
              store.normalizePathForCompare,
              store.activeWorkspacePath(),
              t("sidebar.history.unknownWorkspace"),
            );
            const hasSearch = Boolean(searchQuery().trim());
            return groups.map((group) => {
              const isExpanded = () => hasSearch || !collapsedHistoryGroups()[group.key];
              return (
                <View testID={`history-group-${group.slug}`} class="gap-0.5">
                  <Collapsible
                    open={isExpanded()}
                    reveal
                    class="gap-0.5"
                    content={
                      <View class="pl-2 gap-0.5">
                        {group.items.map((item) => {
                          const loading = () => store.loadingSessionId() === item.session_id;
                          const subpath = relativeSubpath(
                            item.cwd,
                            group.path,
                            store.normalizePathForCompare,
                          );
                          const metaText = subpath
                            ? `${subpath} · ${item.session_id.slice(0, 8)}`
                            : item.session_id.slice(0, 8);
                          return (
                            <View class="flex-row items-center gap-0.5 min-w-0">
                              <Button
                                testID={`history-item-${item.session_id}`}
                                busy={loading()}
                                onPress={() => {
                                  void store.openHistorySession(item);
                                  props.onNavigate?.();
                                }}
                                class="flex-1 min-w-0 rounded-lg bg-transparent px-2.5 py-1.5 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                              >
                                <Text class="w-full min-w-0 line-clamp-1 text-xs font-medium text-sidebar-foreground">
                                  {loading()
                                    ? t("sidebar.history.loadingItem", { title: item.title })
                                    : item.title}
                                </Text>
                                <Text class="w-full min-w-0 line-clamp-1 text-[11px] text-muted-foreground">
                                  {metaText}
                                </Text>
                              </Button>
                              <Button
                                testID={`history-delete-${item.session_id}`}
                                accessibilityLabel={t("sidebar.history.deleteA11y", {
                                  title: item.title,
                                })}
                                tooltip={
                                  <AppTooltip
                                    label={t("sidebar.history.deleteA11y", { title: item.title })}
                                  />
                                }
                                onPress={() => void store.deleteSession(item.session_id)}
                                class="shrink-0 min-h-6 min-w-6 items-center justify-center rounded-md px-1 py-0.5 bg-transparent hover:bg-destructive/15 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                              >
                                <AppIcon
                                  testID={`icon-history-delete-${item.session_id}`}
                                  name="trash-2"
                                  size={12}
                                  class="tint-muted-foreground"
                                />
                              </Button>
                            </View>
                          );
                        })}
                      </View>
                    }
                  >
                    <View
                      testID={`history-group-toggle-${group.slug}`}
                      role="button"
                      accessibilityLabel={t("sidebar.history.groupToggleA11y", {
                        name: group.subtitle ? `${group.label} (${group.subtitle})` : group.label,
                        count: group.items.length,
                      })}
                      accessibilityState={{ expanded: isExpanded() }}
                      onPress={() => {
                        // A search shows every matching group open. A press then would change
                        // the saved collapse state, but the user would see no change.
                        if (hasSearch) return;
                        toggleHistoryGroup(group.key);
                      }}
                      class="min-h-7 flex-row items-center justify-between gap-1.5 rounded-lg px-2 py-1 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
                        <AppIcon
                          name={isExpanded() ? "chevron-down" : "chevron-right"}
                          size={11}
                          class="tint-muted-foreground"
                        />
                        <Text class="min-w-0 line-clamp-1 text-xs font-semibold text-sidebar-foreground">
                          {group.label}
                        </Text>
                        {group.subtitle ? (
                          <Text class="flex-1 min-w-0 line-clamp-1 text-[11px] text-muted-foreground">
                            {group.subtitle}
                          </Text>
                        ) : null}
                      </View>
                      <Text class="shrink-0 font-mono text-[11px] text-muted-foreground">
                        {`(${group.items.length})`}
                      </Text>
                    </View>
                  </Collapsible>
                </View>
              );
            });
          })()}
        </View>
      </Scroll>

      {/* Pinned Sidebar Footer: Settings + Quiet Engine Status */}
      <View class="border-t border-sidebar-border/80 bg-sidebar px-2.5 py-2 gap-1.5">
        <Button
          testID="nav-ade-settings"
          role="tab"
          selected={isSettingsActive()}
          onPress={() => selectTab("settings")}
          class={
            isSettingsActive()
              ? "min-h-8 flex-row items-center justify-between rounded-lg bg-sidebar-accent px-2.5 py-1.5 focus-visible:ring-2 focus-visible:ring-ring"
              : "min-h-8 flex-row items-center justify-between rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          }
        >
          <View class="flex-row items-center gap-2 min-w-0">
            <AppIcon
              testID="icon-nav-settings"
              name="settings"
              size={14}
              class={
                isSettingsActive() ? "tint-sidebar-accent-foreground" : "tint-muted-foreground"
              }
            />
            <Text
              class={
                isSettingsActive()
                  ? "text-xs font-semibold text-sidebar-accent-foreground"
                  : "text-xs font-medium text-sidebar-foreground"
              }
            >
              {t("tabs.settings.label")}
            </Text>
          </View>
          {settingsHint ? <Text class={KBD_PILL_CLASS}>{settingsHint}</Text> : null}
        </Button>

        <View class="flex-row items-center justify-between gap-1.5 px-2 py-0.5">
          <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
            <View
              class={
                store.connected()
                  ? "shrink-0 h-2 w-2 rounded-full bg-ok"
                  : store.connecting()
                    ? "shrink-0 h-2 w-2 rounded-full bg-warn"
                    : "shrink-0 h-2 w-2 rounded-full bg-muted-foreground/50"
              }
            />
            <Text
              testID="daemon-conn-label"
              class="flex-1 min-w-0 line-clamp-1 text-[11px] font-medium text-muted-foreground"
            >
              {store.connected()
                ? t("sidebar.daemon.online", {
                    engine: store.daemonEngine() || t("sidebar.daemon.engineFallback"),
                  })
                : store.connecting()
                  ? t("sidebar.daemon.connecting")
                  : t("sidebar.daemon.offline")}
            </Text>
          </View>
          {store.connected() ? (
            <Button
              testID="ade-disconnect-btn"
              accessibilityLabel={t("sidebar.daemon.disconnectA11y")}
              tooltip={<AppTooltip label={t("sidebar.daemon.disconnectA11y")} />}
              onPress={() => store.disconnectDaemon()}
              class={GHOST_ICON_BTN_SM}
            >
              <AppIcon name="unplug" size={12} class="tint-muted-foreground" />
            </Button>
          ) : null}
        </View>
      </View>
    </View>
  );
}

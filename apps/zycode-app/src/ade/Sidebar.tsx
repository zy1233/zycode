import { appInfo, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input } from "nsh/base";
import type { AdeStore } from "./store";
import type { AdeTab } from "./types";

function pathTail(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

const WORKBENCH_TABS: { id: AdeTab; label: string; devOnly?: boolean }[] = [
  { id: "chat", label: "Chat" },
  { id: "diff", label: "Diff Reviewer" },
  { id: "approvals", label: "Approvals" },
  { id: "settings", label: "Settings" },
  { id: "spike", label: "Spike Lab", devOnly: true },
];

export function Sidebar(props: { store: AdeStore; onNavigate?: () => void }) {
  const { store } = props;
  const isDev = appInfo().development;
  const newWsPath = signal("");
  const newWtBranch = signal("");
  const newWtDir = signal("");
  const addWsOpen = signal(false);
  const addWtOpen = signal(false);

  const selectTab = (tab: AdeTab) => {
    store.setupWizardOpen.set(false);
    store.activeTab.set(tab);
    props.onNavigate?.();
  };

  const pendingCount = () => store.allPendingApprovals().length;
  const activeWs = () => store.activeWorkspace();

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

  const visibleTabs = WORKBENCH_TABS.filter((t) => isDev || !t.devOnly);

  return (
    <View class="flex-1 flex-col border-r border-sidebar-border bg-sidebar">
      {/* Compact Brand & Daemon Strip */}
      <View class="border-b border-sidebar-border px-3.5 py-2.5 gap-2">
        <View class="flex-row items-center justify-between gap-2">
          <View class="flex-row items-center gap-2">
            <View class="h-2.5 w-2.5 rounded-full bg-primary" />
            <Text role="header" accessibilityLevel={1} class="text-sm font-semibold text-sidebar-foreground">
              zycode
            </Text>
          </View>

          {store.connected() ? (
            <Button
              testID="ade-disconnect-btn"
              accessibilityLabel="Disconnect from daemon"
              onPress={() => store.disconnectDaemon()}
              class="min-h-6 justify-center rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-muted-foreground">Disconnect</Text>
            </Button>
          ) : null}
        </View>

        <View class="flex-row items-center justify-between gap-1.5">
          <View class="flex-row items-center gap-1.5">
            <Text
              class={
                store.connected()
                  ? "text-xs font-semibold text-ok"
                  : store.connecting()
                    ? "text-xs font-semibold text-warn"
                    : "text-xs text-muted-foreground"
              }
            >
              {store.connected() ? "●" : store.connecting() ? "◌" : "○"}
            </Text>
            <Text testID="daemon-conn-label" class="text-xs font-medium text-sidebar-foreground">
              {store.connected()
                ? `Daemon Online (${store.daemonEngine() || "ready"})`
                : store.connecting()
                  ? "Connecting Daemon..."
                  : "Daemon Offline"}
            </Text>
          </View>
          {store.daemonStatus() ? (
            <Text class="text-xs text-muted-foreground">
              {`PID ${store.daemonStatus()!.pid}`}
            </Text>
          ) : null}
        </View>

        {store.connectionError() ? (
          <View class="rounded-md border border-destructive/40 bg-card px-2 py-1.5">
            <Text testID="daemon-conn-error" class="text-xs text-destructive">
              {`⚠ ${store.connectionError()}`}
            </Text>
          </View>
        ) : null}

        {!store.connected() ? (
          <View class="flex-row flex-wrap gap-1.5 pt-0.5">
            <Button
              testID="ade-connect-btn"
              onPress={() => void store.connectDaemon()}
              class="min-h-7 justify-center rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-primary-foreground">Connect</Text>
            </Button>
            {isDev ? (
              <Button
                testID="ade-sandbox-btn"
                onPress={() => void store.bootstrapSandboxDemo()}
                class="min-h-7 justify-center rounded-md border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-sidebar-foreground">Mock Sandbox</Text>
              </Button>
            ) : null}
            {isDev && store.pythonAvailable ? (
              <Button
                testID="ade-py-sandbox-btn"
                onPress={() => void store.bootstrapPythonSandbox()}
                class="min-h-7 justify-center rounded-md border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-sidebar-foreground">Python Sandbox</Text>
              </Button>
            ) : null}
          </View>
        ) : null}
      </View>

      <Scroll class="flex-1 bg-sidebar" contentClass="p-3 gap-5">
        {/* Primary Workbench Navigation */}
        <View role="tablist" class="gap-0.5">
          <Text class="px-2 pb-1 text-xs font-semibold text-muted-foreground">WORKBENCH</Text>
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
                    : "min-h-8 flex-row items-center justify-between rounded-lg bg-transparent px-2.5 py-1.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <View class="flex-row items-center gap-2">
                  <View
                    class={
                      isSelected()
                        ? "h-3.5 w-1 rounded-full bg-primary"
                        : "h-3.5 w-1 rounded-full bg-transparent"
                    }
                  />
                  <Text
                    class={
                      isSelected()
                        ? "text-sm font-semibold text-sidebar-accent-foreground"
                        : "text-sm text-sidebar-foreground"
                    }
                  >
                    {item.id === "approvals" ? `Approvals (${pendingCount()})` : item.label}
                  </Text>
                </View>
                {item.id === "approvals" && pendingCount() > 0 ? (
                  <View class="rounded-full bg-destructive px-1.5 py-0.5">
                    <Text class="text-xs font-semibold text-destructive-foreground">
                      {`${pendingCount()}`}
                    </Text>
                  </View>
                ) : null}
              </Button>
            );
          })}
        </View>

        {/* Active Sessions */}
        <View class="gap-1.5">
          <View class="flex-row items-center justify-between px-2">
            <Text class="text-xs font-semibold text-muted-foreground">SESSIONS</Text>
            <Button
              testID="session-new-btn"
              accessibilityLabel="Create new agent session"
              disabled={store.creatingSession()}
              onPress={() => {
                if (store.creatingSession()) return;
                void store.createSession();
                selectTab("chat");
              }}
              class="min-h-6 justify-center rounded-md bg-primary px-2 py-0.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {store.creatingSession() ? "Creating..." : "+ New"}
              </Text>
            </Button>
          </View>

          {store.sessions().length === 0 ? (
            <Text class="px-2 text-xs text-muted-foreground">No active sessions.</Text>
          ) : (
            store.sessions().map((sess) => {
              const selected = () => store.activeSessionId() === sess.session_id;
              const snap = () => store.snapshots()[sess.session_id];
              const firstUser = () =>
                snap()?.committed_messages.find((m) => m.role === "user")?.text;
              const histTitle = () =>
                store.historySessions().find((h) => h.session_id === sess.session_id)?.title;
              const label = () => firstUser()?.trim() || histTitle() || sess.session_id.slice(0, 18);
              return (
                <Button
                  testID={`session-item-${sess.session_id}`}
                  selected={selected()}
                  onPress={() => {
                    void store.selectSession(sess.session_id);
                    selectTab("chat");
                  }}
                  class={
                    selected()
                      ? "rounded-lg border border-sidebar-border bg-card px-2.5 py-2 items-start gap-0.5 focus-visible:ring-2 focus-visible:ring-ring"
                      : "rounded-lg border border-transparent bg-transparent px-2.5 py-2 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <View class="w-full flex-row items-center gap-1.5">
                    <Text
                      class={
                        sess.status === "busy"
                          ? "text-xs font-semibold text-primary"
                          : selected()
                            ? "text-xs font-semibold text-primary"
                            : "text-xs text-ok"
                      }
                    >
                      {sess.status === "busy" ? "●" : selected() ? "●" : "○"}
                    </Text>
                    <Text
                      class={
                        selected()
                          ? "flex-1 line-clamp-1 text-xs font-semibold text-foreground"
                          : "flex-1 line-clamp-1 text-xs font-medium text-sidebar-foreground"
                      }
                    >
                      {label()}
                    </Text>
                  </View>
                  <Text class="line-clamp-1 pl-3.5 text-xs text-muted-foreground">
                    {`${sess.status} · ${sess.engine} · ${sess.permission_mode}`}
                  </Text>
                </Button>
              );
            })
          )}
        </View>

        {/* Persisted Conversation History (<home>/sessions/*.jsonl) */}
        <View testID="history-sessions-section" class="gap-1.5">
          <View class="flex-row items-center justify-between px-2">
            <Text class="text-xs font-semibold text-muted-foreground">
              {`HISTORY (${store.historySessions().length})`}
            </Text>
            <Button
              testID="history-refresh-btn"
              accessibilityLabel="Refresh conversation history"
              onPress={() => void store.refreshSessionHistory()}
              class="min-h-6 justify-center rounded-md bg-transparent px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs text-muted-foreground">Refresh</Text>
            </Button>
          </View>

          {(() => {
            const activeIds = new Set(store.sessions().map((s) => s.session_id));
            const closedHistory = store
              .historySessions()
              .filter((h) => !activeIds.has(h.session_id));
            if (closedHistory.length === 0) {
              return (
                <Text class="px-2 text-xs text-muted-foreground">
                  {store.historySessions().length > 0
                    ? "All saved sessions are open above."
                    : "No saved conversations yet."}
                </Text>
              );
            }
            return closedHistory.slice(0, 30).map((item) => {
              const loading = () => store.loadingSessionId() === item.session_id;
              return (
                <Button
                  testID={`history-item-${item.session_id}`}
                  busy={loading()}
                  onPress={() => {
                    void store.openHistorySession(item);
                    props.onNavigate?.();
                  }}
                  class="rounded-lg border border-transparent bg-transparent px-2.5 py-2 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="w-full line-clamp-1 text-xs font-medium text-sidebar-foreground">
                    {loading() ? `Loading: ${item.title}` : item.title}
                  </Text>
                  <Text class="w-full line-clamp-1 text-xs text-muted-foreground">
                    {`${pathTail(item.cwd)} · ${item.session_id.slice(0, 8)}`}
                  </Text>
                </Button>
              );
            });
          })()}
        </View>

        {/* Workspaces & Worktrees */}
        <View class="gap-1.5">
          <Collapsible
            open={addWsOpen()}
            reveal
            class="gap-1.5"
            content={
              <View class="flex-row gap-1.5 px-1 pt-0.5">
                <Input
                  testID="ws-path-input"
                  accessibilityLabel="Repository path"
                  value={newWsPath()}
                  placeholder="/path/to/repo"
                  onChange={({ value }) => newWsPath.set(value)}
                  onSubmit={() => void handleAddWorkspace()}
                  class="flex-1 rounded-md border border-input bg-card px-2 py-1.5 text-xs text-foreground focus:border-ring"
                />
                <Button
                  testID="ws-add-btn"
                  onPress={() => void handleAddWorkspace()}
                  class="min-h-7 items-center justify-center rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-primary-foreground">Add</Text>
                </Button>
              </View>
            }
          >
            <View class="flex-row items-center justify-between px-2">
              <Text class="text-xs font-semibold text-muted-foreground">WORKSPACES</Text>
              <View
                testID="ws-toggle-add-btn"
                role="button"
                accessibilityLabel="Toggle add workspace form"
                accessibilityState={{ expanded: addWsOpen() }}
                onPress={() => addWsOpen.update((v) => !v)}
                class="min-h-6 justify-center rounded-md bg-transparent px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs text-muted-foreground">
                  {addWsOpen() ? "Close" : "+ Add"}
                </Text>
              </View>
            </View>
          </Collapsible>

          {store.workspaces().length === 0 ? (
            <Text class="px-2 text-xs text-muted-foreground">No workspaces registered yet.</Text>
          ) : (
            store.workspaces().map((ws) => {
              const selected = () => store.activeWorkspacePath() === ws.path;
              return (
                <Button
                  testID={`ws-item-${pathTail(ws.path)}`}
                  selected={selected()}
                  onPress={() => {
                    void store.selectWorkspace(ws.path);
                    props.onNavigate?.();
                  }}
                  class={
                    selected()
                      ? "rounded-lg border border-sidebar-border bg-card px-2.5 py-2 items-start gap-0.5 focus-visible:ring-2 focus-visible:ring-ring"
                      : "rounded-lg border border-transparent bg-transparent px-2.5 py-2 items-start gap-0.5 hover:bg-sidebar-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <Text class="w-full line-clamp-1 text-xs font-semibold text-sidebar-foreground">
                    {pathTail(ws.path)}
                  </Text>
                  <Text class={ws.trusted ? "w-full line-clamp-1 text-xs text-ok" : "w-full line-clamp-1 text-xs text-warn"}>
                    {ws.trusted ? "✓ Trusted · Git unlocked" : "⚠ Untrusted · 0 git spawns"}
                  </Text>
                </Button>
              );
            })
          )}

          {/* Active workspace worktrees (only shown when trusted) */}
          {activeWs()?.trusted ? (
            <View class="rounded-lg border border-sidebar-border bg-card p-2.5 gap-2">
              <Collapsible
                open={addWtOpen()}
                reveal
                class="gap-2"
                content={
                  <View class="gap-1.5 pt-1">
                    <Input
                      testID="wt-branch-input"
                      accessibilityLabel="New worktree branch name"
                      value={newWtBranch()}
                      placeholder="feat/new-worktree"
                      onChange={({ value }) => newWtBranch.set(value)}
                      class="rounded-md border border-input bg-background px-2 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                    <Input
                      testID="wt-dir-input"
                      accessibilityLabel="New worktree directory path"
                      value={newWtDir()}
                      placeholder="/tmp/wt-dir"
                      onChange={({ value }) => newWtDir.set(value)}
                      class="rounded-md border border-input bg-background px-2 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                    <Button
                      testID="wt-create-btn"
                      onPress={() => void handleCreateWorktree()}
                      class="min-h-7 justify-center rounded-md bg-secondary px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-secondary-foreground">
                        + Create Worktree
                      </Text>
                    </Button>
                  </View>
                }
              >
                <View class="flex-row items-center justify-between gap-1">
                  <Text testID="worktree-count" class="text-xs font-semibold text-foreground">
                    {`Worktrees (${store.worktrees().length})`}
                  </Text>
                  <View
                    testID="wt-toggle-add-btn"
                    role="button"
                    accessibilityLabel="Toggle create worktree form"
                    accessibilityState={{ expanded: addWtOpen() }}
                    onPress={() => addWtOpen.update((v) => !v)}
                    class="min-h-6 justify-center rounded bg-transparent px-1.5 py-0.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <Text class="text-xs text-muted-foreground">
                      {addWtOpen() ? "Close" : "+ New"}
                    </Text>
                  </View>
                </View>
              </Collapsible>

              {store.worktrees().map((wt) => (
                <View class="flex-row items-center justify-between gap-1.5">
                  <Text class="flex-1 text-xs text-muted-foreground">
                    {`${wt.branch ?? "detached"} (${pathTail(wt.path)})${wt.is_main ? " *" : ""}`}
                  </Text>
                  {!wt.is_main ? (
                    <Button
                      onPress={() => void store.removeWorktree(wt.path, true)}
                      class="rounded border border-border bg-background px-1.5 py-0.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs text-foreground">Drop</Text>
                    </Button>
                  ) : null}
                </View>
              ))}
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}

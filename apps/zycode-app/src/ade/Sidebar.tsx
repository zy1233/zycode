import { appInfo, Scroll, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
import type { AdeStore } from "./store";
import type { AdeTab } from "./types";

function pathTail(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

const WORKBENCH_TABS: { id: AdeTab; label: string; devOnly?: boolean }[] = [
  { id: "chat", label: "Chat & Steer / BTW" },
  { id: "diff", label: "Diff Reviewer" },
  { id: "approvals", label: "Approvals" },
  { id: "settings", label: "Settings & Trust" },
  { id: "spike", label: "Phase 1.0 Spike Lab", devOnly: true },
];

export function Sidebar(props: { store: AdeStore; onNavigate?: () => void }) {
  const { store } = props;
  const isDev = appInfo().development;
  const newWsPath = signal("");
  const newWtBranch = signal("");
  const newWtDir = signal("");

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
  };

  const handleCreateWorktree = async () => {
    const branch = newWtBranch().trim();
    const dir = newWtDir().trim();
    if (!branch || !dir) return;
    await store.createWorktree(branch, dir);
    newWtBranch.set("");
    newWtDir.set("");
  };

  const visibleTabs = WORKBENCH_TABS.filter((t) => isDev || !t.devOnly);

  return (
    <Scroll class="flex-1 bg-card" contentClass="p-3 gap-4">
      {/* Daemon connection status */}
      <View class="rounded-md border border-border bg-background p-2.5 gap-2">
        <View class="flex-row items-center justify-between">
          <Text testID="daemon-conn-label" class="text-xs font-semibold text-foreground">
            {store.connected()
              ? `Daemon Online (${store.daemonEngine() || "ready"})`
              : store.connecting()
                ? "Connecting Daemon..."
                : "Daemon Offline"}
          </Text>
          {store.daemonStatus() ? (
            <Text class="text-xs text-muted-foreground">
              {`PID ${store.daemonStatus()!.pid}`}
            </Text>
          ) : null}
        </View>

        {store.connected() ? (
          <Text testID="daemon-epoch-text" class="text-xs text-muted-foreground">
            {`epoch=${store.daemonEpoch().slice(0, 14)}...`}
          </Text>
        ) : (
          <Text class="text-xs text-muted-foreground">
            Connect to zycode-daemon to manage workspaces and agent sessions.
          </Text>
        )}

        {store.connectionError() ? (
          <Text testID="daemon-conn-error" class="text-xs text-destructive">
            {store.connectionError()}
          </Text>
        ) : null}

        <View class="flex-row flex-wrap gap-1.5">
          {!store.connected() ? (
            <>
              <Button
                testID="ade-connect-btn"
                onPress={() => void store.connectDaemon()}
                class="rounded-md bg-primary px-2.5 py-1.5"
              >
                <Text class="text-xs font-medium text-primary-foreground">Connect</Text>
              </Button>
              {isDev ? (
                <Button
                  testID="ade-sandbox-btn"
                  onPress={() => void store.bootstrapSandboxDemo()}
                  class="rounded-md bg-secondary px-2.5 py-1.5"
                >
                  <Text class="text-xs font-medium text-secondary-foreground">Mock Sandbox</Text>
                </Button>
              ) : null}
              {isDev && store.pythonAvailable ? (
                <Button
                  testID="ade-py-sandbox-btn"
                  onPress={() => void store.bootstrapPythonSandbox()}
                  class="rounded-md border border-border bg-card px-2.5 py-1.5"
                >
                  <Text class="text-xs font-medium text-foreground">Python Sandbox</Text>
                </Button>
              ) : null}
            </>
          ) : (
            <Button
              testID="ade-disconnect-btn"
              onPress={() => store.disconnectDaemon()}
              class="rounded-md border border-border bg-card px-2.5 py-1.5"
            >
              <Text class="text-xs text-foreground">Disconnect</Text>
            </Button>
          )}
        </View>
      </View>

      {/* Primary ADE Navigation */}
      <View class="gap-1">
        <Text class="px-1 text-xs font-semibold text-muted-foreground">WORKBENCH</Text>
        {visibleTabs.map((item) => (
          <Button
            testID={`nav-ade-${item.id}`}
            onPress={() => selectTab(item.id)}
            class={
              store.activeTab() === item.id
                ? "rounded-md bg-primary px-3 py-2 items-start"
                : "rounded-md bg-transparent px-3 py-2 items-start"
            }
          >
            <Text
              class={
                store.activeTab() === item.id
                  ? "text-sm font-medium text-primary-foreground"
                  : "text-sm text-foreground"
              }
            >
              {item.id === "approvals" ? `Approvals (${pendingCount()})` : item.label}
            </Text>
          </Button>
        ))}
      </View>

      {/* Workspaces & Worktrees */}
      <View class="gap-2">
        <Text class="px-1 text-xs font-semibold text-muted-foreground">WORKSPACES (RM-3)</Text>
        <View class="flex-row gap-1.5">
          <Input
            testID="ws-path-input"
            value={newWsPath()}
            placeholder="/path/to/repo"
            onChange={({ value }) => newWsPath.set(value)}
            onSubmit={() => void handleAddWorkspace()}
            class="flex-1 rounded-md border border-border bg-background px-2 py-1.5 text-xs text-foreground"
          />
          <Button
            testID="ws-add-btn"
            onPress={() => void handleAddWorkspace()}
            class="rounded-md bg-secondary px-2.5 py-1.5"
          >
            <Text class="text-xs text-secondary-foreground">Add</Text>
          </Button>
        </View>

        {store.workspaces().length === 0 ? (
          <Text class="px-1 text-xs text-muted-foreground">No workspaces registered yet.</Text>
        ) : (
          store.workspaces().map((ws) => {
            const selected = store.activeWorkspacePath() === ws.path;
            return (
              <Button
                testID={`ws-item-${pathTail(ws.path)}`}
                onPress={() => {
                  void store.selectWorkspace(ws.path);
                  props.onNavigate?.();
                }}
                class={
                  selected
                    ? "rounded-md border border-primary bg-background px-2.5 py-2 items-start"
                    : "rounded-md border border-border bg-background px-2.5 py-2 items-start"
                }
              >
                <Text class="text-xs font-semibold text-foreground">{pathTail(ws.path)}</Text>
                <Text class="text-xs text-muted-foreground">
                  {ws.trusted ? "Trusted · Git unlocked" : "Untrusted · 0 git spawns"}
                </Text>
              </Button>
            );
          })
        )}

        {/* Active workspace worktrees (only shown when trusted) */}
        {activeWs()?.trusted ? (
          <View class="rounded-md border border-border bg-background p-2 gap-1.5">
            <Text testID="worktree-count" class="text-xs font-semibold text-foreground">
              {`Worktrees (${store.worktrees().length})`}
            </Text>
            {store.worktrees().map((wt) => (
              <View class="flex-row items-center justify-between gap-1">
                <Text class="flex-1 text-xs text-muted-foreground">
                  {`${wt.branch ?? "detached"} (${pathTail(wt.path)})${wt.is_main ? " *" : ""}`}
                </Text>
                {!wt.is_main ? (
                  <Button
                    onPress={() => void store.removeWorktree(wt.path, true)}
                    class="rounded border border-border px-1.5 py-0.5"
                  >
                    <Text class="text-xs text-foreground">Drop</Text>
                  </Button>
                ) : null}
              </View>
            ))}
            <View class="gap-1 pt-1">
              <Input
                testID="wt-branch-input"
                value={newWtBranch()}
                placeholder="feat/new-worktree"
                onChange={({ value }) => newWtBranch.set(value)}
                class="rounded border border-border bg-card px-2 py-1 text-xs text-foreground"
              />
              <Input
                testID="wt-dir-input"
                value={newWtDir()}
                placeholder="/tmp/wt-dir"
                onChange={({ value }) => newWtDir.set(value)}
                class="rounded border border-border bg-card px-2 py-1 text-xs text-foreground"
              />
              <Button
                testID="wt-create-btn"
                onPress={() => void handleCreateWorktree()}
                class="rounded bg-secondary px-2 py-1"
              >
                <Text class="text-xs text-secondary-foreground">+ Create Worktree</Text>
              </Button>
            </View>
          </View>
        ) : null}
      </View>

      {/* Active Sessions */}
      <View class="gap-2">
        <View class="flex-row items-center justify-between px-1">
          <Text class="text-xs font-semibold text-muted-foreground">SESSIONS</Text>
          <Button
            testID="session-new-btn"
            onPress={() => {
              if (store.creatingSession()) return;
              void store.createSession();
              selectTab("chat");
            }}
            class="rounded bg-primary px-2 py-1"
          >
            <Text class="text-xs text-primary-foreground">
              {store.creatingSession() ? "Creating..." : "+ New"}
            </Text>
          </Button>
        </View>

        {store.sessions().length === 0 ? (
          <Text class="px-1 text-xs text-muted-foreground">No active sessions.</Text>
        ) : (
          store.sessions().map((sess) => {
            const selected = store.activeSessionId() === sess.session_id;
            const snap = store.snapshots()[sess.session_id];
            const firstUser = snap?.committed_messages.find((m) => m.role === "user")?.text;
            const histTitle = store
              .historySessions()
              .find((h) => h.session_id === sess.session_id)?.title;
            const label = (firstUser?.trim() || histTitle || sess.session_id.slice(0, 18)).slice(
              0,
              42,
            );
            return (
              <Button
                testID={`session-item-${sess.session_id}`}
                onPress={() => {
                  void store.selectSession(sess.session_id);
                  selectTab("chat");
                }}
                class={
                  selected
                    ? "rounded-md border border-primary bg-background px-2.5 py-2 items-start"
                    : "rounded-md border border-border bg-background px-2.5 py-2 items-start"
                }
              >
                <Text class="text-xs font-semibold text-foreground">{label}</Text>
                <Text class="text-xs text-muted-foreground">
                  {`${sess.status} · ${sess.engine} · ${sess.permission_mode}`}
                </Text>
              </Button>
            );
          })
        )}
      </View>

      {/* Persisted Conversation History (<home>/sessions/*.jsonl) */}
      <View testID="history-sessions-section" class="gap-2">
        <View class="flex-row items-center justify-between px-1">
          <Text class="text-xs font-semibold text-muted-foreground">
            {`HISTORY (${store.historySessions().length})`}
          </Text>
          <Button
            testID="history-refresh-btn"
            onPress={() => void store.refreshSessionHistory()}
            class="rounded border border-border bg-background px-2 py-0.5"
          >
            <Text class="text-xs text-foreground">Refresh</Text>
          </Button>
        </View>

        {(() => {
          const activeIds = new Set(store.sessions().map((s) => s.session_id));
          const closedHistory = store
            .historySessions()
            .filter((h) => !activeIds.has(h.session_id));
          if (closedHistory.length === 0) {
            return (
              <Text class="px-1 text-xs text-muted-foreground">
                {store.historySessions().length > 0
                  ? "All saved sessions are open above."
                  : "No saved conversations yet."}
              </Text>
            );
          }
          return closedHistory.slice(0, 30).map((item) => {
            const loading = store.loadingSessionId() === item.session_id;
            return (
              <Button
                testID={`history-item-${item.session_id}`}
                onPress={() => {
                  void store.openHistorySession(item);
                  props.onNavigate?.();
                }}
                class="rounded-md border border-border bg-background px-2.5 py-2 items-start"
              >
                <Text class="text-xs font-medium text-foreground">
                  {loading ? `Loading: ${item.title.slice(0, 34)}` : item.title.slice(0, 44)}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {`${pathTail(item.cwd)} · ${item.session_id.slice(0, 8)}`}
                </Text>
              </Button>
            );
          });
        })()}
      </View>
    </Scroll>
  );
}

// Resizable live Swarm side panel docked beside the Coordinator chat inside ChatWorkspace.
// Lets users monitor tasks, worker pills, inline approvals, and the shared Board Feed without
// leaving the conversation, and expands 1-click into the full standalone Swarm Board.

import { effect, Scroll, signal, Text, View } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import {
  buildSwarmFeed,
  computeDependencyChain,
  filterSwarmFeed,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmTaskView,
  taskDependencyRole,
} from "./swarmBoard";
import {
  actorBadgeClasses,
  feedKindClass,
  LiveElapsedText,
  LivePulseDot,
  progressSummaryText,
  runStatusBadgeClass,
  runStatusDot,
  runStatusTextClass,
  segmentClass,
  taskStatusTextClass,
  verifierBadgeClass,
  verifierTextClass,
  workerDotClass,
  workerDotGlyph,
} from "./swarmUi";
import { statusMark } from "./toolProgress";
import type { PendingApproval } from "./types";

type SideTab = "tasks" | "feed";

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

function taskSortOrder(status: SwarmTaskStatus): number {
  switch (status) {
    case "doing":
      return 0;
    case "todo":
      return 1;
    case "failed":
      return 2;
    case "skipped":
      return 3;
    case "done":
      return 4;
  }
}

export function ChatSwarmPanel(props: { store: AdeStore }) {
  const { store } = props;
  const sideTab = signal<SideTab>("tasks");
  const expandedTaskId = signal<string | null>(null);
  const selectedWorkerFilter = signal<string>("all");
  const feedFilter = signal<string>("all");
  const draft = signal("");
  const composing = signal(false);

  const displayRun = (): SwarmRunView | null => {
    const wanted = store.selectedSwarmRunId();
    const sessionRuns = store.activeSessionSwarmRuns();
    if (sessionRuns.length > 0) {
      if (wanted) {
        const hit = sessionRuns.find((r) => r.id === wanted);
        if (hit) return hit;
      }
      return sessionRuns[0];
    }
    const all = store.allSwarmRuns();
    if (all.length === 0) return null;
    if (wanted) {
      const hit = all.find((r) => r.id === wanted);
      if (hit) return hit;
    }
    return all[0];
  };

  const hasRun = () => displayRun() !== null;
  const switchableRuns = () => {
    const sessionRuns = store.activeSessionSwarmRuns();
    return sessionRuns.length > 0 ? sessionRuns : store.allSwarmRuns();
  };

  let lastRunId = "";
  effect(() => {
    const id = displayRun()?.id ?? "";
    if (id !== lastRunId) {
      lastRunId = id;
      expandedTaskId.set(null);
      selectedWorkerFilter.set("all");
      feedFilter.set("all");
    }
  });

  const activeBusy = () => store.activeSnapshot()?.session_meta.status === "busy";
  const canLaunch = () => store.connected() && !activeBusy() && draft().trim().length > 0;

  const submitJob = () => {
    if (composing()) return;
    const text = draft().trim();
    if (!text || !store.connected() || activeBusy()) return;
    draft.set("");
    void store.runSwarmJob(text);
  };

  return (
    <View
      testID="chat-swarm-panel"
      class="flex-1 flex-col min-w-0 overflow-hidden bg-sidebar"
    >
      {/* Side Panel Header */}
      <View class="flex-row items-center justify-between gap-2 border-b border-sidebar-border px-3 py-2.5 min-w-0">
        <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
          <AppIcon name="kanban" size={14} class="tint-primary" />
          <Text class="shrink-0 text-xs font-semibold text-sidebar-foreground">
            {t("chat.swarmPanel.title")}
          </Text>
          {(() => {
            const run = displayRun();
            if (!run) return null;
            return (
              <LiveElapsedText
                testID="chat-swarm-elapsed"
                startedAtMs={() => run.startedAtMs}
                finishedAtMs={() => run.finishedAtMs}
                running={() => run.status === "running"}
                class="shrink-0 font-mono text-xs text-muted-foreground"
              />
            );
          })()}
        </View>

        <View class="shrink-0 flex-row items-center gap-1">
          {displayRun()?.status === "running" ? (
            <Button
              testID="chat-swarm-stop-btn"
              onPress={() => {
                const cur = displayRun();
                if (cur) void store.cancelTurnForSession(cur.sessionId);
              }}
              class="min-h-6 flex-row items-center justify-center gap-1 rounded-md bg-destructive px-2 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="square" size={10} class="tint-destructive-foreground" />
              <Text class="text-xs font-semibold text-destructive-foreground">
                {t("swarm.toolbar.stop")}
              </Text>
            </Button>
          ) : null}
          <Button
            testID="chat-swarm-expand-btn"
            accessibilityLabel={t("chat.swarmPanel.fullBoard")}
            onPress={() => {
              const cur = displayRun();
              store.openSwarmBoard(cur?.sessionId, cur?.toolCallId);
            }}
            class="min-h-6 flex-row items-center justify-center gap-1 rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="maximize-2" size={11} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">
              {t("chat.swarmPanel.fullBoard")}
            </Text>
          </Button>
          <Button
            testID="chat-swarm-close-btn"
            accessibilityLabel={t("chat.swarmPanel.closeA11y")}
            onPress={() => store.chatSwarmPanelOpen.set(false)}
            class="min-h-6 flex-row items-center justify-center rounded-md border border-sidebar-border bg-card px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="x" size={12} class="tint-foreground" />
          </Button>
        </View>
      </View>

      {/* Empty State with inline /swarm launcher (wrapped in <If> to retain input focus) */}
      <If when={!hasRun()}>
        {() => (
          <View testID="chat-swarm-empty" class="flex-1 p-3.5 gap-3 min-w-0 overflow-hidden">
            <View class="rounded-lg border border-sidebar-border bg-card p-3 gap-1.5">
              <Text class="text-xs font-semibold text-foreground">
                {t("chat.swarmPanel.emptyTitle")}
              </Text>
              <Text class="w-full min-w-0 text-xs text-muted-foreground">
                {t("chat.swarmPanel.emptyBody")}
              </Text>
            </View>
            {!store.connected() ? (
              <Button
                testID="chat-swarm-connect-btn"
                onPress={() => void store.connectDaemon()}
                class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90"
              >
                <AppIcon name="plug" size={12} class="tint-primary-foreground" />
                <Text class="text-xs font-semibold text-primary-foreground">
                  {t("swarm.launcher.connectBtn")}
                </Text>
              </Button>
            ) : (
              <View class="gap-2 min-w-0">
                <Input
                  testID="chat-swarm-launch-input"
                  accessibilityLabel={t("swarm.launcher.inputA11y")}
                  value={draft()}
                  placeholder={t("swarm.launcher.placeholder")}
                  onChange={({ value }) => draft.set(value)}
                  onCompositionChange={({ composing: c }) => composing.set(c)}
                  onSubmit={() => submitJob()}
                  class="rounded-lg border border-input bg-card px-2.5 py-2 text-xs text-foreground focus:border-ring"
                />
                <View class="flex-row gap-2">
                  <Button
                    testID="chat-swarm-launch-btn"
                    disabled={!canLaunch()}
                    onPress={submitJob}
                    class="flex-1 min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-50"
                  >
                    <AppIcon name="send" size={11} class="tint-primary-foreground" />
                    <Text class="text-xs font-semibold text-primary-foreground">
                      {t("swarm.launcher.launchBtn")}
                    </Text>
                  </Button>
                  <Button
                    testID="chat-swarm-mode-on-btn"
                    disabled={activeBusy()}
                    onPress={() => void store.sendSwarmMode(true)}
                    class="shrink-0 min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-foreground">
                      {t("swarm.launcher.modeOnBtn")}
                    </Text>
                  </Button>
                </View>
              </View>
            )}
          </View>
        )}
      </If>

      {/* Active Run Body */}
      <If when={hasRun()}>
        {() => {
          const run = () => displayRun()!;
          const loc = currentLocaleTag();

          const sortedTasks = () => {
            const cur = run();
            const workerFilter = selectedWorkerFilter();
            const filtered =
              workerFilter === "all"
                ? cur.tasks
                : workerFilter === "verifier"
                  ? cur.tasks.filter((tk) => tk.origin === "verifier")
                  : cur.tasks.filter((tk) => tk.worker === workerFilter);
            return filtered
              .map((task, idx) => ({ task, idx }))
              .sort((a, b) => {
                const diff = taskSortOrder(a.task.status) - taskSortOrder(b.task.status);
                return diff !== 0 ? diff : a.idx - b.idx;
              })
              .map(({ task }) => task);
          };

          const feedItems = () => buildSwarmFeed(run());
          const visibleFeed = () => {
            const items = feedItems();
            const workerFilter = selectedWorkerFilter();
            const preset = feedFilter();
            const byPreset = filterSwarmFeed(items, preset);
            if (workerFilter === "all") return byPreset;
            return byPreset.filter((it) => it.actor === workerFilter);
          };

          return (
            <View class="flex-1 flex-col min-w-0 overflow-hidden">
              {/* Compact Summary Header */}
              <View class="border-b border-sidebar-border p-3 gap-2 min-w-0 bg-card/60">
                {!run().isActiveSession ? (
                  <View class="rounded-md border border-warn/40 bg-background px-2 py-1">
                    <Text class="text-xs text-warn">
                      {t("chat.swarmPanel.otherSessionHint", { session: run().sessionLabel })}
                    </Text>
                  </View>
                ) : null}

                {switchableRuns().length > 1 ? (
                  <View class="flex-row flex-wrap gap-1">
                    {switchableRuns().map((r) => {
                      const active = r.id === run().id;
                      return (
                        <Button
                          testID={`chat-swarm-run-${r.toolCallId}`}
                          selected={active}
                          onPress={() => store.selectedSwarmRunId.set(r.id)}
                          class={
                            active
                              ? "max-w-44 min-w-0 overflow-hidden min-h-6 flex-row items-center gap-1 rounded border border-primary/60 bg-secondary px-2 py-0.5"
                              : "max-w-44 min-w-0 overflow-hidden min-h-6 flex-row items-center gap-1 rounded border border-sidebar-border bg-background px-2 py-0.5 hover:bg-sidebar-accent"
                          }
                        >
                          <Text class={runStatusTextClass(r.status)}>{runStatusDot(r.status)}</Text>
                          <Text class="min-w-0 line-clamp-1 text-xs text-foreground">{r.goal}</Text>
                        </Button>
                      );
                    })}
                  </View>
                ) : null}

                {/* Inline Pending Approval Banner */}
                {(() => {
                  const approvals = store.snapshots()[run().sessionId]?.pending_approvals ?? [];
                  if (approvals.length === 0) return null;
                  const ap = approvals[0];
                  const isTrust = isProjectTrustApproval(ap);
                  return (
                    <View
                      testID="chat-swarm-approval-banner"
                      role="alert"
                      class="rounded-lg border border-primary/50 bg-background p-2 gap-1.5"
                    >
                      <Text class="w-full min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                        {t("chat.pendingApproval", {
                          count: approvals.length,
                          tool: ap.tool_name,
                          summary: ap.summary,
                        })}
                      </Text>
                      <View class="flex-row flex-wrap gap-1.5">
                        <Button
                          testID="chat-swarm-approval-allow-btn"
                          onPress={() =>
                            void store.respondApproval(
                              ap.session_id,
                              ap.request_id,
                              ap.tool_name,
                              isTrust ? "allow_always" : "allow_once",
                            )
                          }
                          class="min-h-6 rounded bg-primary px-2 py-0.5 hover:opacity-90"
                        >
                          <Text class="text-xs font-medium text-primary-foreground">
                            {isTrust ? t("chat.trustRemember") : t("chat.allowOnce")}
                          </Text>
                        </Button>
                        <Button
                          testID="chat-swarm-approval-reject-btn"
                          onPress={() =>
                            void store.respondApproval(
                              ap.session_id,
                              ap.request_id,
                              ap.tool_name,
                              "reject",
                            )
                          }
                          class="min-h-6 rounded bg-destructive px-2 py-0.5 hover:opacity-90"
                        >
                          <Text class="text-xs font-medium text-destructive-foreground">
                            {isTrust ? t("chat.dontTrust") : t("chat.reject")}
                          </Text>
                        </Button>
                      </View>
                    </View>
                  );
                })()}

                <View class="flex-row items-start justify-between gap-2 min-w-0">
                  <Text class="flex-1 min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                    {run().goal}
                  </Text>
                  <View class={runStatusBadgeClass(run().status)}>
                    <LivePulseDot
                      running={() => run().status === "running"}
                      activeClass={runStatusTextClass(run().status)}
                      idleClass={runStatusTextClass(run().status)}
                      glyph={runStatusDot(run().status)}
                    />
                    <Text class={runStatusTextClass(run().status)}>
                      {t(`swarm.status.${run().status}`)}
                    </Text>
                  </View>
                </View>

                <View class="w-full min-w-0 gap-1">
                  <View class="w-full min-w-0 flex-row gap-1">
                    {(run().tasks.length > 0
                      ? run().tasks.map((tk) => tk.status)
                      : (["todo"] as SwarmTaskStatus[])
                    ).map((st) => (
                      <View class={segmentClass(st)} />
                    ))}
                  </View>
                  <View class="flex-row flex-wrap items-center justify-between gap-1">
                    <Text class="text-xs text-muted-foreground">{progressSummaryText(run())}</Text>
                    <View class={verifierBadgeClass(run().verifier.state)}>
                      <Text class={verifierTextClass(run().verifier.state)}>
                        {`${t("swarm.verifier.label")}: ${t(`swarm.verifier.${run().verifier.state}`)}`}
                      </Text>
                    </View>
                  </View>
                </View>

                {/* Clickable Colored Worker Pills (toggle filter) */}
                <View class="flex-row flex-wrap items-center gap-1">
                  {run().workers.map((w) => {
                    const active = selectedWorkerFilter() === w.name;
                    const tone = actorBadgeClasses(w.name);
                    return (
                      <Button
                        testID={`chat-swarm-worker-${w.name}`}
                        selected={active}
                        onPress={() =>
                          selectedWorkerFilter.update((cur) => (cur === w.name ? "all" : w.name))
                        }
                        class={
                          active
                            ? `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                            : `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                        }
                      >
                        <LivePulseDot
                          running={() => w.state === "working"}
                          activeClass={`shrink-0 text-xs font-semibold ${tone.dotClass}`}
                          idleClass={workerDotClass(w.state)}
                          glyph={workerDotGlyph(w.state)}
                        />
                        <Text class={`font-mono text-xs font-semibold ${tone.textClass}`}>
                          {w.name}
                        </Text>
                      </Button>
                    );
                  })}
                  <Button
                    testID="chat-swarm-worker-verifier"
                    selected={selectedWorkerFilter() === "verifier"}
                    onPress={() =>
                      selectedWorkerFilter.update((cur) => (cur === "verifier" ? "all" : "verifier"))
                    }
                    class={
                      selectedWorkerFilter() === "verifier"
                        ? `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 ${actorBadgeClasses("verifier").activePillClass}`
                        : `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 hover:opacity-90 ${actorBadgeClasses("verifier").pillClass}`
                    }
                  >
                    <LivePulseDot
                      running={() => run().verifier.state === "running"}
                      activeClass={`shrink-0 text-xs font-semibold ${actorBadgeClasses("verifier").dotClass}`}
                      idleClass={`shrink-0 text-xs font-semibold ${actorBadgeClasses("verifier").dotClass}`}
                      glyph={run().verifier.state === "running" ? "●" : "◆"}
                    />
                    <Text
                      class={`text-xs font-semibold ${actorBadgeClasses("verifier").textClass}`}
                    >
                      {t("swarm.verifier.label")}
                    </Text>
                  </Button>
                </View>

                {/* Tab Bar */}
                <View class="flex-row items-center gap-1 pt-0.5">
                  <Button
                    testID="chat-swarm-tab-tasks"
                    selected={sideTab() === "tasks"}
                    onPress={() => sideTab.set("tasks")}
                    class={
                      sideTab() === "tasks"
                        ? "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-primary/40 bg-secondary px-2 py-1"
                        : "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-transparent bg-transparent px-2 py-1 hover:bg-sidebar-accent"
                    }
                  >
                    <AppIcon name="kanban" size={11} class="tint-foreground" />
                    <Text class="text-xs font-medium text-foreground">
                      {t("chat.swarmPanel.tabTasks", { count: run().tasks.length })}
                    </Text>
                  </Button>
                  <Button
                    testID="chat-swarm-tab-feed"
                    selected={sideTab() === "feed"}
                    onPress={() => sideTab.set("feed")}
                    class={
                      sideTab() === "feed"
                        ? "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-primary/40 bg-secondary px-2 py-1"
                        : "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-transparent bg-transparent px-2 py-1 hover:bg-sidebar-accent"
                    }
                  >
                    <AppIcon name="activity" size={11} class="tint-foreground" />
                    <Text class="text-xs font-medium text-foreground">
                      {t("chat.swarmPanel.tabFeed", { count: feedItems().length })}
                    </Text>
                  </Button>
                </View>
              </View>

              {/* Independently Scrollable Body */}
              <Scroll class="flex-1 min-w-0" contentClass="p-3 gap-2">
                {sideTab() === "tasks" ? (
                  <View testID="chat-swarm-tasks-list" class="w-full min-w-0 gap-1.5">
                    {(() => {
                      const cur = run();
                      const rel = computeDependencyChain(cur.tasks, expandedTaskId());
                      const list = sortedTasks();
                      if (list.length === 0) {
                        return (
                          <Text class="px-1 py-2 text-xs text-muted-foreground">
                            {t("swarm.columns.empty")}
                          </Text>
                        );
                      }
                      return list.map((task: SwarmTaskView) => {
                        const expanded = expandedTaskId() === task.id;
                        const role = taskDependencyRole(rel, task.id);
                        const wTone = task.worker ? actorBadgeClasses(task.worker) : null;
                        return (
                          <View
                            class={
                              expanded
                                ? "w-full min-w-0 overflow-hidden rounded-lg border border-primary bg-card"
                                : role === "upstream"
                                  ? "w-full min-w-0 overflow-hidden rounded-lg border border-warn bg-card"
                                  : role === "downstream"
                                    ? "w-full min-w-0 overflow-hidden rounded-lg border border-sky-500/70 bg-card"
                                    : role === "unrelated"
                                      ? "w-full min-w-0 overflow-hidden rounded-lg border border-sidebar-border bg-card opacity-60"
                                      : "w-full min-w-0 overflow-hidden rounded-lg border border-sidebar-border bg-card"
                            }
                          >
                            <Button
                              testID={`chat-swarm-task-${task.id}`}
                              selected={expanded}
                              onPress={() =>
                                expandedTaskId.update((prev) => (prev === task.id ? null : task.id))
                              }
                              class="w-full min-w-0 items-start p-2.5 gap-1 hover:bg-accent/50"
                            >
                              <View class="w-full min-w-0 flex-row items-center justify-between gap-1.5">
                                <View class="flex-1 min-w-0 flex-row flex-wrap items-center gap-1">
                                  <Text class={taskStatusTextClass(task.status)}>
                                    {statusMark(task.status)}
                                  </Text>
                                  <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">
                                    {task.id}
                                  </Text>
                                  {role === "upstream" ? (
                                    <Text class="shrink-0 font-mono text-xs font-semibold text-warn">
                                      ↑
                                    </Text>
                                  ) : role === "downstream" ? (
                                    <Text class="shrink-0 font-mono text-xs font-semibold text-sky-700 dark:text-sky-300">
                                      ↓
                                    </Text>
                                  ) : null}
                                  {task.origin !== "plan" ? (
                                    <View class="shrink-0 rounded bg-secondary px-1 py-0.5">
                                      <Text class="text-xs text-muted-foreground">
                                        {t(`swarm.origin.${task.origin}`)}
                                      </Text>
                                    </View>
                                  ) : null}
                                </View>
                                {task.worker && wTone ? (
                                  <View
                                    class={`shrink-0 rounded border px-1.5 py-0.5 ${wTone.pillClass}`}
                                  >
                                    <Text class={`font-mono text-xs font-medium ${wTone.textClass}`}>
                                      {task.worker}
                                    </Text>
                                  </View>
                                ) : null}
                              </View>
                              <Text class="w-full min-w-0 line-clamp-2 text-xs font-medium text-foreground">
                                {task.title}
                              </Text>
                              {task.status === "doing" && task.lastAction ? (
                                <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                  {`▸ ${task.lastAction}`}
                                </Text>
                              ) : task.summary ? (
                                <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                  {task.summary}
                                </Text>
                              ) : null}
                            </Button>

                            {expanded ? (
                              <View class="border-t border-border/70 bg-background/70 px-2.5 py-2 gap-1.5 min-w-0">
                                {task.durationText || task.tokens !== null ? (
                                  <View class="flex-row flex-wrap items-center gap-2">
                                    {task.durationText ? (
                                      <Text class="font-mono text-xs text-muted-foreground">
                                        {task.durationText}
                                      </Text>
                                    ) : null}
                                    {task.tokens !== null ? (
                                      <Text class="font-mono text-xs text-muted-foreground">
                                        {t("swarm.overview.tokensMeta", {
                                          tokens: task.tokens.toLocaleString(loc),
                                        })}
                                      </Text>
                                    ) : null}
                                  </View>
                                ) : null}

                                {rel && rel.directUpstream.length > 0 ? (
                                  <View class="flex-row flex-wrap items-center gap-1">
                                    <Text class="text-xs text-muted-foreground">
                                      {t("swarm.inspector.dependsOn")}
                                    </Text>
                                    {rel.directUpstream.map((depId) => (
                                      <Button
                                        onPress={() => expandedTaskId.set(depId)}
                                        class="min-h-5 rounded border border-warn/50 bg-card px-1.5 py-0.5 hover:bg-accent"
                                      >
                                        <Text class="font-mono text-xs text-warn">{depId}</Text>
                                      </Button>
                                    ))}
                                  </View>
                                ) : null}

                                {rel && rel.directDownstream.length > 0 ? (
                                  <View class="flex-row flex-wrap items-center gap-1">
                                    <Text class="text-xs text-muted-foreground">
                                      {t("swarm.inspector.unblocks")}
                                    </Text>
                                    {rel.directDownstream.map((childId) => (
                                      <Button
                                        onPress={() => expandedTaskId.set(childId)}
                                        class="min-h-5 rounded border border-sky-500/50 bg-card px-1.5 py-0.5 hover:bg-accent"
                                      >
                                        <Text class="font-mono text-xs text-sky-700 dark:text-sky-300">
                                          {childId}
                                        </Text>
                                      </Button>
                                    ))}
                                  </View>
                                ) : null}

                                {task.prompt ? (
                                  <View class="rounded border border-border bg-card p-2 overflow-hidden">
                                    <TextView
                                      markdown={task.prompt}
                                      selectable
                                      class="w-full min-w-0 text-xs text-foreground"
                                    />
                                  </View>
                                ) : null}

                                {task.resultText ? (
                                  <View class="rounded border border-border bg-card p-2 overflow-hidden">
                                    <TextView
                                      markdown={task.resultText}
                                      selectable
                                      class="w-full min-w-0 text-xs text-foreground"
                                    />
                                  </View>
                                ) : null}
                              </View>
                            ) : null}
                          </View>
                        );
                      });
                    })()}
                  </View>
                ) : (
                  <View testID="chat-swarm-feed-list" class="w-full min-w-0 gap-2">
                    <View class="flex-row flex-wrap items-center gap-1">
                      {(["all", "milestones", "notes"] as const).map((preset) => {
                        const active = feedFilter() === preset;
                        return (
                          <Button
                            testID={`chat-swarm-feed-filter-${preset}`}
                            selected={active}
                            onPress={() => feedFilter.set(preset)}
                            class={
                              active
                                ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                : "min-h-6 justify-center rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent"
                            }
                          >
                            <Text
                              class={
                                active
                                  ? "text-xs font-medium text-primary-foreground"
                                  : "text-xs text-foreground"
                              }
                            >
                              {t(`swarm.feed.${preset}`)}
                            </Text>
                          </Button>
                        );
                      })}
                    </View>

                    {visibleFeed().length === 0 ? (
                      <Text class="px-1 py-2 text-xs text-muted-foreground">
                        {t("swarm.feed.empty")}
                      </Text>
                    ) : (
                      visibleFeed().map((item) => {
                        const tone = actorBadgeClasses(item.actor);
                        const isNote = item.kind === "note";
                        return (
                          <View
                            class={
                              isNote
                                ? "w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 p-2.5 gap-1"
                                : "w-full min-w-0 rounded-lg border border-sidebar-border bg-card p-2.5 gap-1"
                            }
                          >
                            <View class="flex-row flex-wrap items-center justify-between gap-1">
                              <View class="flex-row flex-wrap items-center gap-1">
                                <View
                                  class={`shrink-0 rounded border px-1.5 py-0.5 ${tone.pillClass}`}
                                >
                                  <Text class={`font-mono text-xs font-semibold ${tone.textClass}`}>
                                    {`@${item.actor}`}
                                  </Text>
                                </View>
                                <Text class={feedKindClass(item.kind)}>
                                  {t(`swarm.feed.kind.${item.kind}`)}
                                </Text>
                              </View>
                              {item.taskId ? (
                                <Button
                                  testID={`chat-swarm-feed-task-${item.taskId}`}
                                  onPress={() => {
                                    sideTab.set("tasks");
                                    expandedTaskId.set(item.taskId);
                                  }}
                                  class="min-h-5 rounded border border-border bg-background px-1.5 py-0.5 hover:bg-accent"
                                >
                                  <Text class="font-mono text-xs text-primary">{item.taskId}</Text>
                                </Button>
                              ) : null}
                            </View>
                            <Text class="w-full min-w-0 text-xs text-foreground">{item.text}</Text>
                            {item.detail ? (
                              <Text class="w-full min-w-0 text-xs text-muted-foreground">
                                {item.detail}
                              </Text>
                            ) : null}
                          </View>
                        );
                      })
                    )}
                  </View>
                )}
              </Scroll>
            </View>
          );
        }}
      </If>
    </View>
  );
}

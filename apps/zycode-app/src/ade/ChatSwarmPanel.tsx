// Resizable live Swarm side panel docked beside the Coordinator chat inside ChatWorkspace.
// Lets users monitor tasks, worker pills, inline approvals, and the shared Board Feed without
// leaving the conversation, and expands 1-click into the full standalone Swarm Board.
// Uses keyed `<Each>` and `<If>` throughout so high-frequency X16 streaming deltas update text
// and styles in place without remounting buttons, flickering selected tabs, or dropping clicks.

import { computed, effect, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ThemedTextView as TextView } from "./ThemedTextView";
import { ThemedInput } from "./ThemedInput";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import { AppTooltip } from "./tooltip";
import {
  buildActorTranscript,
  buildSwarmFeed,
  computeDependencyChain,
  filterSwarmFeed,
  formatCostUsd,
  matchSwarmApprovals,
  type SwarmFeedItem,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmTaskView,
  type SwarmWorkerView,
  taskDependencyRole,
} from "./swarmModel";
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
  SubagentTranscriptView,
  taskStatusTextClass,
  verifierBadgeClass,
  verifierTextClass,
  workerDotClass,
  workerDotGlyph,
} from "./swarmUi";
import { statusMark } from "./toolProgress";
import type { PendingApproval } from "./types";

type SideTab = "tasks" | "feed" | "transcript";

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

  const displayRun = computed<SwarmRunView | null>(() => {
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
  });

  const hasRun = computed(() => displayRun() !== null);
  const isDisplayRunRunning = computed(() => displayRun()?.status === "running");
  const switchableRuns = computed(() => {
    const sessionRuns = store.activeSessionSwarmRuns();
    return sessionRuns.length > 0 ? sessionRuns : store.allSwarmRuns();
  });
  const hasMultipleRuns = computed(() => switchableRuns().length > 1);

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
          <If when={hasRun()}>
            <LiveElapsedText
              testID="chat-swarm-elapsed"
              startedAtMs={() => displayRun()?.startedAtMs ?? 0}
              finishedAtMs={() => displayRun()?.finishedAtMs ?? null}
              running={() => isDisplayRunRunning()}
              class="shrink-0 font-mono text-xs text-muted-foreground"
            />
          </If>
        </View>

        <View class="shrink-0 flex-row items-center gap-1">
          <If when={isDisplayRunRunning()}>
            <Button
              testID="chat-swarm-stop-btn"
              accessibilityLabel={t("swarm.toolbar.stop")}
              tooltip={<AppTooltip label={t("swarm.toolbar.stop")} placement="bottom" />}
              onPress={() => {
                const cur = displayRun();
                if (cur) void store.cancelTurnForSession(cur.sessionId);
              }}
              class="min-h-6 min-w-6 items-center justify-center rounded-md bg-destructive px-1.5 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="square" size={11} class="tint-destructive-foreground" />
            </Button>
          </If>
          <Button
            testID="chat-swarm-expand-btn"
            accessibilityLabel={t("chat.swarmPanel.fullBoard")}
            tooltip={<AppTooltip label={t("chat.swarmPanel.fullBoard")} placement="bottom" />}
            onPress={() => {
              const cur = displayRun();
              store.openSwarmBoard(cur?.sessionId, cur?.toolCallId);
            }}
            class="min-h-6 min-w-6 items-center justify-center rounded-md border border-sidebar-border bg-card px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="maximize-2" size={12} class="tint-foreground" />
          </Button>
          <Button
            testID="chat-swarm-close-btn"
            accessibilityLabel={t("chat.swarmPanel.closeA11y")}
            tooltip={<AppTooltip label={t("chat.swarmPanel.closeA11y")} placement="bottom" />}
            onPress={() => store.chatSwarmPanelOpen.set(false)}
            class="min-h-6 min-w-6 items-center justify-center rounded-md border border-sidebar-border bg-card px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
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
            <If when={!store.connected()}>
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
            </If>
            <If when={store.connected()}>
              <View class="gap-2 min-w-0">
                <ThemedInput
                  testID="chat-swarm-launch-input"
                  accessibilityLabel={t("swarm.launcher.inputA11y")}
                  value={draft()}
                  placeholder={t("swarm.launcher.placeholder")}
                  onChange={({ value }) => draft.set(value)}
                  onCompositionChange={({ composing: c }) => composing.set(c)}
                  onSubmit={() => submitJob()}
                  class="rounded-lg border border-input bg-card px-2.5 py-2 text-xs text-foreground focus:border-ring"
                />
                <View class="flex-row items-center justify-end gap-2">
                  <Button
                    testID="chat-swarm-mode-on-btn"
                    disabled={activeBusy()}
                    onPress={() => void store.sendSwarmMode(true)}
                    class="flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-foreground">
                      {t("swarm.launcher.modeOnBtn")}
                    </Text>
                  </Button>
                  <Button
                    testID="chat-swarm-mode-off-btn"
                    disabled={activeBusy()}
                    onPress={() => void store.sendSwarmMode(false)}
                    class="flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-lg border border-sidebar-border bg-card px-2.5 py-1 hover:bg-sidebar-accent disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.launcher.modeOffBtn")}
                    </Text>
                  </Button>
                  <Button
                    testID="chat-swarm-launch-btn"
                    accessibilityLabel={t("swarm.launcher.launchBtn")}
                    tooltip={<AppTooltip label={t("swarm.launcher.launchBtn")} />}
                    disabled={!canLaunch()}
                    onPress={submitJob}
                    class="shrink-0 min-h-7 min-w-8 items-center justify-center rounded-lg bg-primary px-2 py-1 hover:opacity-90 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="send" size={12} class="tint-primary-foreground" />
                  </Button>
                </View>
                <Text
                  testID="chat-swarm-cost-hint"
                  class="w-full min-w-0 text-xs text-muted-foreground"
                >
                  {t("swarm.launcher.costHint")}
                </Text>
              </View>
            </If>
          </View>
        )}
      </If>

      {/* Active Run Body */}
      <If when={hasRun()}>
        {() => {
          const run = () => displayRun()!;
          const loc = currentLocaleTag();

          const matchedApprovals = computed(() => {
            const cur = run();
            const rawApprovals = store.snapshots()[cur.sessionId]?.pending_approvals ?? [];
            return matchSwarmApprovals(rawApprovals, cur);
          });
          const activeBannerApprovals = computed(() => matchedApprovals().relevant.slice(0, 1));
          const verifierApCount = computed(() => matchedApprovals().byActor.verifier?.length ?? 0);

          const progressSegments = computed(() => {
            const cur = run();
            if (cur.tasks.length === 0) {
              return [{ key: "__empty__", status: "todo" as SwarmTaskStatus }];
            }
            return cur.tasks.map((tk) => ({ key: tk.id, status: tk.status }));
          });

          const sortedTasks = computed(() => {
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
          });

          const depRel = computed(() => computeDependencyChain(run().tasks, expandedTaskId()));

          const feedItems = computed(() => buildSwarmFeed(run()));
          const visibleFeed = computed(() => {
            const items = feedItems();
            const workerFilter = selectedWorkerFilter();
            const preset = feedFilter();
            const byPreset = filterSwarmFeed(items, preset);
            if (workerFilter === "all") return byPreset;
            return byPreset.filter((it) => it.actor === workerFilter);
          });

          const transcriptActors = computed(() => {
            const cur = run();
            const actorsWithEvents = Array.from(
              new Set(cur.subagentEvents.map((ev) => ev.actor)),
            );
            return Array.from(
              new Set([
                ...cur.workers.map((w) => w.name),
                ...actorsWithEvents,
                "verifier",
              ]),
            );
          });

          const activeTranscriptActor = computed(() => {
            const filterActor = selectedWorkerFilter();
            if (filterActor !== "all") return filterActor;
            const cur = run();
            const actorsWithEvents = cur.subagentEvents.map((ev) => ev.actor);
            return (
              cur.workers.find((w) => w.state === "working")?.name ??
              actorsWithEvents[0] ??
              cur.workers[0]?.name ??
              "verifier"
            );
          });

          const activeTranscriptMeta = computed(() => {
            const cur = run();
            const actor = activeTranscriptActor();
            if (actor === "verifier") {
              return { tokens: cur.verifier.liveTokens, cost: cur.verifier.liveCost };
            }
            const w = cur.workers.find((x) => x.name === actor);
            return { tokens: w?.liveTokens ?? null, cost: w?.liveCost ?? null };
          });

          const transcriptBlocks = computed(() => {
            const cur = run();
            return buildActorTranscript(
              cur.subagentEvents,
              activeTranscriptActor(),
              null,
              cur.status,
            );
          });

          const verifierTone = actorBadgeClasses("verifier");

          return (
            <View class="flex-1 flex-col min-w-0 overflow-hidden">
              {/* Compact Summary Header */}
              <View class="border-b border-sidebar-border p-3 gap-2 min-w-0 bg-card/60">
                <If when={!run().isActiveSession}>
                  <View class="rounded-md border border-warn/40 bg-background px-2 py-1">
                    <Text class="text-xs text-warn">
                      {t("chat.swarmPanel.otherSessionHint", { session: run().sessionLabel })}
                    </Text>
                  </View>
                </If>

                <If when={hasMultipleRuns()}>
                  <View class="flex-row flex-wrap gap-1">
                    <Each of={switchableRuns()} key={(r: SwarmRunView) => r.id}>
                      {(r) => {
                        const runId = r().id;
                        const toolCallId = r().toolCallId;
                        const active = () => run().id === runId;
                        return (
                          <Button
                            testID={`chat-swarm-run-${toolCallId}`}
                            selected={active()}
                            onPress={() => store.selectedSwarmRunId.set(runId)}
                            class={
                              active()
                                ? "max-w-44 min-w-0 overflow-hidden min-h-6 flex-row items-center gap-1 rounded border border-primary/60 bg-secondary px-2 py-0.5"
                                : "max-w-44 min-w-0 overflow-hidden min-h-6 flex-row items-center gap-1 rounded border border-sidebar-border bg-background px-2 py-0.5 hover:bg-sidebar-accent"
                            }
                          >
                            <Text class={runStatusTextClass(r().status)}>
                              {runStatusDot(r().status)}
                            </Text>
                            <Text class="min-w-0 line-clamp-1 text-xs text-foreground">
                              {r().goal}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </If>

                {/* Inline Pending Approval Banner — keyed by request_id so resolving A never reuses focus for B */}
                <Each of={activeBannerApprovals()} key={(ap: PendingApproval) => ap.request_id}>
                  {(ap) => {
                    const requestId = ap().request_id;
                    const sessionId = ap().session_id;
                    const toolName = ap().tool_name;
                    const isTrust = isProjectTrustApproval(ap());
                    const apActor = () => ap().origin?.actor ?? null;
                    const apTask = () => ap().origin?.taskId ?? null;
                    return (
                      <View
                        testID="chat-swarm-approval-banner"
                        role="alert"
                        class="rounded-lg border border-primary/50 bg-background p-2 gap-1.5"
                      >
                        <View class="flex-row flex-wrap items-center gap-1">
                          <If when={apActor()}>
                            {(actor) => {
                              const tone = () => actorBadgeClasses(actor());
                              return (
                                <Button
                                  testID="chat-swarm-approval-origin-actor"
                                  onPress={() => {
                                    selectedWorkerFilter.set(actor());
                                    sideTab.set("transcript");
                                  }}
                                  class={`min-h-5 rounded border px-1.5 py-0.5 hover:opacity-90 ${tone().pillClass}`}
                                >
                                  <Text
                                    class={`font-mono text-xs font-semibold ${tone().textClass}`}
                                  >
                                    {`@${actor()}`}
                                  </Text>
                                </Button>
                              );
                            }}
                          </If>
                          <If when={apTask()}>
                            {(taskId) => (
                              <Button
                                testID="chat-swarm-approval-origin-task"
                                onPress={() => {
                                  sideTab.set("tasks");
                                  expandedTaskId.set(taskId());
                                }}
                                class="min-h-5 rounded border border-border bg-card px-1.5 py-0.5 hover:bg-accent"
                              >
                                <Text class="font-mono text-xs font-medium text-primary">
                                  {taskId()}
                                </Text>
                              </Button>
                            )}
                          </If>
                          <If when={!apActor() && !apTask()}>
                            <View
                              testID="chat-swarm-approval-origin-unknown"
                              class="shrink-0 rounded border border-border bg-muted px-1.5 py-0.5"
                            >
                              <Text class="text-xs font-medium text-muted-foreground">
                                {t("swarm.approval.unknownOrigin")}
                              </Text>
                            </View>
                          </If>
                        </View>
                        <Text class="w-full min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                          {t("chat.pendingApproval", {
                            count: matchedApprovals().relevant.length,
                            tool: toolName,
                            summary: ap().summary,
                          })}
                        </Text>
                        <View class="flex-row flex-wrap gap-1.5">
                          <Button
                            testID="chat-swarm-approval-allow-btn"
                            onPress={() => {
                              void store.respondApproval(
                                sessionId,
                                requestId,
                                toolName,
                                isTrust ? "allow_always" : "allow_once",
                              );
                            }}
                            class="min-h-6 rounded bg-primary px-2 py-0.5 hover:opacity-90"
                          >
                            <Text class="text-xs font-medium text-primary-foreground">
                              {isTrust ? t("chat.trustRemember") : t("chat.allowOnce")}
                            </Text>
                          </Button>
                          <Button
                            testID="chat-swarm-approval-reject-btn"
                            onPress={() => {
                              void store.respondApproval(sessionId, requestId, toolName, "reject");
                            }}
                            class="min-h-6 rounded bg-destructive px-2 py-0.5 hover:opacity-90"
                          >
                            <Text class="text-xs font-medium text-destructive-foreground">
                              {isTrust ? t("chat.dontTrust") : t("chat.reject")}
                            </Text>
                          </Button>
                        </View>
                      </View>
                    );
                  }}
                </Each>

                <View class="flex-row items-start justify-between gap-2 min-w-0">
                  <Text class="flex-1 min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                    {run().goal}
                  </Text>
                  <View class={runStatusBadgeClass(run().status)}>
                    <LivePulseDot
                      running={() => run().status === "running"}
                      activeClass={() => runStatusTextClass(run().status)}
                      idleClass={() => runStatusTextClass(run().status)}
                      glyph={() => runStatusDot(run().status)}
                    />
                    <Text class={runStatusTextClass(run().status)}>
                      {t(`swarm.status.${run().status}`)}
                    </Text>
                  </View>
                </View>

                <View class="w-full min-w-0 gap-1">
                  <View class="w-full min-w-0 flex-row gap-1">
                    <Each
                      of={progressSegments()}
                      key={(seg: { key: string; status: SwarmTaskStatus }) => seg.key}
                    >
                      {(seg) => <View class={segmentClass(seg().status)} />}
                    </Each>
                  </View>
                  <View class="flex-row flex-wrap items-center justify-between gap-1">
                    <View class="flex-row flex-wrap items-center gap-2">
                      <Text class="text-xs text-muted-foreground">
                        {progressSummaryText(run())}
                      </Text>
                      <If when={run().totalTokens !== null}>
                        <Text
                          testID="chat-swarm-total-tokens"
                          class="font-mono text-xs text-muted-foreground"
                        >
                          {t("swarm.overview.tokensMeta", {
                            tokens: (run().totalTokens ?? 0).toLocaleString(loc),
                          })}
                        </Text>
                      </If>
                      <If when={formatCostUsd(run().totalCost) !== null}>
                        <Text class="font-mono text-xs text-muted-foreground">
                          {formatCostUsd(run().totalCost) ?? ""}
                        </Text>
                      </If>
                    </View>
                    <View class={verifierBadgeClass(run().verifier.state)}>
                      <Text class={verifierTextClass(run().verifier.state)}>
                        {`${t("swarm.verifier.label")}: ${t(`swarm.verifier.${run().verifier.state}`)}`}
                      </Text>
                    </View>
                  </View>
                </View>

                {/* Clickable Colored Worker Pills (toggle filter) */}
                <View class="flex-row flex-wrap items-center gap-1">
                  <Each of={run().workers} key={(w: SwarmWorkerView) => w.name}>
                    {(w) => {
                      const workerName = w().name;
                      const tone = actorBadgeClasses(workerName);
                      const active = () => selectedWorkerFilter() === workerName;
                      const apCount = () => matchedApprovals().byActor[workerName]?.length ?? 0;
                      return (
                        <Button
                          testID={`chat-swarm-worker-${workerName}`}
                          selected={active()}
                          onPress={() =>
                            selectedWorkerFilter.update((cur) =>
                              cur === workerName ? "all" : workerName,
                            )
                          }
                          class={
                            active()
                              ? `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                              : `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                          }
                        >
                          <LivePulseDot
                            running={() => w().state === "working"}
                            activeClass={`shrink-0 text-xs font-semibold ${tone.dotClass}`}
                            idleClass={() => workerDotClass(w().state)}
                            glyph={() => workerDotGlyph(w().state)}
                          />
                          <Text class={`font-mono text-xs font-semibold ${tone.textClass}`}>
                            {workerName}
                          </Text>
                          <If when={apCount() > 0}>
                            <View
                              testID={`chat-swarm-worker-approval-${workerName}`}
                              class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                            >
                              <Text class="font-mono text-xs font-semibold text-warn">
                                {`${apCount()}`}
                              </Text>
                            </View>
                          </If>
                        </Button>
                      );
                    }}
                  </Each>
                  <Button
                    testID="chat-swarm-worker-verifier"
                    selected={selectedWorkerFilter() === "verifier"}
                    onPress={() =>
                      selectedWorkerFilter.update((cur) =>
                        cur === "verifier" ? "all" : "verifier",
                      )
                    }
                    class={
                      selectedWorkerFilter() === "verifier"
                        ? `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 ${verifierTone.activePillClass}`
                        : `min-h-6 flex-row items-center gap-1 rounded-md border px-2 py-0.5 hover:opacity-90 ${verifierTone.pillClass}`
                    }
                  >
                    <LivePulseDot
                      running={() => run().verifier.state === "running"}
                      activeClass={`shrink-0 text-xs font-semibold ${verifierTone.dotClass}`}
                      idleClass={`shrink-0 text-xs font-semibold ${verifierTone.dotClass}`}
                      glyph={() => (run().verifier.state === "running" ? "●" : "◆")}
                    />
                    <Text class={`text-xs font-semibold ${verifierTone.textClass}`}>
                      {t("swarm.verifier.label")}
                    </Text>
                    <If when={verifierApCount() > 0}>
                      <View
                        testID="chat-swarm-worker-approval-verifier"
                        class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                      >
                        <Text class="font-mono text-xs font-semibold text-warn">
                          {`${verifierApCount()}`}
                        </Text>
                      </View>
                    </If>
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
                  <Button
                    testID="chat-swarm-tab-transcript"
                    selected={sideTab() === "transcript"}
                    onPress={() => sideTab.set("transcript")}
                    class={
                      sideTab() === "transcript"
                        ? "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-primary/40 bg-secondary px-2 py-1"
                        : "flex-1 min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-transparent bg-transparent px-2 py-1 hover:bg-sidebar-accent"
                    }
                  >
                    <AppIcon name="terminal" size={11} class="tint-foreground" />
                    <Text class="text-xs font-medium text-foreground">
                      {t("chat.swarmPanel.tabTranscript")}
                    </Text>
                  </Button>
                </View>
              </View>

              {/* Independently Scrollable Body */}
              <Scroll class="flex-1 min-w-0" contentClass="p-3 gap-2">
                <If when={sideTab() === "tasks"}>
                  <View testID="chat-swarm-tasks-list" class="w-full min-w-0 gap-1.5">
                    <If when={sortedTasks().length === 0}>
                      <Text class="px-1 py-2 text-xs text-muted-foreground">
                        {t("swarm.columns.empty")}
                      </Text>
                    </If>
                    <Each of={sortedTasks()} key={(tk: SwarmTaskView) => tk.id}>
                      {(task) => {
                        const taskId = task().id;
                        const expanded = () => expandedTaskId() === taskId;
                        const role = () => taskDependencyRole(depRel(), taskId);
                        const taskApCount = () => matchedApprovals().byTaskId[taskId]?.length ?? 0;
                        const workerTone = () => {
                          const w = task().worker;
                          return w ? actorBadgeClasses(w) : null;
                        };
                        const cardClass = () => {
                          if (expanded()) {
                            return "w-full min-w-0 overflow-hidden rounded-lg border border-primary bg-card";
                          }
                          if (taskApCount() > 0) {
                            return "w-full min-w-0 overflow-hidden rounded-lg border border-warn bg-warn/10";
                          }
                          const r = role();
                          if (r === "upstream") {
                            return "w-full min-w-0 overflow-hidden rounded-lg border border-warn bg-card";
                          }
                          if (r === "downstream") {
                            return "w-full min-w-0 overflow-hidden rounded-lg border border-sky-500/70 bg-card";
                          }
                          if (r === "unrelated") {
                            return "w-full min-w-0 overflow-hidden rounded-lg border border-sidebar-border bg-card opacity-60";
                          }
                          return "w-full min-w-0 overflow-hidden rounded-lg border border-sidebar-border bg-card";
                        };
                        const showLiveAction = () =>
                          task().status === "doing" && Boolean(task().lastAction);
                        return (
                          <View class={cardClass()}>
                            <Button
                              testID={`chat-swarm-task-${taskId}`}
                              selected={expanded()}
                              onPress={() =>
                                expandedTaskId.update((prev) => (prev === taskId ? null : taskId))
                              }
                              class="w-full min-w-0 items-start p-2.5 gap-1 hover:bg-accent/50"
                            >
                              <View class="w-full min-w-0 flex-row items-center justify-between gap-1.5">
                                <View class="flex-1 min-w-0 flex-row flex-wrap items-center gap-1">
                                  <Text class={taskStatusTextClass(task().status)}>
                                    {statusMark(task().status)}
                                  </Text>
                                  <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">
                                    {taskId}
                                  </Text>
                                  <If when={taskApCount() > 0}>
                                    <View
                                      testID={`chat-swarm-task-approval-${taskId}`}
                                      class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                                    >
                                      <Text class="text-xs font-semibold text-warn">
                                        {t("swarm.approval.badge", { count: taskApCount() })}
                                      </Text>
                                    </View>
                                  </If>
                                  <If when={role() === "upstream"}>
                                    <Text class="shrink-0 font-mono text-xs font-semibold text-warn">
                                      ↑
                                    </Text>
                                  </If>
                                  <If when={role() === "downstream"}>
                                    <Text class="shrink-0 font-mono text-xs font-semibold text-sky-700 dark:text-sky-300">
                                      ↓
                                    </Text>
                                  </If>
                                  <If
                                    when={(() => {
                                      const o = task().origin;
                                      return o === "plan" ? null : o;
                                    })()}
                                  >
                                    {(origin) => (
                                      <View class="shrink-0 rounded bg-secondary px-1 py-0.5">
                                        <Text class="text-xs text-muted-foreground">
                                          {t(`swarm.origin.${origin()}`)}
                                        </Text>
                                      </View>
                                    )}
                                  </If>
                                </View>
                                <If when={Boolean(task().worker && workerTone())}>
                                  <View
                                    class={`shrink-0 rounded border px-1.5 py-0.5 ${workerTone()?.pillClass ?? ""}`}
                                  >
                                    <Text
                                      class={`font-mono text-xs font-medium ${workerTone()?.textClass ?? ""}`}
                                    >
                                      {task().worker ?? ""}
                                    </Text>
                                  </View>
                                </If>
                              </View>
                              <Text class="w-full min-w-0 line-clamp-2 text-xs font-medium text-foreground">
                                {task().title}
                              </Text>
                              <If when={showLiveAction()}>
                                <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                  {`▸ ${task().lastAction ?? ""}`}
                                </Text>
                              </If>
                              <If when={!showLiveAction() && Boolean(task().summary)}>
                                <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                  {task().summary ?? ""}
                                </Text>
                              </If>
                            </Button>

                            <If when={expanded()}>
                              <View class="border-t border-border/70 bg-background/70 px-2.5 py-2 gap-1.5 min-w-0">
                                <If when={Boolean(task().durationText) || task().tokens !== null}>
                                  <View class="flex-row flex-wrap items-center gap-2">
                                    <If when={Boolean(task().durationText)}>
                                      <Text class="font-mono text-xs text-muted-foreground">
                                        {task().durationText ?? ""}
                                      </Text>
                                    </If>
                                    <If when={task().tokens !== null}>
                                      <Text class="font-mono text-xs text-muted-foreground">
                                        {t("swarm.overview.tokensMeta", {
                                          tokens: (task().tokens ?? 0).toLocaleString(loc),
                                        })}
                                      </Text>
                                    </If>
                                  </View>
                                </If>

                                <If when={(depRel()?.directUpstream.length ?? 0) > 0}>
                                  <View class="flex-row flex-wrap items-center gap-1">
                                    <Text class="text-xs text-muted-foreground">
                                      {t("swarm.inspector.dependsOn")}
                                    </Text>
                                    <Each
                                      of={depRel()?.directUpstream ?? []}
                                      key={(depId: string) => depId}
                                    >
                                      {(depId) => {
                                        const id = depId();
                                        return (
                                          <Button
                                            onPress={() => expandedTaskId.set(id)}
                                            class="min-h-5 rounded border border-warn/50 bg-card px-1.5 py-0.5 hover:bg-accent"
                                          >
                                            <Text class="font-mono text-xs text-warn">{id}</Text>
                                          </Button>
                                        );
                                      }}
                                    </Each>
                                  </View>
                                </If>

                                <If when={(depRel()?.directDownstream.length ?? 0) > 0}>
                                  <View class="flex-row flex-wrap items-center gap-1">
                                    <Text class="text-xs text-muted-foreground">
                                      {t("swarm.inspector.unblocks")}
                                    </Text>
                                    <Each
                                      of={depRel()?.directDownstream ?? []}
                                      key={(childId: string) => childId}
                                    >
                                      {(childId) => {
                                        const id = childId();
                                        return (
                                          <Button
                                            onPress={() => expandedTaskId.set(id)}
                                            class="min-h-5 rounded border border-sky-500/50 bg-card px-1.5 py-0.5 hover:bg-accent"
                                          >
                                            <Text class="font-mono text-xs text-sky-700 dark:text-sky-300">
                                              {id}
                                            </Text>
                                          </Button>
                                        );
                                      }}
                                    </Each>
                                  </View>
                                </If>

                                <If when={Boolean(task().prompt)}>
                                  <View class="rounded border border-border bg-card p-2 overflow-hidden">
                                    <TextView
                                      markdown={task().prompt ?? ""}
                                      selectable
                                      typography="compact"
                                      class="w-full min-w-0 text-foreground"
                                    />
                                  </View>
                                </If>

                                <If when={Boolean(task().resultText)}>
                                  <View class="rounded border border-border bg-card p-2 overflow-hidden">
                                    <TextView
                                      markdown={task().resultText ?? ""}
                                      selectable
                                      typography="compact"
                                      class="w-full min-w-0 text-foreground"
                                    />
                                  </View>
                                </If>
                              </View>
                            </If>
                          </View>
                        );
                      }}
                    </Each>
                  </View>
                </If>

                <If when={sideTab() === "feed"}>
                  <View testID="chat-swarm-feed-list" class="w-full min-w-0 gap-2">
                    <View class="flex-row flex-wrap items-center gap-1">
                      {(["all", "milestones", "notes"] as const).map((preset) => {
                        const active = () => feedFilter() === preset;
                        return (
                          <Button
                            testID={`chat-swarm-feed-filter-${preset}`}
                            selected={active()}
                            onPress={() => feedFilter.set(preset)}
                            class={
                              active()
                                ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                : "min-h-6 justify-center rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent"
                            }
                          >
                            <Text
                              class={
                                active()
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

                    <If when={visibleFeed().length === 0}>
                      <Text class="px-1 py-2 text-xs text-muted-foreground">
                        {t("swarm.feed.empty")}
                      </Text>
                    </If>

                    <Each of={visibleFeed()} key={(item: SwarmFeedItem) => item.id}>
                      {(item) => {
                        const tone = () => actorBadgeClasses(item().actor);
                        const isNote = () => item().kind === "note";
                        return (
                          <View
                            class={
                              isNote()
                                ? "w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 p-2.5 gap-1"
                                : "w-full min-w-0 rounded-lg border border-sidebar-border bg-card p-2.5 gap-1"
                            }
                          >
                            <View class="flex-row flex-wrap items-center justify-between gap-1">
                              <View class="flex-row flex-wrap items-center gap-1">
                                <View
                                  class={`shrink-0 rounded border px-1.5 py-0.5 ${tone().pillClass}`}
                                >
                                  <Text
                                    class={`font-mono text-xs font-semibold ${tone().textClass}`}
                                  >
                                    {`@${item().actor}`}
                                  </Text>
                                </View>
                                <Text class={feedKindClass(item().kind)}>
                                  {t(`swarm.feed.kind.${item().kind}`)}
                                </Text>
                              </View>
                              <If when={item().taskId}>
                                {(taskId) => (
                                  <Button
                                    testID={`chat-swarm-feed-task-${taskId()}`}
                                    onPress={() => {
                                      sideTab.set("tasks");
                                      expandedTaskId.set(taskId());
                                    }}
                                    class="min-h-5 rounded border border-border bg-background px-1.5 py-0.5 hover:bg-accent"
                                  >
                                    <Text class="font-mono text-xs text-primary">{taskId()}</Text>
                                  </Button>
                                )}
                              </If>
                            </View>
                            <Text class="w-full min-w-0 text-xs text-foreground">
                              {item().text}
                            </Text>
                            <If when={Boolean(item().detail)}>
                              <Text class="w-full min-w-0 text-xs text-muted-foreground">
                                {item().detail ?? ""}
                              </Text>
                            </If>
                          </View>
                        );
                      }}
                    </Each>
                  </View>
                </If>

                <If when={sideTab() === "transcript"}>
                  <View class="w-full min-w-0 gap-2">
                    <View class="flex-row flex-wrap items-center gap-1">
                      <Each of={transcriptActors()} key={(actor: string) => actor}>
                        {(actor) => {
                          const name = actor();
                          const tone = actorBadgeClasses(name);
                          const active = () => activeTranscriptActor() === name;
                          return (
                            <Button
                              testID={`chat-swarm-transcript-actor-${name}`}
                              selected={active()}
                              onPress={() => selectedWorkerFilter.set(name)}
                              class={
                                active()
                                  ? `min-h-6 rounded border px-2 py-0.5 ${tone.activePillClass}`
                                  : `min-h-6 rounded border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                              }
                            >
                              <Text class={`font-mono text-xs font-semibold ${tone.textClass}`}>
                                {name}
                              </Text>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                    <If
                      when={
                        activeTranscriptMeta().tokens !== null ||
                        formatCostUsd(activeTranscriptMeta().cost) !== null
                      }
                    >
                      <View class="flex-row flex-wrap items-center gap-2">
                        <If when={activeTranscriptMeta().tokens !== null}>
                          <Text class="font-mono text-xs text-muted-foreground">
                            {t("swarm.overview.tokensMeta", {
                              tokens: (activeTranscriptMeta().tokens ?? 0).toLocaleString(loc),
                            })}
                          </Text>
                        </If>
                        <If when={formatCostUsd(activeTranscriptMeta().cost) !== null}>
                          <Text class="font-mono text-xs text-muted-foreground">
                            {formatCostUsd(activeTranscriptMeta().cost) ?? ""}
                          </Text>
                        </If>
                      </View>
                    </If>
                    <SubagentTranscriptView
                      testID="chat-swarm-transcript"
                      droppedCount={() => run().subagentEventsDropped}
                      blocks={() => transcriptBlocks()}
                    />
                  </View>
                </If>
              </Scroll>
            </View>
          );
        }}
      </If>
    </View>
  );
}

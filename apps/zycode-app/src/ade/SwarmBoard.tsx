// Standalone Swarm Board with Master-Detail Inspector, dependency chain highlighting,
// unified chronological Board Feed, Kanban quick filters, and isolated live timers.
// Uses keyed `<Each>` and `<If>` throughout so high-frequency X16 streaming deltas update text
// and styles in place without remounting buttons, flickering selected tabs, or dropping clicks.

import { computed, effect, keymap, Scroll, signal, Text, View, windowSize } from "nsh";
import { Button, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { ThemedTextView as TextView } from "./ThemedTextView";
import { ThemedInput } from "./ThemedInput";
import { fencedCodeMarkdown } from "./ChatWorkspace";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import { AppTooltip } from "./tooltip";
import {
  buildActorTranscript,
  buildSwarmFeed,
  buildWorkerDetail,
  computeDependencyChain,
  filterSwarmFeed,
  formatCostUsd,
  matchSwarmApprovals,
  type SwarmActivityEntry,
  type SwarmDependencyRole,
  type SwarmFeedItem,
  type SwarmMatchedApprovals,
  type SwarmNoteEntry,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmTaskView,
  type SwarmWorkerView,
  taskDependencyRole,
} from "./swarmModel";
import {
  actorBadgeClasses,
  activityKindClass,
  feedKindClass,
  InlineApprovalCard,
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

type DetailTab = "feed" | "activity" | "notes" | "verifier" | "output";

type InspectorTarget =
  | { kind: "task"; taskId: string }
  | { kind: "worker"; workerName: string }
  | { kind: "verifier" }
  | null;

function isProjectTrustApproval(ap: PendingApproval): boolean {
  return ap.kind === "project_trust" || ap.tool_name === "project_trust";
}

function SwarmLauncher(props: {
  store: AdeStore;
  draft: () => string;
  setDraft: (v: string) => void;
  composing: () => boolean;
  setComposing: (v: boolean) => void;
  onSubmitted?: () => void;
}) {
  const { store } = props;
  const activeBusy = () => store.activeSnapshot()?.session_meta.status === "busy";
  const canSubmit = () =>
    store.connected() && !activeBusy() && props.draft().trim().length > 0;

  const submitJob = () => {
    if (props.composing()) return;
    const text = props.draft().trim();
    if (!text || !store.connected() || activeBusy()) return;
    props.setDraft("");
    void store.runSwarmJob(text).then((sent) => {
      if (sent) props.onSubmitted?.();
    });
  };

  const enableMode = () => {
    if (!store.connected() || activeBusy()) return;
    void store.sendSwarmMode(true).then((sent) => {
      if (sent) props.onSubmitted?.();
    });
  };

  const disableMode = () => {
    if (!store.connected() || activeBusy()) return;
    void store.sendSwarmMode(false).then((sent) => {
      if (sent) props.onSubmitted?.();
    });
  };

  return (
    <View class="rounded-xl border border-border bg-card p-3.5 gap-2.5 min-w-0 overflow-hidden">
      <Text class="text-xs font-semibold text-foreground">{t("swarm.launcher.title")}</Text>
      <If when={!store.connected()}>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="swarm-connect-btn"
            onPress={() => void store.connectDaemon()}
            class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="plug" size={12} class="tint-primary-foreground" />
            <Text class="text-xs font-semibold text-primary-foreground">
              {t("swarm.launcher.connectBtn")}
            </Text>
          </Button>
        </View>
      </If>
      <If when={store.connected()}>
        {() => (
          <>
            <If when={activeBusy()}>
              <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-warn/40 bg-background px-3 py-2">
                <Text class="flex-1 min-w-0 text-xs text-warn">
                  {t("swarm.launcher.busyHint")}
                </Text>
                <Button
                  testID="swarm-new-session-btn"
                  accessibilityLabel={t("swarm.launcher.newSessionBtn")}
                  tooltip={<AppTooltip label={t("swarm.launcher.newSessionBtn")} />}
                  onPress={() => void store.createSession()}
                  class="shrink-0 min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-card px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="plus" size={12} class="tint-foreground" />
                </Button>
              </View>
            </If>
            <View class="flex-row flex-wrap items-center gap-2 min-w-0">
              <ThemedInput
                testID="swarm-launch-input"
                accessibilityLabel={t("swarm.launcher.inputA11y")}
                value={props.draft()}
                placeholder={t("swarm.launcher.placeholder")}
                onChange={({ value }) => props.setDraft(value)}
                onCompositionChange={({ composing }) => props.setComposing(composing)}
                onSubmit={() => submitJob()}
                class="flex-1 min-w-48 rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
              />
              <Button
                testID="swarm-launch-btn"
                accessibilityLabel={t("swarm.launcher.launchBtn")}
                tooltip={<AppTooltip label={t("swarm.launcher.launchBtn")} />}
                disabled={!canSubmit()}
                onPress={submitJob}
                class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-lg bg-primary px-2 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="send" size={13} class="tint-primary-foreground" />
              </Button>
              <Button
                testID="swarm-mode-on-btn"
                accessibilityLabel={t("swarm.launcher.modeOnBtn")}
                tooltip={<AppTooltip label={t("swarm.launcher.modeOnBtn")} />}
                disabled={activeBusy()}
                onPress={enableMode}
                class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="users" size={13} class="tint-foreground" />
              </Button>
              <Button
                testID="swarm-mode-off-btn"
                accessibilityLabel={t("swarm.launcher.modeOffBtn")}
                tooltip={<AppTooltip label={t("swarm.launcher.modeOffBtn")} />}
                disabled={activeBusy()}
                onPress={disableMode}
                class="shrink-0 min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="power" size={13} class="tint-muted-foreground" />
              </Button>
            </View>
            <Text testID="swarm-launcher-cost-hint" class="w-full min-w-0 text-xs text-muted-foreground">
              {t("swarm.launcher.costHint")}
            </Text>
          </>
        )}
      </If>
    </View>
  );
}

function TaskCard(props: {
  task: () => SwarmTaskView;
  selected: () => boolean;
  getDepRole: () => SwarmDependencyRole;
  pendingApprovalCount?: () => number;
  showStatusPill?: boolean;
  onPress: () => void;
  onHoverStart: () => void;
  onHoverEnd: () => void;
}) {
  const taskId = props.task().id;
  const loc = currentLocaleTag();
  const wTone = () => {
    const w = props.task().worker;
    return w ? actorBadgeClasses(w) : null;
  };
  const approvalCount = () => props.pendingApprovalCount?.() ?? 0;
  const hasApproval = () => approvalCount() > 0;
  const showLiveAction = () =>
    props.task().status === "doing" && Boolean(props.task().lastAction);

  const cardClass = () => {
    const role = props.getDepRole();
    if (role === "selected" || props.selected()) {
      return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-primary bg-card p-2.5 gap-1.5 focus-visible:ring-2 focus-visible:ring-ring";
    }
    if (hasApproval()) {
      return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-warn bg-warn/10 p-2.5 gap-1.5 hover:bg-warn/15 focus-visible:ring-2 focus-visible:ring-ring";
    }
    if (role === "upstream") {
      return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-warn bg-card p-2.5 gap-1.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring";
    }
    if (role === "downstream") {
      return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-sky-500/70 bg-card p-2.5 gap-1.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring";
    }
    if (role === "unrelated") {
      return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-border bg-background p-2.5 gap-1.5 opacity-55 hover:opacity-100 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring";
    }
    return "w-full min-w-0 overflow-hidden items-start rounded-lg border border-border bg-background p-2.5 gap-1.5 hover:bg-accent/60 active:opacity-85 focus-visible:ring-2 focus-visible:ring-ring";
  };

  return (
    <Button
      testID={`swarm-task-card-${taskId}`}
      selected={props.selected()}
      onPress={props.onPress}
      onMouseEnter={props.onHoverStart}
      onMouseLeave={props.onHoverEnd}
      class={cardClass()}
    >
      <View class="w-full min-w-0 flex-row flex-wrap items-center justify-between gap-1">
        <View class="min-w-0 flex-row flex-wrap items-center gap-1">
          <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">{taskId}</Text>
          <If when={hasApproval()}>
            <View
              testID={`swarm-task-approval-${taskId}`}
              class="shrink-0 rounded bg-warn/20 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-warn">
                {t("swarm.approval.badge", { count: approvalCount() })}
              </Text>
            </View>
          </If>
          <If
            when={(() => {
              const o = props.task().origin;
              return o === "plan" ? null : o;
            })()}
          >
            {(origin) => (
              <View class="shrink-0 rounded bg-secondary px-1.5 py-0.5">
                <Text class="text-xs text-muted-foreground">{t(`swarm.origin.${origin()}`)}</Text>
              </View>
            )}
          </If>
          <If when={props.getDepRole() === "upstream"}>
            <View
              testID={`swarm-dep-badge-${taskId}`}
              class="shrink-0 rounded bg-warn/15 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-warn">{t("swarm.dep.upstreamBadge")}</Text>
            </View>
          </If>
          <If when={props.getDepRole() === "downstream"}>
            <View
              testID={`swarm-dep-badge-${taskId}`}
              class="shrink-0 rounded bg-sky-500/15 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-sky-700 dark:text-sky-300">
                {t("swarm.dep.downstreamBadge")}
              </Text>
            </View>
          </If>
          <If when={Boolean(props.showStatusPill)}>
            <View
              class={
                props.task().status === "failed"
                  ? "shrink-0 rounded bg-destructive/15 px-1.5 py-0.5"
                  : "shrink-0 rounded bg-warn/15 px-1.5 py-0.5"
              }
            >
              <Text class={taskStatusTextClass(props.task().status)}>
                {t(`swarm.taskStatus.${props.task().status}`)}
              </Text>
            </View>
          </If>
        </View>
        <If when={Boolean(props.task().worker && wTone())}>
          <View class={`shrink-0 rounded border px-1.5 py-0.5 ${wTone()?.pillClass ?? ""}`}>
            <Text class={`font-mono text-xs font-medium ${wTone()?.textClass ?? ""}`}>
              {props.task().worker ?? ""}
            </Text>
          </View>
        </If>
      </View>

      <Text class="w-full min-w-0 line-clamp-2 text-xs font-medium text-foreground">
        {props.task().title}
      </Text>

      <If when={props.task().dependsOn.length > 0}>
        <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-muted-foreground">
          {t("swarm.card.after", { deps: props.task().dependsOn.join(", ") })}
        </Text>
      </If>

      <If when={showLiveAction()}>
        <Text class="w-full min-w-0 line-clamp-2 font-mono text-xs text-primary">
          {`▸ ${props.task().lastAction ?? ""}`}
        </Text>
      </If>
      <If when={!showLiveAction() && Boolean(props.task().summary)}>
        <Text class="w-full min-w-0 line-clamp-2 text-xs text-muted-foreground">
          {props.task().summary ?? ""}
        </Text>
      </If>

      <If when={Boolean(props.task().durationText) || props.task().tokens !== null}>
        <View class="w-full min-w-0 flex-row flex-wrap items-center gap-2 pt-0.5">
          <If when={Boolean(props.task().durationText)}>
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {props.task().durationText ?? ""}
            </Text>
          </If>
          <If when={props.task().tokens !== null}>
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {t("swarm.overview.tokensMeta", {
                tokens: (props.task().tokens ?? 0).toLocaleString(loc),
              })}
            </Text>
          </If>
        </View>
      </If>
    </Button>
  );
}

function KanbanColumn(props: {
  testID: string;
  title: string;
  dotClass: string;
  tasks: () => SwarmTaskView[];
  selectedTaskId: () => string | null;
  getDepRole: (id: string) => SwarmDependencyRole;
  getApprovalCount?: (id: string) => number;
  showStatusPill?: boolean;
  onSelectTask: (id: string) => void;
  onHoverTask: (id: string | null) => void;
}) {
  return (
    <View
      testID={props.testID}
      class="flex-1 min-w-0 overflow-hidden rounded-xl border border-border bg-card p-3 gap-2"
    >
      <View class="w-full min-w-0 flex-row items-center justify-between gap-2 pb-1 border-b border-border/70">
        <View class="flex-1 min-w-0 flex-row items-center gap-1.5">
          <Text class={props.dotClass}>●</Text>
          <Text class="min-w-0 line-clamp-1 text-xs font-semibold text-foreground">
            {props.title}
          </Text>
        </View>
        <View class="shrink-0 rounded-full bg-secondary px-2 py-0.5">
          <Text class="text-xs font-semibold text-foreground">{`${props.tasks().length}`}</Text>
        </View>
      </View>

      <If when={props.tasks().length === 0}>
        <Text class="px-1 py-2 text-xs text-muted-foreground">{t("swarm.columns.empty")}</Text>
      </If>
      <If when={props.tasks().length > 0}>
        <View class="w-full min-w-0 gap-2">
          <Each of={props.tasks()} key={(tk: SwarmTaskView) => tk.id}>
            {(task) => {
              const id = task().id;
              return (
                <TaskCard
                  task={task}
                  selected={() => props.selectedTaskId() === id}
                  getDepRole={() => props.getDepRole(id)}
                  pendingApprovalCount={() => props.getApprovalCount?.(id) ?? 0}
                  showStatusPill={props.showStatusPill}
                  onPress={() => props.onSelectTask(id)}
                  onHoverStart={() => props.onHoverTask(id)}
                  onHoverEnd={() => props.onHoverTask(null)}
                />
              );
            }}
          </Each>
        </View>
      </If>
    </View>
  );
}

function SwarmInspectorPanel(props: {
  store: AdeStore;
  run: () => SwarmRunView;
  approvals: () => SwarmMatchedApprovals;
  target: () => Exclude<InspectorTarget, null>;
  docked: boolean;
  onClose: () => void;
  onSelectTask: (taskId: string) => void;
  onSelectWorker: (workerName: string) => void;
}) {
  const loc = currentLocaleTag();

  const headerTitle = () => {
    const tgt = props.target();
    if (tgt.kind === "task") return t("swarm.inspector.taskHeading");
    if (tgt.kind === "worker") return t("swarm.inspector.workerHeading");
    return t("swarm.inspector.verifierHeading");
  };

  const containerClass = props.docked
    ? "flex-1 flex-col min-w-0 overflow-hidden bg-card"
    : "w-full min-w-0 overflow-hidden rounded-xl border border-primary/50 bg-card";

  const selectedTask = computed(() => {
    const tgt = props.target();
    if (tgt.kind !== "task") return null;
    return props.run().tasks.find((tk) => tk.id === tgt.taskId) ?? null;
  });

  const selectedTaskChain = computed(() => {
    const tk = selectedTask();
    return tk ? computeDependencyChain(props.run().tasks, tk.id) : null;
  });

  const taskById = computed(() => new Map(props.run().tasks.map((tk) => [tk.id, tk])));

  const selectedTaskApprovals = computed(() => {
    const tk = selectedTask();
    return tk ? (props.approvals().byTaskId[tk.id] ?? []) : [];
  });

  const selectedTaskTranscript = computed(() => {
    const tk = selectedTask();
    const run = props.run();
    if (!tk || !tk.worker) return [];
    return buildActorTranscript(run.subagentEvents, tk.worker, tk.id, run.status);
  });

  const workerDetail = computed(() => {
    const tgt = props.target();
    if (tgt.kind !== "worker") return null;
    return buildWorkerDetail(props.run(), tgt.workerName);
  });

  const workerApprovals = computed(() => {
    const d = workerDetail();
    return d ? (props.approvals().byActor[d.worker.name] ?? []) : [];
  });

  const workerTranscript = computed(() => {
    const d = workerDetail();
    const run = props.run();
    if (!d) return [];
    return buildActorTranscript(run.subagentEvents, d.worker.name, null, run.status);
  });

  const verifierActivity = computed(() =>
    props.run().activity.filter((a) => a.actor === "verifier"),
  );
  const verifierApprovals = computed(() => props.approvals().byActor.verifier ?? []);
  const verifierTranscript = computed(() => {
    const run = props.run();
    return buildActorTranscript(run.subagentEvents, "verifier", null, run.status);
  });

  return (
    <View class={containerClass}>
      {/* Inspector Header */}
      <View class="flex-row items-center justify-between gap-2 border-b border-border px-4 py-2.5 min-w-0">
        <Text class="flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-muted-foreground">
          {headerTitle()}
        </Text>
        <Button
          testID="swarm-inspector-close-btn"
          accessibilityLabel={t("common.close")}
          tooltip={<AppTooltip label={t("common.close")} shortcut="escape" placement="bottom" />}
          onPress={props.onClose}
          class="shrink-0 min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon name="x" size={12} class="tint-foreground" />
        </Button>
      </View>

      <Scroll class={props.docked ? "flex-1 min-w-0" : "w-full min-w-0"} contentClass="p-4 gap-3">
        {/* Task Inspector */}
        <If when={props.target().kind === "task"}>
          {() => (
            <>
              <If when={!selectedTask()}>
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.inspector.noDetails")}
                </Text>
              </If>
              <If when={selectedTask()}>
              {(tk) => {
                const wTone = () => {
                  const w = tk().worker;
                  return w ? actorBadgeClasses(w) : null;
                };
                return (
                  <View testID="swarm-task-inspector" class="w-full min-w-0 gap-3">
                    <View class="w-full min-w-0 flex-row items-start gap-2">
                      <Text class={taskStatusTextClass(tk().status)}>
                        {statusMark(tk().status)}
                      </Text>
                      <Text class="shrink-0 font-mono text-sm font-semibold text-foreground">
                        {tk().id}
                      </Text>
                      <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
                        {tk().title}
                      </Text>
                    </View>

                    <View class="flex-row flex-wrap items-center gap-2">
                      <View class="rounded bg-secondary px-2 py-0.5">
                        <Text class={taskStatusTextClass(tk().status)}>
                          {t(`swarm.taskStatus.${tk().status}`)}
                        </Text>
                      </View>
                      <If when={Boolean(tk().worker && wTone())}>
                        <Button
                          testID="swarm-inspector-worker-chip"
                          onPress={() => {
                            const w = tk().worker;
                            if (w) props.onSelectWorker(w);
                          }}
                          class={`min-h-6 flex-row items-center gap-1 rounded border px-2 py-0.5 hover:opacity-90 ${wTone()?.pillClass ?? ""}`}
                        >
                          <Text class={`font-mono text-xs font-semibold ${wTone()?.textClass ?? ""}`}>
                            {tk().worker ?? ""}
                          </Text>
                        </Button>
                      </If>
                      <If
                        when={(() => {
                          const o = tk().origin;
                          return o === "plan" ? null : o;
                        })()}
                      >
                        {(origin) => (
                          <View class="rounded bg-secondary px-2 py-0.5">
                            <Text class="text-xs text-muted-foreground">
                              {t(`swarm.origin.${origin()}`)}
                            </Text>
                          </View>
                        )}
                      </If>
                      <If when={Boolean(tk().durationText)}>
                        <Text class="font-mono text-xs text-muted-foreground">
                          {tk().durationText ?? ""}
                        </Text>
                      </If>
                      <If when={tk().tokens !== null}>
                        <Text class="font-mono text-xs text-muted-foreground">
                          {t("swarm.overview.tokensMeta", {
                            tokens: (tk().tokens ?? 0).toLocaleString(loc),
                          })}
                        </Text>
                      </If>
                    </View>

                    <Each
                      of={selectedTaskApprovals()}
                      key={(ap: PendingApproval) => ap.request_id}
                    >
                      {(ap) => (
                        <InlineApprovalCard
                          testID={`swarm-task-inline-approval-${ap().request_id}`}
                          approval={ap()}
                          onRespond={(decision) => {
                            const cur = ap();
                            void props.store.respondApproval(
                              cur.session_id,
                              cur.request_id,
                              cur.tool_name,
                              decision,
                            );
                          }}
                          onInspectAll={() => props.store.activeTab.set("approvals")}
                        />
                      )}
                    </Each>

                    <If when={tk().dependsOn.length > 0}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.dependsOn")}
                        </Text>
                        <View class="flex-row flex-wrap items-center gap-1.5">
                          <Each of={tk().dependsOn} key={(depId: string) => depId}>
                            {(depId) => {
                              const id = depId();
                              const depTask = () => taskById().get(id);
                              return (
                                <Button
                                  testID={`swarm-dep-chip-${id}`}
                                  onPress={() => {
                                    if (depTask()) props.onSelectTask(id);
                                  }}
                                  class="min-h-6 flex-row items-center gap-1 rounded border border-warn/50 bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                  <If when={depTask()}>
                                    {(dep) => (
                                      <Text class={taskStatusTextClass(dep().status)}>
                                        {statusMark(dep().status)}
                                      </Text>
                                    )}
                                  </If>
                                  <Text class="font-mono text-xs text-foreground">{id}</Text>
                                </Button>
                              );
                            }}
                          </Each>
                        </View>
                      </View>
                    </If>

                    <If when={(selectedTaskChain()?.directDownstream.length ?? 0) > 0}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.unblocks")}
                        </Text>
                        <View class="flex-row flex-wrap items-center gap-1.5">
                          <Each
                            of={selectedTaskChain()?.directDownstream ?? []}
                            key={(childId: string) => childId}
                          >
                            {(childId) => {
                              const id = childId();
                              const childTask = () => taskById().get(id);
                              return (
                                <Button
                                  testID={`swarm-downstream-chip-${id}`}
                                  onPress={() => {
                                    if (childTask()) props.onSelectTask(id);
                                  }}
                                  class="min-h-6 flex-row items-center gap-1 rounded border border-sky-500/50 bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                  <If when={childTask()}>
                                    {(child) => (
                                      <Text class={taskStatusTextClass(child().status)}>
                                        {statusMark(child().status)}
                                      </Text>
                                    )}
                                  </If>
                                  <Text class="font-mono text-xs text-sky-700 dark:text-sky-300">
                                    {id}
                                  </Text>
                                </Button>
                              );
                            }}
                          </Each>
                        </View>
                      </View>
                    </If>

                    <If when={Boolean(tk().lastAction)}>
                      <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.liveAction")}
                        </Text>
                        <Text class="w-full min-w-0 font-mono text-xs text-primary">
                          {`▸ ${tk().lastAction ?? ""}`}
                        </Text>
                      </View>
                    </If>

                    <If when={Boolean(tk().prompt)}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.prompt")}
                        </Text>
                        <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                          <TextView
                            markdown={tk().prompt ?? ""}
                            selectable
                            typography="compact"
                            class="w-full min-w-0 text-foreground"
                          />
                        </View>
                      </View>
                    </If>

                    <If when={Boolean(tk().summary)}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.summary")}
                        </Text>
                        <Text class="w-full min-w-0 text-xs text-foreground">
                          {tk().summary ?? ""}
                        </Text>
                      </View>
                    </If>

                    <If when={Boolean(tk().resultText)}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.result")}
                        </Text>
                        <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                          <TextView
                            markdown={tk().resultText ?? ""}
                            selectable
                            typography="compact"
                            class="w-full min-w-0 text-foreground"
                          />
                        </View>
                      </View>
                    </If>

                    <If when={Boolean(tk().worker)}>
                      <View class="w-full min-w-0 gap-1.5">
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {t("swarm.transcript.heading")}
                        </Text>
                        <SubagentTranscriptView
                          testID="swarm-task-transcript"
                          blocks={() => selectedTaskTranscript()}
                          droppedCount={() => props.run().subagentEventsDropped}
                        />
                      </View>
                    </If>
                    <If
                      when={
                        !tk().worker && !tk().prompt && !tk().summary && !tk().lastAction
                      }
                    >
                      <Text class="text-xs text-muted-foreground">
                        {t("swarm.inspector.noDetails")}
                      </Text>
                    </If>
                  </View>
                );
              }}
            </If>
            </>
          )}
        </If>

        {/* Worker Inspector */}
        <If when={props.target().kind === "worker"}>
          {() => (
            <>
              <If when={!workerDetail()}>
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.inspector.noDetails")}
                </Text>
              </If>
              <If when={workerDetail()}>
              {(detail) => {
                const tone = () => actorBadgeClasses(detail().worker.name);
                const shownTokens = () => detail().worker.liveTokens ?? detail().totalTokens;
                const shownCost = () => formatCostUsd(detail().worker.liveCost);
                return (
                  <View testID="swarm-worker-inspector" class="w-full min-w-0 gap-3">
                    <View class="flex-row flex-wrap items-center justify-between gap-2">
                      <View class="flex-row items-center gap-2">
                        <View class={`rounded border px-2 py-0.5 ${tone().pillClass}`}>
                          <Text class={`font-mono text-sm font-semibold ${tone().textClass}`}>
                            {detail().worker.name}
                          </Text>
                        </View>
                        <LivePulseDot
                          running={() => detail().worker.state === "working"}
                          activeClass={() => `text-xs font-semibold ${tone().dotClass}`}
                          idleClass={() => workerDotClass(detail().worker.state)}
                          glyph={() => workerDotGlyph(detail().worker.state)}
                        />
                        <Text class="text-xs text-muted-foreground">
                          {t(`swarm.workers.${detail().worker.state}`)}
                        </Text>
                      </View>
                      <Text class="font-mono text-xs text-muted-foreground">
                        {t("swarm.workers.stats", {
                          done: detail().worker.completedCount,
                          failed: detail().worker.failedCount,
                        })}
                      </Text>
                    </View>

                    <If when={shownTokens() !== null || shownCost() !== null}>
                      <View class="flex-row flex-wrap items-center gap-2">
                        <If when={shownTokens() !== null}>
                          <Text class="font-mono text-xs text-muted-foreground">
                            {t("swarm.overview.tokensMeta", {
                              tokens: (shownTokens() ?? 0).toLocaleString(loc),
                            })}
                          </Text>
                        </If>
                        <If when={shownCost() !== null}>
                          <Text class="font-mono text-xs text-muted-foreground">
                            {shownCost() ?? ""}
                          </Text>
                        </If>
                      </View>
                    </If>

                    <Each of={workerApprovals()} key={(ap: PendingApproval) => ap.request_id}>
                      {(ap) => (
                        <InlineApprovalCard
                          testID={`swarm-worker-inline-approval-${ap().request_id}`}
                          approval={ap()}
                          onRespond={(decision) => {
                            const cur = ap();
                            void props.store.respondApproval(
                              cur.session_id,
                              cur.request_id,
                              cur.tool_name,
                              decision,
                            );
                          }}
                          onJumpTask={(id) => props.onSelectTask(id)}
                          onInspectAll={() => props.store.activeTab.set("approvals")}
                        />
                      )}
                    </Each>

                    <If when={Boolean(detail().worker.currentTaskId)}>
                      <Button
                        testID="swarm-worker-active-task-btn"
                        onPress={() => {
                          const tid = detail().worker.currentTaskId;
                          if (tid) props.onSelectTask(tid);
                        }}
                        class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90"
                      >
                        <Text class="text-xs font-semibold text-primary-foreground">
                          {t("swarm.inspector.inspectActiveTask", {
                            id: detail().worker.currentTaskId ?? "",
                          })}
                        </Text>
                      </Button>
                    </If>

                    <If when={Boolean(detail().worker.lastAction)}>
                      <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("swarm.inspector.liveAction")}
                        </Text>
                        <Text class="w-full min-w-0 font-mono text-xs text-primary">
                          {`▸ ${detail().worker.lastAction ?? ""}`}
                        </Text>
                      </View>
                    </If>

                    <View class="w-full min-w-0 gap-1.5">
                      <Text class="text-xs font-semibold text-muted-foreground">
                        {t("swarm.transcript.heading")}
                      </Text>
                      <SubagentTranscriptView
                        testID="swarm-worker-transcript"
                        droppedCount={() => props.run().subagentEventsDropped}
                        blocks={() => workerTranscript()}
                      />
                    </View>

                    <View class="w-full min-w-0 gap-1.5">
                      <Text class="text-xs font-semibold text-muted-foreground">
                        {t("swarm.inspector.assignedTasks", { count: detail().tasks.length })}
                      </Text>
                      <If when={detail().tasks.length === 0}>
                        <Text class="text-xs text-muted-foreground">
                          {t("swarm.columns.empty")}
                        </Text>
                      </If>
                      <Each of={detail().tasks} key={(tk: SwarmTaskView) => tk.id}>
                        {(tk) => {
                          const tid = tk().id;
                          return (
                            <Button
                              testID={`swarm-worker-task-${tid}`}
                              onPress={() => props.onSelectTask(tid)}
                              class="w-full min-w-0 items-start rounded-lg border border-border bg-background p-2.5 gap-1 hover:bg-accent"
                            >
                              <View class="w-full flex-row items-center justify-between gap-2">
                                <View class="flex-row items-center gap-1.5">
                                  <Text class={taskStatusTextClass(tk().status)}>
                                    {statusMark(tk().status)}
                                  </Text>
                                  <Text class="font-mono text-xs font-semibold text-foreground">
                                    {tid}
                                  </Text>
                                </View>
                                <Text class={taskStatusTextClass(tk().status)}>
                                  {t(`swarm.taskStatus.${tk().status}`)}
                                </Text>
                              </View>
                              <Text class="w-full min-w-0 line-clamp-2 text-xs text-foreground">
                                {tk().title}
                              </Text>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>

                    <If when={detail().notes.length > 0}>
                      <View class="w-full min-w-0 gap-1.5">
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {t("swarm.tabs.notes", { count: detail().notes.length })}
                        </Text>
                        <Each
                          of={detail().notes.map((n, idx) => ({ idx, note: n }))}
                          key={(row: { idx: number; note: SwarmNoteEntry }) => row.idx}
                        >
                          {(row) => (
                            <View class="w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 px-2.5 py-2">
                              <Text class="w-full min-w-0 text-xs text-foreground">
                                {row().note.text}
                              </Text>
                            </View>
                          )}
                        </Each>
                      </View>
                    </If>

                    <If when={detail().activity.length > 0}>
                      <View class="w-full min-w-0 gap-1">
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {t("swarm.inspector.workerActivity", { count: detail().activity.length })}
                        </Text>
                        <Each
                          of={detail().activity.map((entry, idx) => ({ idx, entry }))}
                          key={(row: { idx: number; entry: SwarmActivityEntry }) => row.idx}
                        >
                          {(row) => (
                            <View class="w-full min-w-0 rounded-md border border-border/60 bg-background px-2 py-1.5">
                              <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                                {row().entry.text}
                              </Text>
                            </View>
                          )}
                        </Each>
                      </View>
                    </If>
                  </View>
                );
              }}
            </If>
            </>
          )}
        </If>

        {/* Verifier Inspector */}
        <If when={props.target().kind === "verifier"}>
          <View testID="swarm-verifier-inspector" class="w-full min-w-0 gap-3">
            <View class="flex-row flex-wrap items-center gap-2">
              <View class={verifierBadgeClass(props.run().verifier.state)}>
                <Text class={verifierTextClass(props.run().verifier.state)}>
                  {t(`swarm.verifier.${props.run().verifier.state}`)}
                </Text>
              </View>
              <If when={props.run().verifier.rounds !== null}>
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.verifier.rounds", { count: props.run().verifier.rounds ?? 0 })}
                </Text>
              </If>
              <If when={props.run().verifier.liveTokens !== null}>
                <Text class="font-mono text-xs text-muted-foreground">
                  {t("swarm.overview.tokensMeta", {
                    tokens: (props.run().verifier.liveTokens ?? 0).toLocaleString(loc),
                  })}
                </Text>
              </If>
              <If when={formatCostUsd(props.run().verifier.liveCost) !== null}>
                <Text class="font-mono text-xs text-muted-foreground">
                  {formatCostUsd(props.run().verifier.liveCost) ?? ""}
                </Text>
              </If>
            </View>

            <Each of={verifierApprovals()} key={(ap: PendingApproval) => ap.request_id}>
              {(ap) => (
                <InlineApprovalCard
                  testID={`swarm-verifier-inline-approval-${ap().request_id}`}
                  approval={ap()}
                  onRespond={(decision) => {
                    const cur = ap();
                    void props.store.respondApproval(
                      cur.session_id,
                      cur.request_id,
                      cur.tool_name,
                      decision,
                    );
                  }}
                  onInspectAll={() => props.store.activeTab.set("approvals")}
                />
              )}
            </Each>

            <If when={Boolean(props.run().verifier.lastAction)}>
              <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("swarm.inspector.liveAction")}
                </Text>
                <Text class="w-full min-w-0 font-mono text-xs text-primary">
                  {`▸ ${props.run().verifier.lastAction ?? ""}`}
                </Text>
              </View>
            </If>

            <View class="w-full min-w-0 gap-1.5">
              <Text class="text-xs font-semibold text-muted-foreground">
                {t("swarm.transcript.heading")}
              </Text>
              <SubagentTranscriptView
                testID="swarm-verifier-transcript"
                droppedCount={() => props.run().subagentEventsDropped}
                blocks={() => verifierTranscript()}
              />
            </View>

            <If when={Boolean(props.run().verifier.instructions)}>
              <View class="w-full min-w-0 gap-1">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("swarm.verifier.instructions")}
                </Text>
                <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                  <TextView
                    markdown={props.run().verifier.instructions ?? ""}
                    selectable
                    typography="compact"
                    class="w-full min-w-0 text-foreground"
                  />
                </View>
              </View>
            </If>

            <If when={Boolean(props.run().verifier.answer)}>
              <View class="w-full min-w-0 gap-1">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("swarm.verifier.answer")}
                </Text>
                <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                  <TextView
                    markdown={props.run().verifier.answer ?? ""}
                    selectable
                    typography="compact"
                    class="w-full min-w-0 text-foreground"
                  />
                </View>
              </View>
            </If>
            <If when={!props.run().verifier.answer}>
              <Text class="text-xs text-muted-foreground">
                {t("swarm.verifier.emptyAnswer")}
              </Text>
            </If>

            <If when={props.run().verifier.droppedFindings.length > 0}>
              <View class="w-full min-w-0 gap-1 rounded-lg border border-warn/40 bg-background p-2.5">
                <Text class="text-xs font-semibold text-warn">
                  {t("swarm.verifier.droppedFindings")}
                </Text>
                <Each
                  of={props.run().verifier.droppedFindings.map((finding, idx) => ({
                    idx,
                    finding,
                  }))}
                  key={(row: { idx: number; finding: string }) => row.idx}
                >
                  {(row) => (
                    <Text class="w-full min-w-0 text-xs text-foreground">
                      {`• ${row().finding}`}
                    </Text>
                  )}
                </Each>
              </View>
            </If>

            <If when={verifierActivity().length > 0}>
              <View class="w-full min-w-0 gap-1">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("swarm.inspector.workerActivity", { count: verifierActivity().length })}
                </Text>
                <Each
                  of={verifierActivity().map((entry, idx) => ({ idx, entry }))}
                  key={(row: { idx: number; entry: SwarmActivityEntry }) => row.idx}
                >
                  {(row) => (
                    <View class="w-full min-w-0 rounded-md border border-border/60 bg-background px-2 py-1.5">
                      <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                        {row().entry.text}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </View>
        </If>
      </Scroll>
    </View>
  );
}

export function SwarmBoard(props: { store: AdeStore }) {
  const { store } = props;
  const launcherOpen = signal(false);
  const launcherDraft = signal("");
  const launcherComposing = signal(false);
  const inspectorTarget = signal<InspectorTarget>(null);
  const hoveredTaskId = signal<string | null>(null);
  const inspectorWidth = signal(390);
  const boardFilter = signal("all");
  const detailTab = signal<DetailTab>("feed");
  const feedFilter = signal("all");
  const activityFilter = signal("all");

  const runs = () => store.allSwarmRuns();
  const hasRuns = computed(() => runs().length > 0);
  const activeRun = computed<SwarmRunView | null>(() => {
    const list = runs();
    if (list.length === 0) return null;
    const wanted = store.selectedSwarmRunId();
    return (wanted ? list.find((r) => r.id === wanted) : null) ?? list[0];
  });
  const hasActiveRun = computed(() => activeRun() !== null);
  const isActiveRunRunning = computed(() => activeRun()?.status === "running");

  const isWide = () => windowSize().width >= 1040;

  let lastRunId = "";
  effect(() => {
    const cur = activeRun();
    const id = cur?.id ?? "";
    if (id !== lastRunId) {
      lastRunId = id;
      inspectorTarget.set(null);
      hoveredTaskId.set(null);
      boardFilter.set("all");
      feedFilter.set("all");
      activityFilter.set("all");
      if (cur && !cur.rawOutput && detailTab() === "output") {
        detailTab.set("feed");
      }
    }
  });

  // Bind Escape to close the right Inspector drawer when Swarm Board is focused.
  effect(() => {
    const needsEscape =
      store.activeTab() === "swarm" &&
      inspectorTarget() !== null &&
      store.activeMenu() === null &&
      !store.commandPaletteOpen();
    if (!needsEscape) return;
    let dispose: (() => void) | null = null;
    try {
      const bound = keymap.bind(
        "escape",
        () => {
          inspectorTarget.set(null);
        },
        { when: "always", overFocused: true },
      );
      if (typeof bound === "function") {
        dispose = bound;
      }
    } catch {
      // Ignore if test host omits keymap.bind.
    }
    return () => {
      if (dispose) {
        try {
          dispose();
        } catch {
          // Ignore cleanup errors on test hosts.
        }
      }
    };
  });

  const selectedTaskId = () => {
    const tgt = inspectorTarget();
    return tgt?.kind === "task" ? tgt.taskId : null;
  };

  const toggleTask = (id: string) => {
    inspectorTarget.update((cur) =>
      cur?.kind === "task" && cur.taskId === id ? null : { kind: "task", taskId: id },
    );
  };

  const toggleWorker = (workerName: string) => {
    inspectorTarget.update((cur) =>
      cur?.kind === "worker" && cur.workerName === workerName
        ? null
        : { kind: "worker", workerName },
    );
  };

  const toggleVerifier = () => {
    inspectorTarget.update((cur) => (cur?.kind === "verifier" ? null : { kind: "verifier" }));
  };

  const focusTaskId = () => hoveredTaskId() ?? selectedTaskId();
  const depChain = computed(() => {
    const r = activeRun();
    return r ? computeDependencyChain(r.tasks, focusTaskId()) : null;
  });
  const getDepRole = (taskId: string) => taskDependencyRole(depChain(), taskId);

  return (
    <View class="flex-1 min-w-0 bg-background overflow-hidden">
      <If when={!hasRuns()}>
        {() => (
          <Scroll class="flex-1 bg-background min-w-0" contentClass="p-4 gap-3.5">
            <View testID="swarm-empty-state" class="w-full max-w-3xl self-center gap-4 min-w-0 py-6">
              <View class="rounded-xl border border-border bg-card p-6 gap-3 min-w-0 overflow-hidden">
                <View class="flex-row items-center gap-2">
                  <AppIcon name="kanban" size={18} class="tint-primary" />
                  <Text class="text-base font-semibold text-foreground">
                    {t("swarm.empty.title")}
                  </Text>
                </View>
                <Text class="w-full min-w-0 text-xs text-muted-foreground">
                  {t("swarm.empty.body")}
                </Text>
                <View class="rounded-lg border border-warn/40 bg-background px-3 py-2">
                  <Text class="w-full min-w-0 text-xs text-warn">
                    {t("swarm.empty.costNote")}
                  </Text>
                </View>
              </View>

              <SwarmLauncher
                store={store}
                draft={() => launcherDraft()}
                setDraft={(v) => launcherDraft.set(v)}
                composing={() => launcherComposing()}
                setComposing={(v) => launcherComposing.set(v)}
              />
            </View>
          </Scroll>
        )}
      </If>

      <If when={hasRuns()}>
        {() => (
          <ResizablePanelGroup
            axis="horizontal"
            class="flex-1 min-w-0 bg-background"
            handleClass="bg-border group-hover:bg-primary/60 group-active:bg-primary"
            handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-60 transition"
          >
            <ResizablePanel minSize={520} class="flex-col min-w-0 overflow-hidden bg-background">
              <Scroll class="flex-1 min-w-0" contentClass="p-4 gap-3.5">
                <View testID="swarm-board-root" class="w-full min-w-0 gap-3.5">
                  {/* Top Toolbar & Run Switcher */}
                  <View
                    testID="swarm-toolbar"
                    class="w-full min-w-0 overflow-hidden flex-row flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-card px-3 py-2"
                  >
                    <View class="flex-1 min-w-0 flex-row flex-wrap items-center gap-1.5">
                      <Each of={runs()} key={(r: SwarmRunView) => r.id}>
                        {(r) => {
                          const runId = r().id;
                          const toolCallId = r().toolCallId;
                          const selected = () => activeRun()?.id === runId;
                          return (
                            <Button
                              testID={`swarm-run-tab-${toolCallId}`}
                              selected={selected()}
                              onPress={() => store.selectedSwarmRunId.set(runId)}
                              class={
                                selected()
                                  ? "max-w-72 min-w-0 overflow-hidden min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary/60 bg-secondary px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                  : "max-w-72 min-w-0 overflow-hidden min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                              }
                            >
                              <LivePulseDot
                                running={() => r().status === "running"}
                                activeClass={() => runStatusTextClass(r().status)}
                                idleClass={() => runStatusTextClass(r().status)}
                                glyph={() => runStatusDot(r().status)}
                              />
                              <Text class="min-w-0 line-clamp-1 text-xs font-medium text-foreground">
                                {r().goal}
                              </Text>
                              <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                                {`${r().counts.done}/${r().counts.total}`}
                              </Text>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>

                    <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
                      <Button
                        testID="swarm-new-toggle-btn"
                        accessibilityLabel={
                          launcherOpen() ? t("common.close") : t("swarm.toolbar.newSwarm")
                        }
                        tooltip={
                          <AppTooltip
                            label={
                              launcherOpen() ? t("common.close") : t("swarm.toolbar.newSwarm")
                            }
                            placement="bottom"
                          />
                        }
                        onPress={() => launcherOpen.update((v) => !v)}
                        class="min-h-7 min-w-7 items-center justify-center rounded-lg border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon
                          name={launcherOpen() ? "x" : "plus"}
                          size={13}
                          class="tint-foreground"
                        />
                      </Button>
                      <If when={isActiveRunRunning()}>
                        <Button
                          testID="swarm-stop-btn"
                          accessibilityLabel={t("swarm.toolbar.stop")}
                          tooltip={
                            <AppTooltip label={t("swarm.toolbar.stop")} placement="bottom" />
                          }
                          onPress={() => {
                            const cur = activeRun();
                            if (cur) void store.cancelTurnForSession(cur.sessionId);
                          }}
                          class="min-h-7 min-w-7 items-center justify-center rounded-lg bg-destructive px-1.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="square" size={12} class="tint-destructive-foreground" />
                        </Button>
                      </If>
                      <Button
                        testID="swarm-open-chat-btn"
                        accessibilityLabel={t("swarm.toolbar.openChat")}
                        tooltip={
                          <AppTooltip label={t("swarm.toolbar.openChat")} placement="bottom" />
                        }
                        onPress={() => {
                          const cur = activeRun();
                          if (cur) {
                            void store.selectSession(cur.sessionId);
                          }
                          store.activeTab.set("chat");
                        }}
                        class="min-h-7 min-w-7 items-center justify-center rounded-lg border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="external-link" size={13} class="tint-foreground" />
                      </Button>
                    </View>
                  </View>

                  {/* Collapsible New Swarm Launcher — kept in <If> so live updates preserve input focus */}
                  <If when={launcherOpen()}>
                    {() => (
                      <SwarmLauncher
                        store={store}
                        draft={() => launcherDraft()}
                        setDraft={(v) => launcherDraft.set(v)}
                        composing={() => launcherComposing()}
                        setComposing={(v) => launcherComposing.set(v)}
                        onSubmitted={() => launcherOpen.set(false)}
                      />
                    )}
                  </If>

                  <If when={hasActiveRun()}>
                    {() => {
                      const run = () => activeRun()!;
                      const loc = currentLocaleTag();

                      const filteredTasks = computed(() => {
                        const cur = run();
                        const filter = boardFilter();
                        return cur.tasks.filter((tk) => {
                          if (filter === "all") return true;
                          if (filter === "origin:extra") return tk.origin !== "plan";
                          if (filter.startsWith("worker:")) {
                            return tk.worker === filter.slice(7);
                          }
                          return true;
                        });
                      });
                      const todoTasks = computed(() =>
                        filteredTasks().filter((tk) => tk.status === "todo"),
                      );
                      const doingTasks = computed(() =>
                        filteredTasks().filter((tk) => tk.status === "doing"),
                      );
                      const doneTasks = computed(() =>
                        filteredTasks().filter((tk) => tk.status === "done"),
                      );
                      const issuesTasks = computed(() =>
                        filteredTasks().filter(
                          (tk) => tk.status === "failed" || tk.status === "skipped",
                        ),
                      );
                      const extraOriginCount = computed(
                        () => run().tasks.filter((tk) => tk.origin !== "plan").length,
                      );
                      const workersWithTasks = computed(() => {
                        const cur = run();
                        return cur.workers.filter((w) =>
                          cur.tasks.some((tk) => tk.worker === w.name),
                        );
                      });
                      const matchedApprovals = computed(() => {
                        const cur = run();
                        const pending = store.snapshots()[cur.sessionId]?.pending_approvals ?? [];
                        return matchSwarmApprovals(pending, cur);
                      });
                      const activeBannerApprovals = computed(() =>
                        matchedApprovals().relevant.slice(0, 1),
                      );
                      const getApprovalCount = (taskId: string) =>
                        matchedApprovals().byTaskId[taskId]?.length ?? 0;
                      const activeWorkersCount = computed(
                        () => run().workers.filter((w) => w.state === "working").length,
                      );
                      const workerCountTotal = computed(() =>
                        Math.max(run().workers.length, run().plannedWorkers ?? 0),
                      );
                      const feedItems = computed(() => buildSwarmFeed(run()));
                      const filteredFeed = computed(() =>
                        filterSwarmFeed(feedItems(), feedFilter()),
                      );
                      const feedActors = computed(() =>
                        Array.from(new Set(feedItems().map((e) => e.actor))),
                      );
                      const filteredActivity = computed(() => {
                        const f = activityFilter();
                        const list = run().activity;
                        return f === "all" ? list : list.filter((e) => e.actor === f);
                      });
                      const actorFilters = computed(() => [
                        "all",
                        ...Array.from(new Set(run().activity.map((e) => e.actor))),
                      ]);
                      const segments = computed(() => {
                        const cur = run();
                        return cur.tasks.length > 0
                          ? cur.tasks.map((tk) => ({ key: tk.id, status: tk.status }))
                          : [{ key: "__empty__", status: "todo" as SwarmTaskStatus }];
                      });
                      const verifierApCount = computed(
                        () => matchedApprovals().byActor.verifier?.length ?? 0,
                      );
                      const verifierTone = actorBadgeClasses("verifier");
                      const depChainWithLinks = computed(() => {
                        const chain = depChain();
                        if (!chain || (chain.upstream.size === 0 && chain.downstream.size === 0)) {
                          return null;
                        }
                        return chain;
                      });

                      return (
                        <>
                          {/* Inline Pending Approval Banner — keyed by request_id so resolving A never reuses focus for B */}
                          <Each
                            of={activeBannerApprovals()}
                            key={(ap: PendingApproval) => ap.request_id}
                          >
                            {(ap) => {
                              const requestId = ap().request_id;
                              const sessionId = ap().session_id;
                              const toolName = ap().tool_name;
                              const isTrust = isProjectTrustApproval(ap());
                              const apActor = () => ap().origin?.actor ?? null;
                              const apTask = () => ap().origin?.taskId ?? null;
                              return (
                                <View
                                  testID="swarm-approval-banner"
                                  role="alert"
                                  accessibilityLiveRegion="assertive"
                                  class="w-full min-w-0 overflow-hidden rounded-xl border border-primary/50 bg-card p-3.5 gap-2"
                                >
                                  <View class="flex-row flex-wrap items-center gap-1.5">
                                    <If when={apActor()}>
                                      {(actor) => {
                                        const tone = () => actorBadgeClasses(actor());
                                        return (
                                          <Button
                                            testID="swarm-approval-origin-actor"
                                            onPress={() => {
                                              const a = actor();
                                              inspectorTarget.set(
                                                a === "verifier"
                                                  ? { kind: "verifier" }
                                                  : { kind: "worker", workerName: a },
                                              );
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
                                          testID="swarm-approval-origin-task"
                                          onPress={() =>
                                            inspectorTarget.set({ kind: "task", taskId: taskId() })
                                          }
                                          class="min-h-5 rounded border border-border bg-background px-1.5 py-0.5 hover:bg-accent"
                                        >
                                          <Text class="font-mono text-xs font-medium text-primary">
                                            {taskId()}
                                          </Text>
                                        </Button>
                                      )}
                                    </If>
                                    <If when={!apActor() && !apTask()}>
                                      <View
                                        testID="swarm-approval-origin-unknown"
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
                                  <View class="flex-row flex-wrap gap-2">
                                    <Button
                                      testID="swarm-approval-allow-btn"
                                      onPress={() => {
                                        void store.respondApproval(
                                          sessionId,
                                          requestId,
                                          toolName,
                                          isTrust ? "allow_always" : "allow_once",
                                        );
                                      }}
                                      class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                                    >
                                      <AppIcon
                                        name={isTrust ? "shield-check" : "check"}
                                        size={12}
                                        class="tint-primary-foreground"
                                      />
                                      <Text class="text-xs font-medium text-primary-foreground">
                                        {isTrust ? t("chat.trustRemember") : t("chat.allowOnce")}
                                      </Text>
                                    </Button>
                                    <Button
                                      testID="swarm-approval-reject-btn"
                                      onPress={() => {
                                        void store.respondApproval(
                                          sessionId,
                                          requestId,
                                          toolName,
                                          "reject",
                                        );
                                      }}
                                      class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-destructive px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                                    >
                                      <AppIcon
                                        name="x"
                                        size={12}
                                        class="tint-destructive-foreground"
                                      />
                                      <Text class="text-xs font-medium text-destructive-foreground">
                                        {isTrust ? t("chat.dontTrust") : t("chat.reject")}
                                      </Text>
                                    </Button>
                                    <Button
                                      testID="swarm-approval-inspect-btn"
                                      onPress={() => store.activeTab.set("approvals")}
                                      class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                    >
                                      <AppIcon name="eye" size={12} class="tint-foreground" />
                                      <Text class="text-xs font-medium text-foreground">
                                        {t("chat.inspectPayload")}
                                      </Text>
                                    </Button>
                                  </View>
                                </View>
                              );
                            }}
                          </Each>

                          {/* Overview & Goal Card */}
                          <View
                            testID="swarm-overview-card"
                            class="w-full min-w-0 overflow-hidden rounded-xl border border-border bg-card p-4 gap-3"
                          >
                            <View class="w-full min-w-0 flex-row flex-wrap items-start justify-between gap-2">
                              <Text
                                testID="swarm-goal-text"
                                class="flex-1 min-w-0 text-sm font-semibold text-foreground"
                              >
                                {run().goal}
                              </Text>
                              <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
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
                                <View class={verifierBadgeClass(run().verifier.state)}>
                                  <Text class={verifierTextClass(run().verifier.state)}>
                                    {`${t("swarm.verifier.label")}: ${t(`swarm.verifier.${run().verifier.state}`)}`}
                                  </Text>
                                </View>
                              </View>
                            </View>

                            <View class="w-full min-w-0 flex-row flex-wrap items-center gap-3">
                              <Text class="min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                {`${run().workspaceLabel} · ${run().sessionLabel}`}
                              </Text>
                              <Text class="shrink-0 text-xs text-muted-foreground">
                                {t("swarm.overview.workersMeta", {
                                  active: activeWorkersCount(),
                                  total: workerCountTotal(),
                                })}
                              </Text>
                              <View class="shrink-0 flex-row items-center gap-1">
                                <AppIcon name="clock" size={12} class="tint-muted-foreground" />
                                <LiveElapsedText
                                  testID="swarm-elapsed-text"
                                  startedAtMs={() => run().startedAtMs}
                                  finishedAtMs={() => run().finishedAtMs}
                                  running={() => run().status === "running"}
                                />
                              </View>
                              <If when={run().totalTokens !== null}>
                                <Text
                                  testID="swarm-total-tokens"
                                  class="shrink-0 font-mono text-xs text-muted-foreground"
                                >
                                  {t("swarm.overview.tokensMeta", {
                                    tokens: (run().totalTokens ?? 0).toLocaleString(loc),
                                  })}
                                </Text>
                              </If>
                              <If when={formatCostUsd(run().totalCost) !== null}>
                                <Text
                                  testID="swarm-total-cost"
                                  class="shrink-0 font-mono text-xs text-muted-foreground"
                                >
                                  {formatCostUsd(run().totalCost) ?? ""}
                                </Text>
                              </If>
                              <If when={run().verifier.rounds !== null}>
                                <Text class="shrink-0 text-xs text-muted-foreground">
                                  {t("swarm.verifier.rounds", {
                                    count: run().verifier.rounds ?? 0,
                                  })}
                                </Text>
                              </If>
                            </View>

                            <View class="w-full min-w-0 gap-1.5">
                              <View testID="swarm-progress-bar" class="w-full min-w-0 flex-row gap-1">
                                <Each
                                  of={segments()}
                                  key={(seg: { key: string; status: SwarmTaskStatus }) => seg.key}
                                >
                                  {(seg) => <View class={segmentClass(seg().status)} />}
                                </Each>
                              </View>
                              <Text class="w-full min-w-0 text-xs text-muted-foreground">
                                {progressSummaryText(run())}
                              </Text>
                            </View>

                            <If when={Boolean(run().refusal)}>
                              <View
                                testID="swarm-notice-banner"
                                class="w-full min-w-0 rounded-lg border border-destructive/40 bg-background px-3 py-2"
                              >
                                <Text class="w-full min-w-0 text-xs text-destructive">
                                  {run().refusal ?? ""}
                                </Text>
                              </View>
                            </If>
                            <If when={!run().refusal && run().status === "cancelled"}>
                              <View
                                testID="swarm-notice-banner"
                                class="w-full min-w-0 rounded-lg border border-warn/40 bg-background px-3 py-2"
                              >
                                <Text class="w-full min-w-0 text-xs text-warn">
                                  {t("swarm.overview.cancelledNotice")}
                                </Text>
                              </View>
                            </If>
                          </View>

                          {/* Workers & Verifier Strip */}
                          <View testID="swarm-workers-strip" class="w-full min-w-0 gap-1.5">
                            <Text class="px-1 text-xs font-semibold text-muted-foreground">
                              {t("swarm.workers.heading")}
                            </Text>
                            <View class="w-full min-w-0 flex-row flex-wrap gap-2">
                              <Each of={run().workers} key={(w: SwarmWorkerView) => w.name}>
                                {(w) => {
                                  const workerName = w().name;
                                  const tone = actorBadgeClasses(workerName);
                                  const apCount = () =>
                                    matchedApprovals().byActor[workerName]?.length ?? 0;
                                  const isSelected = () => {
                                    const tgt = inspectorTarget();
                                    return tgt?.kind === "worker" && tgt.workerName === workerName;
                                  };
                                  return (
                                    <Button
                                      testID={`swarm-worker-${workerName}`}
                                      selected={isSelected()}
                                      onPress={() => toggleWorker(workerName)}
                                      class={
                                        isSelected()
                                          ? `min-w-40 max-w-64 overflow-hidden items-start rounded-lg border bg-card px-3 py-2 gap-0.5 focus-visible:ring-2 focus-visible:ring-ring ${tone.activePillClass}`
                                          : apCount() > 0
                                            ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-warn bg-warn/10 px-3 py-2 gap-0.5 hover:bg-warn/15 focus-visible:ring-2 focus-visible:ring-ring"
                                            : w().state === "working"
                                              ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-primary/50 bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                              : "min-w-36 max-w-60 overflow-hidden items-start rounded-lg border border-border bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                      }
                                    >
                                      <View class="w-full min-w-0 flex-row items-center justify-between gap-2">
                                        <View class="flex-row items-center gap-1.5 min-w-0">
                                          <LivePulseDot
                                            running={() => w().state === "working"}
                                            activeClass={`shrink-0 text-xs font-semibold ${tone.dotClass}`}
                                            idleClass={() => workerDotClass(w().state)}
                                            glyph={() => workerDotGlyph(w().state)}
                                          />
                                          <Text
                                            class={`font-mono text-xs font-semibold ${tone.textClass}`}
                                          >
                                            {workerName}
                                          </Text>
                                          <Text class="text-xs text-muted-foreground">
                                            {t(`swarm.workers.${w().state}`)}
                                          </Text>
                                          <If when={apCount() > 0}>
                                            <View
                                              testID={`swarm-worker-approval-${workerName}`}
                                              class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                                            >
                                              <Text class="font-mono text-xs font-semibold text-warn">
                                                {`${apCount()}`}
                                              </Text>
                                            </View>
                                          </If>
                                        </View>
                                        <If when={w().completedCount > 0 || w().failedCount > 0}>
                                          <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                                            {t("swarm.workers.stats", {
                                              done: w().completedCount,
                                              failed: w().failedCount,
                                            })}
                                          </Text>
                                        </If>
                                      </View>
                                      <If when={Boolean(w().currentTaskId)}>
                                        <Text class="w-full min-w-0 line-clamp-1 text-xs font-medium text-foreground">
                                          {`${w().currentTaskId ?? ""}: ${w().currentTaskTitle ?? ""}`}
                                        </Text>
                                      </If>
                                      <If when={Boolean(w().lastAction)}>
                                        <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                          {`▸ ${w().lastAction ?? ""}`}
                                        </Text>
                                      </If>
                                      <If when={w().liveTokens !== null}>
                                        <Text class="font-mono text-xs text-muted-foreground">
                                          {t("swarm.overview.tokensMeta", {
                                            tokens: (w().liveTokens ?? 0).toLocaleString(loc),
                                          })}
                                        </Text>
                                      </If>
                                    </Button>
                                  );
                                }}
                              </Each>

                              {/* Verifier Card */}
                              <Button
                                testID="swarm-worker-verifier"
                                selected={inspectorTarget()?.kind === "verifier"}
                                onPress={toggleVerifier}
                                class={
                                  inspectorTarget()?.kind === "verifier"
                                    ? `min-w-40 max-w-64 overflow-hidden items-start rounded-lg border bg-card px-3 py-2 gap-0.5 focus-visible:ring-2 focus-visible:ring-ring ${verifierTone.activePillClass}`
                                    : verifierApCount() > 0
                                      ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-warn bg-warn/10 px-3 py-2 gap-0.5 hover:bg-warn/15 focus-visible:ring-2 focus-visible:ring-ring"
                                      : run().verifier.state === "running"
                                        ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-primary/50 bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                        : "min-w-36 max-w-60 overflow-hidden items-start rounded-lg border border-border bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <View class="w-full min-w-0 flex-row items-center justify-between gap-2">
                                  <View class="flex-row items-center gap-1.5 min-w-0">
                                    <AppIcon
                                      name="shield-check"
                                      size={12}
                                      class="tint-foreground"
                                    />
                                    <Text class={`text-xs font-semibold ${verifierTone.textClass}`}>
                                      {t("swarm.verifier.label")}
                                    </Text>
                                    <If when={verifierApCount() > 0}>
                                      <View
                                        testID="swarm-worker-approval-verifier"
                                        class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                                      >
                                        <Text class="font-mono text-xs font-semibold text-warn">
                                          {`${verifierApCount()}`}
                                        </Text>
                                      </View>
                                    </If>
                                  </View>
                                  <Text class={verifierTextClass(run().verifier.state)}>
                                    {t(`swarm.verifier.${run().verifier.state}`)}
                                  </Text>
                                </View>
                                <If when={Boolean(run().verifier.lastAction)}>
                                  <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                    {`▸ ${run().verifier.lastAction ?? ""}`}
                                  </Text>
                                </If>
                                <If
                                  when={
                                    !run().verifier.lastAction && run().verifier.rounds !== null
                                  }
                                >
                                  <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                    {t("swarm.verifier.rounds", {
                                      count: run().verifier.rounds ?? 0,
                                    })}
                                  </Text>
                                </If>
                                <If when={run().verifier.liveTokens !== null}>
                                  <Text class="font-mono text-xs text-muted-foreground">
                                    {t("swarm.overview.tokensMeta", {
                                      tokens: (run().verifier.liveTokens ?? 0).toLocaleString(loc),
                                    })}
                                  </Text>
                                </If>
                              </Button>
                            </View>
                          </View>

                          {/* Kanban Quick Filter Bar */}
                          <If when={workersWithTasks().length > 0 || extraOriginCount() > 0}>
                            <View
                              testID="swarm-board-filters"
                              class="w-full min-w-0 flex-row flex-wrap items-center gap-1.5"
                            >
                              <Button
                                testID="swarm-filter-all"
                                selected={boardFilter() === "all"}
                                onPress={() => boardFilter.set("all")}
                                class={
                                  boardFilter() === "all"
                                    ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                    : "min-h-6 justify-center rounded-md border border-border bg-card px-2 py-0.5 hover:bg-accent"
                                }
                              >
                                <Text
                                  class={
                                    boardFilter() === "all"
                                      ? "text-xs font-medium text-primary-foreground"
                                      : "text-xs text-foreground"
                                  }
                                >
                                  {t("swarm.filters.all", { count: run().tasks.length })}
                                </Text>
                              </Button>
                              <Each of={workersWithTasks()} key={(w: SwarmWorkerView) => w.name}>
                                {(w) => {
                                  const workerName = w().name;
                                  const key = `worker:${workerName}`;
                                  const tone = actorBadgeClasses(workerName);
                                  const active = () => boardFilter() === key;
                                  const count = () =>
                                    run().tasks.filter((tk) => tk.worker === workerName).length;
                                  return (
                                    <Button
                                      testID={`swarm-filter-worker-${workerName}`}
                                      selected={active()}
                                      onPress={() =>
                                        boardFilter.update((cur) => (cur === key ? "all" : key))
                                      }
                                      class={
                                        active()
                                          ? `min-h-6 justify-center rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                                          : `min-h-6 justify-center rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                                      }
                                    >
                                      <Text class={`font-mono text-xs font-medium ${tone.textClass}`}>
                                        {`${workerName} (${count()})`}
                                      </Text>
                                    </Button>
                                  );
                                }}
                              </Each>
                              <If when={extraOriginCount() > 0}>
                                <Button
                                  testID="swarm-filter-origin-extra"
                                  selected={boardFilter() === "origin:extra"}
                                  onPress={() =>
                                    boardFilter.update((cur) =>
                                      cur === "origin:extra" ? "all" : "origin:extra",
                                    )
                                  }
                                  class={
                                    boardFilter() === "origin:extra"
                                      ? "min-h-6 justify-center rounded-md border border-warn bg-warn/20 px-2 py-0.5"
                                      : "min-h-6 justify-center rounded-md border border-border bg-card px-2 py-0.5 hover:bg-accent"
                                  }
                                >
                                  <Text class="text-xs font-medium text-foreground">
                                    {t("swarm.filters.extra", { count: extraOriginCount() })}
                                  </Text>
                                </Button>
                              </If>
                            </View>
                          </If>

                          {/* Dependency Chain Hint Strip */}
                          <If when={depChainWithLinks()}>
                            {(chain) => (
                              <View
                                testID="swarm-dep-chain-hint"
                                class="w-full min-w-0 flex-row flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-1.5"
                              >
                                <Text class="font-mono text-xs font-semibold text-foreground">
                                  {t("swarm.dep.chainHint", {
                                    id: chain().focusId,
                                    up: chain().upstream.size,
                                    down: chain().downstream.size,
                                  })}
                                </Text>
                              </View>
                            )}
                          </If>

                          {/* Kanban Columns */}
                          <View
                            testID="swarm-kanban-columns"
                            class="w-full min-w-0 flex-row items-start gap-3"
                          >
                            <KanbanColumn
                              testID="swarm-col-todo"
                              title={t("swarm.columns.todo")}
                              dotClass="shrink-0 text-xs text-muted-foreground"
                              tasks={() => todoTasks()}
                              selectedTaskId={selectedTaskId}
                              getDepRole={getDepRole}
                              getApprovalCount={getApprovalCount}
                              onSelectTask={toggleTask}
                              onHoverTask={(id) => hoveredTaskId.set(id)}
                            />
                            <KanbanColumn
                              testID="swarm-col-doing"
                              title={t("swarm.columns.doing")}
                              dotClass="shrink-0 text-xs font-semibold text-primary"
                              tasks={() => doingTasks()}
                              selectedTaskId={selectedTaskId}
                              getDepRole={getDepRole}
                              getApprovalCount={getApprovalCount}
                              onSelectTask={toggleTask}
                              onHoverTask={(id) => hoveredTaskId.set(id)}
                            />
                            <KanbanColumn
                              testID="swarm-col-done"
                              title={t("swarm.columns.done")}
                              dotClass="shrink-0 text-xs font-semibold text-ok"
                              tasks={() => doneTasks()}
                              selectedTaskId={selectedTaskId}
                              getDepRole={getDepRole}
                              getApprovalCount={getApprovalCount}
                              onSelectTask={toggleTask}
                              onHoverTask={(id) => hoveredTaskId.set(id)}
                            />
                            <If when={issuesTasks().length > 0}>
                              <KanbanColumn
                                testID="swarm-col-issues"
                                title={t("swarm.columns.issues")}
                                dotClass="shrink-0 text-xs font-semibold text-destructive"
                                tasks={() => issuesTasks()}
                                selectedTaskId={selectedTaskId}
                                getDepRole={getDepRole}
                                getApprovalCount={getApprovalCount}
                                showStatusPill
                                onSelectTask={toggleTask}
                                onHoverTask={(id) => hoveredTaskId.set(id)}
                              />
                            </If>
                          </View>

                          {/* Narrow-viewport stacked Inspector (< 1040pt) */}
                          <If when={!isWide() && inspectorTarget() !== null}>
                            {() => (
                              <SwarmInspectorPanel
                                store={store}
                                run={() => activeRun()!}
                                approvals={() => matchedApprovals()}
                                target={() => inspectorTarget()!}
                                docked={false}
                                onClose={() => inspectorTarget.set(null)}
                                onSelectTask={(id) =>
                                  inspectorTarget.set({ kind: "task", taskId: id })
                                }
                                onSelectWorker={(name) =>
                                  inspectorTarget.set({ kind: "worker", workerName: name })
                                }
                              />
                            )}
                          </If>

                          {/* Bottom Detail Panel: Board Feed / Activity / Notes / Verifier / Raw Output */}
                          <View
                            testID="swarm-detail-panel"
                            class="w-full min-w-0 overflow-hidden rounded-xl border border-border bg-card p-3.5 gap-3"
                          >
                            <View class="w-full min-w-0 flex-row flex-wrap items-center gap-1.5 border-b border-border/70 pb-2">
                              <Button
                                testID="swarm-tab-feed"
                                selected={detailTab() === "feed"}
                                onPress={() => detailTab.set("feed")}
                                class={
                                  detailTab() === "feed"
                                    ? "min-h-7 flex-row items-center gap-1.5 rounded-lg bg-secondary border border-primary/40 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                    : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <AppIcon name="kanban" size={12} class="tint-foreground" />
                                <Text class="text-xs font-medium text-foreground">
                                  {t("swarm.tabs.feed", { count: feedItems().length })}
                                </Text>
                              </Button>
                              <Button
                                testID="swarm-tab-activity"
                                selected={detailTab() === "activity"}
                                onPress={() => detailTab.set("activity")}
                                class={
                                  detailTab() === "activity"
                                    ? "min-h-7 flex-row items-center gap-1.5 rounded-lg bg-secondary border border-primary/40 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                    : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <AppIcon name="activity" size={12} class="tint-foreground" />
                                <Text class="text-xs font-medium text-foreground">
                                  {t("swarm.tabs.activity", { count: run().activity.length })}
                                </Text>
                              </Button>
                              <Button
                                testID="swarm-tab-notes"
                                selected={detailTab() === "notes"}
                                onPress={() => detailTab.set("notes")}
                                class={
                                  detailTab() === "notes"
                                    ? "min-h-7 flex-row items-center gap-1.5 rounded-lg bg-secondary border border-primary/40 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                    : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <AppIcon name="file-text" size={12} class="tint-foreground" />
                                <Text class="text-xs font-medium text-foreground">
                                  {t("swarm.tabs.notes", { count: run().notes.length })}
                                </Text>
                              </Button>
                              <Button
                                testID="swarm-tab-verifier"
                                selected={detailTab() === "verifier"}
                                onPress={() => detailTab.set("verifier")}
                                class={
                                  detailTab() === "verifier"
                                    ? "min-h-7 flex-row items-center gap-1.5 rounded-lg bg-secondary border border-primary/40 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                    : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                }
                              >
                                <AppIcon name="shield-check" size={12} class="tint-foreground" />
                                <Text class="text-xs font-medium text-foreground">
                                  {t("swarm.tabs.verifier", {
                                    state: t(`swarm.verifier.${run().verifier.state}`),
                                  })}
                                </Text>
                              </Button>
                              <If when={Boolean(run().rawOutput)}>
                                <Button
                                  testID="swarm-tab-output"
                                  selected={detailTab() === "output"}
                                  onPress={() => detailTab.set("output")}
                                  class={
                                    detailTab() === "output"
                                      ? "min-h-7 flex-row items-center gap-1.5 rounded-lg bg-secondary border border-primary/40 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                      : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-transparent bg-transparent px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                                  }
                                >
                                  <AppIcon name="terminal" size={12} class="tint-foreground" />
                                  <Text class="text-xs font-medium text-foreground">
                                    {t("swarm.tabs.output")}
                                  </Text>
                                </Button>
                              </If>
                            </View>

                            <If when={detailTab() === "feed"}>
                              <View testID="swarm-feed-list" class="w-full min-w-0 gap-2">
                                <View class="flex-row flex-wrap items-center gap-1.5">
                                  {(["all", "milestones", "notes"] as const).map((preset) => {
                                    const active = () => feedFilter() === preset;
                                    return (
                                      <Button
                                        testID={`swarm-feed-filter-${preset}`}
                                        selected={active()}
                                        onPress={() => feedFilter.set(preset)}
                                        class={
                                          active()
                                            ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                            : "min-h-6 justify-center rounded-md border border-border bg-background px-2 py-0.5 hover:bg-accent"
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
                                  <Each of={feedActors()} key={(actor: string) => actor}>
                                    {(actor) => {
                                      const name = actor();
                                      const tone = actorBadgeClasses(name);
                                      const active = () => feedFilter() === name;
                                      return (
                                        <Button
                                          testID={`swarm-feed-filter-${name}`}
                                          selected={active()}
                                          onPress={() => feedFilter.set(name)}
                                          class={
                                            active()
                                              ? `min-h-6 justify-center rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                                              : `min-h-6 justify-center rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                                          }
                                        >
                                          <Text
                                            class={`font-mono text-xs font-medium ${tone.textClass}`}
                                          >
                                            {`@${name}`}
                                          </Text>
                                        </Button>
                                      );
                                    }}
                                  </Each>
                                </View>

                                <If when={filteredFeed().length === 0}>
                                  <Text class="text-xs text-muted-foreground">
                                    {t("swarm.feed.empty")}
                                  </Text>
                                </If>
                                <If when={filteredFeed().length > 0}>
                                  <Scroll class="max-h-72 w-full min-w-0" contentClass="gap-1.5">
                                    <Each of={filteredFeed()} key={(item: SwarmFeedItem) => item.id}>
                                      {(item) => {
                                        const tone = () => actorBadgeClasses(item().actor);
                                        const isNote = () => item().kind === "note";
                                        return (
                                          <View
                                            class={
                                              isNote()
                                                ? "w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 gap-1"
                                                : "w-full min-w-0 rounded-lg border border-border/70 bg-background px-3 py-2 gap-1"
                                            }
                                          >
                                            <View class="w-full min-w-0 flex-row flex-wrap items-center justify-between gap-1.5">
                                              <View class="flex-row flex-wrap items-center gap-1.5">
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
                                                    testID={`swarm-feed-task-${taskId()}`}
                                                    onPress={() =>
                                                      inspectorTarget.set({
                                                        kind: "task",
                                                        taskId: taskId(),
                                                      })
                                                    }
                                                    class="min-h-5 rounded border border-border bg-card px-1.5 py-0.5 hover:bg-accent"
                                                  >
                                                    <Text class="font-mono text-xs font-medium text-primary">
                                                      {taskId()}
                                                    </Text>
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
                                  </Scroll>
                                </If>
                              </View>
                            </If>

                            <If when={detailTab() === "activity"}>
                              <View testID="swarm-activity-list" class="w-full min-w-0 gap-2">
                                <If when={actorFilters().length > 2}>
                                  <View class="flex-row flex-wrap items-center gap-1.5">
                                    <Each of={actorFilters()} key={(actor: string) => actor}>
                                      {(actor) => {
                                        const name = actor();
                                        const active = () => activityFilter() === name;
                                        return (
                                          <Button
                                            testID={`swarm-activity-filter-${name}`}
                                            selected={active()}
                                            onPress={() => activityFilter.set(name)}
                                            class={
                                              active()
                                                ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                                : "min-h-6 justify-center rounded-md border border-border bg-background px-2 py-0.5 hover:bg-accent"
                                            }
                                          >
                                            <Text
                                              class={
                                                active()
                                                  ? "font-mono text-xs font-medium text-primary-foreground"
                                                  : "font-mono text-xs text-foreground"
                                              }
                                            >
                                              {name === "all" ? t("swarm.activity.all") : name}
                                            </Text>
                                          </Button>
                                        );
                                      }}
                                    </Each>
                                  </View>
                                </If>

                                <If when={filteredActivity().length === 0}>
                                  <Text class="text-xs text-muted-foreground">
                                    {t("swarm.activity.empty")}
                                  </Text>
                                </If>
                                <If when={filteredActivity().length > 0}>
                                  <Scroll class="max-h-64 w-full min-w-0" contentClass="gap-1">
                                    <Each
                                      of={filteredActivity().map((entry, idx) => ({ idx, entry }))}
                                      key={(row: { idx: number; entry: SwarmActivityEntry }) =>
                                        row.idx
                                      }
                                    >
                                      {(row) => (
                                        <View class="w-full min-w-0 flex-row items-start gap-2 rounded-md border border-border/60 bg-background px-2.5 py-1.5">
                                          <Text
                                            class={`shrink-0 font-mono ${activityKindClass(row().entry.kind)}`}
                                          >
                                            {row().entry.actor}
                                          </Text>
                                          <Text class="flex-1 min-w-0 font-mono text-xs text-foreground">
                                            {row().entry.text}
                                          </Text>
                                        </View>
                                      )}
                                    </Each>
                                  </Scroll>
                                </If>
                              </View>
                            </If>

                            <If when={detailTab() === "notes"}>
                              <View testID="swarm-notes-list" class="w-full min-w-0 gap-2">
                                <If when={run().notes.length === 0}>
                                  <Text class="text-xs text-muted-foreground">
                                    {t("swarm.notes.empty")}
                                  </Text>
                                </If>
                                <Each
                                  of={run().notes.map((note, idx) => ({ idx, note }))}
                                  key={(row: { idx: number; note: SwarmNoteEntry }) => row.idx}
                                >
                                  {(row) => (
                                    <View class="w-full min-w-0 rounded-lg border border-border bg-background px-3 py-2 gap-1">
                                      <Text class="font-mono text-xs font-semibold text-warn">
                                        {row().note.author}
                                      </Text>
                                      <Text class="w-full min-w-0 text-xs text-foreground">
                                        {row().note.text}
                                      </Text>
                                    </View>
                                  )}
                                </Each>
                              </View>
                            </If>

                            <If when={detailTab() === "verifier"}>
                              <View testID="swarm-verifier-panel" class="w-full min-w-0 gap-3">
                                <View class="flex-row flex-wrap items-center gap-2">
                                  <View class={verifierBadgeClass(run().verifier.state)}>
                                    <Text class={verifierTextClass(run().verifier.state)}>
                                      {t(`swarm.verifier.${run().verifier.state}`)}
                                    </Text>
                                  </View>
                                  <If when={run().verifier.rounds !== null}>
                                    <Text class="text-xs text-muted-foreground">
                                      {t("swarm.verifier.rounds", {
                                        count: run().verifier.rounds ?? 0,
                                      })}
                                    </Text>
                                  </If>
                                </View>

                                <If when={Boolean(run().verifier.lastAction)}>
                                  <Text class="w-full min-w-0 font-mono text-xs text-primary">
                                    {`▸ ${run().verifier.lastAction ?? ""}`}
                                  </Text>
                                </If>

                                <If when={Boolean(run().verifier.instructions)}>
                                  <View class="w-full min-w-0 gap-1">
                                    <Text class="text-xs font-medium text-muted-foreground">
                                      {t("swarm.verifier.instructions")}
                                    </Text>
                                    <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                                      <TextView
                                        markdown={run().verifier.instructions ?? ""}
                                        selectable
                                        typography="compact"
                                        class="w-full min-w-0 text-foreground"
                                      />
                                    </View>
                                  </View>
                                </If>

                                <If when={Boolean(run().verifier.answer)}>
                                  <View class="w-full min-w-0 gap-1">
                                    <Text class="text-xs font-medium text-muted-foreground">
                                      {t("swarm.verifier.answer")}
                                    </Text>
                                    <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                                      <TextView
                                        markdown={run().verifier.answer ?? ""}
                                        selectable
                                        typography="compact"
                                        class="w-full min-w-0 text-foreground"
                                      />
                                    </View>
                                  </View>
                                </If>
                                <If when={!run().verifier.answer}>
                                  <Text class="text-xs text-muted-foreground">
                                    {t("swarm.verifier.emptyAnswer")}
                                  </Text>
                                </If>

                                <If when={run().verifier.droppedFindings.length > 0}>
                                  <View class="w-full min-w-0 gap-1 rounded-lg border border-warn/40 bg-background p-2.5">
                                    <Text class="text-xs font-semibold text-warn">
                                      {t("swarm.verifier.droppedFindings")}
                                    </Text>
                                    <Each
                                      of={run().verifier.droppedFindings.map((finding, idx) => ({
                                        idx,
                                        finding,
                                      }))}
                                      key={(row: { idx: number; finding: string }) => row.idx}
                                    >
                                      {(row) => (
                                        <Text class="w-full min-w-0 text-xs text-foreground">
                                          {`• ${row().finding}`}
                                        </Text>
                                      )}
                                    </Each>
                                  </View>
                                </If>
                              </View>
                            </If>

                            <If when={detailTab() === "output" && Boolean(run().rawOutput)}>
                              <Scroll
                                class="max-h-80 w-full min-w-0 rounded-lg border border-border bg-background"
                                contentClass="p-3"
                              >
                                <TextView
                                  markdown={fencedCodeMarkdown("text", run().rawOutput ?? "")}
                                  selectable
                                  typography="compact"
                                  class="w-full min-w-0 text-foreground"
                                />
                              </Scroll>
                            </If>
                          </View>
                        </>
                      );
                    }}
                  </If>
                </View>
              </Scroll>
            </ResizablePanel>

            {/* Docked Master-Detail Inspector Drawer (>= 1040pt) */}
            <ResizablePanel
              visible={isWide() && inspectorTarget() !== null}
              size={inspectorWidth()}
              minSize={320}
              maxSize={540}
              fixed
              onResize={({ size }) => inspectorWidth.set(Math.round(size))}
              class="flex-col min-w-0 overflow-hidden bg-card"
            >
              <If when={isWide() && inspectorTarget() !== null}>
                {() => (
                  <SwarmInspectorPanel
                    store={store}
                    run={() => activeRun()!}
                    approvals={() =>
                      matchSwarmApprovals(
                        store.snapshots()[activeRun()!.sessionId]?.pending_approvals ?? [],
                        activeRun()!,
                      )
                    }
                    target={() => inspectorTarget()!}
                    docked
                    onClose={() => inspectorTarget.set(null)}
                    onSelectTask={(id) => inspectorTarget.set({ kind: "task", taskId: id })}
                    onSelectWorker={(name) =>
                      inspectorTarget.set({ kind: "worker", workerName: name })
                    }
                  />
                )}
              </If>
            </ResizablePanel>
          </ResizablePanelGroup>
        )}
      </If>
    </View>
  );
}

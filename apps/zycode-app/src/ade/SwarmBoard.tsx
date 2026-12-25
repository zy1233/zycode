// Standalone Swarm Board with Master-Detail Inspector, dependency chain highlighting,
// unified chronological Board Feed, Kanban quick filters, and isolated live timers.

import { effect, keymap, Scroll, signal, Text, View, windowSize } from "nsh";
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
  type SwarmDependencyRole,
  type SwarmMatchedApprovals,
  type SwarmRunView,
  type SwarmTaskStatus,
  type SwarmTaskView,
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
      {!store.connected() ? (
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
      ) : (
        <>
          {activeBusy() ? (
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
          ) : null}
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
    </View>
  );
}

function TaskCard(props: {
  task: SwarmTaskView;
  selected: () => boolean;
  getDepRole: () => SwarmDependencyRole;
  pendingApprovalCount?: number;
  showStatusPill?: boolean;
  onPress: () => void;
  onHoverStart: () => void;
  onHoverEnd: () => void;
}) {
  const { task } = props;
  const loc = currentLocaleTag();
  const wTone = task.worker ? actorBadgeClasses(task.worker) : null;
  const hasApproval = () => (props.pendingApprovalCount ?? 0) > 0;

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
      testID={`swarm-task-card-${task.id}`}
      selected={props.selected()}
      onPress={props.onPress}
      onMouseEnter={props.onHoverStart}
      onMouseLeave={props.onHoverEnd}
      class={cardClass()}
    >
      <View class="w-full min-w-0 flex-row flex-wrap items-center justify-between gap-1">
        <View class="min-w-0 flex-row flex-wrap items-center gap-1">
          <Text class="shrink-0 font-mono text-xs font-semibold text-foreground">{task.id}</Text>
          {hasApproval() ? (
            <View
              testID={`swarm-task-approval-${task.id}`}
              class="shrink-0 rounded bg-warn/20 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-warn">
                {t("swarm.approval.badge", { count: props.pendingApprovalCount ?? 0 })}
              </Text>
            </View>
          ) : null}
          {task.origin !== "plan" ? (
            <View class="shrink-0 rounded bg-secondary px-1.5 py-0.5">
              <Text class="text-xs text-muted-foreground">
                {t(`swarm.origin.${task.origin}`)}
              </Text>
            </View>
          ) : null}
          {props.getDepRole() === "upstream" ? (
            <View
              testID={`swarm-dep-badge-${task.id}`}
              class="shrink-0 rounded bg-warn/15 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-warn">{t("swarm.dep.upstreamBadge")}</Text>
            </View>
          ) : props.getDepRole() === "downstream" ? (
            <View
              testID={`swarm-dep-badge-${task.id}`}
              class="shrink-0 rounded bg-sky-500/15 px-1.5 py-0.5"
            >
              <Text class="text-xs font-semibold text-sky-700 dark:text-sky-300">
                {t("swarm.dep.downstreamBadge")}
              </Text>
            </View>
          ) : null}
          {props.showStatusPill ? (
            <View
              class={
                task.status === "failed"
                  ? "shrink-0 rounded bg-destructive/15 px-1.5 py-0.5"
                  : "shrink-0 rounded bg-warn/15 px-1.5 py-0.5"
              }
            >
              <Text class={taskStatusTextClass(task.status)}>
                {t(`swarm.taskStatus.${task.status}`)}
              </Text>
            </View>
          ) : null}
        </View>
        {task.worker && wTone ? (
          <View class={`shrink-0 rounded border px-1.5 py-0.5 ${wTone.pillClass}`}>
            <Text class={`font-mono text-xs font-medium ${wTone.textClass}`}>{task.worker}</Text>
          </View>
        ) : null}
      </View>

      <Text class="w-full min-w-0 line-clamp-2 text-xs font-medium text-foreground">
        {task.title}
      </Text>

      {task.dependsOn.length > 0 ? (
        <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-muted-foreground">
          {t("swarm.card.after", { deps: task.dependsOn.join(", ") })}
        </Text>
      ) : null}

      {task.status === "doing" && task.lastAction ? (
        <Text class="w-full min-w-0 line-clamp-2 font-mono text-xs text-primary">
          {`▸ ${task.lastAction}`}
        </Text>
      ) : task.summary ? (
        <Text class="w-full min-w-0 line-clamp-2 text-xs text-muted-foreground">
          {task.summary}
        </Text>
      ) : null}

      {task.durationText || task.tokens !== null ? (
        <View class="w-full min-w-0 flex-row flex-wrap items-center gap-2 pt-0.5">
          {task.durationText ? (
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {task.durationText}
            </Text>
          ) : null}
          {task.tokens !== null ? (
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {t("swarm.overview.tokensMeta", { tokens: task.tokens.toLocaleString(loc) })}
            </Text>
          ) : null}
        </View>
      ) : null}
    </Button>
  );
}

function KanbanColumn(props: {
  testID: string;
  title: string;
  dotClass: string;
  tasks: SwarmTaskView[];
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
          <Text class="text-xs font-semibold text-foreground">{`${props.tasks.length}`}</Text>
        </View>
      </View>

      {props.tasks.length === 0 ? (
        <Text class="px-1 py-2 text-xs text-muted-foreground">{t("swarm.columns.empty")}</Text>
      ) : (
        <View class="w-full min-w-0 gap-2">
          {props.tasks.map((task) => (
            <TaskCard
              task={task}
              selected={() => props.selectedTaskId() === task.id}
              getDepRole={() => props.getDepRole(task.id)}
              pendingApprovalCount={props.getApprovalCount?.(task.id) ?? 0}
              showStatusPill={props.showStatusPill}
              onPress={() => props.onSelectTask(task.id)}
              onHoverStart={() => props.onHoverTask(task.id)}
              onHoverEnd={() => props.onHoverTask(null)}
            />
          ))}
        </View>
      )}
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
        {(() => {
          const run = props.run();
          const tgt = props.target();
          const matched = props.approvals();

          if (tgt.kind === "task") {
            const selectedTask = run.tasks.find((tk) => tk.id === tgt.taskId) ?? null;
            if (!selectedTask) {
              return (
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.inspector.noDetails")}
                </Text>
              );
            }
            const chain = computeDependencyChain(run.tasks, selectedTask.id);
            const taskById = new Map(run.tasks.map((tk) => [tk.id, tk]));
            const wTone = selectedTask.worker ? actorBadgeClasses(selectedTask.worker) : null;
            const taskApprovals = matched.byTaskId[selectedTask.id] ?? [];
            const taskTranscript = () =>
              selectedTask.worker
                ? buildActorTranscript(
                    run.subagentEvents,
                    selectedTask.worker,
                    selectedTask.id,
                    run.status,
                  )
                : [];

            return (
              <View testID="swarm-task-inspector" class="w-full min-w-0 gap-3">
                <View class="w-full min-w-0 flex-row items-start gap-2">
                  <Text class={taskStatusTextClass(selectedTask.status)}>
                    {statusMark(selectedTask.status)}
                  </Text>
                  <Text class="shrink-0 font-mono text-sm font-semibold text-foreground">
                    {selectedTask.id}
                  </Text>
                  <Text class="flex-1 min-w-0 text-sm font-semibold text-foreground">
                    {selectedTask.title}
                  </Text>
                </View>

                <View class="flex-row flex-wrap items-center gap-2">
                  <View class="rounded bg-secondary px-2 py-0.5">
                    <Text class={taskStatusTextClass(selectedTask.status)}>
                      {t(`swarm.taskStatus.${selectedTask.status}`)}
                    </Text>
                  </View>
                  {selectedTask.worker && wTone ? (
                    <Button
                      testID="swarm-inspector-worker-chip"
                      onPress={() => props.onSelectWorker(selectedTask.worker!)}
                      class={`min-h-6 flex-row items-center gap-1 rounded border px-2 py-0.5 hover:opacity-90 ${wTone.pillClass}`}
                    >
                      <Text class={`font-mono text-xs font-semibold ${wTone.textClass}`}>
                        {selectedTask.worker}
                      </Text>
                    </Button>
                  ) : null}
                  {selectedTask.origin !== "plan" ? (
                    <View class="rounded bg-secondary px-2 py-0.5">
                      <Text class="text-xs text-muted-foreground">
                        {t(`swarm.origin.${selectedTask.origin}`)}
                      </Text>
                    </View>
                  ) : null}
                  {selectedTask.durationText ? (
                    <Text class="font-mono text-xs text-muted-foreground">
                      {selectedTask.durationText}
                    </Text>
                  ) : null}
                  {selectedTask.tokens !== null ? (
                    <Text class="font-mono text-xs text-muted-foreground">
                      {t("swarm.overview.tokensMeta", {
                        tokens: selectedTask.tokens.toLocaleString(loc),
                      })}
                    </Text>
                  ) : null}
                </View>

                {taskApprovals.map((ap) => (
                  <InlineApprovalCard
                    testID={`swarm-task-inline-approval-${ap.request_id}`}
                    approval={ap}
                    onRespond={(decision) =>
                      void props.store.respondApproval(
                        ap.session_id,
                        ap.request_id,
                        ap.tool_name,
                        decision,
                      )
                    }
                    onInspectAll={() => props.store.activeTab.set("approvals")}
                  />
                ))}

                {selectedTask.dependsOn.length > 0 ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.dependsOn")}
                    </Text>
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      {selectedTask.dependsOn.map((depId) => {
                        const depTask = taskById.get(depId);
                        return (
                          <Button
                            testID={`swarm-dep-chip-${depId}`}
                            onPress={() => {
                              if (depTask) props.onSelectTask(depId);
                            }}
                            class="min-h-6 flex-row items-center gap-1 rounded border border-warn/50 bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            {depTask ? (
                              <Text class={taskStatusTextClass(depTask.status)}>
                                {statusMark(depTask.status)}
                              </Text>
                            ) : null}
                            <Text class="font-mono text-xs text-foreground">{depId}</Text>
                          </Button>
                        );
                      })}
                    </View>
                  </View>
                ) : null}

                {chain && chain.directDownstream.length > 0 ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.unblocks")}
                    </Text>
                    <View class="flex-row flex-wrap items-center gap-1.5">
                      {chain.directDownstream.map((childId) => {
                        const childTask = taskById.get(childId);
                        return (
                          <Button
                            testID={`swarm-downstream-chip-${childId}`}
                            onPress={() => {
                              if (childTask) props.onSelectTask(childId);
                            }}
                            class="min-h-6 flex-row items-center gap-1 rounded border border-sky-500/50 bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            {childTask ? (
                              <Text class={taskStatusTextClass(childTask.status)}>
                                {statusMark(childTask.status)}
                              </Text>
                            ) : null}
                            <Text class="font-mono text-xs text-sky-700 dark:text-sky-300">
                              {childId}
                            </Text>
                          </Button>
                        );
                      })}
                    </View>
                  </View>
                ) : null}

                {selectedTask.lastAction ? (
                  <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.liveAction")}
                    </Text>
                    <Text class="w-full min-w-0 font-mono text-xs text-primary">
                      {`▸ ${selectedTask.lastAction}`}
                    </Text>
                  </View>
                ) : null}

                {selectedTask.prompt ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.prompt")}
                    </Text>
                    <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                      <TextView
                        markdown={selectedTask.prompt}
                        selectable
                        typography="compact"
                        class="w-full min-w-0 text-foreground"
                      />
                    </View>
                  </View>
                ) : null}

                {selectedTask.summary ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.summary")}
                    </Text>
                    <Text class="w-full min-w-0 text-xs text-foreground">
                      {selectedTask.summary}
                    </Text>
                  </View>
                ) : null}

                {selectedTask.resultText ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.result")}
                    </Text>
                    <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                      <TextView
                        markdown={selectedTask.resultText}
                        selectable
                        typography="compact"
                        class="w-full min-w-0 text-foreground"
                      />
                    </View>
                  </View>
                ) : null}

                {selectedTask.worker ? (
                  <View class="w-full min-w-0 gap-1.5">
                    <Text class="text-xs font-semibold text-muted-foreground">
                      {t("swarm.transcript.heading")}
                    </Text>
                    <SubagentTranscriptView
                      testID="swarm-task-transcript"
                      blocks={taskTranscript}
                      droppedCount={() => run.subagentEventsDropped}
                    />
                  </View>
                ) : !selectedTask.prompt && !selectedTask.summary && !selectedTask.lastAction ? (
                  <Text class="text-xs text-muted-foreground">
                    {t("swarm.inspector.noDetails")}
                  </Text>
                ) : null}
              </View>
            );
          }

          if (tgt.kind === "worker") {
            const detail = buildWorkerDetail(run, tgt.workerName);
            if (!detail) {
              return (
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.inspector.noDetails")}
                </Text>
              );
            }
            const tone = actorBadgeClasses(detail.worker.name);
            const workerApprovals = matched.byActor[detail.worker.name] ?? [];
            const shownTokens = detail.worker.liveTokens ?? detail.totalTokens;
            const shownCost = formatCostUsd(detail.worker.liveCost);
            return (
              <View testID="swarm-worker-inspector" class="w-full min-w-0 gap-3">
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <View class="flex-row items-center gap-2">
                    <View class={`rounded border px-2 py-0.5 ${tone.pillClass}`}>
                      <Text class={`font-mono text-sm font-semibold ${tone.textClass}`}>
                        {detail.worker.name}
                      </Text>
                    </View>
                    <LivePulseDot
                      running={() => detail.worker.state === "working"}
                      activeClass={`text-xs font-semibold ${tone.dotClass}`}
                      idleClass={workerDotClass(detail.worker.state)}
                      glyph={workerDotGlyph(detail.worker.state)}
                    />
                    <Text class="text-xs text-muted-foreground">
                      {t(`swarm.workers.${detail.worker.state}`)}
                    </Text>
                  </View>
                  <Text class="font-mono text-xs text-muted-foreground">
                    {t("swarm.workers.stats", {
                      done: detail.worker.completedCount,
                      failed: detail.worker.failedCount,
                    })}
                  </Text>
                </View>

                {shownTokens !== null || shownCost !== null ? (
                  <View class="flex-row flex-wrap items-center gap-2">
                    {shownTokens !== null ? (
                      <Text class="font-mono text-xs text-muted-foreground">
                        {t("swarm.overview.tokensMeta", {
                          tokens: shownTokens.toLocaleString(loc),
                        })}
                      </Text>
                    ) : null}
                    {shownCost ? (
                      <Text class="font-mono text-xs text-muted-foreground">{shownCost}</Text>
                    ) : null}
                  </View>
                ) : null}

                {workerApprovals.map((ap) => (
                  <InlineApprovalCard
                    testID={`swarm-worker-inline-approval-${ap.request_id}`}
                    approval={ap}
                    onRespond={(decision) =>
                      void props.store.respondApproval(
                        ap.session_id,
                        ap.request_id,
                        ap.tool_name,
                        decision,
                      )
                    }
                    onJumpTask={(id) => props.onSelectTask(id)}
                    onInspectAll={() => props.store.activeTab.set("approvals")}
                  />
                ))}

                {detail.worker.currentTaskId ? (
                  <Button
                    testID="swarm-worker-active-task-btn"
                    onPress={() => props.onSelectTask(detail.worker.currentTaskId!)}
                    class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90"
                  >
                    <Text class="text-xs font-semibold text-primary-foreground">
                      {t("swarm.inspector.inspectActiveTask", {
                        id: detail.worker.currentTaskId,
                      })}
                    </Text>
                  </Button>
                ) : null}

                {detail.worker.lastAction ? (
                  <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("swarm.inspector.liveAction")}
                    </Text>
                    <Text class="w-full min-w-0 font-mono text-xs text-primary">
                      {`▸ ${detail.worker.lastAction}`}
                    </Text>
                  </View>
                ) : null}

                <View class="w-full min-w-0 gap-1.5">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("swarm.transcript.heading")}
                  </Text>
                  <SubagentTranscriptView
                    testID="swarm-worker-transcript"
                    droppedCount={() => run.subagentEventsDropped}
                    blocks={() =>
                      buildActorTranscript(run.subagentEvents, detail.worker.name, null, run.status)
                    }
                  />
                </View>

                <View class="w-full min-w-0 gap-1.5">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("swarm.inspector.assignedTasks", { count: detail.tasks.length })}
                  </Text>
                  {detail.tasks.length === 0 ? (
                    <Text class="text-xs text-muted-foreground">{t("swarm.columns.empty")}</Text>
                  ) : (
                    detail.tasks.map((tk) => (
                      <Button
                        testID={`swarm-worker-task-${tk.id}`}
                        onPress={() => props.onSelectTask(tk.id)}
                        class="w-full min-w-0 items-start rounded-lg border border-border bg-background p-2.5 gap-1 hover:bg-accent"
                      >
                        <View class="w-full flex-row items-center justify-between gap-2">
                          <View class="flex-row items-center gap-1.5">
                            <Text class={taskStatusTextClass(tk.status)}>
                              {statusMark(tk.status)}
                            </Text>
                            <Text class="font-mono text-xs font-semibold text-foreground">
                              {tk.id}
                            </Text>
                          </View>
                          <Text class={taskStatusTextClass(tk.status)}>
                            {t(`swarm.taskStatus.${tk.status}`)}
                          </Text>
                        </View>
                        <Text class="w-full min-w-0 line-clamp-2 text-xs text-foreground">
                          {tk.title}
                        </Text>
                      </Button>
                    ))
                  )}
                </View>

                {detail.notes.length > 0 ? (
                  <View class="w-full min-w-0 gap-1.5">
                    <Text class="text-xs font-semibold text-muted-foreground">
                      {t("swarm.tabs.notes", { count: detail.notes.length })}
                    </Text>
                    {detail.notes.map((n) => (
                      <View class="w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 px-2.5 py-2">
                        <Text class="w-full min-w-0 text-xs text-foreground">{n.text}</Text>
                      </View>
                    ))}
                  </View>
                ) : null}

                {detail.activity.length > 0 ? (
                  <View class="w-full min-w-0 gap-1">
                    <Text class="text-xs font-semibold text-muted-foreground">
                      {t("swarm.inspector.workerActivity", { count: detail.activity.length })}
                    </Text>
                    {detail.activity.map((entry) => (
                      <View class="w-full min-w-0 rounded-md border border-border/60 bg-background px-2 py-1.5">
                        <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                          {entry.text}
                        </Text>
                      </View>
                    ))}
                  </View>
                ) : null}
              </View>
            );
          }

          const verifierActivity = run.activity.filter((a) => a.actor === "verifier");
          const verifierApprovals = matched.byActor.verifier ?? [];
          const verifierCost = formatCostUsd(run.verifier.liveCost);
          return (
            <View testID="swarm-verifier-inspector" class="w-full min-w-0 gap-3">
              <View class="flex-row flex-wrap items-center gap-2">
                <View class={verifierBadgeClass(run.verifier.state)}>
                  <Text class={verifierTextClass(run.verifier.state)}>
                    {t(`swarm.verifier.${run.verifier.state}`)}
                  </Text>
                </View>
                {run.verifier.rounds !== null ? (
                  <Text class="text-xs text-muted-foreground">
                    {t("swarm.verifier.rounds", { count: run.verifier.rounds })}
                  </Text>
                ) : null}
                {run.verifier.liveTokens !== null ? (
                  <Text class="font-mono text-xs text-muted-foreground">
                    {t("swarm.overview.tokensMeta", {
                      tokens: run.verifier.liveTokens.toLocaleString(loc),
                    })}
                  </Text>
                ) : null}
                {verifierCost ? (
                  <Text class="font-mono text-xs text-muted-foreground">{verifierCost}</Text>
                ) : null}
              </View>

              {verifierApprovals.map((ap) => (
                <InlineApprovalCard
                  testID={`swarm-verifier-inline-approval-${ap.request_id}`}
                  approval={ap}
                  onRespond={(decision) =>
                    void props.store.respondApproval(
                      ap.session_id,
                      ap.request_id,
                      ap.tool_name,
                      decision,
                    )
                  }
                  onInspectAll={() => props.store.activeTab.set("approvals")}
                />
              ))}

              {run.verifier.lastAction ? (
                <View class="w-full min-w-0 gap-1 rounded-lg border border-primary/30 bg-background p-2.5">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("swarm.inspector.liveAction")}
                  </Text>
                  <Text class="w-full min-w-0 font-mono text-xs text-primary">
                    {`▸ ${run.verifier.lastAction}`}
                  </Text>
                </View>
              ) : null}

              <View class="w-full min-w-0 gap-1.5">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("swarm.transcript.heading")}
                </Text>
                <SubagentTranscriptView
                  testID="swarm-verifier-transcript"
                  droppedCount={() => run.subagentEventsDropped}
                  blocks={() =>
                    buildActorTranscript(run.subagentEvents, "verifier", null, run.status)
                  }
                />
              </View>

              {run.verifier.instructions ? (
                <View class="w-full min-w-0 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("swarm.verifier.instructions")}
                  </Text>
                  <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                    <TextView
                      markdown={run.verifier.instructions}
                      selectable
                      typography="compact"
                      class="w-full min-w-0 text-foreground"
                    />
                  </View>
                </View>
              ) : null}

              {run.verifier.answer ? (
                <View class="w-full min-w-0 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("swarm.verifier.answer")}
                  </Text>
                  <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                    <TextView
                      markdown={run.verifier.answer}
                      selectable
                      typography="compact"
                      class="w-full min-w-0 text-foreground"
                    />
                  </View>
                </View>
              ) : (
                <Text class="text-xs text-muted-foreground">
                  {t("swarm.verifier.emptyAnswer")}
                </Text>
              )}

              {run.verifier.droppedFindings.length > 0 ? (
                <View class="w-full min-w-0 gap-1 rounded-lg border border-warn/40 bg-background p-2.5">
                  <Text class="text-xs font-semibold text-warn">
                    {t("swarm.verifier.droppedFindings")}
                  </Text>
                  {run.verifier.droppedFindings.map((finding) => (
                    <Text class="w-full min-w-0 text-xs text-foreground">{`• ${finding}`}</Text>
                  ))}
                </View>
              ) : null}

              {verifierActivity.length > 0 ? (
                <View class="w-full min-w-0 gap-1">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("swarm.inspector.workerActivity", { count: verifierActivity.length })}
                  </Text>
                  {verifierActivity.map((entry) => (
                    <View class="w-full min-w-0 rounded-md border border-border/60 bg-background px-2 py-1.5">
                      <Text class="w-full min-w-0 font-mono text-xs text-foreground">
                        {entry.text}
                      </Text>
                    </View>
                  ))}
                </View>
              ) : null}
            </View>
          );
        })()}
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
  const hasRuns = () => runs().length > 0;
  const activeRun = (): SwarmRunView | null => {
    const list = runs();
    if (list.length === 0) return null;
    const wanted = store.selectedSwarmRunId();
    return (wanted ? list.find((r) => r.id === wanted) : null) ?? list[0];
  };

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
  const depChain = () => {
    const r = activeRun();
    return r ? computeDependencyChain(r.tasks, focusTaskId()) : null;
  };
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
                      {runs().map((r) => {
                        const selected = () => activeRun()?.id === r.id;
                        return (
                          <Button
                            testID={`swarm-run-tab-${r.toolCallId}`}
                            selected={selected()}
                            onPress={() => store.selectedSwarmRunId.set(r.id)}
                            class={
                              selected()
                                ? "max-w-72 min-w-0 overflow-hidden min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary/60 bg-secondary px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                                : "max-w-72 min-w-0 overflow-hidden min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                            }
                          >
                            <LivePulseDot
                              running={() => r.status === "running"}
                              activeClass={runStatusTextClass(r.status)}
                              idleClass={runStatusTextClass(r.status)}
                              glyph={runStatusDot(r.status)}
                            />
                            <Text class="min-w-0 line-clamp-1 text-xs font-medium text-foreground">
                              {r.goal}
                            </Text>
                            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                              {`${r.counts.done}/${r.counts.total}`}
                            </Text>
                          </Button>
                        );
                      })}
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
                      {activeRun()?.status === "running" ? (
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
                      ) : null}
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

                  {(() => {
                    const run = activeRun();
                    if (!run) return null;

                    const loc = currentLocaleTag();
                    const curBoardFilter = boardFilter();
                    const matchesBoardFilter = (tk: SwarmTaskView) => {
                      if (curBoardFilter === "all") return true;
                      if (curBoardFilter === "origin:extra") return tk.origin !== "plan";
                      if (curBoardFilter.startsWith("worker:")) {
                        return tk.worker === curBoardFilter.slice(7);
                      }
                      return true;
                    };
                    const filteredTasks = run.tasks.filter(matchesBoardFilter);
                    const todoTasks = filteredTasks.filter((tk) => tk.status === "todo");
                    const doingTasks = filteredTasks.filter((tk) => tk.status === "doing");
                    const doneTasks = filteredTasks.filter((tk) => tk.status === "done");
                    const issuesTasks = filteredTasks.filter(
                      (tk) => tk.status === "failed" || tk.status === "skipped",
                    );
                    const extraOriginCount = run.tasks.filter((tk) => tk.origin !== "plan").length;
                    const workersWithTasks = run.workers.filter((w) =>
                      run.tasks.some((tk) => tk.worker === w.name),
                    );
                    const pendingApprovals =
                      store.snapshots()[run.sessionId]?.pending_approvals ?? [];
                    const matchedApprovals = matchSwarmApprovals(pendingApprovals, run);
                    const getApprovalCount = (taskId: string) =>
                      matchedApprovals.byTaskId[taskId]?.length ?? 0;
                    const activeWorkersCount = run.workers.filter(
                      (w) => w.state === "working",
                    ).length;
                    const workerCountTotal = Math.max(run.workers.length, run.plannedWorkers ?? 0);
                    const feedItems = buildSwarmFeed(run);
                    const filteredFeed = filterSwarmFeed(feedItems, feedFilter());
                    const feedActors = Array.from(new Set(feedItems.map((e) => e.actor)));
                    const filteredActivity =
                      activityFilter() === "all"
                        ? run.activity
                        : run.activity.filter((e) => e.actor === activityFilter());
                    const actorFilters = [
                      "all",
                      ...Array.from(new Set(run.activity.map((e) => e.actor))),
                    ];
                    const segments =
                      run.tasks.length > 0
                        ? run.tasks.map((tk) => tk.status)
                        : (["todo"] as SwarmTaskStatus[]);

                    return (
                      <>
                        {/* Inline Pending Approval Banner for this Swarm's Session */}
                        {matchedApprovals.relevant.length > 0
                          ? (() => {
                              const ap = matchedApprovals.relevant[0];
                              const isTrust = isProjectTrustApproval(ap);
                              const apActor = ap.origin?.actor ?? null;
                              const apTask = ap.origin?.taskId ?? null;
                              const apTone = apActor ? actorBadgeClasses(apActor) : null;
                              return (
                                <View
                                  testID="swarm-approval-banner"
                                  role="alert"
                                  accessibilityLiveRegion="assertive"
                                  class="w-full min-w-0 overflow-hidden rounded-xl border border-primary/50 bg-card p-3.5 gap-2"
                                >
                                  {apActor || apTask ? (
                                    <View class="flex-row flex-wrap items-center gap-1.5">
                                      {apActor && apTone ? (
                                        <Button
                                          testID="swarm-approval-origin-actor"
                                          onPress={() =>
                                            inspectorTarget.set(
                                              apActor === "verifier"
                                                ? { kind: "verifier" }
                                                : { kind: "worker", workerName: apActor },
                                            )
                                          }
                                          class={`min-h-5 rounded border px-1.5 py-0.5 hover:opacity-90 ${apTone.pillClass}`}
                                        >
                                          <Text
                                            class={`font-mono text-xs font-semibold ${apTone.textClass}`}
                                          >
                                            {`@${apActor}`}
                                          </Text>
                                        </Button>
                                      ) : null}
                                      {apTask ? (
                                        <Button
                                          testID="swarm-approval-origin-task"
                                          onPress={() =>
                                            inspectorTarget.set({ kind: "task", taskId: apTask })
                                          }
                                          class="min-h-5 rounded border border-border bg-background px-1.5 py-0.5 hover:bg-accent"
                                        >
                                          <Text class="font-mono text-xs font-medium text-primary">
                                            {apTask}
                                          </Text>
                                        </Button>
                                      ) : null}
                                    </View>
                                  ) : (
                                    <View class="flex-row flex-wrap items-center gap-1.5">
                                      <View
                                        testID="swarm-approval-origin-unknown"
                                        class="shrink-0 rounded border border-border bg-muted px-1.5 py-0.5"
                                      >
                                        <Text class="text-xs font-medium text-muted-foreground">
                                          {t("swarm.approval.unknownOrigin")}
                                        </Text>
                                      </View>
                                    </View>
                                  )}
                                  <Text class="w-full min-w-0 line-clamp-2 text-xs font-semibold text-foreground">
                                    {t("chat.pendingApproval", {
                                      count: matchedApprovals.relevant.length,
                                      tool: ap.tool_name,
                                      summary: ap.summary,
                                    })}
                                  </Text>
                                  <View class="flex-row flex-wrap gap-2">
                                    <Button
                                      testID="swarm-approval-allow-btn"
                                      onPress={() =>
                                        void store.respondApproval(
                                          ap.session_id,
                                          ap.request_id,
                                          ap.tool_name,
                                          isTrust ? "allow_always" : "allow_once",
                                        )
                                      }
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
                                      onPress={() =>
                                        void store.respondApproval(
                                          ap.session_id,
                                          ap.request_id,
                                          ap.tool_name,
                                          "reject",
                                        )
                                      }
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
                            })()
                          : null}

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
                              {run.goal}
                            </Text>
                            <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
                              <View class={runStatusBadgeClass(run.status)}>
                                <LivePulseDot
                                  running={() => run.status === "running"}
                                  activeClass={runStatusTextClass(run.status)}
                                  idleClass={runStatusTextClass(run.status)}
                                  glyph={runStatusDot(run.status)}
                                />
                                <Text class={runStatusTextClass(run.status)}>
                                  {t(`swarm.status.${run.status}`)}
                                </Text>
                              </View>
                              <View class={verifierBadgeClass(run.verifier.state)}>
                                <Text class={verifierTextClass(run.verifier.state)}>
                                  {`${t("swarm.verifier.label")}: ${t(`swarm.verifier.${run.verifier.state}`)}`}
                                </Text>
                              </View>
                            </View>
                          </View>

                          <View class="w-full min-w-0 flex-row flex-wrap items-center gap-3">
                            <Text class="min-w-0 line-clamp-1 text-xs text-muted-foreground">
                              {`${run.workspaceLabel} · ${run.sessionLabel}`}
                            </Text>
                            <Text class="shrink-0 text-xs text-muted-foreground">
                              {t("swarm.overview.workersMeta", {
                                active: activeWorkersCount,
                                total: workerCountTotal,
                              })}
                            </Text>
                            <View class="shrink-0 flex-row items-center gap-1">
                              <AppIcon name="clock" size={12} class="tint-muted-foreground" />
                              <LiveElapsedText
                                testID="swarm-elapsed-text"
                                startedAtMs={() => run.startedAtMs}
                                finishedAtMs={() => run.finishedAtMs}
                                running={() => run.status === "running"}
                              />
                            </View>
                            {run.totalTokens !== null ? (
                              <Text
                                testID="swarm-total-tokens"
                                class="shrink-0 font-mono text-xs text-muted-foreground"
                              >
                                {t("swarm.overview.tokensMeta", {
                                  tokens: run.totalTokens.toLocaleString(loc),
                                })}
                              </Text>
                            ) : null}
                            {formatCostUsd(run.totalCost) ? (
                              <Text
                                testID="swarm-total-cost"
                                class="shrink-0 font-mono text-xs text-muted-foreground"
                              >
                                {formatCostUsd(run.totalCost)!}
                              </Text>
                            ) : null}
                            {run.verifier.rounds !== null ? (
                              <Text class="shrink-0 text-xs text-muted-foreground">
                                {t("swarm.verifier.rounds", { count: run.verifier.rounds })}
                              </Text>
                            ) : null}
                          </View>

                          <View class="w-full min-w-0 gap-1.5">
                            <View testID="swarm-progress-bar" class="w-full min-w-0 flex-row gap-1">
                              {segments.map((st) => (
                                <View class={segmentClass(st)} />
                              ))}
                            </View>
                            <Text class="w-full min-w-0 text-xs text-muted-foreground">
                              {progressSummaryText(run)}
                            </Text>
                          </View>

                          {run.refusal ? (
                            <View
                              testID="swarm-notice-banner"
                              class="w-full min-w-0 rounded-lg border border-destructive/40 bg-background px-3 py-2"
                            >
                              <Text class="w-full min-w-0 text-xs text-destructive">
                                {run.refusal}
                              </Text>
                            </View>
                          ) : run.status === "cancelled" ? (
                            <View
                              testID="swarm-notice-banner"
                              class="w-full min-w-0 rounded-lg border border-warn/40 bg-background px-3 py-2"
                            >
                              <Text class="w-full min-w-0 text-xs text-warn">
                                {t("swarm.overview.cancelledNotice")}
                              </Text>
                            </View>
                          ) : null}
                        </View>

                        {/* Workers & Verifier Strip */}
                        <View testID="swarm-workers-strip" class="w-full min-w-0 gap-1.5">
                          <Text class="px-1 text-xs font-semibold text-muted-foreground">
                            {t("swarm.workers.heading")}
                          </Text>
                          <View class="w-full min-w-0 flex-row flex-wrap gap-2">
                            {run.workers.map((w) => {
                              const tone = actorBadgeClasses(w.name);
                              const apCount = matchedApprovals.byActor[w.name]?.length ?? 0;
                              const isSelected = () => {
                                const tgt = inspectorTarget();
                                return tgt?.kind === "worker" && tgt.workerName === w.name;
                              };
                              return (
                                <Button
                                  testID={`swarm-worker-${w.name}`}
                                  selected={isSelected()}
                                  onPress={() => toggleWorker(w.name)}
                                  class={
                                    isSelected()
                                      ? `min-w-40 max-w-64 overflow-hidden items-start rounded-lg border bg-card px-3 py-2 gap-0.5 focus-visible:ring-2 focus-visible:ring-ring ${tone.activePillClass}`
                                      : apCount > 0
                                        ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-warn bg-warn/10 px-3 py-2 gap-0.5 hover:bg-warn/15 focus-visible:ring-2 focus-visible:ring-ring"
                                        : w.state === "working"
                                          ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-primary/50 bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                          : "min-w-36 max-w-60 overflow-hidden items-start rounded-lg border border-border bg-card px-3 py-2 gap-0.5 hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
                                  }
                                >
                                  <View class="w-full min-w-0 flex-row items-center justify-between gap-2">
                                    <View class="flex-row items-center gap-1.5 min-w-0">
                                      <LivePulseDot
                                        running={() => w.state === "working"}
                                        activeClass={`shrink-0 text-xs font-semibold ${tone.dotClass}`}
                                        idleClass={workerDotClass(w.state)}
                                        glyph={workerDotGlyph(w.state)}
                                      />
                                      <Text
                                        class={`font-mono text-xs font-semibold ${tone.textClass}`}
                                      >
                                        {w.name}
                                      </Text>
                                      <Text class="text-xs text-muted-foreground">
                                        {t(`swarm.workers.${w.state}`)}
                                      </Text>
                                      {apCount > 0 ? (
                                        <View
                                          testID={`swarm-worker-approval-${w.name}`}
                                          class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                                        >
                                          <Text class="font-mono text-xs font-semibold text-warn">
                                            {`${apCount}`}
                                          </Text>
                                        </View>
                                      ) : null}
                                    </View>
                                    {w.completedCount > 0 || w.failedCount > 0 ? (
                                      <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                                        {t("swarm.workers.stats", {
                                          done: w.completedCount,
                                          failed: w.failedCount,
                                        })}
                                      </Text>
                                    ) : null}
                                  </View>
                                  {w.currentTaskId ? (
                                    <Text class="w-full min-w-0 line-clamp-1 text-xs font-medium text-foreground">
                                      {`${w.currentTaskId}: ${w.currentTaskTitle ?? ""}`}
                                    </Text>
                                  ) : null}
                                  {w.lastAction ? (
                                    <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                      {`▸ ${w.lastAction}`}
                                    </Text>
                                  ) : null}
                                  {w.liveTokens !== null ? (
                                    <Text class="font-mono text-xs text-muted-foreground">
                                      {t("swarm.overview.tokensMeta", {
                                        tokens: w.liveTokens.toLocaleString(loc),
                                      })}
                                    </Text>
                                  ) : null}
                                </Button>
                              );
                            })}

                            {/* Verifier Card */}
                            {(() => {
                              const verifierApCount = matchedApprovals.byActor.verifier?.length ?? 0;
                              return (
                                <Button
                                  testID="swarm-worker-verifier"
                                  selected={inspectorTarget()?.kind === "verifier"}
                                  onPress={toggleVerifier}
                                  class={
                                    inspectorTarget()?.kind === "verifier"
                                      ? `min-w-40 max-w-64 overflow-hidden items-start rounded-lg border bg-card px-3 py-2 gap-0.5 focus-visible:ring-2 focus-visible:ring-ring ${actorBadgeClasses("verifier").activePillClass}`
                                      : verifierApCount > 0
                                        ? "min-w-40 max-w-64 overflow-hidden items-start rounded-lg border border-warn bg-warn/10 px-3 py-2 gap-0.5 hover:bg-warn/15 focus-visible:ring-2 focus-visible:ring-ring"
                                        : run.verifier.state === "running"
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
                                      <Text
                                        class={`text-xs font-semibold ${actorBadgeClasses("verifier").textClass}`}
                                      >
                                        {t("swarm.verifier.label")}
                                      </Text>
                                      {verifierApCount > 0 ? (
                                        <View
                                          testID="swarm-worker-approval-verifier"
                                          class="shrink-0 rounded bg-warn/20 px-1 py-0.5"
                                        >
                                          <Text class="font-mono text-xs font-semibold text-warn">
                                            {`${verifierApCount}`}
                                          </Text>
                                        </View>
                                      ) : null}
                                    </View>
                                    <Text class={verifierTextClass(run.verifier.state)}>
                                      {t(`swarm.verifier.${run.verifier.state}`)}
                                    </Text>
                                  </View>
                                  {run.verifier.lastAction ? (
                                    <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-primary">
                                      {`▸ ${run.verifier.lastAction}`}
                                    </Text>
                                  ) : run.verifier.rounds !== null ? (
                                    <Text class="w-full min-w-0 line-clamp-1 text-xs text-muted-foreground">
                                      {t("swarm.verifier.rounds", { count: run.verifier.rounds })}
                                    </Text>
                                  ) : null}
                                  {run.verifier.liveTokens !== null ? (
                                    <Text class="font-mono text-xs text-muted-foreground">
                                      {t("swarm.overview.tokensMeta", {
                                        tokens: run.verifier.liveTokens.toLocaleString(loc),
                                      })}
                                    </Text>
                                  ) : null}
                                </Button>
                              );
                            })()}
                          </View>
                        </View>

                        {/* Kanban Quick Filter Bar */}
                        {workersWithTasks.length > 0 || extraOriginCount > 0 ? (
                          <View
                            testID="swarm-board-filters"
                            class="w-full min-w-0 flex-row flex-wrap items-center gap-1.5"
                          >
                            <Button
                              testID="swarm-filter-all"
                              selected={curBoardFilter === "all"}
                              onPress={() => boardFilter.set("all")}
                              class={
                                curBoardFilter === "all"
                                  ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                  : "min-h-6 justify-center rounded-md border border-border bg-card px-2 py-0.5 hover:bg-accent"
                              }
                            >
                              <Text
                                class={
                                  curBoardFilter === "all"
                                    ? "text-xs font-medium text-primary-foreground"
                                    : "text-xs text-foreground"
                                }
                              >
                                {t("swarm.filters.all", { count: run.tasks.length })}
                              </Text>
                            </Button>
                            {workersWithTasks.map((w) => {
                              const key = `worker:${w.name}`;
                              const active = curBoardFilter === key;
                              const tone = actorBadgeClasses(w.name);
                              const count = run.tasks.filter((tk) => tk.worker === w.name).length;
                              return (
                                <Button
                                  testID={`swarm-filter-worker-${w.name}`}
                                  selected={active}
                                  onPress={() =>
                                    boardFilter.update((cur) => (cur === key ? "all" : key))
                                  }
                                  class={
                                    active
                                      ? `min-h-6 justify-center rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                                      : `min-h-6 justify-center rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                                  }
                                >
                                  <Text class={`font-mono text-xs font-medium ${tone.textClass}`}>
                                    {`${w.name} (${count})`}
                                  </Text>
                                </Button>
                              );
                            })}
                            {extraOriginCount > 0 ? (
                              <Button
                                testID="swarm-filter-origin-extra"
                                selected={curBoardFilter === "origin:extra"}
                                onPress={() =>
                                  boardFilter.update((cur) =>
                                    cur === "origin:extra" ? "all" : "origin:extra",
                                  )
                                }
                                class={
                                  curBoardFilter === "origin:extra"
                                    ? "min-h-6 justify-center rounded-md border border-warn bg-warn/20 px-2 py-0.5"
                                    : "min-h-6 justify-center rounded-md border border-border bg-card px-2 py-0.5 hover:bg-accent"
                                }
                              >
                                <Text class="text-xs font-medium text-foreground">
                                  {t("swarm.filters.extra", { count: extraOriginCount })}
                                </Text>
                              </Button>
                            ) : null}
                          </View>
                        ) : null}

                        {/* Dependency Chain Hint Strip */}
                        {(() => {
                          const chain = depChain();
                          if (
                            !chain ||
                            (chain.upstream.size === 0 && chain.downstream.size === 0)
                          ) {
                            return null;
                          }
                          return (
                            <View
                              testID="swarm-dep-chain-hint"
                              class="w-full min-w-0 flex-row flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-1.5"
                            >
                              <Text class="font-mono text-xs font-semibold text-foreground">
                                {t("swarm.dep.chainHint", {
                                  id: chain.focusId,
                                  up: chain.upstream.size,
                                  down: chain.downstream.size,
                                })}
                              </Text>
                            </View>
                          );
                        })()}

                        {/* Kanban Columns */}
                        <View
                          testID="swarm-kanban-columns"
                          class="w-full min-w-0 flex-row items-start gap-3"
                        >
                          <KanbanColumn
                            testID="swarm-col-todo"
                            title={t("swarm.columns.todo")}
                            dotClass="shrink-0 text-xs text-muted-foreground"
                            tasks={todoTasks}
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
                            tasks={doingTasks}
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
                            tasks={doneTasks}
                            selectedTaskId={selectedTaskId}
                            getDepRole={getDepRole}
                            getApprovalCount={getApprovalCount}
                            onSelectTask={toggleTask}
                            onHoverTask={(id) => hoveredTaskId.set(id)}
                          />
                          {issuesTasks.length > 0 ? (
                            <KanbanColumn
                              testID="swarm-col-issues"
                              title={t("swarm.columns.issues")}
                              dotClass="shrink-0 text-xs font-semibold text-destructive"
                              tasks={issuesTasks}
                              selectedTaskId={selectedTaskId}
                              getDepRole={getDepRole}
                              getApprovalCount={getApprovalCount}
                              showStatusPill
                              onSelectTask={toggleTask}
                              onHoverTask={(id) => hoveredTaskId.set(id)}
                            />
                          ) : null}
                        </View>

                        {/* Narrow-viewport stacked Inspector (< 1040pt) */}
                        <If when={!isWide() && inspectorTarget() !== null}>
                          {() => (
                            <SwarmInspectorPanel
                              store={store}
                              run={() => activeRun()!}
                              approvals={() =>
                                matchSwarmApprovals(
                                  store.snapshots()[activeRun()!.sessionId]?.pending_approvals ??
                                    [],
                                  activeRun()!,
                                )
                              }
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
                                {t("swarm.tabs.feed", { count: feedItems.length })}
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
                                {t("swarm.tabs.activity", { count: run.activity.length })}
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
                                {t("swarm.tabs.notes", { count: run.notes.length })}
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
                                  state: t(`swarm.verifier.${run.verifier.state}`),
                                })}
                              </Text>
                            </Button>
                            {run.rawOutput ? (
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
                            ) : null}
                          </View>

                          {detailTab() === "feed" ? (
                            <View testID="swarm-feed-list" class="w-full min-w-0 gap-2">
                              <View class="flex-row flex-wrap items-center gap-1.5">
                                {(["all", "milestones", "notes"] as const).map((preset) => {
                                  const active = feedFilter() === preset;
                                  return (
                                    <Button
                                      testID={`swarm-feed-filter-${preset}`}
                                      selected={active}
                                      onPress={() => feedFilter.set(preset)}
                                      class={
                                        active
                                          ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                          : "min-h-6 justify-center rounded-md border border-border bg-background px-2 py-0.5 hover:bg-accent"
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
                                {feedActors.map((actor) => {
                                  const active = feedFilter() === actor;
                                  const tone = actorBadgeClasses(actor);
                                  return (
                                    <Button
                                      testID={`swarm-feed-filter-${actor}`}
                                      selected={active}
                                      onPress={() => feedFilter.set(actor)}
                                      class={
                                        active
                                          ? `min-h-6 justify-center rounded-md border px-2 py-0.5 ${tone.activePillClass}`
                                          : `min-h-6 justify-center rounded-md border px-2 py-0.5 hover:opacity-90 ${tone.pillClass}`
                                      }
                                    >
                                      <Text
                                        class={`font-mono text-xs font-medium ${tone.textClass}`}
                                      >
                                        {`@${actor}`}
                                      </Text>
                                    </Button>
                                  );
                                })}
                              </View>

                              {filteredFeed.length === 0 ? (
                                <Text class="text-xs text-muted-foreground">
                                  {t("swarm.feed.empty")}
                                </Text>
                              ) : (
                                <Scroll class="max-h-72 w-full min-w-0" contentClass="gap-1.5">
                                  {filteredFeed.map((item) => {
                                    const tone = actorBadgeClasses(item.actor);
                                    const isNote = item.kind === "note";
                                    return (
                                      <View
                                        class={
                                          isNote
                                            ? "w-full min-w-0 rounded-lg border border-warn/40 bg-warn/10 px-3 py-2 gap-1"
                                            : "w-full min-w-0 rounded-lg border border-border/70 bg-background px-3 py-2 gap-1"
                                        }
                                      >
                                        <View class="w-full min-w-0 flex-row flex-wrap items-center justify-between gap-1.5">
                                          <View class="flex-row flex-wrap items-center gap-1.5">
                                            <View
                                              class={`shrink-0 rounded border px-1.5 py-0.5 ${tone.pillClass}`}
                                            >
                                              <Text
                                                class={`font-mono text-xs font-semibold ${tone.textClass}`}
                                              >
                                                {`@${item.actor}`}
                                              </Text>
                                            </View>
                                            <Text class={feedKindClass(item.kind)}>
                                              {t(`swarm.feed.kind.${item.kind}`)}
                                            </Text>
                                          </View>
                                          {item.taskId ? (
                                            <Button
                                              testID={`swarm-feed-task-${item.taskId}`}
                                              onPress={() =>
                                                inspectorTarget.set({
                                                  kind: "task",
                                                  taskId: item.taskId!,
                                                })
                                              }
                                              class="min-h-5 rounded border border-border bg-card px-1.5 py-0.5 hover:bg-accent"
                                            >
                                              <Text class="font-mono text-xs font-medium text-primary">
                                                {item.taskId}
                                              </Text>
                                            </Button>
                                          ) : null}
                                        </View>
                                        <Text class="w-full min-w-0 text-xs text-foreground">
                                          {item.text}
                                        </Text>
                                        {item.detail ? (
                                          <Text class="w-full min-w-0 text-xs text-muted-foreground">
                                            {item.detail}
                                          </Text>
                                        ) : null}
                                      </View>
                                    );
                                  })}
                                </Scroll>
                              )}
                            </View>
                          ) : detailTab() === "activity" ? (
                            <View testID="swarm-activity-list" class="w-full min-w-0 gap-2">
                              {actorFilters.length > 2 ? (
                                <View class="flex-row flex-wrap items-center gap-1.5">
                                  {actorFilters.map((actor) => {
                                    const active = activityFilter() === actor;
                                    return (
                                      <Button
                                        testID={`swarm-activity-filter-${actor}`}
                                        selected={active}
                                        onPress={() => activityFilter.set(actor)}
                                        class={
                                          active
                                            ? "min-h-6 justify-center rounded-md bg-primary px-2 py-0.5"
                                            : "min-h-6 justify-center rounded-md border border-border bg-background px-2 py-0.5 hover:bg-accent"
                                        }
                                      >
                                        <Text
                                          class={
                                            active
                                              ? "font-mono text-xs font-medium text-primary-foreground"
                                              : "font-mono text-xs text-foreground"
                                          }
                                        >
                                          {actor === "all" ? t("swarm.activity.all") : actor}
                                        </Text>
                                      </Button>
                                    );
                                  })}
                                </View>
                              ) : null}

                              {filteredActivity.length === 0 ? (
                                <Text class="text-xs text-muted-foreground">
                                  {t("swarm.activity.empty")}
                                </Text>
                              ) : (
                                <Scroll class="max-h-64 w-full min-w-0" contentClass="gap-1">
                                  {filteredActivity.map((entry) => (
                                    <View class="w-full min-w-0 flex-row items-start gap-2 rounded-md border border-border/60 bg-background px-2.5 py-1.5">
                                      <Text
                                        class={`shrink-0 font-mono ${activityKindClass(entry.kind)}`}
                                      >
                                        {entry.actor}
                                      </Text>
                                      <Text class="flex-1 min-w-0 font-mono text-xs text-foreground">
                                        {entry.text}
                                      </Text>
                                    </View>
                                  ))}
                                </Scroll>
                              )}
                            </View>
                          ) : detailTab() === "notes" ? (
                            <View testID="swarm-notes-list" class="w-full min-w-0 gap-2">
                              {run.notes.length === 0 ? (
                                <Text class="text-xs text-muted-foreground">
                                  {t("swarm.notes.empty")}
                                </Text>
                              ) : (
                                run.notes.map((note) => (
                                  <View class="w-full min-w-0 rounded-lg border border-border bg-background px-3 py-2 gap-1">
                                    <Text class="font-mono text-xs font-semibold text-warn">
                                      {note.author}
                                    </Text>
                                    <Text class="w-full min-w-0 text-xs text-foreground">
                                      {note.text}
                                    </Text>
                                  </View>
                                ))
                              )}
                            </View>
                          ) : detailTab() === "verifier" ? (
                            <View testID="swarm-verifier-panel" class="w-full min-w-0 gap-3">
                              <View class="flex-row flex-wrap items-center gap-2">
                                <View class={verifierBadgeClass(run.verifier.state)}>
                                  <Text class={verifierTextClass(run.verifier.state)}>
                                    {t(`swarm.verifier.${run.verifier.state}`)}
                                  </Text>
                                </View>
                                {run.verifier.rounds !== null ? (
                                  <Text class="text-xs text-muted-foreground">
                                    {t("swarm.verifier.rounds", { count: run.verifier.rounds })}
                                  </Text>
                                ) : null}
                              </View>

                              {run.verifier.lastAction ? (
                                <Text class="w-full min-w-0 font-mono text-xs text-primary">
                                  {`▸ ${run.verifier.lastAction}`}
                                </Text>
                              ) : null}

                              {run.verifier.instructions ? (
                                <View class="w-full min-w-0 gap-1">
                                  <Text class="text-xs font-medium text-muted-foreground">
                                    {t("swarm.verifier.instructions")}
                                  </Text>
                                  <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                                    <TextView
                                      markdown={run.verifier.instructions}
                                      selectable
                                      typography="compact"
                                      class="w-full min-w-0 text-foreground"
                                    />
                                  </View>
                                </View>
                              ) : null}

                              {run.verifier.answer ? (
                                <View class="w-full min-w-0 gap-1">
                                  <Text class="text-xs font-medium text-muted-foreground">
                                    {t("swarm.verifier.answer")}
                                  </Text>
                                  <View class="w-full min-w-0 rounded-lg border border-border bg-background p-2.5 overflow-hidden">
                                    <TextView
                                      markdown={run.verifier.answer}
                                      selectable
                                      typography="compact"
                                      class="w-full min-w-0 text-foreground"
                                    />
                                  </View>
                                </View>
                              ) : (
                                <Text class="text-xs text-muted-foreground">
                                  {t("swarm.verifier.emptyAnswer")}
                                </Text>
                              )}

                              {run.verifier.droppedFindings.length > 0 ? (
                                <View class="w-full min-w-0 gap-1 rounded-lg border border-warn/40 bg-background p-2.5">
                                  <Text class="text-xs font-semibold text-warn">
                                    {t("swarm.verifier.droppedFindings")}
                                  </Text>
                                  {run.verifier.droppedFindings.map((finding) => (
                                    <Text class="w-full min-w-0 text-xs text-foreground">
                                      {`• ${finding}`}
                                    </Text>
                                  ))}
                                </View>
                              ) : null}
                            </View>
                          ) : run.rawOutput ? (
                            <Scroll
                              class="max-h-80 w-full min-w-0 rounded-lg border border-border bg-background"
                              contentClass="p-3"
                            >
                              <TextView
                                markdown={fencedCodeMarkdown("text", run.rawOutput)}
                                selectable
                                typography="compact"
                                class="w-full min-w-0 text-foreground"
                              />
                            </Scroll>
                          ) : null}
                        </View>
                      </>
                    );
                  })()}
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

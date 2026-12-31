import { effect, linkedSignal, Scroll, signal, Text, View } from "nsh";
import {
  Button,
  type DiffAnnotation,
  type DiffFile,
  DiffView,
  type DiffViewRef,
  ResizablePanel,
  ResizablePanelGroup,
} from "nsh/base";
import { ThemedInput } from "./ThemedInput";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import { AppTooltip } from "./tooltip";
import {
  GHOST_ICON_BTN,
  GHOST_ICON_BTN_SM,
  SEGMENT_GROUP_CLASS,
  SEGMENT_ITEM_ACTIVE,
  SEGMENT_ITEM_IDLE,
} from "./uiStyles";

function summarizeUnifiedDiffStats(patch: string): string {
  if (!patch.trim()) return t("diff.noChanges");
  let added = 0;
  let deleted = 0;
  let hunks = 0;
  for (const line of patch.split(/\r?\n/)) {
    if (line.startsWith("@@")) {
      hunks += 1;
    } else if (line.startsWith("+") && !line.startsWith("+++")) {
      added += 1;
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      deleted += 1;
    }
  }
  return t("diff.statsSummary", { added, deleted, hunks });
}

interface ReviewNote {
  id: string;
  side: "old" | "new";
  line: number;
  text: string;
}

export function DiffWorkbench(props: { store: AdeStore }) {
  const { store } = props;
  const layout = signal<"split" | "unified">("split");
  const stats = linkedSignal<{ added: number; deleted: number; hunks: number } | null>(() => {
    void store.gitDiff();
    return null;
  });
  const currentHunk = linkedSignal<number | null>(() => {
    void store.gitDiff();
    return null;
  });
  const selectedLine = signal<string | null>(null);
  const notes = signal<ReviewNote[]>([]);
  const commitMessage = signal("");
  const includeUntrackedRevert = signal(false);
  const prOpen = signal(false);
  const prTitle = signal("");
  const prBody = signal("");
  const prBase = signal("");
  const prDraft = signal(false);
  const copiedPath = signal(false);
  const selectedFile = signal<string | null>(null);
  let diffRef: DiffViewRef | undefined;

  const activePath = () => store.activeWorkspacePath();
  const status = () => store.gitStatus();
  const isTrusted = () => Boolean(activePath()) && !store.diffTrustBlocked();

  const jumpToDiffFile = async (filePath: string, stagedScope: boolean) => {
    selectedFile.set(filePath);
    if (store.diffStaged() !== stagedScope) {
      await store.setDiffStaged(stagedScope);
    }
    diffRef?.expandFile(filePath);
    diffRef?.scrollToFile(filePath);
  };

  const statsText = () => {
    const s = stats();
    if (s) {
      return t("diff.statsSummary", { added: s.added, deleted: s.deleted, hunks: s.hunks });
    }
    return summarizeUnifiedDiffStats(store.gitDiff());
  };

  effect(() => {
    const isConn = store.connected();
    const tab = store.activeTab();
    const ws = store.activeWorkspacePath();
    if (isConn && tab === "diff" && ws) {
      void store.refreshGitState(ws);
    }
  });

  const jumpNextHunk = async () => {
    if (!diffRef) return;
    const idx = await diffRef.nextHunk();
    currentHunk.set(idx);
  };

  const toggleFirstFile = async () => {
    if (!diffRef) return;
    const files = await diffRef.files();
    if (files.length === 0) return;
    diffRef.toggleFile(files[0].path);
  };

  const addNoteAtSelected = () => {
    const id = `review-${notes().length + 1}`;
    notes.update((prev) => [
      ...prev,
      {
        id,
        side: "new",
        line: 2,
        text: t("diff.reviewNoteText"),
      },
    ]);
  };

  const handleCommit = async () => {
    const res = await store.commitWorkspace(commitMessage());
    if (res !== null) {
      commitMessage.set("");
    }
  };

  const handleCreatePr = async () => {
    const res = await store.createPullRequest(
      prTitle(),
      prBody(),
      prBase() || undefined,
      prDraft(),
    );
    if (res !== null) {
      prOpen.set(false);
    }
  };

  const handleCopyPath = async () => {
    if (!activePath()) return;
    const ok = await store.copyTextToClipboard(activePath());
    if (ok) copiedPath.set(true);
  };

  return (
    <View class="flex-1 min-w-0 flex-col bg-background">
      {/* Slim Unified Diff Toolbar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border/70 bg-background px-4 py-2 min-w-0">
        <View class="flex-1 min-w-0 gap-0.5">
          <View class="flex-row items-center gap-1.5 min-w-0">
            <AppIcon name="git-branch" size={13} class="tint-primary" />
            <Text
              testID="ade-diff-header"
              role="header"
              accessibilityLevel={1}
              class="flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-foreground"
            >
              {activePath()
                ? status()
                  ? t("diff.statusSummary", {
                      branch: status()!.branch,
                      staged: status()!.staged.length,
                      modified: status()!.modified.length,
                      untracked: status()!.untracked.length,
                      stats: statsText(),
                    })
                  : t("diff.workspaceLabel", { path: activePath() })
                : t("diff.noWorkspace")}
            </Text>
          </View>
          <Text class="pl-5 text-[11px] text-muted-foreground line-clamp-1">
            {t("diff.metaLine", {
              layout: layout(),
              hunk: currentHunk() ?? t("diff.none"),
              line: selectedLine() ?? t("diff.none"),
              notes: notes().length,
            })}
          </Text>
        </View>

        <View class="shrink-0 flex-row flex-wrap items-center gap-1.5">
          {/* Scope Segmented Switch (Unstaged | Staged) */}
          <View class={SEGMENT_GROUP_CLASS}>
            <Button
              testID="ade-diff-unstaged-btn"
              selected={!store.diffStaged()}
              accessibilityLabel={t("diff.scopeUnstaged")}
              tooltip={<AppTooltip label={t("diff.scopeUnstaged")} placement="bottom" />}
              onPress={() => void store.setDiffStaged(false)}
              class={!store.diffStaged() ? SEGMENT_ITEM_ACTIVE : SEGMENT_ITEM_IDLE}
            >
              <AppIcon
                name="git-compare"
                size={12}
                class={!store.diffStaged() ? "tint-foreground" : "tint-muted-foreground"}
              />
              <Text
                class={
                  !store.diffStaged()
                    ? "text-xs font-medium text-foreground"
                    : "text-xs font-medium text-muted-foreground"
                }
              >
                {t("diff.scopeUnstagedShort")}
              </Text>
            </Button>
            <Button
              testID="ade-diff-staged-btn"
              selected={store.diffStaged()}
              accessibilityLabel={t("diff.scopeStaged")}
              tooltip={<AppTooltip label={t("diff.scopeStaged")} placement="bottom" />}
              onPress={() => void store.setDiffStaged(true)}
              class={store.diffStaged() ? SEGMENT_ITEM_ACTIVE : SEGMENT_ITEM_IDLE}
            >
              <AppIcon
                name="layers"
                size={12}
                class={store.diffStaged() ? "tint-primary" : "tint-muted-foreground"}
              />
              <Text
                class={
                  store.diffStaged()
                    ? "text-xs font-medium text-foreground"
                    : "text-xs font-medium text-muted-foreground"
                }
              >
                {t("diff.scopeStagedShort")}
              </Text>
            </Button>
          </View>

          {/* Layout Segmented Switch (Split | Unified) */}
          <View class={SEGMENT_GROUP_CLASS}>
            <Button
              testID="ade-diff-layout-btn"
              selected={layout() === "split"}
              accessibilityLabel={t("diff.layoutSplitShort")}
              tooltip={<AppTooltip label={t("diff.layoutSplitShort")} placement="bottom" />}
              onPress={() => layout.set("split")}
              class={layout() === "split" ? SEGMENT_ITEM_ACTIVE : SEGMENT_ITEM_IDLE}
            >
              <AppIcon
                name="columns-2"
                size={12}
                class={layout() === "split" ? "tint-foreground" : "tint-muted-foreground"}
              />
              <Text
                class={
                  layout() === "split"
                    ? "text-xs font-medium text-foreground"
                    : "text-xs font-medium text-muted-foreground"
                }
              >
                {t("diff.layoutSplitShort")}
              </Text>
            </Button>
            <Button
              testID="ade-diff-unified-btn"
              selected={layout() === "unified"}
              accessibilityLabel={t("diff.layoutUnifiedShort")}
              tooltip={<AppTooltip label={t("diff.layoutUnifiedShort")} placement="bottom" />}
              onPress={() => layout.set("unified")}
              class={layout() === "unified" ? SEGMENT_ITEM_ACTIVE : SEGMENT_ITEM_IDLE}
            >
              <AppIcon
                name="rows-2"
                size={12}
                class={layout() === "unified" ? "tint-foreground" : "tint-muted-foreground"}
              />
              <Text
                class={
                  layout() === "unified"
                    ? "text-xs font-medium text-foreground"
                    : "text-xs font-medium text-muted-foreground"
                }
              >
                {t("diff.layoutUnifiedShort")}
              </Text>
            </Button>
          </View>

          <View class="mx-0.5 h-4 w-px bg-border/70" />

          <Button
            testID="ade-diff-refresh-btn"
            accessibilityLabel={t("diff.refreshDiff")}
            tooltip={<AppTooltip label={t("diff.refreshDiff")} placement="bottom" />}
            onPress={() => void store.refreshGitState()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="refresh-cw" size={13} class="tint-foreground" />
          </Button>
          <Button
            testID="ade-diff-hunk-btn"
            accessibilityLabel={t("diff.nextHunk")}
            tooltip={<AppTooltip label={t("diff.nextHunk")} placement="bottom" />}
            onPress={() => void jumpNextHunk()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="arrow-down" size={13} class="tint-muted-foreground" />
          </Button>
          <Button
            testID="ade-diff-collapse-btn"
            accessibilityLabel={t("diff.toggleFirstFile")}
            tooltip={<AppTooltip label={t("diff.toggleFirstFile")} placement="bottom" />}
            onPress={() => void toggleFirstFile()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="chevrons-up-down" size={13} class="tint-muted-foreground" />
          </Button>
          <Button
            testID="ade-diff-note-btn"
            accessibilityLabel={t("diff.addReviewNote")}
            tooltip={<AppTooltip label={t("diff.addReviewNote")} placement="bottom" />}
            onPress={addNoteAtSelected}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="message-square-plus" size={13} class="tint-muted-foreground" />
          </Button>

          <View class="mx-0.5 h-4 w-px bg-border/70" />

          <Button
            testID="ade-diff-copy-path-btn"
            accessibilityLabel={copiedPath() ? t("common.copied") : t("diff.copyPath")}
            tooltip={<AppTooltip label={copiedPath() ? t("common.copied") : t("diff.copyPath")} placement="bottom" />}
            onPress={() => void handleCopyPath()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon
              name={copiedPath() ? "check" : "copy"}
              size={13}
              class={copiedPath() ? "tint-ok" : "tint-muted-foreground"}
            />
          </Button>
          <Button
            testID="ade-diff-terminal-btn"
            accessibilityLabel={t("diff.terminal")}
            tooltip={<AppTooltip label={t("diff.terminal")} placement="bottom" />}
            onPress={() => void store.openActiveWorkspaceTerminal()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="terminal" size={13} class="tint-muted-foreground" />
          </Button>
          <Button
            testID="ade-diff-handoff-btn"
            accessibilityLabel={t("diff.openInIde")}
            tooltip={<AppTooltip label={t("diff.openInIde")} placement="bottom" />}
            onPress={() => store.openActiveWorkspaceInIde()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="external-link" size={13} class="tint-muted-foreground" />
          </Button>
        </View>
      </View>

      {/* Main Content: Fail-Closed Trust Guard OR Codex-Style Master-Detail Split Diff Workbench */}
      {store.diffTrustBlocked() ? (
        <View class="flex-1 items-center justify-center p-6">
          <View
            testID="rm3-trust-guard"
            class="w-full max-w-lg rounded-2xl border border-warn/50 bg-card p-6 gap-3.5 shadow-sm"
          >
            <View class="flex-row items-center gap-2.5">
              <View class="h-8 w-8 items-center justify-center rounded-xl bg-warn/15">
                <AppIcon name="shield-alert" size={16} class="tint-warn" />
              </View>
              <Text class="text-sm font-semibold text-foreground">
                {t("diff.trustRequiredTitle")}
              </Text>
            </View>
            <Text class="text-xs text-muted-foreground">
              {store.diffError() ?? t("diff.trustRequiredBody")}
            </Text>
            <View class="flex-row gap-2 pt-1">
              <Button
                testID="rm3-grant-trust-btn"
                onPress={() => {
                  if (activePath()) {
                    void store.setWorkspaceTrust(activePath(), true);
                  }
                }}
                class="min-h-9 flex-row items-center justify-center gap-1.5 rounded-xl bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="shield-check" size={14} class="tint-primary-foreground" />
                <Text class="text-xs font-semibold text-primary-foreground">
                  {t("diff.grantTrustBtn")}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      ) : (
        <ResizablePanelGroup
          axis="horizontal"
          class="flex-1 min-w-0 bg-background"
          handleClass="bg-border/60 group-hover:bg-primary/60 group-active:bg-primary"
          handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-60 transition"
        >
          {/* Left Rail: Grouped Changed Files + Anchored Commit / Push / PR Composer */}
          <ResizablePanel
            testID="ade-diff-files-panel"
            visible={Boolean(isTrusted() && status())}
            size={272}
            minSize={210}
            maxSize={420}
            fixed
            class="flex-col min-w-0 overflow-hidden bg-sidebar/55"
          >
            {/* A refresh of the git state gives a new status object. `If` keeps this section for it;
                a ternary would build it again, and the commit input would lose the focus. */}
            <If when={isTrusted() ? status() : null}>
              {(st) => {
                const totalChanged = () =>
                  st().staged.length + st().modified.length + st().untracked.length;
                return (
                  <View class="flex-1 min-w-0 flex-col">
                    {/* File Rail Header + Bulk Actions */}
                    <View class="flex-row items-center justify-between gap-1.5 border-b border-border/60 px-3 py-2">
                      <Text class="text-[11px] font-semibold text-muted-foreground">
                        {t("diff.filesHeading", { count: totalChanged() })}
                      </Text>
                      <View class="flex-row items-center gap-0.5">
                        <Button
                          testID="ade-diff-stage-all-btn"
                          accessibilityLabel={t("diff.stageAll")}
                          tooltip={<AppTooltip label={t("diff.stageAll")} />}
                          onPress={() => void store.stageFiles([])}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="plus" size={12} class="tint-foreground" />
                        </Button>
                        <Button
                          testID="ade-diff-unstage-all-btn"
                          accessibilityLabel={t("diff.unstageAll")}
                          tooltip={<AppTooltip label={t("diff.unstageAll")} />}
                          onPress={() => void store.unstageFiles([])}
                          class={GHOST_ICON_BTN_SM}
                        >
                          <AppIcon name="minus" size={12} class="tint-foreground" />
                        </Button>
                        <Button
                          testID="ade-diff-revert-btn"
                          accessibilityLabel={t("diff.revertChanges")}
                          tooltip={<AppTooltip label={t("diff.revertChanges")} />}
                          onPress={() => void store.revertFiles([], includeUntrackedRevert())}
                          class="min-h-6 min-w-6 items-center justify-center rounded-md bg-transparent px-1 py-0.5 hover:bg-destructive/15 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="undo-2" size={12} class="tint-destructive" />
                        </Button>
                      </View>
                    </View>

                    {/* Scrollable Grouped Changed Files */}
                    <Scroll class="flex-1 min-w-0" contentClass="p-2 gap-3">
                      {st().staged.length > 0 ? (
                        <View class="gap-0.5">
                          <Text class="px-2 py-0.5 text-[11px] font-semibold text-ok">
                            {t("diff.groupStaged", { count: st().staged.length })}
                          </Text>
                          {st().staged.map((f) => {
                            const active = () => selectedFile() === f && store.diffStaged();
                            return (
                              <View
                                class={
                                  active()
                                    ? "flex-row items-center justify-between gap-1 rounded-lg bg-accent px-1 py-0.5"
                                    : "flex-row items-center justify-between gap-1 rounded-lg px-1 py-0.5 hover:bg-accent/60"
                                }
                              >
                                <Button
                                  testID={`ade-diff-file-staged-${f}`}
                                  selected={active()}
                                  onPress={() => void jumpToDiffFile(f, true)}
                                  class="flex-1 min-w-0 rounded-md px-1.5 py-1 items-start active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                  <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-ok">
                                    {`[S] ${f}`}
                                  </Text>
                                </Button>
                                <Button
                                  accessibilityLabel={t("diff.unstage")}
                                  tooltip={<AppTooltip label={t("diff.unstage")} />}
                                  onPress={() => void store.unstageFiles([f])}
                                  class={GHOST_ICON_BTN_SM}
                                >
                                  <AppIcon name="minus" size={11} class="tint-foreground" />
                                </Button>
                              </View>
                            );
                          })}
                        </View>
                      ) : null}

                      {st().modified.length > 0 ? (
                        <View class="gap-0.5">
                          <Text class="px-2 py-0.5 text-[11px] font-semibold text-warn">
                            {t("diff.groupModified", { count: st().modified.length })}
                          </Text>
                          {st().modified.map((f) => {
                            const active = () => selectedFile() === f && !store.diffStaged();
                            return (
                              <View
                                class={
                                  active()
                                    ? "flex-row items-center justify-between gap-1 rounded-lg bg-accent px-1 py-0.5"
                                    : "flex-row items-center justify-between gap-1 rounded-lg px-1 py-0.5 hover:bg-accent/60"
                                }
                              >
                                <Button
                                  testID={`ade-diff-file-modified-${f}`}
                                  selected={active()}
                                  onPress={() => void jumpToDiffFile(f, false)}
                                  class="flex-1 min-w-0 rounded-md px-1.5 py-1 items-start active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                  <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-warn">
                                    {`[M] ${f}`}
                                  </Text>
                                </Button>
                                <View class="shrink-0 flex-row gap-0.5">
                                  <Button
                                    accessibilityLabel={t("diff.stage")}
                                    tooltip={<AppTooltip label={t("diff.stage")} />}
                                    onPress={() => void store.stageFiles([f])}
                                    class={GHOST_ICON_BTN_SM}
                                  >
                                    <AppIcon name="plus" size={11} class="tint-foreground" />
                                  </Button>
                                  <Button
                                    accessibilityLabel={t("diff.revert")}
                                    tooltip={<AppTooltip label={t("diff.revert")} />}
                                    onPress={() => void store.revertFiles([f], false)}
                                    class={GHOST_ICON_BTN_SM}
                                  >
                                    <AppIcon name="undo-2" size={11} class="tint-destructive" />
                                  </Button>
                                </View>
                              </View>
                            );
                          })}
                        </View>
                      ) : null}

                      {st().untracked.length > 0 ? (
                        <View class="gap-0.5">
                          <Text class="px-2 py-0.5 text-[11px] font-semibold text-muted-foreground">
                            {t("diff.groupUntracked", { count: st().untracked.length })}
                          </Text>
                          {st().untracked.map((f) => {
                            const active = () => selectedFile() === f && !store.diffStaged();
                            return (
                              <View
                                class={
                                  active()
                                    ? "flex-row items-center justify-between gap-1 rounded-lg bg-accent px-1 py-0.5"
                                    : "flex-row items-center justify-between gap-1 rounded-lg px-1 py-0.5 hover:bg-accent/60"
                                }
                              >
                                <Button
                                  testID={`ade-diff-file-untracked-${f}`}
                                  selected={active()}
                                  onPress={() => void jumpToDiffFile(f, false)}
                                  class="flex-1 min-w-0 rounded-md px-1.5 py-1 items-start active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                  <Text class="w-full min-w-0 line-clamp-1 font-mono text-xs text-muted-foreground">
                                    {`[?] ${f}`}
                                  </Text>
                                </Button>
                                <Button
                                  accessibilityLabel={t("diff.stage")}
                                  tooltip={<AppTooltip label={t("diff.stage")} />}
                                  onPress={() => void store.stageFiles([f])}
                                  class={GHOST_ICON_BTN_SM}
                                >
                                  <AppIcon name="plus" size={11} class="tint-foreground" />
                                </Button>
                              </View>
                            );
                          })}
                        </View>
                      ) : null}

                      {totalChanged() === 0 ? (
                        <Text class="px-2 py-3 text-xs text-muted-foreground">
                          {t("diff.noChanges")}
                        </Text>
                      ) : null}
                    </Scroll>

                    {/* Anchored Commit, Push & PR Controls */}
                    <View class="border-t border-border/70 bg-card/85 p-2.5 gap-2">
                      {store.diffActionMessage() ? (
                        <Text testID="ade-diff-action-msg" class="text-xs font-medium text-ok">
                          {`✓ ${store.diffActionMessage()}`}
                        </Text>
                      ) : null}

                      <ThemedInput
                        testID="ade-diff-commit-input"
                        accessibilityLabel={t("diff.commitA11y")}
                        value={commitMessage()}
                        placeholder={t("diff.commitPlaceholder")}
                        onChange={({ value }) => commitMessage.set(value)}
                        onSubmit={() => void handleCommit()}
                        class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground focus:border-ring"
                      />

                      <View class="flex-row flex-wrap items-center justify-between gap-1.5">
                        <Button
                          testID="ade-diff-revert-untracked-btn"
                          selected={includeUntrackedRevert()}
                          onPress={() => includeUntrackedRevert.update((v) => !v)}
                          class={
                            includeUntrackedRevert()
                              ? "min-h-6 flex-row items-center gap-1 rounded-md border border-warn/50 bg-warn/10 px-2 py-0.5"
                              : "min-h-6 flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-accent"
                          }
                        >
                          <AppIcon
                            name={includeUntrackedRevert() ? "check" : "square"}
                            size={11}
                            class={includeUntrackedRevert() ? "tint-warn" : "tint-muted-foreground"}
                          />
                          <Text class="text-[11px] text-muted-foreground">
                            {includeUntrackedRevert()
                              ? t("diff.inclUntrackedOn")
                              : t("diff.inclUntrackedOff")}
                          </Text>
                        </Button>

                        <View class="flex-row items-center gap-1">
                          <Button
                            testID="ade-diff-commit-btn"
                            accessibilityLabel={t("diff.commit")}
                            tooltip={<AppTooltip label={t("diff.commit")} />}
                            onPress={() => void handleCommit()}
                            class="min-h-7 flex-row items-center justify-center gap-1 rounded-lg bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <AppIcon name="git-commit" size={12} class="tint-primary-foreground" />
                            <Text class="text-xs font-medium text-primary-foreground">
                              {t("diff.commit")}
                            </Text>
                          </Button>
                          <Button
                            testID="ade-diff-push-btn"
                            accessibilityLabel={t("diff.push")}
                            tooltip={<AppTooltip label={t("diff.push")} />}
                            onPress={() => void store.pushWorkspace()}
                            class={GHOST_ICON_BTN}
                          >
                            <AppIcon name="upload" size={13} class="tint-foreground" />
                          </Button>
                          <Button
                            testID="ade-diff-pr-btn"
                            accessibilityLabel={t("diff.createPr")}
                            tooltip={<AppTooltip label={t("diff.createPr")} />}
                            onPress={() => prOpen.update((v) => !v)}
                            class={prOpen() ? "min-h-7 min-w-7 items-center justify-center rounded-lg bg-secondary px-1.5 py-1" : GHOST_ICON_BTN}
                          >
                            <AppIcon name="git-pull-request" size={13} class="tint-foreground" />
                          </Button>
                        </View>
                      </View>

                      {prOpen() ? (
                        <View
                          testID="ade-diff-pr-form"
                          class="rounded-xl border border-border/80 bg-background p-2.5 gap-1.5"
                        >
                          <Text class="text-xs font-semibold text-foreground">
                            {t("diff.prHeading")}
                          </Text>
                          <ThemedInput
                            testID="ade-pr-title-input"
                            value={prTitle()}
                            placeholder={t("diff.prTitlePlaceholder")}
                            onChange={({ value }) => prTitle.set(value)}
                            class="w-full rounded-lg border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                          />
                          <ThemedInput
                            testID="ade-pr-base-input"
                            value={prBase()}
                            placeholder={t("diff.prBasePlaceholder")}
                            onChange={({ value }) => prBase.set(value)}
                            class="w-full rounded-lg border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                          />
                          <ThemedInput
                            testID="ade-pr-body-input"
                            value={prBody()}
                            placeholder={t("diff.prBodyPlaceholder")}
                            onChange={({ value }) => prBody.set(value)}
                            class="w-full rounded-lg border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                          />
                          <View class="flex-row items-center justify-between gap-2 pt-0.5">
                            <Button
                              selected={prDraft()}
                              onPress={() => prDraft.update((v) => !v)}
                              class="min-h-7 flex-row items-center justify-center gap-1 rounded-lg bg-transparent px-2 py-1 hover:bg-accent"
                            >
                              <AppIcon
                                name={prDraft() ? "check" : "square"}
                                size={12}
                                class={prDraft() ? "tint-primary" : "tint-muted-foreground"}
                              />
                              <Text class="text-xs text-foreground">
                                {prDraft() ? t("diff.draftPrOn") : t("diff.draftPrOff")}
                              </Text>
                            </Button>
                            <Button
                              testID="ade-pr-submit-btn"
                              onPress={() => void handleCreatePr()}
                              class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90"
                            >
                              <AppIcon name="send" size={12} class="tint-primary-foreground" />
                              <Text class="text-xs font-medium text-primary-foreground">
                                {t("diff.submitPr")}
                              </Text>
                            </Button>
                          </View>
                        </View>
                      ) : null}
                    </View>
                  </View>
                );
              }}
            </If>
          </ResizablePanel>

          {/* Right Pane: Full-Height DiffView Canvas */}
          <ResizablePanel minSize={360} class="flex-col min-w-0 overflow-hidden bg-background p-3">
            {store.diffError() ? (
              <View class="rounded-2xl border border-destructive/40 bg-destructive/5 p-4">
                <Text testID="ade-diff-error" class="text-xs font-medium text-destructive">
                  {`⚠ ${store.diffError()}`}
                </Text>
              </View>
            ) : !store.gitDiff().trim() ? (
              <View class="flex-1 items-center justify-center p-6">
                <View class="w-full max-w-md rounded-2xl border border-border/70 bg-card p-6 items-center gap-2">
                  <View class="h-9 w-9 items-center justify-center rounded-full bg-ok/15">
                    <AppIcon name="circle-check" size={18} class="tint-ok" />
                  </View>
                  <Text
                    testID="ade-diff-empty"
                    class="text-sm font-semibold text-foreground text-center"
                  >
                    {t("diff.cleanTitle")}
                  </Text>
                  <Text class="text-xs text-muted-foreground text-center">
                    {t("diff.cleanBody")}
                  </Text>
                </View>
              </View>
            ) : (
              <DiffView
                testID="ade-diff-view"
                ref={(r) => {
                  diffRef = r;
                }}
                patch={store.gitDiff()}
                layout={layout()}
                contextLines={3}
                lineNumbers
                annotations={notes().map(({ id, side, line }) => ({ id, side, line }))}
                renderAnnotation={(a: DiffAnnotation) => {
                  const item = notes().find((n) => n.id === a.id);
                  return (
                    <View class="m-2 rounded-xl border border-border bg-card p-2.5 shadow-sm">
                      <Text class="text-xs text-foreground">{item ? item.text : a.id}</Text>
                    </View>
                  );
                }}
                renderFileHeader={(file: DiffFile) => (
                  <Button
                    testID={`ade-diff-file-header-${file.index}`}
                    onPress={() => diffRef?.toggleFile(file.path)}
                    class="flex-row items-center gap-2 border-b border-border/80 bg-muted/75 px-3 py-1.5 hover:bg-muted"
                  >
                    <AppIcon
                      name={file.collapsed ? "chevron-right" : "chevron-down"}
                      size={12}
                      class="tint-muted-foreground"
                    />
                    <Text class="flex-1 min-w-0 line-clamp-1 font-mono text-xs font-semibold text-foreground">
                      {file.path}
                    </Text>
                    <Text class="font-mono text-xs font-medium text-emerald-600">{`+${file.added}`}</Text>
                    <Text class="font-mono text-xs font-medium text-destructive">{`−${file.deleted}`}</Text>
                  </Button>
                )}
                onStatsChange={({ stats: s }) => {
                  stats.set({ added: s.added, deleted: s.deleted, hunks: s.hunks });
                }}
                onLineNumberPress={({ line }) => {
                  selectedLine.set(`${line.side}:${line.line}`);
                }}
                class="flex-1 rounded-xl border border-border/80"
              />
            )}
          </ResizablePanel>
        </ResizablePanelGroup>
      )}
    </View>
  );
}

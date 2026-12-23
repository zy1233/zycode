import { effect, Scroll, signal, Text, View } from "nsh";
import {
  Button,
  type DiffAnnotation,
  type DiffFile,
  DiffView,
  type DiffViewRef,
  Input,
} from "nsh/base";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import { AppTooltip } from "./tooltip";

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
  const stats = signal<{ added: number; deleted: number; hunks: number } | null>(null);
  const currentHunk = signal<number | null>(null);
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
  let diffRef: DiffViewRef | undefined;

  const activePath = () => store.activeWorkspacePath();
  const status = () => store.gitStatus();
  const isTrusted = () => Boolean(activePath()) && !store.diffTrustBlocked();

  const statsText = () => {
    const s = stats();
    if (s) {
      return t("diff.statsSummary", { added: s.added, deleted: s.deleted, hunks: s.hunks });
    }
    return summarizeUnifiedDiffStats(store.gitDiff());
  };

  effect(() => {
    if (!store.gitDiff().trim()) {
      stats.set(null);
      currentHunk.set(null);
    }
  });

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
    <View class="flex-1 min-w-0 gap-3 bg-background p-4">
      {/* Compact Unified Toolbar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-card px-3 py-2">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="ade-diff-refresh-btn"
            accessibilityLabel={t("diff.refreshDiff")}
            tooltip={<AppTooltip label={t("diff.refreshDiff")} />}
            onPress={() => void store.refreshGitState()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg bg-primary px-2 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="refresh-cw" size={13} class="tint-primary-foreground" />
          </Button>
          <Button
            testID="ade-diff-staged-btn"
            selected={store.diffStaged()}
            accessibilityLabel={
              store.diffStaged() ? t("diff.scopeStaged") : t("diff.scopeUnstaged")
            }
            tooltip={
              <AppTooltip
                label={store.diffStaged() ? t("diff.scopeStaged") : t("diff.scopeUnstaged")}
              />
            }
            onPress={() => void store.toggleDiffStaged()}
            class={
              store.diffStaged()
                ? "min-h-8 min-w-8 items-center justify-center rounded-lg border border-primary/50 bg-secondary px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                : "min-h-8 min-w-8 items-center justify-center rounded-lg bg-secondary px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            }
          >
            <AppIcon
              name={store.diffStaged() ? "layers" : "git-compare"}
              size={13}
              class={store.diffStaged() ? "tint-primary" : "tint-secondary-foreground"}
            />
          </Button>
          <Button
            testID="ade-diff-layout-btn"
            accessibilityLabel={t("diff.layoutLabel", { layout: layout() })}
            tooltip={<AppTooltip label={t("diff.layoutLabel", { layout: layout() })} />}
            onPress={() => layout.update((v) => (v === "split" ? "unified" : "split"))}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon
              name={layout() === "split" ? "columns-2" : "rows-2"}
              size={13}
              class="tint-foreground"
            />
          </Button>
          <Button
            testID="ade-diff-hunk-btn"
            accessibilityLabel={t("diff.nextHunk")}
            tooltip={<AppTooltip label={t("diff.nextHunk")} />}
            onPress={() => void jumpNextHunk()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="arrow-down" size={13} class="tint-foreground" />
          </Button>
          <Button
            testID="ade-diff-collapse-btn"
            accessibilityLabel={t("diff.toggleFirstFile")}
            tooltip={<AppTooltip label={t("diff.toggleFirstFile")} />}
            onPress={() => void toggleFirstFile()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="chevrons-up-down" size={13} class="tint-foreground" />
          </Button>
          <Button
            testID="ade-diff-note-btn"
            accessibilityLabel={t("diff.addReviewNote")}
            tooltip={<AppTooltip label={t("diff.addReviewNote")} />}
            onPress={addNoteAtSelected}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="message-square-plus" size={13} class="tint-foreground" />
          </Button>
        </View>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="ade-diff-copy-path-btn"
            accessibilityLabel={copiedPath() ? t("common.copied") : t("diff.copyPath")}
            tooltip={<AppTooltip label={copiedPath() ? t("common.copied") : t("diff.copyPath")} />}
            onPress={() => void handleCopyPath()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon
              name={copiedPath() ? "check" : "copy"}
              size={13}
              class={copiedPath() ? "tint-ok" : "tint-foreground"}
            />
          </Button>
          <Button
            testID="ade-diff-terminal-btn"
            accessibilityLabel={t("diff.terminal")}
            tooltip={<AppTooltip label={t("diff.terminal")} />}
            onPress={() => void store.openActiveWorkspaceTerminal()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="terminal" size={13} class="tint-foreground" />
          </Button>
          <Button
            testID="ade-diff-handoff-btn"
            accessibilityLabel={t("diff.openInIde")}
            tooltip={<AppTooltip label={t("diff.openInIde")} />}
            onPress={() => store.openActiveWorkspaceInIde()}
            class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="external-link" size={13} class="tint-foreground" />
          </Button>
        </View>
      </View>

      {/* Git Status Summary Strip */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3.5 py-2">
        <Text testID="ade-diff-header" class="text-xs font-semibold text-foreground">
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
        <Text class="text-xs text-muted-foreground">
          {t("diff.metaLine", {
            layout: layout(),
            hunk: currentHunk() ?? t("diff.none"),
            line: selectedLine() ?? t("diff.none"),
            notes: notes().length,
          })}
        </Text>
      </View>

      {/* Trusted Git Stage / Unstage / Revert / Commit / Push / PR Controls */}
      {/* A refresh of the git state gives a new status object. `If` keeps this section for it; a
          ternary would build it again, and the commit input would lose the focus. */}
      <If when={isTrusted() ? status() : null}>
        {(st) => (
          <View class="rounded-xl border border-border bg-card p-3 gap-2.5">
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                testID="ade-diff-stage-all-btn"
                accessibilityLabel={t("diff.stageAll")}
                tooltip={<AppTooltip label={t("diff.stageAll")} />}
                onPress={() => void store.stageFiles([])}
                class="min-h-7 min-w-7 items-center justify-center rounded-md bg-secondary px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="plus" size={12} class="tint-secondary-foreground" />
              </Button>
              <Button
                testID="ade-diff-unstage-all-btn"
                accessibilityLabel={t("diff.unstageAll")}
                tooltip={<AppTooltip label={t("diff.unstageAll")} />}
                onPress={() => void store.unstageFiles([])}
                class="min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="minus" size={12} class="tint-foreground" />
              </Button>
              <Button
                testID="ade-diff-revert-btn"
                accessibilityLabel={t("diff.revertChanges")}
                tooltip={<AppTooltip label={t("diff.revertChanges")} />}
                onPress={() => void store.revertFiles([], includeUntrackedRevert())}
                class="min-h-7 min-w-7 items-center justify-center rounded-md bg-destructive px-1.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="undo-2" size={12} class="tint-destructive-foreground" />
              </Button>
              <Button
                testID="ade-diff-revert-untracked-btn"
                selected={includeUntrackedRevert()}
                onPress={() => includeUntrackedRevert.update((v) => !v)}
                class={
                  includeUntrackedRevert()
                    ? "min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-warn/60 bg-secondary px-2 py-1"
                    : "min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-border bg-background px-2 py-1"
                }
              >
                <AppIcon
                  name={includeUntrackedRevert() ? "check" : "square"}
                  size={12}
                  class={includeUntrackedRevert() ? "tint-warn" : "tint-muted-foreground"}
                />
                <Text class="text-xs text-foreground">
                  {includeUntrackedRevert() ? t("diff.inclUntrackedOn") : t("diff.inclUntrackedOff")}
                </Text>
              </Button>
              <Input
                autoCapitalize="none"
                autoCorrect={false}
                testID="ade-diff-commit-input"
                accessibilityLabel={t("diff.commitA11y")}
                value={commitMessage()}
                placeholder={t("diff.commitPlaceholder")}
                onChange={({ value }) => commitMessage.set(value)}
                onSubmit={() => void handleCommit()}
                class="flex-1 min-w-44 rounded-md border border-input bg-background px-2.5 py-1 text-xs text-foreground"
              />
              <Button
                testID="ade-diff-commit-btn"
                accessibilityLabel={t("diff.commit")}
                tooltip={<AppTooltip label={t("diff.commit")} />}
                onPress={() => void handleCommit()}
                class="min-h-7 min-w-7 items-center justify-center rounded-md bg-primary px-2 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="git-commit" size={12} class="tint-primary-foreground" />
              </Button>
              <Button
                testID="ade-diff-push-btn"
                accessibilityLabel={t("diff.push")}
                tooltip={<AppTooltip label={t("diff.push")} />}
                onPress={() => void store.pushWorkspace()}
                class="min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="upload" size={12} class="tint-foreground" />
              </Button>
              <Button
                testID="ade-diff-pr-btn"
                accessibilityLabel={t("diff.createPr")}
                tooltip={<AppTooltip label={t("diff.createPr")} />}
                onPress={() => prOpen.update((v) => !v)}
                class="min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-background px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="git-pull-request" size={12} class="tint-foreground" />
              </Button>
            </View>

            {prOpen() ? (
              <View
                testID="ade-diff-pr-form"
                class="rounded-lg border border-border bg-background p-3 gap-2"
              >
                <Text class="text-xs font-semibold text-foreground">{t("diff.prHeading")}</Text>
                <View class="flex-row flex-wrap gap-2">
                  <Input
                    autoCapitalize="none"
                    autoCorrect={false}
                    testID="ade-pr-title-input"
                    value={prTitle()}
                    placeholder={t("diff.prTitlePlaceholder")}
                    onChange={({ value }) => prTitle.set(value)}
                    class="flex-1 min-w-48 rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                  />
                  <Input
                    autoCapitalize="none"
                    autoCorrect={false}
                    testID="ade-pr-base-input"
                    value={prBase()}
                    placeholder={t("diff.prBasePlaceholder")}
                    onChange={({ value }) => prBase.set(value)}
                    class="w-40 rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                  />
                </View>
                <Input
                  autoCapitalize="none"
                  autoCorrect={false}
                  testID="ade-pr-body-input"
                  value={prBody()}
                  placeholder={t("diff.prBodyPlaceholder")}
                  onChange={({ value }) => prBody.set(value)}
                  class="rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                />
                <View class="flex-row items-center gap-2">
                  <Button
                    selected={prDraft()}
                    onPress={() => prDraft.update((v) => !v)}
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded border border-border bg-card px-2.5 py-1"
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
                    class="min-h-7 flex-row items-center justify-center gap-1.5 rounded bg-primary px-3 py-1"
                  >
                    <AppIcon name="send" size={12} class="tint-primary-foreground" />
                    <Text class="text-xs font-medium text-primary-foreground">
                      {t("diff.submitPr")}
                    </Text>
                  </Button>
                </View>
              </View>
            ) : null}

            {store.diffActionMessage() ? (
              <Text testID="ade-diff-action-msg" class="text-xs font-medium text-ok">
                {`✓ ${store.diffActionMessage()}`}
              </Text>
            ) : null}

            {/* Changed File List */}
            {st().staged.length + st().modified.length + st().untracked.length > 0 ? (
              <Scroll class="max-h-28" contentClass="gap-1">
                {st().staged.map((f) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                    <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-ok">{`[S] ${f}`}</Text>
                    <Button
                      accessibilityLabel={t("diff.unstage")}
                      tooltip={<AppTooltip label={t("diff.unstage")} />}
                      onPress={() => void store.unstageFiles([f])}
                      class="shrink-0 min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="minus" size={11} class="tint-foreground" />
                    </Button>
                  </View>
                ))}
                {st().modified.map((f) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                    <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-warn">{`[M] ${f}`}</Text>
                    <View class="shrink-0 flex-row gap-1">
                      <Button
                        accessibilityLabel={t("diff.stage")}
                        tooltip={<AppTooltip label={t("diff.stage")} />}
                        onPress={() => void store.stageFiles([f])}
                        class="min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="plus" size={11} class="tint-foreground" />
                      </Button>
                      <Button
                        accessibilityLabel={t("diff.revert")}
                        tooltip={<AppTooltip label={t("diff.revert")} />}
                        onPress={() => void store.revertFiles([f], false)}
                        class="min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <AppIcon name="undo-2" size={11} class="tint-destructive" />
                      </Button>
                    </View>
                  </View>
                ))}
                {st().untracked.map((f) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                    <Text class="flex-1 min-w-0 line-clamp-1 text-xs text-muted-foreground">{`[?] ${f}`}</Text>
                    <Button
                      accessibilityLabel={t("diff.stage")}
                      tooltip={<AppTooltip label={t("diff.stage")} />}
                      onPress={() => void store.stageFiles([f])}
                      class="shrink-0 min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="plus" size={11} class="tint-foreground" />
                    </Button>
                  </View>
                ))}
              </Scroll>
            ) : null}
          </View>
        )}
      </If>

      {/* Fail-Closed Project Trust Guard Card */}
      {store.diffTrustBlocked() ? (
        <View
          testID="rm3-trust-guard"
          class="w-full max-w-2xl self-center my-4 rounded-xl border border-warn/60 bg-card p-5 gap-3"
        >
          <Text class="text-sm font-semibold text-foreground">{t("diff.trustRequiredTitle")}</Text>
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
              class="min-h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="shield-check" size={13} class="tint-primary-foreground" />
              <Text class="text-xs font-semibold text-primary-foreground">
                {t("diff.grantTrustBtn")}
              </Text>
            </Button>
          </View>
        </View>
      ) : store.diffError() ? (
        <View class="rounded-xl border border-destructive/40 bg-card p-4">
          <Text testID="ade-diff-error" class="text-xs font-medium text-destructive">
            {`⚠ ${store.diffError()}`}
          </Text>
        </View>
      ) : !store.gitDiff().trim() ? (
        <View class="rounded-xl border border-border bg-card p-5 gap-1">
          <Text testID="ade-diff-empty" class="text-sm font-medium text-foreground">
            {t("diff.cleanTitle")}
          </Text>
          <Text class="text-xs text-muted-foreground">{t("diff.cleanBody")}</Text>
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
              <View class="m-2 rounded-lg border border-border bg-card p-2.5">
                <Text class="text-xs text-foreground">{item ? item.text : a.id}</Text>
              </View>
            );
          }}
          renderFileHeader={(file: DiffFile) => (
            <Button
              testID={`ade-diff-file-header-${file.index}`}
              onPress={() => diffRef?.toggleFile(file.path)}
              class="flex-row items-center gap-2 border-b border-border bg-muted px-3 py-1"
            >
              <AppIcon
                name={file.collapsed ? "chevron-right" : "chevron-down"}
                size={12}
                class="tint-muted-foreground"
              />
              <Text class="flex-1 min-w-0 line-clamp-1 text-xs font-semibold text-foreground">
                {file.path}
              </Text>
              <Text class="text-xs font-medium text-emerald-600">{`+${file.added}`}</Text>
              <Text class="text-xs font-medium text-destructive">{`−${file.deleted}`}</Text>
            </Button>
          )}
          onStatsChange={({ stats: s }) => {
            stats.set({ added: s.added, deleted: s.deleted, hunks: s.hunks });
          }}
          onLineNumberPress={({ line }) => {
            selectedLine.set(`${line.side}:${line.line}`);
          }}
          class="flex-1 rounded-xl border border-border"
        />
      )}
    </View>
  );
}

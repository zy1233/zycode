import { effect, Scroll, signal, Text, View } from "nsh";
import { Button, type DiffAnnotation, DiffView, type DiffViewRef, Input } from "nsh/base";
import type { AdeStore } from "./store";

function summarizeUnifiedDiffStats(patch: string): string {
  if (!patch.trim()) return "no changes";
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
  return `+${added} -${deleted} (${hunks} hunks)`;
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
  const statsText = signal("no changes");
  const currentHunk = signal<number | null>(null);
  const selectedLine = signal("none");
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

  effect(() => {
    const patch = store.gitDiff();
    if (!patch.trim()) {
      statsText.set("no changes");
      currentHunk.set(null);
      return;
    }
    statsText.set(summarizeUnifiedDiffStats(patch));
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
        text: "Review note attached via zycode Diff Reviewer",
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
    <View class="flex-1 gap-3 bg-background p-4">
      {/* Compact Unified Toolbar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-card px-3 py-2">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="ade-diff-refresh-btn"
            onPress={() => void store.refreshGitState()}
            class="min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-primary-foreground">Refresh Diff</Text>
          </Button>
          <Button
            testID="ade-diff-staged-btn"
            selected={store.diffStaged()}
            onPress={() => void store.toggleDiffStaged()}
            class="min-h-8 justify-center rounded-lg bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-secondary-foreground">
              {store.diffStaged() ? "Scope: Staged" : "Scope: Unstaged"}
            </Text>
          </Button>
          <Button
            testID="ade-diff-layout-btn"
            onPress={() => layout.update((v) => (v === "split" ? "unified" : "split"))}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-foreground">{`Layout: ${layout()}`}</Text>
          </Button>
          <Button
            testID="ade-diff-hunk-btn"
            onPress={() => void jumpNextHunk()}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">Next Hunk</Text>
          </Button>
          <Button
            testID="ade-diff-collapse-btn"
            onPress={() => void toggleFirstFile()}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">Toggle First File</Text>
          </Button>
          <Button
            testID="ade-diff-note-btn"
            onPress={addNoteAtSelected}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">+ Review Note</Text>
          </Button>
        </View>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="ade-diff-copy-path-btn"
            onPress={() => void handleCopyPath()}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-2.5 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">{copiedPath() ? "Copied" : "Copy Path"}</Text>
          </Button>
          <Button
            testID="ade-diff-terminal-btn"
            onPress={() => void store.openActiveWorkspaceTerminal()}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-2.5 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs text-foreground">Terminal</Text>
          </Button>
          <Button
            testID="ade-diff-handoff-btn"
            onPress={() => store.openActiveWorkspaceInIde()}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-foreground">Open in IDE</Text>
          </Button>
        </View>
      </View>

      {/* Git Status Summary Strip */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3.5 py-2">
        <Text testID="ade-diff-header" class="text-xs font-semibold text-foreground">
          {activePath()
            ? status()
              ? `branch=${status()!.branch} | staged=${status()!.staged.length} modified=${status()!.modified.length} untracked=${status()!.untracked.length} | ${statsText()}`
              : `workspace=${activePath()}`
            : "No workspace selected"}
        </Text>
        <Text class="text-xs text-muted-foreground">
          {`layout=${layout()} | hunk=${currentHunk() ?? "none"} | line=${selectedLine()} | notes=${notes().length}`}
        </Text>
      </View>

      {/* Trusted Git Stage / Unstage / Revert / Commit / Push / PR Controls */}
      {isTrusted() && status() ? (
        <View class="rounded-xl border border-border bg-card p-3 gap-2.5">
          <View class="flex-row flex-wrap items-center gap-2">
            <Button
              testID="ade-diff-stage-all-btn"
              onPress={() => void store.stageFiles([])}
              class="min-h-7 justify-center rounded-md bg-secondary px-2.5 py-1 hover:bg-accent"
            >
              <Text class="text-xs font-medium text-secondary-foreground">Stage All</Text>
            </Button>
            <Button
              testID="ade-diff-unstage-all-btn"
              onPress={() => void store.unstageFiles([])}
              class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent"
            >
              <Text class="text-xs text-foreground">Unstage All</Text>
            </Button>
            <Button
              testID="ade-diff-revert-btn"
              onPress={() => void store.revertFiles([], includeUntrackedRevert())}
              class="min-h-7 justify-center rounded-md bg-destructive px-2.5 py-1 hover:opacity-90"
            >
              <Text class="text-xs font-medium text-destructive-foreground">Revert Changes</Text>
            </Button>
            <Button
              testID="ade-diff-revert-untracked-btn"
              selected={includeUntrackedRevert()}
              onPress={() => includeUntrackedRevert.update((v) => !v)}
              class={
                includeUntrackedRevert()
                  ? "min-h-7 justify-center rounded-md border border-warn/60 bg-secondary px-2 py-1"
                  : "min-h-7 justify-center rounded-md border border-border bg-background px-2 py-1"
              }
            >
              <Text class="text-xs text-foreground">
                {includeUntrackedRevert() ? "✓ Incl. untracked" : "Incl. untracked"}
              </Text>
            </Button>
            <Input
              testID="ade-diff-commit-input"
              accessibilityLabel="Commit message"
              value={commitMessage()}
              placeholder="Commit message..."
              onChange={({ value }) => commitMessage.set(value)}
              onSubmit={() => void handleCommit()}
              class="flex-1 min-w-44 rounded-md border border-input bg-background px-2.5 py-1 text-xs text-foreground"
            />
            <Button
              testID="ade-diff-commit-btn"
              onPress={() => void handleCommit()}
              class="min-h-7 justify-center rounded-md bg-primary px-3 py-1 hover:opacity-90"
            >
              <Text class="text-xs font-medium text-primary-foreground">Commit</Text>
            </Button>
            <Button
              testID="ade-diff-push-btn"
              onPress={() => void store.pushWorkspace()}
              class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent"
            >
              <Text class="text-xs text-foreground">Push</Text>
            </Button>
            <Button
              testID="ade-diff-pr-btn"
              onPress={() => prOpen.update((v) => !v)}
              class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent"
            >
              <Text class="text-xs text-foreground">Create PR</Text>
            </Button>
          </View>

          {prOpen() ? (
            <View
              testID="ade-diff-pr-form"
              class="rounded-lg border border-border bg-background p-3 gap-2"
            >
              <Text class="text-xs font-semibold text-foreground">Create Pull Request (gh)</Text>
              <View class="flex-row flex-wrap gap-2">
                <Input
                  testID="ade-pr-title-input"
                  value={prTitle()}
                  placeholder="PR title..."
                  onChange={({ value }) => prTitle.set(value)}
                  class="flex-1 min-w-48 rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                />
                <Input
                  testID="ade-pr-base-input"
                  value={prBase()}
                  placeholder="base branch (optional)"
                  onChange={({ value }) => prBase.set(value)}
                  class="w-40 rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
                />
              </View>
              <Input
                testID="ade-pr-body-input"
                value={prBody()}
                placeholder="PR description..."
                onChange={({ value }) => prBody.set(value)}
                class="rounded border border-input bg-card px-2.5 py-1 text-xs text-foreground"
              />
              <View class="flex-row items-center gap-2">
                <Button
                  selected={prDraft()}
                  onPress={() => prDraft.update((v) => !v)}
                  class="min-h-7 justify-center rounded border border-border bg-card px-2.5 py-1"
                >
                  <Text class="text-xs text-foreground">
                    {prDraft() ? "✓ Draft PR" : "Draft: Off"}
                  </Text>
                </Button>
                <Button
                  testID="ade-pr-submit-btn"
                  onPress={() => void handleCreatePr()}
                  class="min-h-7 justify-center rounded bg-primary px-3 py-1"
                >
                  <Text class="text-xs font-medium text-primary-foreground">Submit PR</Text>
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
          {status()!.staged.length + status()!.modified.length + status()!.untracked.length > 0 ? (
            <Scroll class="max-h-28" contentClass="gap-1">
              {status()!.staged.map((f) => (
                <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                  <Text class="flex-1 text-xs text-ok">{`[S] ${f}`}</Text>
                  <Button
                    onPress={() => void store.unstageFiles([f])}
                    class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                  >
                    <Text class="text-xs text-foreground">Unstage</Text>
                  </Button>
                </View>
              ))}
              {status()!.modified.map((f) => (
                <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                  <Text class="flex-1 text-xs text-warn">{`[M] ${f}`}</Text>
                  <View class="flex-row gap-1">
                    <Button
                      onPress={() => void store.stageFiles([f])}
                      class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">Stage</Text>
                    </Button>
                    <Button
                      onPress={() => void store.revertFiles([f], false)}
                      class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                    >
                      <Text class="text-xs text-destructive">Revert</Text>
                    </Button>
                  </View>
                </View>
              ))}
              {status()!.untracked.map((f) => (
                <View class="flex-row items-center justify-between gap-2 rounded bg-background/70 px-2 py-1">
                  <Text class="flex-1 text-xs text-muted-foreground">{`[?] ${f}`}</Text>
                  <Button
                    onPress={() => void store.stageFiles([f])}
                    class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                  >
                    <Text class="text-xs text-foreground">Stage</Text>
                  </Button>
                </View>
              ))}
            </Scroll>
          ) : null}
        </View>
      ) : null}

      {/* Fail-Closed Project Trust Guard Card */}
      {store.diffTrustBlocked() ? (
        <View
          testID="rm3-trust-guard"
          class="w-full max-w-2xl self-center my-4 rounded-xl border border-warn/60 bg-card p-5 gap-3"
        >
          <Text class="text-sm font-semibold text-foreground">⚠ Project Trust Required</Text>
          <Text class="text-xs text-muted-foreground">
            {store.diffError() ??
              "Untrusted workspace blocked before spawning any git subprocess. Inspect the repository before granting trust."}
          </Text>
          <View class="flex-row gap-2 pt-1">
            <Button
              testID="rm3-grant-trust-btn"
              onPress={() => {
                if (activePath()) {
                  void store.setWorkspaceTrust(activePath(), true);
                }
              }}
              class="min-h-9 justify-center rounded-lg bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-semibold text-primary-foreground">
                Trust Project & Unlock Git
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
            ✓ Working tree diff is clean for the selected scope.
          </Text>
          <Text class="text-xs text-muted-foreground">
            Switch between Unstaged and Staged above, or refresh after editing files.
          </Text>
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
          onStatsChange={({ stats }) => {
            statsText.set(`+${stats.added} -${stats.deleted} (${stats.hunks} hunks)`);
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

import { signal, Text, View } from "nsh";
import { Button, type DiffAnnotation, DiffView, type DiffViewRef } from "nsh/base";
import type { AdeStore } from "./store";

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
  let diffRef: DiffViewRef | undefined;

  const activePath = () => store.activeWorkspacePath();
  const status = () => store.gitStatus();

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

  return (
    <View class="flex-1 gap-3 bg-background p-4">
      {/* Toolbar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="ade-diff-refresh-btn"
            onPress={() => void store.refreshGitState()}
            class="rounded-md bg-primary px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-primary-foreground">Refresh Diff</Text>
          </Button>
          <Button
            testID="ade-diff-staged-btn"
            onPress={() => void store.toggleDiffStaged()}
            class="rounded-md bg-secondary px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-secondary-foreground">
              {store.diffStaged() ? "Scope: Staged" : "Scope: Unstaged"}
            </Text>
          </Button>
          <Button
            testID="ade-diff-layout-btn"
            onPress={() => layout.update((v) => (v === "split" ? "unified" : "split"))}
            class="rounded-md border border-border bg-card px-3 py-1.5"
          >
            <Text class="text-xs text-foreground">{`Layout: ${layout()}`}</Text>
          </Button>
          <Button
            testID="ade-diff-hunk-btn"
            onPress={() => void jumpNextHunk()}
            class="rounded-md border border-border bg-card px-3 py-1.5"
          >
            <Text class="text-xs text-foreground">Next Hunk</Text>
          </Button>
          <Button
            testID="ade-diff-collapse-btn"
            onPress={() => void toggleFirstFile()}
            class="rounded-md border border-border bg-card px-3 py-1.5"
          >
            <Text class="text-xs text-foreground">Toggle First File</Text>
          </Button>
          <Button
            testID="ade-diff-note-btn"
            onPress={addNoteAtSelected}
            class="rounded-md border border-border bg-card px-3 py-1.5"
          >
            <Text class="text-xs text-foreground">+ Review Note</Text>
          </Button>
        </View>

        <Button
          testID="ade-diff-handoff-btn"
          onPress={() => store.openActiveWorkspaceInIde()}
          class="rounded-md border border-border bg-card px-3 py-1.5"
        >
          <Text class="text-xs text-foreground">Open in IDE</Text>
        </Button>
      </View>

      {/* Git Status Summary Strip */}
      <View class="rounded-md border border-border bg-card p-3 gap-1">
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

      {/* RM-3 Fail-Closed Trust Guard Card */}
      {store.diffTrustBlocked() ? (
        <View
          testID="rm3-trust-guard"
          class="rounded-md border border-destructive bg-card p-4 gap-3"
        >
          <Text class="text-sm font-semibold text-foreground">
            RM-3 Project Trust Required (untrusted_project)
          </Text>
          <Text class="text-xs text-muted-foreground">
            {store.diffError() ??
              "Untrusted workspace blocked by TrustedRepoGate (0 git subprocesses spawned). Inspect the repository before granting trust."}
          </Text>
          <View class="flex-row gap-2">
            <Button
              testID="rm3-grant-trust-btn"
              onPress={() => {
                if (activePath()) {
                  void store.setWorkspaceTrust(activePath(), true);
                }
              }}
              class="rounded-md bg-primary px-3.5 py-2"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                Trust Project & Unlock Git
              </Text>
            </Button>
          </View>
        </View>
      ) : store.diffError() ? (
        <View class="rounded-md border border-border bg-card p-4">
          <Text testID="ade-diff-error" class="text-xs text-destructive">
            {store.diffError()}
          </Text>
        </View>
      ) : !store.gitDiff().trim() ? (
        <View class="rounded-md border border-border bg-card p-4">
          <Text testID="ade-diff-empty" class="text-xs text-muted-foreground">
            Working tree diff is clean for the selected scope.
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
              <View class="m-2 rounded border border-border bg-card p-2">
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
          class="flex-1 rounded-md border border-border"
        />
      )}
    </View>
  );
}

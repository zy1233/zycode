import { signal, Text, View } from "nsh";
import { Button, type DiffAnnotation, DiffView, type DiffViewRef } from "nsh/base";
import { SpikeFixtures } from "zycode-nshm";

interface ReviewComment {
  id: string;
  side: "old" | "new";
  line: number;
  text: string;
}

export function DiffSpike() {
  const patch = signal("");
  const layout = signal<"split" | "unified">("split");
  const statsText = signal("idle");
  const interactionText = signal("No diff loaded yet.");
  const collapsedFiles = signal(0);
  const currentHunk = signal<number | null>(null);
  const selectedLine = signal("none");
  const comments = signal<ReviewComment[]>([]);
  let diffRef: DiffViewRef | undefined;

  const loadLargeDiff = async () => {
    const rssBefore = SpikeFixtures.rssKib();
    const t0 = performance.now();
    const generated = SpikeFixtures.largeMultifileDiff(12, 8);
    const totalLines = generated.split("\n").length;
    patch.set(generated);
    const elapsedMs = Math.round((performance.now() - t0) * 100) / 100;
    const rssAfter = SpikeFixtures.rssKib();
    interactionText.set(
      `Loaded 12-file diff (${totalLines} lines, ${generated.length} B) in ${elapsedMs}ms | rss=${rssBefore}->${rssAfter}KiB`,
    );
  };

  const toggleLayout = () => {
    layout.update((prev) => (prev === "split" ? "unified" : "split"));
  };

  const toggleFirstFile = async () => {
    if (!diffRef) return;
    const files = await diffRef.files();
    if (files.length === 0) return;
    diffRef.toggleFile(files[0].path);
  };

  const jumpNextHunk = async () => {
    if (!diffRef) return;
    const idx = await diffRef.nextHunk();
    currentHunk.set(idx);
    interactionText.set(`Jumped to hunk=${idx ?? "none"}`);
  };

  const addReviewNote = () => {
    const id = `note-${comments().length + 1}`;
    comments.update((prev) => [
      ...prev,
      {
        id,
        side: "new",
        line: 5,
        text: "RM-3 check: ensure TrustedRepoGate runs before git invocation",
      },
    ]);
    interactionText.set(`Added review annotation ${id}`);
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="diff-load-btn"
          onPress={loadLargeDiff}
          class="rounded-md bg-primary px-3 py-2"
        >
          <Text class="text-sm text-primary-foreground">Load 2k+ Diff</Text>
        </Button>
        <Button
          testID="diff-layout-btn"
          onPress={toggleLayout}
          class="rounded-md bg-secondary px-3 py-2"
        >
          <Text class="text-sm text-secondary-foreground">{`Layout: ${layout()}`}</Text>
        </Button>
        <Button
          testID="diff-collapse-first-btn"
          onPress={toggleFirstFile}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">Collapse First File</Text>
        </Button>
        <Button
          testID="diff-next-hunk-btn"
          onPress={jumpNextHunk}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">Next Hunk</Text>
        </Button>
        <Button
          testID="diff-add-note-btn"
          onPress={addReviewNote}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">Add Review Note</Text>
        </Button>
      </View>

      <View class="rounded-md border border-border bg-card p-3 gap-1">
        <Text testID="diff-stats" class="text-sm font-semibold text-foreground">
          {`stats=${statsText()} | layout=${layout()} | collapsed=${collapsedFiles()} | hunk=${currentHunk() ?? "none"}`}
        </Text>
        <Text testID="diff-interaction" class="text-xs text-muted-foreground">
          {interactionText()}
        </Text>
        <Text testID="diff-line" class="text-xs text-muted-foreground">
          {`selected_line=${selectedLine()} | annotations=${comments().length}`}
        </Text>
      </View>

      <DiffView
        testID="diff-view"
        ref={(r) => {
          diffRef = r;
        }}
        patch={patch()}
        layout={layout()}
        contextLines={3}
        lineNumbers
        annotations={comments().map(({ id, side, line }) => ({ id, side, line }))}
        renderAnnotation={(a: DiffAnnotation) => {
          const item = comments().find((c) => c.id === a.id);
          return (
            <View testID={`diff-note-${a.id}`} class="m-2 rounded-md border border-border bg-card p-2">
              <Text class="text-xs text-foreground">{item ? item.text : a.id}</Text>
            </View>
          );
        }}
        onStatsChange={({ stats }) => {
          statsText.set(`+${stats.added} -${stats.deleted} (${stats.hunks} hunks)`);
        }}
        onFileToggle={({ file }) => {
          collapsedFiles.update((n) => (file.collapsed ? n + 1 : Math.max(0, n - 1)));
          interactionText.set(`Toggled ${file.path} collapsed=${file.collapsed}`);
        }}
        onLineNumberPress={({ line }) => {
          selectedLine.set(`${line.side}:${line.line}`);
        }}
        class="flex-1 rounded-md border border-border"
      />
    </View>
  );
}

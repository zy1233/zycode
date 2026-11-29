import { horizontalSizeClass, mount, signal, Text, View } from "nsh";
import {
  Button,
  type ColumnVisibility,
  createNavStack,
  NavPage,
  NavStack,
  SplitView,
} from "nsh/base";
import { Window } from "nsh/desktop";
import { BridgeSpike } from "./src/BridgeSpike";
import { DiffSpike } from "./src/DiffSpike";
import { ImeSpike } from "./src/ImeSpike";
import { MarkdownSpike } from "./src/MarkdownSpike";

type BenchId = "markdown" | "diff" | "ime" | "bridge";

interface BenchEntry {
  id: BenchId;
  label: string;
  subtitle: string;
}

const BENCHES: BenchEntry[] = [
  { id: "markdown", label: "Markdown Stream", subtitle: "Gate 1: >=60 chunks/s 2k+ lines" },
  { id: "diff", label: "Large Diff", subtitle: "Gate 2: 2k+ multi-file SplitView" },
  { id: "ime", label: "CJK IME", subtitle: "Gate 3: preedit / Enter / Esc" },
  { id: "bridge", label: "Bridge RM-1", subtitle: "Gate 4: Callback & gap:true snapshot" },
];

const sidebarNav = createNavStack(["benches"]);
const detailNav = createNavStack(["detail"]);

function HeaderBar(props: { title: string; subtitle?: string }) {
  return (
    <View class="flex-row items-center justify-between border-b border-border bg-card px-4 py-3">
      <View class="gap-0.5">
        <Text class="text-base font-semibold text-foreground">{props.title}</Text>
        {props.subtitle ? (
          <Text class="text-xs text-muted-foreground">{props.subtitle}</Text>
        ) : null}
      </View>
    </View>
  );
}

function SpikeApp() {
  const activeBench = signal<BenchId>("markdown");
  const visibility = signal<ColumnVisibility>("automatic");

  const selectBench = (id: BenchId) => {
    activeBench.set(id);
    if (horizontalSizeClass() === "compact") {
      visibility.set("detailOnly");
    }
  };

  const activeEntry = () => BENCHES.find((b) => b.id === activeBench()) ?? BENCHES[0];

  return (
    <SplitView
      class="flex-1 bg-background"
      columnVisibility={visibility()}
      onColumnVisibilityChange={({ columnVisibility }) => visibility.set(columnVisibility)}
      sidebar={
        <NavStack state={sidebarNav} class="flex-1">
          {() => (
            <NavPage
              title="zycode Spike"
              header={<HeaderBar title="zycode Phase 1.0" subtitle="NSH v0.7.2 Technical Spike" />}
            >
              <View class="flex-1 gap-1 p-2">
                {BENCHES.map((bench) => (
                  <Button
                    testID={`nav-${bench.id}`}
                    onPress={() => selectBench(bench.id)}
                    class={
                      activeBench() === bench.id
                        ? "rounded-md bg-primary px-3 py-2.5 items-start"
                        : "rounded-md bg-transparent px-3 py-2.5 items-start"
                    }
                  >
                    <Text
                      class={
                        activeBench() === bench.id
                          ? "text-sm font-medium text-primary-foreground"
                          : "text-sm font-medium text-foreground"
                      }
                    >
                      {bench.label}
                    </Text>
                    <Text
                      class={
                        activeBench() === bench.id
                          ? "text-xs text-primary-foreground"
                          : "text-xs text-muted-foreground"
                      }
                    >
                      {bench.subtitle}
                    </Text>
                  </Button>
                ))}
              </View>
            </NavPage>
          )}
        </NavStack>
      }
      detail={
        <NavStack state={detailNav} class="flex-1">
          {() => (
            <NavPage
              title={activeEntry().label}
              header={<HeaderBar title={activeEntry().label} subtitle={activeEntry().subtitle} />}
            >
              <View class="flex-1 bg-background">
                {activeBench() === "markdown" ? <MarkdownSpike /> : null}
                {activeBench() === "diff" ? <DiffSpike /> : null}
                {activeBench() === "ime" ? <ImeSpike /> : null}
                {activeBench() === "bridge" ? <BridgeSpike /> : null}
              </View>
            </NavPage>
          )}
        </NavStack>
      }
    />
  );
}

mount(() => (
  <Window id="main" title="zycode — Phase 1.0 NSH Spike">
    <SpikeApp />
  </Window>
));

import { signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { BridgeSpike } from "../BridgeSpike";
import { DiffSpike } from "../DiffSpike";
import { ImeSpike } from "../ImeSpike";
import { MarkdownSpike } from "../MarkdownSpike";

type BenchId = "markdown" | "diff" | "ime" | "bridge";

const BENCHES: { id: BenchId; label: string }[] = [
  { id: "markdown", label: "Gate 1: Markdown Stream" },
  { id: "diff", label: "Gate 2: Large Diff" },
  { id: "ime", label: "Gate 3: CJK IME" },
  { id: "bridge", label: "Gate 4: Bridge RM-1" },
];

export function SpikeLab() {
  const active = signal<BenchId>("markdown");

  return (
    <View class="flex-1 bg-background">
      <View class="flex-row flex-wrap gap-1.5 border-b border-border bg-card px-4 py-2.5">
        {BENCHES.map((b) => (
          <Button
            testID={`nav-${b.id}`}
            onPress={() => active.set(b.id)}
            class={
              active() === b.id
                ? "rounded-md bg-primary px-3 py-1.5"
                : "rounded-md border border-border bg-background px-3 py-1.5"
            }
          >
            <Text
              class={
                active() === b.id
                  ? "text-xs font-medium text-primary-foreground"
                  : "text-xs text-foreground"
              }
            >
              {b.label}
            </Text>
          </Button>
        ))}
      </View>

      <View class="flex-1">
        {active() === "markdown" ? <MarkdownSpike /> : null}
        {active() === "diff" ? <DiffSpike /> : null}
        {active() === "ime" ? <ImeSpike /> : null}
        {active() === "bridge" ? <BridgeSpike /> : null}
      </View>
    </View>
  );
}

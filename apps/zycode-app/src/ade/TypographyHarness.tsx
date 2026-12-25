// Standalone test harness for Typography.test.tsx: the same Markdown in the two text scales of
// ThemedTextView, each in a view that is wider than the text may be.

import { mount, Scroll, View } from "nsh";
import { ThemedTextView } from "./ThemedTextView";

const SAMPLE = [
  "# Heading one",
  "## Heading two",
  "### Heading three",
  "#### Heading four",
  `Paragraph start. ${"A long paragraph of the answer. ".repeat(12)}`,
  "Text with `inline code` and **strong words**.",
  `- Item start. ${"A long item of a list. ".repeat(12)}`,
  "1. Run this:\n\n   ```sh\n   npm run check\n   ```",
  "- [x] Finished step",
  "```sh\ncargo test\n```",
  "| Header cell | Change |\n| --- | --- |\n| Body cell | new |",
].join("\n\n");

function Harness() {
  return (
    <Scroll class="flex-1 bg-background" contentClass="p-4 gap-8">
      <View class="w-[900px]">
        <ThemedTextView
          testID="reading"
          typography="reading"
          markdown={SAMPLE}
          class="w-full min-w-0 text-foreground"
        />
      </View>
      <View class="w-[900px]">
        <ThemedTextView
          testID="compact"
          typography="compact"
          markdown={SAMPLE}
          class="w-full min-w-0 text-foreground"
        />
      </View>
    </Scroll>
  );
}

mount(() => <Harness />);

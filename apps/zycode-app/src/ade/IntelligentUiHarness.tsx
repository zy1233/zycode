// Test harness for IntelligentUi.test.tsx: mounts assistant vs user vs thinking TextViews
// using the real Desktop IntelligentUiView, ThemedTextView, and composer draft insertion without
// needing a live daemon.
import { type InputRef, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import {
  createDesktopIuiStore,
  IntelligentUiBlock,
  IUI_EXTENSIONS,
  IUI_INFLIGHT_MESSAGE_KEY,
} from "./IntelligentUiView";
import { ThemedInput } from "./ThemedInput";
import { ThemedTextView as TextView } from "./ThemedTextView";

const VALID_MD = [
  "Here is the dough calculator.",
  "",
  "```iui",
  "const [n, setN] = useState(7)",
  'const [tab, setTab] = useState("Before")',
  '<Card title="Dough" subtitle="For any batch">',
  '  <Metric label="Flour" value={`${Math.round(n * 122)} g`} />',
  '  <Slider label="Bagels" value={n} min={1} max={24} onChange={setN} />',
  '  <Tabs value={tab} options={["Before", "After"]} onChange={setTab} />',
  '  <Button label="Reset" onClick={() => { setN(7); setTab("Before"); }} />',
  "</Card>",
  "```",
].join("\n");

const BROKEN_MD = ["Broken view:", "", "```iui", "<Text>{count}</Text>", "```"].join("\n");

const STREAM_EMPTY = "```iui\nconst [n, setN] = useState(7)\n";
const STREAM_PARTIAL =
  '```iui\nconst [n, setN] = useState(7)\n<Card title="Live">\n  <Slider label="Bagels" value={n} min={1} max={24} onChange={setN} />\n  <Metric label="Doubled" value={`${n * 2}`} />\n';
const STREAM_CLOSED = `${STREAM_PARTIAL}</Card>\n\`\`\``;

const USER_MD = "```iui\n<Card title=\"UserCard\"><Text>Should stay raw</Text></Card>\n```";

function Harness() {
  const iui = createDesktopIuiStore();
  const draft = signal("");
  const lastCopied = signal("");
  const streamText = signal(STREAM_EMPTY);
  const committedText = signal<string | null>(null);
  const submits = signal(0);
  let composerRef: InputRef | null = null;

  const insertLineIntoComposer = (line: string) => {
    const existing = draft();
    const next = existing.trim().length === 0 ? line : `${existing.replace(/\n+$/, "")}\n${line}`;
    draft.set(next);
    composerRef?.focus();
  };

  const renderAssistantCustom = (
    messageKey: string,
    markdown: () => string,
    messageClosed: boolean,
    prefix: string,
  ) => {
    return (node: Parameters<typeof iui.resolveCustomBlock>[2]) => {
      if (node.name !== "iui") {
        return <Text>{node.text ?? ""}</Text>;
      }
      const { ordinal, source, closed } = iui.resolveCustomBlock(markdown(), messageClosed, node);
      const entry = iui.sync("s1", messageKey, ordinal, source, closed);
      return (
        <IntelligentUiBlock
          store={iui}
          entry={entry}
          testIDPrefix={`${prefix}-${ordinal}`}
          onInsertIntoInput={insertLineIntoComposer}
        />
      );
    };
  };

  return (
    <View class="flex-1 bg-background p-4 gap-3">
      <View class="flex-row gap-2">
        <Button testID="btn-stream-partial" onPress={() => streamText.set(STREAM_PARTIAL)}>
          <Text>partial</Text>
        </Button>
        <Button testID="btn-stream-close" onPress={() => streamText.set(STREAM_CLOSED)}>
          <Text>close</Text>
        </Button>
        <Button
          testID="btn-stream-commit"
          onPress={() => {
            iui.promoteInFlight("s1", "m-stream");
            committedText.set(STREAM_CLOSED);
          }}
        >
          <Text>commit</Text>
        </Button>
        <Button
          testID="btn-copy-valid"
          onPress={() => lastCopied.set(iui.snapshotMarkdown("s1", "m1", VALID_MD))}
        >
          <Text>copy</Text>
        </Button>
      </View>

      <Text testID="copied-out">{lastCopied()}</Text>
      <Text testID="submit-count">{String(submits())}</Text>
      <Text testID="draft-out">{draft()}</Text>

      <ThemedInput
        ref={(node) => {
          composerRef = node;
        }}
        testID="chat-composer"
        multiline
        class="h-16 w-full rounded border border-border px-2 py-1 text-sm text-foreground"
        value={draft()}
        onChange={({ value }) => draft.set(value)}
        onSubmit={() => submits.update((n) => n + 1)}
      />

      <View testID="assistant-valid">
        <TextView
          testID="assistant-valid-tv"
          markdown={VALID_MD}
          extensions={IUI_EXTENSIONS}
          renderCustom={renderAssistantCustom("m1", () => VALID_MD, true, "valid-iui")}
          copyMarkdownText={() => iui.snapshotMarkdown("s1", "m1", VALID_MD)}
          typography="reading"
        />
      </View>

      <View testID="assistant-broken">
        <TextView
          testID="assistant-broken-tv"
          markdown={BROKEN_MD}
          extensions={IUI_EXTENSIONS}
          renderCustom={renderAssistantCustom("m2", () => BROKEN_MD, true, "broken-iui")}
          copyMarkdownText={() => iui.snapshotMarkdown("s1", "m2", BROKEN_MD)}
          typography="reading"
        />
      </View>

      <View testID="assistant-stream">
        {committedText() === null ? (
          <TextView
            testID="assistant-stream-tv"
            markdown={streamText()}
            options={{ streaming: true }}
            extensions={IUI_EXTENSIONS}
            renderCustom={renderAssistantCustom(
              IUI_INFLIGHT_MESSAGE_KEY,
              streamText,
              false,
              "stream-iui",
            )}
            typography="reading"
          />
        ) : (
          <TextView
            testID="assistant-committed-tv"
            markdown={committedText()!}
            extensions={IUI_EXTENSIONS}
            renderCustom={renderAssistantCustom(
              "m-stream",
              () => committedText()!,
              true,
              "committed-iui",
            )}
            typography="reading"
          />
        )}
      </View>

      <View testID="user-raw">
        <TextView testID="user-raw-tv" markdown={USER_MD} typography="reading" />
      </View>
    </View>
  );
}

mount(() => <Harness />);

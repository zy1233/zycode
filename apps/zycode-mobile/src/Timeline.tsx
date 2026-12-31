// The messages of a session.
import { computed, List, signal, Text, View } from "nsh";
import { Button, TextView } from "nsh/base";
import { t } from "nsh/i18n";
import type { Row } from "./types";

/** Nearer to the end than this, the list follows the text. */
const AT_END = 80;

export function Timeline(props: { rows: readonly Row[]; empty?: string }) {
  /** Not in the rows: the list uses a row again for another item. */
  const opened = signal<ReadonlySet<string>>(new Set());
  const press = (id: string) =>
    opened.update((ids) => (ids.has(id) ? new Set([...ids].filter((one) => one !== id)) : new Set([...ids, id])));

  return (
    <List<Row>
      testID="timeline"
      class="flex-1"
      contentClass="gap-2 px-4 py-3"
      each={props.rows}
      keyExtractor={(row) => row.id}
      initialScrollAtEnd
      maintainVisibleContentPosition={{ autoscrollToBottomThreshold: AT_END }}
      keyboardDismissMode="on-drag"
      empty={<Text class="text-sm text-muted-foreground">{props.empty ?? ""}</Text>}
    >
      {(row) => <Message row={row()} open={opened().has(row().id)} press={press} />}
    </List>
  );
}

function Message(props: { row: Row; open: boolean; press: (id: string) => void }) {
  const kind = computed(() => props.row.kind);
  const part = () => {
    switch (kind()) {
      case "assistant":
        return (
          <TextView
            class="text-foreground"
            markdown={props.row.text}
            selectable
            // An answer can name any address. A picture from there would tell it about the phone.
            options={{ streaming: true, images: false }}
          />
        );
      case "tool":
      case "thinking":
        return (
          <Button
            onPress={() => props.press(props.row.id)}
            expanded={props.open}
            class="gap-1 rounded-lg border border-border bg-card px-3 py-2 active:bg-accent"
          >
            <Text
              class={`text-sm ${props.open ? "" : "line-clamp-2"} ${kind() === "tool" ? "font-medium text-foreground" : "italic text-muted-foreground"}`}
            >
              {props.row.text}
            </Text>
            {props.row.tool ? (
              <Text class="text-xs text-muted-foreground">
                {stateOf(props.row.tool.status)}
              </Text>
            ) : null}
            {props.open && props.row.tool?.output ? (
              <Text class="font-mono text-xs text-foreground">{props.row.tool.output}</Text>
            ) : null}
          </Button>
        );
      default:
        return (
          <View class="self-end max-w-[85%] rounded-2xl bg-secondary px-4 py-2 gap-1">
            <Text class="select-text text-base text-secondary-foreground">
              {props.row.text}
            </Text>
            {kind() === "waiting" ? (
              <Text class="text-xs text-muted-foreground">{t("session.waiting")}</Text>
            ) : null}
          </View>
        );
    }
  };
  return <View class="w-full min-w-0">{part()}</View>;
}

function stateOf(status: string): string {
  switch (status) {
    case "running":
      return t("tool.running");
    case "completed":
      return t("tool.completed");
    case "failed":
      return t("tool.failed");
    default:
      return status;
  }
}

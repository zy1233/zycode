// Shared Paper & Ink tooltip component wrapping NSH's native `Tooltip`.
// NSH `<Text>` never inherits text color, so explicit popover foreground tokens are always set.

import { keymap, Text } from "nsh";
import { type Placement, Tooltip } from "nsh/base";

export function formatShortcutHint(shortcut?: string): string | null {
  if (!shortcut) return null;
  try {
    return keymap.label(shortcut);
  } catch {
    return shortcut;
  }
}

export function AppTooltip(props: {
  label: string;
  shortcut?: string;
  placement?: Placement;
  delay?: number;
  testID?: string;
}) {
  const shortcutText = () => formatShortcutHint(props.shortcut);
  return (
    <Tooltip
      testID={props.testID}
      placement={props.placement ?? "top"}
      delay={props.delay ?? 350}
      offset={6}
      class="flex-row items-center gap-1.5 rounded-md border border-border bg-popover px-2 py-1 shadow-md transition-opacity duration-100"
      startingClass="opacity-0"
      endingClass="opacity-0"
    >
      <Text class="text-xs font-medium text-popover-foreground">{props.label}</Text>
      {shortcutText() ? (
        <Text class="font-mono text-xs text-muted-foreground">{shortcutText()}</Text>
      ) : null}
    </Tooltip>
  );
}

// Shared Paper & Ink input wrapper that attaches `onContextMenu` directly to NSH's Input so
// right-clicking opens the app's themed edit menu instead of an unstyled platform menu.
// Never destructure `props` here — NSH tracks reactive getters directly on the `props` object.

import {
  cleanup,
  Clipboard,
  type InputRef,
  Overlay,
  type Point,
  signal,
  Text,
  View,
} from "nsh";
import { Button, Input, type InputProps } from "nsh/base";
import { isAvailable as desktopAvailable, Menu, type MenuRole } from "nsh/desktop";
import { t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import {
  CONTEXT_MENU_POPUP_CLASS,
  MENU_ROW_CLASS,
  MENU_SEPARATOR_CLASS,
} from "./menuStyles";
import { formatShortcutHint } from "./tooltip";

export type ThemedInputProps = Omit<InputProps, "autoCapitalize" | "autoCorrect">;

let closeActiveInputMenu: (() => void) | null = null;

function assignRef(
  target: InputProps["ref"] | undefined,
  node: InputRef | null,
): void {
  if (!target || typeof target !== "function" || !node) return;
  target(node);
}

function performMenuRole(role: MenuRole): void {
  if (!desktopAvailable) return;
  try {
    Menu.perform(role);
  } catch {
    // Ignore unsupported edit roles on restricted or headless hosts.
  }
}

export function ThemedInput(props: ThemedInputProps) {
  let inputRef: InputRef | null = null;
  let uncontrolledValue = props.defaultValue ?? "";
  let selection = { start: 0, end: 0 };
  let selectionReported = false;
  let clipProbeId = 0;

  const menuAnchor = signal<Point | null>(null);
  const menuSelection = signal<{ start: number; end: number }>({ start: 0, end: 0 });
  const canPaste = signal(true);

  const getValue = () => (props.value !== undefined ? props.value : uncontrolledValue);

  const closeMenu = () => {
    clipProbeId += 1;
    if (menuAnchor() !== null) {
      menuAnchor.set(null);
    }
    if (closeActiveInputMenu === closeMenu) {
      closeActiveInputMenu = null;
    }
  };

  cleanup(() => {
    if (closeActiveInputMenu === closeMenu) {
      closeActiveInputMenu = null;
    }
  });

  const hasSelection = () => {
    const sel = menuSelection();
    return sel.end > sel.start;
  };

  const applyTextEdit = (start: number, end: number, replacement: string) => {
    const insert = props.multiline ? replacement : replacement.replace(/\r?\n/g, " ");
    const before = getValue();
    const clampedStart = Math.max(0, Math.min(start, before.length));
    const clampedEnd = Math.max(clampedStart, Math.min(end, before.length));
    const nextCaret = clampedStart + insert.length;
    selectionReported = true;
    selection = { start: nextCaret, end: nextCaret };
    inputRef?.focus();
    inputRef?.setSelection(clampedStart, clampedEnd);
    inputRef?.insertText(insert);
  };

  const handleUndo = () => {
    closeMenu();
    inputRef?.focus();
    performMenuRole("undo");
  };

  const handleRedo = () => {
    closeMenu();
    inputRef?.focus();
    performMenuRole("redo");
  };

  const handleCut = () => {
    const val = getValue();
    const { start, end } = menuSelection();
    const selected = val.slice(start, end);
    closeMenu();
    if (!selected) return;
    void Clipboard.writeText(selected)
      .then((status) => {
        if (status === "failed") {
          inputRef?.focus();
          inputRef?.setSelection(start, end);
          return;
        }
        applyTextEdit(start, end, "");
      })
      .catch(() => {
        inputRef?.focus();
        inputRef?.setSelection(start, end);
      });
  };

  const handleCopy = () => {
    const val = getValue();
    const { start, end } = menuSelection();
    const selected = val.slice(start, end);
    closeMenu();
    if (!selected) return;
    void Clipboard.writeText(selected).catch(() => {
      // Ignore clipboard write errors on restricted hosts.
    });
    inputRef?.focus();
    inputRef?.setSelection(start, end);
  };

  const handlePaste = () => {
    const { start, end } = menuSelection();
    closeMenu();
    void Clipboard.readText()
      .then((clip) => {
        if (!clip) {
          inputRef?.focus();
          return;
        }
        applyTextEdit(start, end, clip);
      })
      .catch(() => {
        inputRef?.focus();
      });
  };

  const handleSelectAll = () => {
    const len = getValue().length;
    closeMenu();
    selectionReported = true;
    selection = { start: 0, end: len };
    inputRef?.focus();
    inputRef?.setSelection(0, len);
  };

  const handleClear = () => {
    const len = getValue().length;
    closeMenu();
    if (len === 0) {
      inputRef?.focus();
      return;
    }
    applyTextEdit(0, len, "");
  };

  const renderRow = (opts: {
    testID: string;
    label: string;
    icon: IconName;
    shortcut?: string;
    disabled?: boolean;
    destructive?: boolean;
    onPress: () => void;
  }) => {
    const hint = formatShortcutHint(opts.shortcut);
    return (
      <Button
        testID={opts.testID}
        role="menuitem"
        disabled={opts.disabled}
        onPress={opts.onPress}
        class={MENU_ROW_CLASS}
      >
        <View class="flex-row items-center gap-2">
          <AppIcon
            name={opts.icon}
            size={12}
            class={opts.destructive ? "tint-destructive" : "tint-muted-foreground"}
          />
          <Text
            class={
              opts.destructive
                ? "text-xs font-medium text-destructive"
                : "text-xs text-popover-foreground"
            }
          >
            {opts.label}
          </Text>
        </View>
        {hint ? (
          <Text class="font-mono text-xs text-muted-foreground">{hint}</Text>
        ) : null}
      </Button>
    );
  };

  return (
    <>
      <Input
        autoCapitalize="none"
        autoCorrect={false}
        ref={(node) => {
          inputRef = node;
          assignRef(props.ref, node);
        }}
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
        accessibilityHint={props.accessibilityHint}
        accessibilityDescription={props.accessibilityDescription}
        value={props.value}
        defaultValue={props.defaultValue}
        placeholder={props.placeholder}
        masked={props.masked}
        multiline={props.multiline}
        maxLength={props.maxLength}
        readonly={props.readonly}
        disabled={props.disabled}
        autoFocus={props.autoFocus}
        selectTextOnFocus={props.selectTextOnFocus}
        submitBehavior={props.submitBehavior}
        pasteBehavior={props.pasteBehavior}
        pasteMaxSize={props.pasteMaxSize}
        keyboardType={props.keyboardType}
        returnKeyType={props.returnKeyType}
        autoComplete={props.autoComplete}
        scrollbar={props.scrollbar}
        class={props.class}
        classList={props.classList}
        style={props.style}
        tooltip={props.tooltip}
        onFocus={props.onFocus}
        onBlur={props.onBlur}
        onSubmit={props.onSubmit}
        onPaste={props.onPaste}
        onKeyPress={props.onKeyPress}
        onCompositionChange={props.onCompositionChange}
        onContentSizeChange={props.onContentSizeChange}
        onCaretMove={props.onCaretMove}
        onChange={(e) => {
          uncontrolledValue = e.value;
          props.onChange?.(e);
        }}
        onSelectionChange={(e) => {
          selectionReported = true;
          selection = { start: e.start, end: e.end };
          props.onSelectionChange?.(e);
        }}
        onContextMenu={(e) => {
          props.onContextMenu?.(e);
          if (props.disabled) return;
          if (closeActiveInputMenu && closeActiveInputMenu !== closeMenu) {
            closeActiveInputMenu();
          }
          const val = getValue();
          if (selectionReported) {
            const rawStart = Math.max(0, Math.min(selection.start, val.length));
            const rawEnd = Math.max(0, Math.min(selection.end, val.length));
            menuSelection.set({
              start: Math.min(rawStart, rawEnd),
              end: Math.max(rawStart, rawEnd),
            });
          } else {
            menuSelection.set({ start: val.length, end: val.length });
          }
          canPaste.set(true);
          const probeId = ++clipProbeId;
          menuAnchor.set(e.pagePosition);
          closeActiveInputMenu = closeMenu;
          void Clipboard.hasText()
            .then((has) => {
              if (clipProbeId === probeId) canPaste.set(has);
            })
            .catch(() => {
              if (clipProbeId === probeId) canPaste.set(true);
            });
        }}
      />
      {menuAnchor() ? (
        <Overlay
          testID="input-context-menu-overlay"
          anchor={menuAnchor()}
          placement="bottom"
          align="start"
          offset={2}
          margin={8}
          onPressOutside={closeMenu}
          onCancel={closeMenu}
        >
          <View
            testID="input-context-menu"
            role="menu"
            accessibilityLabel={t("inputMenu.ariaLabel")}
            class={CONTEXT_MENU_POPUP_CLASS}
          >
            {renderRow({
              testID: "input-ctx-undo",
              label: t("inputMenu.undo"),
              icon: "undo-2",
              shortcut: "mod+z",
              disabled: Boolean(props.readonly),
              onPress: handleUndo,
            })}
            {renderRow({
              testID: "input-ctx-redo",
              label: t("inputMenu.redo"),
              icon: "redo-2",
              shortcut: "mod+shift+z",
              disabled: Boolean(props.readonly),
              onPress: handleRedo,
            })}
            <View class={MENU_SEPARATOR_CLASS} />
            {renderRow({
              testID: "input-ctx-cut",
              label: t("inputMenu.cut"),
              icon: "scissors",
              shortcut: "mod+x",
              disabled: Boolean(props.readonly) || Boolean(props.masked) || !hasSelection(),
              onPress: handleCut,
            })}
            {renderRow({
              testID: "input-ctx-copy",
              label: t("inputMenu.copy"),
              icon: "copy",
              shortcut: "mod+c",
              disabled: Boolean(props.masked) || !hasSelection(),
              onPress: handleCopy,
            })}
            {renderRow({
              testID: "input-ctx-paste",
              label: t("inputMenu.paste"),
              icon: "clipboard-paste",
              shortcut: "mod+v",
              disabled: Boolean(props.readonly) || !canPaste(),
              onPress: handlePaste,
            })}
            <View class={MENU_SEPARATOR_CLASS} />
            {renderRow({
              testID: "input-ctx-select-all",
              label: t("inputMenu.selectAll"),
              icon: "text-select",
              shortcut: "mod+a",
              disabled: getValue().length === 0,
              onPress: handleSelectAll,
            })}
            {renderRow({
              testID: "input-ctx-clear",
              label: t("inputMenu.clear"),
              icon: "trash-2",
              destructive: true,
              disabled: Boolean(props.readonly) || getValue().length === 0,
              onPress: handleClear,
            })}
          </View>
        </Overlay>
      ) : null}
    </>
  );
}

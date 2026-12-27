// Shared Paper & Ink TextView wrapper that attaches `onContextMenu` directly to NSH's TextView
// so right-clicking chat output opens the app's themed copy menu instead of an unstyled platform
// menu. Never destructure `props` here — NSH tracks reactive getters directly on `props`.

import {
  cleanup,
  Clipboard,
  Overlay,
  type Point,
  signal,
  Text,
  View,
} from "nsh";
import {
  Button,
  TextView,
  type TextViewProps,
  type TextViewRef,
} from "nsh/base";
import { isAvailable as desktopAvailable, Menu } from "nsh/desktop";
import { t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import {
  CONTEXT_MENU_POPUP_CLASS,
  MENU_ROW_CLASS,
  MENU_SEPARATOR_CLASS,
} from "./menuStyles";
import { TEXT_VIEW_CLASSES, type TextViewTypography } from "./textViewTypography";
import { formatShortcutHint } from "./tooltip";

/** `typography` sets the sizes of all parts, so there is no `classes`, and `class` has no size. */
export type ThemedTextViewProps = Omit<TextViewProps, "classes"> & {
  typography: TextViewTypography;
  /** Optional replacement for copied Markdown (e.g. `iui` blocks replaced with `snapshot()`). */
  copyMarkdownText?: () => string;
};

let closeActiveTextViewMenu: (() => void) | null = null;

function assignRef(
  target: TextViewProps["ref"] | undefined,
  node: TextViewRef | null,
): void {
  if (!target || !node) return;
  if (typeof target === "function") {
    target(node);
  }
}

function resolvePlainText(props: ThemedTextViewProps): string {
  if (props.copyMarkdownText) {
    const md = props.copyMarkdownText();
    try {
      const doc = TextView.parse(md, props.options ?? null, null);
      const plain = TextView.plainText(doc);
      if (plain.trim()) return plain;
    } catch {
      // Fall back to snapshot-substituted markdown if parsing fails.
    }
    return md;
  }
  if (props.document) {
    try {
      return TextView.plainText(props.document);
    } catch {
      return "";
    }
  }
  if (props.markdown) {
    try {
      const doc = TextView.parse(props.markdown, props.options ?? null, props.extensions ?? null);
      const plain = TextView.plainText(doc);
      if (plain.trim()) return plain;
    } catch {
      // Fall back to raw markdown if parsing fails.
    }
    return props.markdown;
  }
  if (props.html) {
    try {
      const doc = TextView.parseHtml(props.html, props.extensions ?? null);
      const plain = TextView.plainText(doc);
      if (plain.trim()) return plain;
    } catch {
      // Fall back to raw html if parsing fails.
    }
    return props.html;
  }
  return "";
}

export function ThemedTextView(props: ThemedTextViewProps) {
  let textViewRef: TextViewRef | null = null;
  let selectedText = "";
  let probeId = 0;

  const menuAnchor = signal<Point | null>(null);
  const menuSelection = signal("");

  const closeMenu = () => {
    probeId += 1;
    if (menuAnchor() !== null) {
      menuAnchor.set(null);
    }
    if (closeActiveTextViewMenu === closeMenu) {
      closeActiveTextViewMenu = null;
    }
  };

  cleanup(() => {
    if (closeActiveTextViewMenu === closeMenu) {
      closeActiveTextViewMenu = null;
    }
  });

  const hasSelection = () => menuSelection().length > 0;
  const hasContent = () =>
    Boolean(
      (props.markdown && props.markdown.length > 0) ||
        (props.html && props.html.length > 0) ||
        props.document,
    );

  const handleCopySelection = () => {
    const selected = menuSelection();
    closeMenu();
    if (!selected) return;
    void Clipboard.writeText(selected).catch(() => {
      if (desktopAvailable) {
        try {
          Menu.perform("copy");
        } catch {
          // Ignore on restricted/headless hosts.
        }
      }
    });
  };

  const handleCopyAll = () => {
    const plain = resolvePlainText(props);
    closeMenu();
    if (!plain) return;
    void Clipboard.writeText(plain).catch(() => {
      // Ignore clipboard write errors on headless hosts.
    });
  };

  const handleCopyMarkdown = () => {
    const md = props.copyMarkdownText ? props.copyMarkdownText() : (props.markdown ?? "");
    closeMenu();
    if (!md) return;
    void Clipboard.writeText(md).catch(() => {
      // Ignore clipboard write errors on headless hosts.
    });
  };

  const renderRow = (opts: {
    testID: string;
    label: string;
    icon: IconName;
    shortcut?: string;
    disabled?: boolean;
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
          <AppIcon name={opts.icon} size={12} class="tint-muted-foreground" />
          <Text class="text-xs text-popover-foreground">{opts.label}</Text>
        </View>
        {hint ? <Text class="font-mono text-xs text-muted-foreground">{hint}</Text> : null}
      </Button>
    );
  };

  return (
    <>
      <TextView
        ref={(node) => {
          textViewRef = node;
          assignRef(props.ref, node);
        }}
        testID={props.testID}
        accessibilityLabel={props.accessibilityLabel}
        accessibilityHint={props.accessibilityHint}
        accessibilityDescription={props.accessibilityDescription}
        markdown={props.markdown}
        html={props.html}
        document={props.document}
        options={props.options}
        extensions={props.extensions}
        classes={TEXT_VIEW_CLASSES[props.typography]}
        styles={props.styles}
        selectable={props.selectable}
        searchMatches={props.searchMatches}
        currentSearchMatch={props.currentSearchMatch}
        links={props.links}
        contextMenu={props.contextMenu ?? []}
        codeBlockScrollbar={props.codeBlockScrollbar}
        codeBlockLanguageLabel={props.codeBlockLanguageLabel}
        tableScrollbar={props.tableScrollbar}
        streamingCaret={props.streamingCaret}
        renderCustom={props.renderCustom}
        renderCodeBlock={props.renderCodeBlock}
        renderCodeBlockAction={props.renderCodeBlockAction}
        codeBlockActions={props.codeBlockActions}
        renderTableActions={props.renderTableActions}
        renderMath={props.renderMath}
        renderImage={props.renderImage}
        class={props.class}
        classList={props.classList}
        style={props.style}
        tooltip={props.tooltip}
        onLinkPress={props.onLinkPress}
        onImagePress={props.onImagePress}
        onTaskPress={props.onTaskPress}
        onCodeBlockAction={props.onCodeBlockAction}
        onContextMenuSelect={props.onContextMenuSelect}
        onSelectionChange={(e) => {
          selectedText = e.text;
          props.onSelectionChange?.(e);
        }}
        onContextMenu={(e) => {
          props.onContextMenu?.(e);
          if (closeActiveTextViewMenu && closeActiveTextViewMenu !== closeMenu) {
            closeActiveTextViewMenu();
          }
          menuSelection.set(selectedText);
          const currentProbe = ++probeId;
          menuAnchor.set(e.pagePosition);
          closeActiveTextViewMenu = closeMenu;
          if (props.selectable && textViewRef) {
            void textViewRef
              .selectedText()
              .then((text) => {
                if (probeId === currentProbe && text) {
                  menuSelection.set(text);
                }
              })
              .catch(() => {
                // Keep last reported selection on platforms where selectedText() is unavailable.
              });
          }
        }}
      />
      {menuAnchor() ? (
        <Overlay
          testID="textview-context-menu-overlay"
          anchor={menuAnchor()}
          placement="bottom"
          align="start"
          offset={2}
          margin={8}
          onPressOutside={closeMenu}
          onCancel={closeMenu}
        >
          <View
            testID="textview-context-menu"
            role="menu"
            accessibilityLabel={t("textViewMenu.ariaLabel")}
            class={CONTEXT_MENU_POPUP_CLASS}
          >
            {renderRow({
              testID: "textview-ctx-copy",
              label: t("textViewMenu.copy"),
              icon: "copy",
              shortcut: "mod+c",
              disabled: !hasSelection(),
              onPress: handleCopySelection,
            })}
            <View class={MENU_SEPARATOR_CLASS} />
            {renderRow({
              testID: "textview-ctx-copy-all",
              label: t("textViewMenu.copyAll"),
              icon: "file-text",
              disabled: !hasContent(),
              onPress: handleCopyAll,
            })}
            {props.markdown ? (
              renderRow({
                testID: "textview-ctx-copy-markdown",
                label: t("textViewMenu.copyMarkdown"),
                icon: "code",
                disabled: !hasContent(),
                onPress: handleCopyMarkdown,
              })
            ) : null}
          </View>
        </Overlay>
      ) : null}
    </>
  );
}

import { appInfo, effect, type JSX, keymap, platform, Scroll, signal, Text, View } from "nsh";
import {
  Button,
  Dialog,
  Input,
  Menu as BaseMenu,
  MenuItem as BaseMenuItem,
  MenuSeparator,
  Submenu,
} from "nsh/base";
import {
  currentWindow,
  isAvailable as desktopAvailable,
  type MenuItem,
} from "nsh/desktop";
import type { AdeStore } from "./store";

export interface DesktopActions {
  showMainWindow: () => void;
  hideMainWindow: () => void;
  toggleSidebar: () => void;
  quitApp: () => void;
  /** Checks for an app update and shows Settings' "Updates" card (absent: no menu item). */
  checkForUpdates?: () => void;
}

type MenuItemEntry = MenuItem | null | undefined | false;
type ActionMenuItem = Exclude<MenuItem, { type: "separator" }>;

function isSeparator(item: MenuItem): item is { type: "separator" } {
  return "type" in item && item.type === "separator";
}

function formatShortcut(shortcut?: string): string | null {
  if (!shortcut) return null;
  try {
    return keymap.label(shortcut);
  } catch {
    return shortcut;
  }
}

function pathTail(p: string): string {
  const clean = p.replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

export function buildMenuSections(
  store: AdeStore,
  actions: DesktopActions,
): { label: string; items: MenuItemEntry[] }[] {
  const isDev = appInfo().development;
  const activeSnap = store.activeSnapshot();
  const activeSessionTrusted = store.activeSessionWorkspaceTrusted();
  const activeMode =
    activeSnap?.session_meta.permission_mode ?? store.configSummary()?.permission ?? "ask";
  const activeThinking =
    activeSnap?.session_meta.thinking_level ?? store.configSummary()?.thinking_level ?? "off";
  const home = store.homeInfo();

  return [
    {
      label: "File",
      items: [
        {
          label: "New Session",
          shortcut: "mod+n",
          disabled: !store.connected(),
          onSelect: () => {
            store.activeTab.set("chat");
            void store.createSession();
          },
        },
        { type: "separator" },
        {
          label: "Setup Wizard / Configure Model...",
          onSelect: () => {
            store.setupWizardDismissed.set(false);
            store.setupWizardOpen.set(true);
            store.activeTab.set("chat");
          },
        },
        Boolean(home?.legacy_exists) && {
          label: "Migrate ~/.pi-python → ~/.zycode",
          onSelect: () => void store.migrateLegacyHome(false),
        },
        {
          label: "Settings & Project Trust",
          shortcut: "mod+,",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("settings");
          },
        },
        // macOS has it in the app menu.
        platform.os !== "macos" &&
          actions.checkForUpdates && {
            label: "Check for Updates...",
            onSelect: () => actions.checkForUpdates?.(),
          },
        { type: "separator" },
        {
          label: "Hide to System Tray",
          onSelect: () => actions.hideMainWindow(),
        },
        {
          label: "Quit zycode",
          shortcut: "mod+q",
          onSelect: () => actions.quitApp(),
        },
      ],
    },
    {
      label: "Session",
      items: [
        {
          label: "Agent Chat",
          shortcut: "mod+1",
          checked: store.activeTab() === "chat",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("chat");
          },
        },
        {
          label: "Toggle /btw Side Chat",
          checked: store.btwOpen(),
          onSelect: () => {
            store.activeTab.set("chat");
            store.btwOpen.update((v) => !v);
          },
        },
        {
          label: "Cancel Active Turn",
          disabled: activeSnap?.session_meta.status !== "busy",
          onSelect: () => void store.cancelActiveTurn(),
        },
        { type: "separator" },
        {
          label: "Permission Mode",
          disabled: !activeSnap,
          submenu: (["ask", "auto", "always-approve"] as const).map((mode) => ({
            label:
              mode === "always-approve" && !activeSessionTrusted
                ? "always-approve (trust required)"
                : mode,
            checked: activeMode === mode,
            disabled: mode === "always-approve" && !activeSessionTrusted,
            destructive: mode === "always-approve",
            onSelect: () => void store.setActivePermissionMode(mode),
          })),
        },
        {
          label: "Thinking Level",
          disabled: !activeSnap,
          submenu: (["off", "minimal", "low", "medium", "high", "xhigh", "max"] as const).map(
            (lvl) => ({
              label: lvl,
              checked: activeThinking === lvl,
              onSelect: () => void store.setActiveThinkingLevel(lvl),
            }),
          ),
        },
      ],
    },
    {
      label: "Workspace",
      items: [
        {
          label: "Diff Reviewer",
          shortcut: "mod+2",
          checked: store.activeTab() === "diff",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("diff");
          },
        },
        {
          label: `HITL Approvals (${store.allPendingApprovals().length})`,
          shortcut: "mod+3",
          checked: store.activeTab() === "approvals",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("approvals");
          },
        },
        { type: "separator" },
        {
          label: "Open in VS Code",
          onSelect: () => store.openActiveWorkspaceInIde("code"),
        },
        {
          label: "Open in Cursor",
          onSelect: () => store.openActiveWorkspaceInIde("cursor"),
        },
        {
          label: "Open in Zed",
          onSelect: () => store.openActiveWorkspaceInIde("zed"),
        },
        {
          label: "Open External Terminal",
          onSelect: () => void store.openActiveWorkspaceTerminal(),
        },
      ],
    },
    {
      label: "Daemon",
      items: [
        {
          label: store.connected() ? "Reconnect Daemon" : "Connect Daemon",
          onSelect: () => void store.connectDaemon(),
        },
        {
          label: "Refresh Status",
          disabled: !store.connected(),
          onSelect: () => void store.refreshDaemonStatus(),
        },
        { type: "separator" },
        {
          label: "Drain & Stop Daemon (Safe)",
          disabled: !store.connected(),
          onSelect: () => void store.drainAndRestartDaemon(false),
        },
        {
          label: "Force Stop Daemon",
          disabled: !store.connected(),
          destructive: true,
          onSelect: () => void store.drainAndRestartDaemon(true),
        },
        { type: "separator" },
        {
          label: "Keep in System Tray on Window Close",
          checked: store.minimizeToTray(),
          onSelect: () => store.minimizeToTray.update((v) => !v),
        },
      ],
    },
    {
      label: "View",
      items: [
        {
          label: "Command Palette...",
          shortcut: "mod+k",
          onSelect: () => store.commandPaletteOpen.update((v) => !v),
        },
        {
          label: "Toggle Sidebar",
          shortcut: "mod+b",
          onSelect: () => actions.toggleSidebar(),
        },
        {
          label: "Appearance",
          submenu: (
            [
              { id: "system", label: "System (Follow OS)" },
              { id: "light", label: "Light (Paper)" },
              { id: "dark", label: "Dark (Ink)" },
            ] as const
          ).map((opt) => ({
            label: opt.label,
            checked: store.colorSchemePref() === opt.id,
            onSelect: () => store.setAppearance(opt.id),
          })),
        },
        { type: "separator" },
        {
          label: "Settings & Trust",
          shortcut: "mod+4",
          checked: store.activeTab() === "settings",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("settings");
          },
        },
        isDev && {
          label: "Spike Lab",
          checked: store.activeTab() === "spike",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("spike");
          },
        },
      ],
    },
  ];
}

export function buildApplicationMenu(
  store: AdeStore,
  actions: DesktopActions,
): MenuItemEntry[] {
  const sections = buildMenuSections(store, actions);
  const editMenu: MenuItem = {
    label: "Edit",
    submenu: [
      { role: "undo" },
      { role: "redo" },
      { type: "separator" },
      { role: "cut" },
      { role: "copy" },
      { role: "paste" },
      { role: "selectAll" },
    ],
  };

  if (platform.os === "macos") {
    return [
      {
        label: "zycode",
        submenu: [
          { role: "about" },
          actions.checkForUpdates && {
            label: "Check for Updates...",
            onSelect: () => actions.checkForUpdates?.(),
          },
          { type: "separator" },
          {
            label: "Settings...",
            shortcut: "mod+,",
            onSelect: () => {
              store.setupWizardOpen.set(false);
              store.activeTab.set("settings");
            },
          },
          { type: "separator" },
          { role: "hide" },
          { role: "hideOthers" },
          { role: "showAll" },
          { type: "separator" },
          {
            label: "Quit zycode",
            shortcut: "mod+q",
            onSelect: () => actions.quitApp(),
          },
        ],
      },
      ...sections.slice(0, 1).map((s) => ({ label: s.label, submenu: s.items })),
      editMenu,
      ...sections.slice(1).map((s) => ({ label: s.label, submenu: s.items })),
    ];
  }

  return [
    ...sections.slice(0, 1).map((s) => ({ label: s.label, submenu: s.items })),
    editMenu,
    ...sections.slice(1).map((s) => ({ label: s.label, submenu: s.items })),
  ];
}

export function buildTrayMenu(
  store: AdeStore,
  actions: DesktopActions,
): MenuItemEntry[] {
  const status = store.daemonStatus();
  const statusLabel = store.connected()
    ? `Daemon Online · PID ${status?.pid ?? "?"} (${store.sessions().length} session(s))`
    : "Daemon Offline";

  return [
    {
      label: "Show zycode",
      onSelect: () => actions.showMainWindow(),
    },
    {
      label: "New Session",
      disabled: !store.connected(),
      onSelect: () => {
        actions.showMainWindow();
        store.activeTab.set("chat");
        void store.createSession();
      },
    },
    {
      label: "Setup Wizard...",
      onSelect: () => {
        actions.showMainWindow();
        store.setupWizardDismissed.set(false);
        store.setupWizardOpen.set(true);
        store.activeTab.set("chat");
      },
    },
    { type: "separator" },
    {
      label: statusLabel,
      disabled: true,
    },
    store.connected()
      ? {
          label: "Stop Daemon (Safe)",
          onSelect: () => void store.drainAndRestartDaemon(false),
        }
      : {
          label: "Connect Daemon",
          onSelect: () => void store.connectDaemon(),
        },
    {
      label: "Keep in Tray on Window Close",
      checked: store.minimizeToTray(),
      onSelect: () => store.minimizeToTray.update((v) => !v),
    },
    { type: "separator" },
    {
      label: "Quit zycode",
      onSelect: () => actions.quitApp(),
    },
  ];
}

const MENU_POPUP_CLASS =
  "min-w-56 rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg transition-all duration-150";
const MENU_POPUP_STARTING = "opacity-0 scale-95 -translate-y-1";
const MENU_POPUP_ENDING = "opacity-0 scale-95";
const MENU_ROW_CLASS =
  "min-h-7 flex-row items-center justify-between gap-5 rounded-md px-2.5 py-1 hover:bg-accent focus:bg-accent active:opacity-80 disabled:opacity-45";

function renderStyledMenuItems(rawItems: readonly MenuItemEntry[]): JSX.Element {
  const items = rawItems.filter((x): x is MenuItem => Boolean(x));
  const hasChecks = items.some(
    (it) => !isSeparator(it) && (it as ActionMenuItem).checked !== undefined,
  );

  return (
    <>
      {items.map((item) => {
        if (isSeparator(item)) {
          return <MenuSeparator class="my-1 h-px bg-border" />;
        }

        if (item.submenu && item.submenu.length > 0) {
          return (
            <Submenu
              offset={6}
              disabled={item.disabled}
              trigger={
                <View class={MENU_ROW_CLASS}>
                  <View class="flex-row items-center gap-2">
                    {hasChecks ? <View class="w-3.5" /> : null}
                    <Text class="text-xs text-popover-foreground">{item.label ?? ""}</Text>
                  </View>
                  <Text class="text-xs text-muted-foreground">›</Text>
                </View>
              }
            >
              {renderStyledMenuItems(item.submenu)}
            </Submenu>
          );
        }

        const shortcutText = formatShortcut(item.shortcut);
        return (
          <BaseMenuItem
            disabled={item.disabled}
            checked={item.checked}
            onSelect={item.onSelect}
            class={MENU_ROW_CLASS}
          >
            <View class="flex-row items-center gap-2">
              {hasChecks ? (
                <View class="w-3.5 items-center justify-center">
                  {item.checked ? (
                    <Text class="text-xs font-semibold text-primary">✓</Text>
                  ) : null}
                </View>
              ) : null}
              <Text
                class={
                  item.destructive
                    ? "text-xs font-medium text-destructive"
                    : "text-xs text-popover-foreground"
                }
              >
                {item.label ?? ""}
              </Text>
            </View>
            {shortcutText ? (
              <Text class="text-xs text-muted-foreground">{shortcutText}</Text>
            ) : null}
          </BaseMenuItem>
        );
      })}
    </>
  );
}

/**
 * Unified custom-drawn title bar & Paper & Ink styled menu bar shared across Windows, macOS, and Linux.
 * - Uses NSH's hidden title bar (`titleBar={{ style: "hidden", height: 38 }}`) so native window
 *   behaviors stay intact on every OS: macOS traffic lights & full-screen/tile menu, Windows 11
 *   caption buttons & Snap Layouts, GTK window buttons, edge resize, Aero Snap, and drag/double-click.
 * - On Windows and Linux, renders Paper & Ink styled `nsh/base` dropdown menus (with hover-to-switch,
 *   keyboard navigation, cascading submenus, checkmarks, and formatted shortcuts) right in the title bar.
 * - On macOS, keeps the native top-of-screen system menu bar via `Menu.setApplicationMenu` while
 *   drawing the same unified 38pt Paper & Ink title bar beside the traffic lights.
 */
const MENU_SECTION_LABELS = ["File", "Session", "Workspace", "Daemon", "View"] as const;

export function DesktopTitleBar(props: { store: AdeStore; actions: DesktopActions }) {
  const { store, actions } = props;
  const win = desktopAvailable ? currentWindow() : null;
  const isMac = platform.os === "macos";
  let hoverSwitchedLabel: string | null = null;
  let hoverSwitchedAt = 0;

  const sectionItems = (label: (typeof MENU_SECTION_LABELS)[number]): MenuItemEntry[] =>
    buildMenuSections(store, actions).find((s) => s.label === label)?.items ?? [];
  const wsName = () => {
    const p = store.activeWorkspacePath();
    return p ? pathTail(p) : null;
  };

  const titleArea = () => win?.titleBar() ?? { height: 38, left: 0, right: 0 };
  const barHeight = () => Math.max(38, titleArea().height || 38);
  const leftInset = () => titleArea().left + 12;
  const rightInset = () => titleArea().right + 10;

  return (
    <View
      testID="desktop-menu-bar"
      desktop={{ windowDrag: true }}
      style={{
        height: barHeight(),
        paddingLeft: leftInset(),
        paddingRight: rightInset(),
      }}
      class="flex-row items-center justify-between border-b border-sidebar-border bg-sidebar"
    >
      {/* Left: Brand emblem + styled dropdown menubar (Windows/Linux) or sidebar toggle (macOS) */}
      <View class="flex-row items-center gap-2">
        <View class="flex-row items-center gap-1.5 pr-0.5">
          <View class="h-2.5 w-2.5 rounded-full bg-primary" />
          <Text class="text-xs font-semibold text-sidebar-foreground">zycode</Text>
        </View>

        {!isMac ? (
          <>
            <View class="h-3.5 w-px bg-sidebar-border" />
            <View
              role="menubar"
              desktop={{ windowDrag: false }}
              class="flex-row items-center gap-0.5"
            >
              {MENU_SECTION_LABELS.map((label) => {
                const isOpen = () => store.activeMenu() === label;
                return (
                  <BaseMenu
                    open={isOpen()}
                    placement="bottom"
                    align="start"
                    offset={4}
                    margin={8}
                    popupClass={MENU_POPUP_CLASS}
                    popupStartingClass={MENU_POPUP_STARTING}
                    popupEndingClass={MENU_POPUP_ENDING}
                    onOpenChange={({ open, reason }) => {
                      if (open) {
                        store.activeMenu.set(label);
                      } else if (store.activeMenu() === label) {
                        if (
                          reason === "triggerPress" &&
                          hoverSwitchedLabel === label &&
                          Date.now() - hoverSwitchedAt < 300
                        ) {
                          hoverSwitchedLabel = null;
                          return;
                        }
                        store.activeMenu.set(null);
                      }
                    }}
                    onClose={() => {
                      if (store.activeMenu() === label) {
                        store.activeMenu.set(null);
                      }
                    }}
                    trigger={
                      <View
                        testID={`menubar-${label.toLowerCase()}`}
                        role="menuitem"
                        accessibilityLabel={`${label} menu`}
                        onMouseEnter={() => {
                          if (store.activeMenu() !== null && store.activeMenu() !== label) {
                            hoverSwitchedLabel = label;
                            hoverSwitchedAt = Date.now();
                            store.activeMenu.set(label);
                          }
                        }}
                        class={
                          isOpen()
                            ? "min-h-7 justify-center rounded-md bg-sidebar-accent px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                            : "min-h-7 justify-center rounded-md bg-transparent px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        }
                      >
                        <Text
                          class={
                            isOpen()
                              ? "text-xs font-semibold text-sidebar-accent-foreground"
                              : "text-xs font-medium text-sidebar-foreground"
                          }
                        >
                          {label}
                        </Text>
                      </View>
                    }
                  >
                    {renderStyledMenuItems(sectionItems(label))}
                  </BaseMenu>
                );
              })}
            </View>
          </>
        ) : null}
      </View>

      {/* Center: Draggable window title & workspace context (double-click to maximize) */}
      <View
        desktop={{ windowDrag: true }}
        class="flex-1 flex-row items-center justify-center px-3"
      >
        <Text class="line-clamp-1 text-xs text-muted-foreground">
          {wsName() ? wsName()! : isMac ? "Agent Development Environment" : ""}
        </Text>
      </View>

      {/* Right: Contextual setup pills & sidebar toggle (padded clear of native window controls) */}
      <View desktop={{ windowDrag: false }} class="flex-row items-center gap-1.5">
        {store.homeInfo()?.needs_migration ? (
          <Button
            testID="menubar-migrate-btn"
            onPress={() => void store.migrateLegacyHome(false)}
            class="min-h-6 justify-center rounded-md bg-primary px-2 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-primary-foreground">Migrate ~/.pi-python</Text>
          </Button>
        ) : null}
        {store.configSummary() && !store.configSummary()!.has_model ? (
          <Button
            testID="menubar-setup-btn"
            onPress={() => {
              store.setupWizardDismissed.set(false);
              store.setupWizardOpen.set(true);
              store.activeTab.set("chat");
            }}
            class="min-h-6 justify-center rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-foreground">Setup Model</Text>
          </Button>
        ) : null}
        <Button
          testID="titlebar-cmd-palette-btn"
          accessibilityLabel="Open Command Palette"
          onPress={() => store.commandPaletteOpen.update((v) => !v)}
          class="min-h-6 justify-center rounded-md border border-sidebar-border bg-card px-2 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs text-muted-foreground">⌘K Commands</Text>
        </Button>
        <Button
          testID="titlebar-sidebar-btn"
          accessibilityLabel="Toggle sidebar"
          onPress={() => actions.toggleSidebar()}
          class="min-h-6 min-w-7 items-center justify-center rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs text-muted-foreground">◧</Text>
        </Button>
      </View>
    </View>
  );
}

/** Backwards-compatible alias for `DesktopTitleBar`. */
export const DesktopMenuBar = DesktopTitleBar;

/** Persistent bottom IDE status bar displaying daemon, home/config, trust, model, and approvals. */
export function DesktopStatusBar(props: { store: AdeStore }) {
  const { store } = props;
  const status = () => store.daemonStatus();
  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();
  const ws = () => store.activeWorkspace();
  const snap = () => store.activeSnapshot();
  const pending = () => store.allPendingApprovals().length;
  const info = appInfo();

  const homeLabel = () => {
    const h = home();
    if (!h) return "home: unresolved";
    if (h.source === "legacy_pi_python") return "~/.pi-python (legacy)";
    if (h.dual_home_notice) return "~/.zycode (dual-home)";
    return "~/.zycode";
  };

  const modelLabel = () => {
    const m = snap()?.session_meta.model;
    if (m) return m;
    const c = cfg();
    if (c?.has_model) return `${c.provider}/${c.model_id}`;
    return "No model configured";
  };

  const modeLabel = () => {
    const m = snap()?.session_meta.permission_mode ?? cfg()?.permission ?? "ask";
    const t = snap()?.session_meta.thinking_level ?? cfg()?.thinking_level ?? "off";
    return `${m} · think:${t}`;
  };

  return (
    <View
      testID="ade-status-bar"
      class="flex-row flex-wrap items-center justify-between gap-2 border-t border-sidebar-border bg-sidebar px-3 py-1"
    >
      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="statusbar-daemon-btn"
          accessibilityLabel="Daemon connection status"
          onPress={() => {
            if (!store.connected()) {
              void store.connectDaemon();
            } else {
              store.setupWizardOpen.set(false);
              store.activeTab.set("settings");
            }
          }}
          class="flex-row items-center gap-1.5 rounded bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text
            class={
              store.connected()
                ? "text-xs font-semibold text-ok"
                : store.connecting()
                  ? "text-xs font-semibold text-warn"
                  : "text-xs text-muted-foreground"
            }
          >
            {store.connected() ? "●" : store.connecting() ? "◌" : "○"}
          </Text>
          <Text class="text-xs font-medium text-sidebar-foreground">
            {store.connected()
              ? `Daemon Online (PID ${status()?.pid ?? "?"})`
              : store.connecting()
                ? "Connecting Daemon..."
                : "Daemon Offline"}
          </Text>
        </Button>

        <Text class="text-xs text-muted-foreground">·</Text>

        <Button
          testID="statusbar-home-btn"
          accessibilityLabel="Active configuration directory"
          onPress={() => {
            if (!cfg()?.has_model || home()?.needs_migration) {
              store.setupWizardDismissed.set(false);
              store.setupWizardOpen.set(true);
              store.activeTab.set("chat");
            } else {
              store.setupWizardOpen.set(false);
              store.activeTab.set("settings");
            }
          }}
          class="rounded bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs text-muted-foreground">{homeLabel()}</Text>
        </Button>

        {ws() ? (
          <>
            <Text class="text-xs text-muted-foreground">·</Text>
            <Button
              testID="statusbar-trust-btn"
              accessibilityLabel="Workspace trust status"
              onPress={() => {
                store.setupWizardOpen.set(false);
                store.activeTab.set("diff");
              }}
              class="rounded bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text
                class={
                  ws()!.trusted ? "text-xs font-medium text-ok" : "text-xs font-medium text-warn"
                }
              >
                {ws()!.trusted ? "✓ Trusted" : "⚠ Untrusted"}
              </Text>
            </Button>
          </>
        ) : null}
      </View>

      <View class="flex-row flex-wrap items-center gap-2.5">
        <Button
          testID="statusbar-model-btn"
          accessibilityLabel="Configure active model"
          onPress={() => {
            store.setupWizardDismissed.set(false);
            store.setupWizardOpen.set(true);
            store.activeTab.set("chat");
          }}
          class="rounded bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-xs font-medium text-sidebar-foreground">{modelLabel()}</Text>
        </Button>

        <Text class="text-xs text-muted-foreground">{modeLabel()}</Text>

        {snap()?.session_meta.context_usage && snap()!.session_meta.context_usage!.size > 0 ? (
          <Text testID="statusbar-context" class="text-xs text-muted-foreground">
            {`Ctx ${Math.round((snap()!.session_meta.context_usage!.used / snap()!.session_meta.context_usage!.size) * 100)}%`}
          </Text>
        ) : null}

        <Button
          testID="statusbar-approvals-btn"
          accessibilityLabel="Pending tool approvals"
          onPress={() => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("approvals");
          }}
          class={
            pending() > 0
              ? "rounded bg-destructive px-2 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              : "rounded bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          }
        >
          <Text
            class={
              pending() > 0
                ? "text-xs font-semibold text-destructive-foreground"
                : "text-xs text-muted-foreground"
            }
          >
            {pending() > 0 ? `⚠ Approvals: ${pending()}` : "Approvals: 0"}
          </Text>
        </Button>

        <Text class="text-xs text-muted-foreground">{`v${info.version ?? "0.1.0"}`}</Text>
      </View>
    </View>
  );
}

interface PaletteItem {
  id: string;
  label: string;
  section: string;
  shortcut?: string;
  run: () => void;
}

export function CommandPalette(props: { store: AdeStore; actions: DesktopActions }) {
  const { store, actions } = props;
  const query = signal("");

  const close = () => {
    query.set("");
    store.commandPaletteComposing.set(false);
    store.commandPaletteOpen.set(false);
  };

  effect(() => {
    if (!store.commandPaletteOpen()) {
      query.set("");
      store.commandPaletteComposing.set(false);
    }
  });

  const items = (): PaletteItem[] => {
    const base: PaletteItem[] = [
      {
        id: "nav-chat",
        label: "Go to Agent Chat",
        section: "Navigation",
        shortcut: "mod+1",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("chat");
        },
      },
      {
        id: "nav-diff",
        label: "Go to Diff Reviewer",
        section: "Navigation",
        shortcut: "mod+2",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("diff");
        },
      },
      {
        id: "nav-approvals",
        label: `Go to HITL Approvals (${store.allPendingApprovals().length})`,
        section: "Navigation",
        shortcut: "mod+3",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("approvals");
        },
      },
      {
        id: "nav-settings",
        label: "Go to Settings & Configuration",
        section: "Navigation",
        shortcut: "mod+4",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("settings");
        },
      },
      {
        id: "session-new",
        label: "Create New Session",
        section: "Session",
        shortcut: "mod+n",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("chat");
          void store.createSession();
        },
      },
      {
        id: "session-compact",
        label: "Compact Active Session Context",
        section: "Session",
        run: () => {
          store.activeTab.set("chat");
          void store.compactActiveSession();
        },
      },
      {
        id: "session-btw",
        label: "Toggle /btw Side Chat",
        section: "Session",
        shortcut: "mod+/",
        run: () => {
          store.activeTab.set("chat");
          store.btwOpen.update((v) => !v);
        },
      },
      {
        id: "session-cancel",
        label: "Cancel Active Turn",
        section: "Session",
        shortcut: "mod+.",
        run: () => void store.cancelActiveTurn(),
      },
      {
        id: "workspace-terminal",
        label: "Open External Terminal in Active Workspace",
        section: "Workspace",
        run: () => void store.openActiveWorkspaceTerminal(),
      },
      {
        id: "workspace-ide",
        label: "Open Active Workspace in VS Code",
        section: "Workspace",
        run: () => store.openActiveWorkspaceInIde("code"),
      },
      {
        id: "view-sidebar",
        label: "Toggle Sidebar",
        section: "View",
        shortcut: "mod+b",
        run: () => actions.toggleSidebar(),
      },
      {
        id: "appearance-light",
        label: "Theme: Light (Paper)",
        section: "Appearance",
        run: () => store.setAppearance("light"),
      },
      {
        id: "appearance-dark",
        label: "Theme: Dark (Ink)",
        section: "Appearance",
        run: () => store.setAppearance("dark"),
      },
      {
        id: "appearance-system",
        label: "Theme: Follow OS System",
        section: "Appearance",
        run: () => store.setAppearance("system"),
      },
      {
        id: "daemon-refresh",
        label: "Refresh Daemon Status",
        section: "Daemon",
        run: () => void store.refreshDaemonStatus(),
      },
      ...store.sessions().map((s) => ({
        id: `switch-session-${s.session_id}`,
        label: `Switch to session ${s.session_id.slice(0, 12)} (${s.status})`,
        section: "Sessions",
        run: () => {
          void store.selectSession(s.session_id);
          store.activeTab.set("chat");
        },
      })),
    ];

    const q = query().trim().toLowerCase();
    if (!q) return base;
    return base.filter(
      (it) =>
        it.label.toLowerCase().includes(q) ||
        it.section.toLowerCase().includes(q) ||
        it.id.toLowerCase().includes(q),
    );
  };

  const execute = (item: PaletteItem) => {
    close();
    item.run();
  };

  return (
    <Dialog
      testID="command-palette"
      open={store.commandPaletteOpen()}
      accessibilityLabel="Command Palette"
      closeOnEscape
      closeOnBackdropPress
      backdropClass="bg-background/70"
      onOpenChange={({ open }) => {
        if (!open) close();
      }}
      onCancel={close}
      class="self-center w-full max-w-lg rounded-xl border border-border bg-card p-4 gap-3"
    >
      <View class="gap-2.5">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-semibold text-foreground">Command Palette</Text>
          <Button
            testID="command-palette-close-btn"
            onPress={close}
            class="min-h-6 justify-center rounded border border-border bg-background px-2 py-0.5 hover:bg-accent"
          >
            <Text class="text-xs text-muted-foreground">Esc</Text>
          </Button>
        </View>

        <Input
          testID="command-palette-input"
          accessibilityLabel="Search commands"
          autoFocus
          value={query()}
          placeholder="Search commands, views, sessions, or actions..."
          onChange={({ value }) => query.set(value)}
          onCompositionChange={({ composing }) => store.commandPaletteComposing.set(composing)}
          onSubmit={() => {
            const first = items()[0];
            if (first) execute(first);
          }}
          class="rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
        />

        <Scroll class="max-h-72" contentClass="gap-1">
          {items().length === 0 ? (
            <Text class="px-2 py-3 text-xs text-muted-foreground">No matching commands.</Text>
          ) : (
            items().map((item) => (
              <Button
                testID={`cmd-item-${item.id}`}
                onPress={() => execute(item)}
                class="flex-row items-center justify-between gap-2 rounded-lg border border-transparent bg-background/70 px-3 py-2 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-foreground">
                  {`${item.section}: ${item.label}`}
                </Text>
                {item.shortcut ? (
                  <Text class="text-xs text-muted-foreground">
                    {formatShortcut(item.shortcut) ?? item.shortcut}
                  </Text>
                ) : null}
              </Button>
            ))
          )}
        </Scroll>
      </View>
    </Dialog>
  );
}

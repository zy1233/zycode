import {
  appInfo,
  cleanup,
  computed,
  effect,
  type JSX,
  keymap,
  linkedSignal,
  platform,
  Scroll,
  type ScrollRef,
  Text,
  View,
} from "nsh";
import {
  Button,
  Dialog,
  Menu as BaseMenu,
  MenuItem as BaseMenuItem,
  MenuSeparator,
  Submenu,
} from "nsh/base";
import { ThemedInput } from "./ThemedInput";
import {
  currentWindow,
  isAvailable as desktopAvailable,
  type MenuItem,
} from "nsh/desktop";
import { pathTail } from "./historyGroups";
import { AppIcon, type IconName } from "./icons";
import { type LocalePref, stateLabel, t } from "./i18n";
import {
  MENU_POPUP_CLASS,
  MENU_POPUP_ENDING,
  MENU_POPUP_STARTING,
  MENU_ROW_CLASS,
  MENU_SEPARATOR_CLASS,
} from "./menuStyles";
import {
  clampSelection,
  computeScrollIntoViewY,
  groupPaletteItems,
  scorePaletteMatch,
  stepSelection,
} from "./paletteNav";
import type { AdeStore } from "./store";
import { nextSafePermissionMode } from "./toolPresentation";
import { AppTooltip } from "./tooltip";
import { GHOST_ICON_BTN_TITLEBAR, KBD_PILL_CLASS } from "./uiStyles";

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

const MENU_SECTION_IDS = ["file", "session", "workspace", "daemon", "view"] as const;
type MenuSectionId = (typeof MENU_SECTION_IDS)[number];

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

export function buildMenuSections(
  store: AdeStore,
  actions: DesktopActions,
): { id: MenuSectionId; label: string; items: MenuItemEntry[] }[] {
  const isDev = appInfo().development;
  const activeSnap = store.activeSnapshot();
  const activeSessionTrusted = store.activeSessionWorkspaceTrusted();
  const activeMode =
    activeSnap?.session_meta.permission_mode ?? store.configSummary()?.permission ?? "ask";
  const activeThinking =
    activeSnap?.session_meta.thinking_level ?? store.configSummary()?.thinking_level ?? "off";
  const home = store.homeInfo();

  const languageOptions: { id: LocalePref; label: string }[] = [
    { id: "system", label: t("menu.view.languageSystem") },
    { id: "en", label: t("menu.view.languageEn") },
    { id: "zh-CN", label: t("menu.view.languageZh") },
    { id: "ja", label: t("menu.view.languageJa") },
    { id: "ko", label: t("menu.view.languageKo") },
    { id: "fr", label: t("menu.view.languageFr") },
    { id: "es", label: t("menu.view.languageEs") },
  ];

  return [
    {
      id: "file",
      label: t("menu.sections.file"),
      items: [
        {
          label: t("menu.file.newSession"),
          shortcut: "mod+n",
          disabled: !store.connected(),
          onSelect: () => {
            store.activeTab.set("chat");
            void store.createSession();
          },
        },
        { type: "separator" },
        {
          label: t("menu.file.setupWizard"),
          onSelect: () => {
            store.setupWizardDismissed.set(false);
            store.setupWizardOpen.set(true);
            store.activeTab.set("chat");
          },
        },
        Boolean(home?.legacy_exists) && {
          label: t("menu.file.migrateLegacy"),
          onSelect: () => void store.migrateLegacyHome(false),
        },
        {
          label: t("menu.file.settingsAndTrust"),
          shortcut: "mod+,",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("settings");
          },
        },
        // macOS has it in the app menu.
        platform.os !== "macos" &&
          actions.checkForUpdates && {
            label: t("menu.file.checkForUpdates"),
            onSelect: () => actions.checkForUpdates?.(),
          },
        { type: "separator" },
        {
          label: t("menu.file.hideToTray"),
          onSelect: () => actions.hideMainWindow(),
        },
        {
          label: t("menu.file.quit"),
          shortcut: "mod+q",
          onSelect: () => actions.quitApp(),
        },
      ],
    },
    {
      id: "session",
      label: t("menu.sections.session"),
      items: [
        {
          label: t("menu.session.agentChat"),
          shortcut: "mod+1",
          checked: store.activeTab() === "chat",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("chat");
          },
        },
        {
          label: t("menu.session.swarmBoard"),
          shortcut: "mod+2",
          checked: store.activeTab() === "swarm",
          onSelect: () => store.openSwarmBoard(),
        },
        {
          label: t("menu.session.toggleSwarmPanel"),
          shortcut: "mod+shift+s",
          checked: store.activeTab() === "chat" && store.chatSwarmPanelOpen(),
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("chat");
            store.toggleChatSwarmPanel();
          },
        },
        {
          label: t("menu.session.toggleBtw"),
          checked: store.btwOpen(),
          onSelect: () => {
            store.activeTab.set("chat");
            const next = !store.btwOpen();
            if (next) store.chatSwarmPanelOpen.set(false);
            store.btwOpen.set(next);
          },
        },
        {
          label: t("menu.session.cancelTurn"),
          disabled: activeSnap?.session_meta.status !== "busy",
          onSelect: () => void store.cancelActiveTurn(),
        },
        { type: "separator" },
        {
          label: t("menu.session.permissionMode"),
          disabled: !activeSnap,
          submenu: (["ask", "auto", "plan", "always-approve"] as const).map((mode) => ({
            label:
              mode === "always-approve" && !activeSessionTrusted
                ? t("menu.session.alwaysApproveTrustRequired")
                : mode,
            checked: activeMode === mode,
            disabled: mode === "always-approve" && !activeSessionTrusted,
            destructive: mode === "always-approve",
            onSelect: () => void store.setActivePermissionMode(mode),
          })),
        },
        {
          label: t("menu.session.thinkingLevel"),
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
      id: "workspace",
      label: t("menu.sections.workspace"),
      items: [
        {
          label: t("menu.workspace.diffReviewer"),
          shortcut: "mod+3",
          checked: store.activeTab() === "diff",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("diff");
          },
        },
        {
          label: t("menu.workspace.approvals", { count: store.allPendingApprovals().length }),
          shortcut: "mod+4",
          checked: store.activeTab() === "approvals",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("approvals");
          },
        },
        { type: "separator" },
        {
          label: t("menu.workspace.openVscode"),
          onSelect: () => store.openActiveWorkspaceInIde("code"),
        },
        {
          label: t("menu.workspace.openCursor"),
          onSelect: () => store.openActiveWorkspaceInIde("cursor"),
        },
        {
          label: t("menu.workspace.openZed"),
          onSelect: () => store.openActiveWorkspaceInIde("zed"),
        },
        {
          label: t("menu.workspace.openTerminal"),
          onSelect: () => void store.openActiveWorkspaceTerminal(),
        },
      ],
    },
    {
      id: "daemon",
      label: t("menu.sections.daemon"),
      items: [
        {
          label: store.connected() ? t("menu.daemon.reconnect") : t("menu.daemon.connect"),
          onSelect: () => void store.connectDaemon(),
        },
        {
          label: t("menu.daemon.refreshStatus"),
          disabled: !store.connected(),
          onSelect: () => void store.refreshDaemonStatus(),
        },
        { type: "separator" },
        {
          label: t("menu.daemon.drainSafe"),
          disabled: !store.connected(),
          onSelect: () => void store.drainAndRestartDaemon(false),
        },
        {
          label: t("menu.daemon.forceStop"),
          disabled: !store.connected(),
          destructive: true,
          onSelect: () => void store.drainAndRestartDaemon(true),
        },
        { type: "separator" },
        {
          label: t("menu.daemon.keepInTray"),
          checked: store.minimizeToTray(),
          onSelect: () => store.setMinimizeToTray(!store.minimizeToTray()),
        },
      ],
    },
    {
      id: "view",
      label: t("menu.sections.view"),
      items: [
        {
          label: t("menu.view.commandPalette"),
          shortcut: "mod+k",
          onSelect: () => store.commandPaletteOpen.update((v) => !v),
        },
        {
          label: t("menu.view.toggleSidebar"),
          shortcut: "mod+b",
          checked: !store.sidebarCollapsed(),
          onSelect: () => actions.toggleSidebar(),
        },
        {
          label: t("menu.view.appearance"),
          submenu: (
            [
              { id: "system", label: t("menu.view.appearanceSystem") },
              { id: "light", label: t("menu.view.appearanceLight") },
              { id: "dark", label: t("menu.view.appearanceDark") },
            ] as const
          ).map((opt) => ({
            label: opt.label,
            checked: store.colorSchemePref() === opt.id,
            onSelect: () => store.setAppearance(opt.id),
          })),
        },
        {
          label: t("menu.view.language"),
          submenu: languageOptions.map((opt) => ({
            label: opt.label,
            checked: store.localePref() === opt.id,
            onSelect: () => store.setAppLocale(opt.id),
          })),
        },
        {
          label: t("menu.view.avatarStudio"),
          onSelect: () => store.openAvatarStudio({ tab: "presets" }),
        },
        { type: "separator" },
        {
          label: t("menu.view.settingsAndTrust"),
          shortcut: "mod+5",
          checked: store.activeTab() === "settings",
          onSelect: () => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("settings");
          },
        },
        isDev && {
          label: t("menu.view.spikeLab"),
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
    label: t("menu.sections.edit"),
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
        label: t("app.brand"),
        submenu: [
          { role: "about" },
          actions.checkForUpdates && {
            label: t("menu.file.checkForUpdates"),
            onSelect: () => actions.checkForUpdates?.(),
          },
          { type: "separator" },
          {
            label: t("menu.app.settings"),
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
            label: t("menu.file.quit"),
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
  const pendingCount = store.allPendingApprovals().length;
  const questionCount = store.allPendingQuestions().length;
  const statusLabel = store.connected()
    ? t("tray.statusOnline", { pid: status?.pid ?? "?", count: store.sessions().length })
    : t("tray.statusOffline");

  return [
    pendingCount > 0
      ? {
          label: t("tray.pendingApprovals", { count: pendingCount }),
          onSelect: () => {
            actions.showMainWindow();
            store.setupWizardOpen.set(false);
            store.activeTab.set("approvals");
          },
        }
      : null,
    questionCount > 0
      ? {
          label: t("tray.pendingQuestions", { count: questionCount }),
          onSelect: () => {
            actions.showMainWindow();
            store.openPendingQuestion();
          },
        }
      : null,
    pendingCount + questionCount > 0 ? { type: "separator" as const } : null,
    {
      label: t("tray.show"),
      onSelect: () => actions.showMainWindow(),
    },
    {
      label: t("tray.newSession"),
      disabled: !store.connected(),
      onSelect: () => {
        actions.showMainWindow();
        store.activeTab.set("chat");
        void store.createSession();
      },
    },
    {
      label: t("tray.companionWindow"),
      checked: store.avatarConfig().window,
      onSelect: () => store.updateAvatarConfig({ window: !store.avatarConfig().window }),
    },
    {
      label: t("tray.setupWizard"),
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
          label: t("tray.stopDaemonSafe"),
          onSelect: () => void store.drainAndRestartDaemon(false),
        }
      : {
          label: t("tray.connectDaemon"),
          onSelect: () => void store.connectDaemon(),
        },
    {
      label: t("tray.keepInTray"),
      checked: store.minimizeToTray(),
      onSelect: () => store.setMinimizeToTray(!store.minimizeToTray()),
    },
    { type: "separator" },
    {
      label: t("tray.quit"),
      onSelect: () => actions.quitApp(),
    },
  ];
}

function renderStyledMenuItems(rawItems: readonly MenuItemEntry[]): JSX.Element {
  const items = rawItems.filter((x): x is MenuItem => Boolean(x));
  const hasChecks = items.some(
    (it) => !isSeparator(it) && (it as ActionMenuItem).checked !== undefined,
  );

  return (
    <>
      {items.map((item) => {
        if (isSeparator(item)) {
          return <MenuSeparator class={MENU_SEPARATOR_CLASS} />;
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
 */
export function DesktopTitleBar(props: { store: AdeStore; actions: DesktopActions }) {
  const { store, actions } = props;
  const win = desktopAvailable ? currentWindow() : null;
  const isMac = platform.os === "macos";
  let hoverSwitchedId: MenuSectionId | null = null;
  let hoverSwitchedAt = 0;

  const sectionItems = (id: MenuSectionId): MenuItemEntry[] =>
    buildMenuSections(store, actions).find((s) => s.id === id)?.items ?? [];
  const wsName = () => {
    const p = store.activeWorkspacePath();
    return p ? pathTail(p) : null;
  };
  const activeBranch = () => store.gitStatus()?.branch ?? null;
  const centerLabel = () => {
    const ws = wsName();
    const branch = activeBranch();
    if (ws && branch) return `${ws} · ${branch}`;
    if (ws) return ws;
    return isMac ? t("app.subtitle") : "";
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
      {/* Left: brand emblem + styled dropdown menubar (Windows/Linux) */}
      <View class="flex-row items-center gap-2">
        <View class="flex-row items-center gap-1.5 pr-0.5">
          <View class="h-2.5 w-2.5 rounded-full bg-primary" />
          <Text class="text-xs font-semibold text-sidebar-foreground">{t("app.brand")}</Text>
        </View>

        {!isMac ? (
          <>
            <View class="h-3.5 w-px bg-sidebar-border" />
            <View
              role="menubar"
              desktop={{ windowDrag: false }}
              class="flex-row items-center gap-0.5"
            >
              {MENU_SECTION_IDS.map((id) => {
                const isOpen = () => store.activeMenu() === id;
                const label = () => t(`menu.sections.${id}`);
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
                        store.activeMenu.set(id);
                      } else if (store.activeMenu() === id) {
                        if (
                          reason === "triggerPress" &&
                          hoverSwitchedId === id &&
                          Date.now() - hoverSwitchedAt < 300
                        ) {
                          hoverSwitchedId = null;
                          return;
                        }
                        store.activeMenu.set(null);
                      }
                    }}
                    onClose={() => {
                      if (store.activeMenu() === id) {
                        store.activeMenu.set(null);
                      }
                    }}
                    trigger={
                      <View
                        testID={`menubar-${id}`}
                        role="menuitem"
                        accessibilityLabel={t("menu.ariaLabel", { label: label() })}
                        onMouseEnter={() => {
                          if (store.activeMenu() !== null && store.activeMenu() !== id) {
                            hoverSwitchedId = id;
                            hoverSwitchedAt = Date.now();
                            store.activeMenu.set(id);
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
                          {label()}
                        </Text>
                      </View>
                    }
                  >
                    {renderStyledMenuItems(sectionItems(id))}
                  </BaseMenu>
                );
              })}
            </View>
          </>
        ) : null}
      </View>

      {/* Center: Draggable window workspace & git branch breadcrumb */}
      <View
        desktop={{ windowDrag: true }}
        class="flex-1 min-w-0 flex-row items-center justify-center gap-1.5 px-3"
      >
        <If when={Boolean(wsName() && activeBranch())}>
          <AppIcon name="git-branch" size={11} class="tint-muted-foreground" />
        </If>
        <Text class="line-clamp-1 text-xs font-medium text-muted-foreground">
          {centerLabel()}
        </Text>
      </View>

      {/* Right: Quick handoff ghost icons, setup cues, sidebar toggle & command palette */}
      <View desktop={{ windowDrag: false }} class="shrink-0 flex-row items-center gap-1">
        {store.homeInfo()?.needs_migration ? (
          <Button
            testID="menubar-migrate-btn"
            accessibilityLabel={t("titlebar.migrateBtn")}
            tooltip={<AppTooltip label={t("titlebar.migrateBtn")} placement="bottom" />}
            onPress={() => void store.migrateLegacyHome(false)}
            class="min-h-6 min-w-6 items-center justify-center rounded-md bg-primary px-1.5 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="folder-input" size={13} class="tint-primary-foreground" />
          </Button>
        ) : null}
        {store.configSummary() && !store.configSummary()!.has_model ? (
          <Button
            testID="menubar-setup-btn"
            accessibilityLabel={t("titlebar.setupModelBtn")}
            tooltip={<AppTooltip label={t("titlebar.setupModelBtn")} placement="bottom" />}
            onPress={() => {
              store.setupWizardDismissed.set(false);
              store.setupWizardOpen.set(true);
              store.activeTab.set("chat");
            }}
            class={GHOST_ICON_BTN_TITLEBAR}
          >
            <AppIcon name="sparkles" size={13} class="tint-primary" />
          </Button>
        ) : null}
        <If when={Boolean(wsName())}>
          <View class="flex-row items-center gap-0.5">
            <Button
              testID="titlebar-terminal-btn"
              accessibilityLabel={t("titlebar.openTerminal")}
              tooltip={<AppTooltip label={t("titlebar.openTerminal")} placement="bottom" />}
              onPress={() => void store.openActiveWorkspaceTerminal()}
              class={GHOST_ICON_BTN_TITLEBAR}
            >
              <AppIcon name="terminal" size={13} class="tint-muted-foreground" />
            </Button>
            <Button
              testID="titlebar-ide-btn"
              accessibilityLabel={t("titlebar.openIde")}
              tooltip={<AppTooltip label={t("titlebar.openIde")} placement="bottom" />}
              onPress={() => store.openActiveWorkspaceInIde()}
              class={GHOST_ICON_BTN_TITLEBAR}
            >
              <AppIcon name="external-link" size={13} class="tint-muted-foreground" />
            </Button>
            <View class="mx-0.5 h-3.5 w-px bg-sidebar-border" />
          </View>
        </If>
        <Button
          testID="titlebar-sidebar-btn"
          selected={!store.sidebarCollapsed()}
          accessibilityLabel={
            store.sidebarCollapsed()
              ? t("titlebar.expandSidebar")
              : t("titlebar.collapseSidebar")
          }
          tooltip={
            <AppTooltip
              testID="tooltip-titlebar-sidebar"
              label={
                store.sidebarCollapsed()
                  ? t("titlebar.expandSidebar")
                  : t("titlebar.collapseSidebar")
              }
              shortcut="mod+b"
              placement="bottom"
            />
          }
          onPress={() => actions.toggleSidebar()}
          class={GHOST_ICON_BTN_TITLEBAR}
        >
          <AppIcon
            testID="icon-titlebar-sidebar"
            name={store.sidebarCollapsed() ? "panel-left-open" : "panel-left-close"}
            size={14}
            class="tint-muted-foreground"
          />
        </Button>
        <Button
          testID="titlebar-cmd-palette-btn"
          accessibilityLabel={t("titlebar.openCommandPalette")}
          tooltip={
            <AppTooltip
              label={t("titlebar.openCommandPalette")}
              shortcut="mod+k"
              placement="bottom"
            />
          }
          onPress={() => store.commandPaletteOpen.update((v) => !v)}
          class={GHOST_ICON_BTN_TITLEBAR}
        >
          <AppIcon name="command" size={14} class="tint-muted-foreground" />
        </Button>
      </View>
    </View>
  );
}

/** Backwards-compatible alias for `DesktopTitleBar`. */
export const DesktopMenuBar = DesktopTitleBar;

/** Quiet, interactive bottom status bar displaying daemon, config, trust, model, mode, context & approvals. */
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
    if (!h) return t("statusbar.homeUnresolved");
    if (h.source === "legacy_pi_python") return t("statusbar.homeLegacy");
    if (h.source === "override" || h.source === "ZYCODE_HOME" || h.source === "PI_HOME") {
      return h.read_path;
    }
    if (h.dual_home_notice) return t("statusbar.homeDual");
    return t("statusbar.homeDefault");
  };

  const modelLabel = () => {
    const m = snap()?.session_meta.model;
    if (m) return m;
    const c = cfg();
    if (c?.has_model) return `${c.provider}/${c.model_id}`;
    return t("statusbar.noModel");
  };

  const modeLabel = () => {
    const m = store.activePermissionMode();
    const th = snap()?.session_meta.thinking_level ?? cfg()?.thinking_level ?? "off";
    return t("statusbar.modeLabel", { mode: stateLabel("mode", m), thinking: th });
  };

  return (
    <View
      testID="ade-status-bar"
      class="flex-row flex-wrap items-center justify-between gap-2 border-t border-sidebar-border/80 bg-sidebar px-3 py-1"
    >
      <View class="flex-row flex-wrap items-center gap-1.5">
        <Button
          testID="statusbar-daemon-btn"
          accessibilityLabel={t("statusbar.daemonStatusA11y")}
          tooltip={<AppTooltip label={t("statusbar.daemonStatusA11y")} placement="top" />}
          onPress={() => {
            if (!store.connected()) {
              void store.connectDaemon();
            } else {
              store.setupWizardOpen.set(false);
              store.activeTab.set("settings");
            }
          }}
          class="flex-row items-center gap-1.5 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <View
            class={
              store.connected()
                ? "h-1.5 w-1.5 rounded-full bg-ok"
                : store.connecting()
                  ? "h-1.5 w-1.5 rounded-full bg-warn"
                  : "h-1.5 w-1.5 rounded-full bg-muted-foreground/50"
            }
          />
          <Text class="text-[11px] font-medium text-sidebar-foreground">
            {store.connected()
              ? t("statusbar.daemonOnline", { pid: status()?.pid ?? "?" })
              : store.connecting()
                ? t("statusbar.daemonConnecting")
                : t("statusbar.daemonOffline")}
          </Text>
        </Button>

        <Button
          testID="statusbar-home-btn"
          accessibilityLabel={t("statusbar.homeA11y")}
          tooltip={<AppTooltip label={t("statusbar.homeA11y")} placement="top" />}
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
          class="flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon name="folder" size={11} class="tint-muted-foreground" />
          <Text class="text-[11px] text-muted-foreground">{homeLabel()}</Text>
        </Button>

        <If when={Boolean(ws())}>
          <Button
            testID="statusbar-trust-btn"
            accessibilityLabel={t("statusbar.trustA11y")}
            tooltip={<AppTooltip label={t("statusbar.trustA11y")} placement="top" />}
            onPress={() => {
              store.setupWizardOpen.set(false);
              store.activeTab.set("diff");
            }}
            class="flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon
              name={ws()?.trusted ? "shield-check" : "shield-alert"}
              size={11}
              class={ws()?.trusted ? "tint-ok" : "tint-warn"}
            />
            <Text
              class={
                ws()?.trusted
                  ? "text-[11px] font-medium text-ok"
                  : "text-[11px] font-medium text-warn"
              }
            >
              {ws()?.trusted ? t("statusbar.trusted") : t("statusbar.untrusted")}
            </Text>
          </Button>
        </If>
      </View>

      <View class="flex-row flex-wrap items-center gap-1.5">
        <Button
          testID="statusbar-model-btn"
          accessibilityLabel={t("statusbar.modelA11y")}
          tooltip={<AppTooltip label={t("statusbar.modelA11y")} placement="top" />}
          onPress={() => {
            store.setupWizardDismissed.set(false);
            store.setupWizardOpen.set(true);
            store.activeTab.set("chat");
          }}
          class="flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon name="cpu" size={11} class="tint-muted-foreground" />
          <Text class="text-[11px] font-medium text-sidebar-foreground">{modelLabel()}</Text>
        </Button>

        <Button
          testID="statusbar-mode-btn"
          accessibilityLabel={t("chat.modePickerA11y")}
          tooltip={<AppTooltip label={t("chat.modeCycleHint")} shortcut="shift+tab" placement="top" />}
          onPress={() => {
            if (snap()) {
              void store.setActivePermissionMode(
                nextSafePermissionMode(store.activePermissionMode()),
              );
            }
          }}
          class="flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Text class="text-[11px] text-muted-foreground">{modeLabel()}</Text>
        </Button>

        <If
          when={Boolean(
            snap()?.session_meta.context_usage && snap()!.session_meta.context_usage!.size > 0,
          )}
        >
          <Button
            testID="statusbar-context"
            accessibilityLabel={t("chat.contextBtnA11y")}
            tooltip={<AppTooltip label={t("chat.contextBtnA11y")} placement="top" />}
            onPress={() => {
              store.setupWizardOpen.set(false);
              store.activeTab.set("chat");
              void store.showContext("local");
            }}
            class="flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="font-mono text-[11px] text-muted-foreground">
              {(() => {
                const usage = snap()?.session_meta.context_usage;
                if (!usage || usage.size <= 0) return "";
                return t("statusbar.ctxLabel", {
                  pct: Math.round((usage.used / usage.size) * 100),
                });
              })()}
            </Text>
          </Button>
        </If>

        <If when={store.runningSwarmRuns().length > 0}>
          <Button
            testID="statusbar-swarm-btn"
            accessibilityLabel={t("statusbar.swarmA11y")}
            tooltip={<AppTooltip label={t("statusbar.swarmA11y")} placement="top" />}
            onPress={() => {
              const first = store.runningSwarmRuns()[0];
              if (first) store.openSwarmBoard(first.sessionId, first.toolCallId);
            }}
            class="flex-row items-center gap-1 rounded-full bg-primary px-2 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="kanban" size={11} class="tint-primary-foreground" />
            <Text class="font-mono text-[11px] font-semibold text-primary-foreground">
              {(() => {
                const runningSwarms = store.runningSwarmRuns();
                const first = runningSwarms[0];
                if (!first) return "";
                return runningSwarms.length === 1 && first.counts.total > 0
                  ? t("statusbar.swarmRunning", {
                      done: first.counts.done,
                      total: first.counts.total,
                    })
                  : t("statusbar.swarmRunningCount", { count: runningSwarms.length });
              })()}
            </Text>
          </Button>
        </If>

        <Button
          testID="statusbar-approvals-btn"
          accessibilityLabel={t("statusbar.approvalsA11y")}
          tooltip={<AppTooltip label={t("statusbar.approvalsA11y")} placement="top" />}
          onPress={() => {
            store.setupWizardOpen.set(false);
            store.activeTab.set("approvals");
          }}
          class={
            pending() > 0
              ? "flex-row items-center gap-1 rounded-full bg-destructive px-2 py-0.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              : "flex-row items-center gap-1 rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          }
        >
          <AppIcon
            name="bell"
            size={11}
            class={pending() > 0 ? "tint-destructive-foreground" : "tint-muted-foreground"}
          />
          <Text
            class={
              pending() > 0
                ? "text-[11px] font-semibold text-destructive-foreground"
                : "text-[11px] text-muted-foreground"
            }
          >
            {pending() > 0
              ? t("statusbar.approvalsPending", { count: pending() })
              : t("statusbar.approvalsZero")}
          </Text>
        </Button>

        <Text class="px-1 font-mono text-[11px] text-muted-foreground/80">
          {`v${info.version ?? "0.1.0"}`}
        </Text>
      </View>
    </View>
  );
}

interface PaletteItem {
  id: string;
  label: string;
  subtitle?: string;
  section: string;
  icon: IconName;
  shortcut?: string;
  run: () => void;
}

interface PaletteSessionEntry {
  sessionId: string;
  title: string;
  wsTail: string;
  status: string;
}

type PaletteRow =
  | { kind: "header"; key: string; section: string; isFirst: boolean }
  | { kind: "item"; key: string; item: PaletteItem; flatIndex: number };

export function CommandPalette(props: { store: AdeStore; actions: DesktopActions }) {
  const { store, actions } = props;
  const query = linkedSignal<string>(() => {
    void store.commandPaletteOpen();
    return "";
  });
  const selectedIndex = linkedSignal<number>(() => {
    void store.commandPaletteOpen();
    void query();
    return 0;
  });

  let paletteScrollRef: ScrollRef | null = null;
  let paletteScrollY = 0;
  let paletteViewportH = 320;
  const rowBounds = new Map<number, { y: number; height: number }>();

  const resetScrollTop = () => {
    paletteScrollY = 0;
    paletteScrollRef?.scrollTo({ y: 0, animated: false });
  };

  const scrollPaletteIndexIntoView = (index: number) => {
    if (!paletteScrollRef) return;
    const bounds = rowBounds.get(index);
    const rowTop = bounds?.y ?? index * 38;
    const rowH = bounds?.height ?? 34;
    const targetY = computeScrollIntoViewY(rowTop, rowH, paletteScrollY, paletteViewportH, 6);
    if (targetY !== null) {
      paletteScrollRef.scrollTo({ y: targetY, animated: false });
      paletteScrollY = targetY;
    }
  };

  const close = () => {
    query.set("");
    selectedIndex.set(0);
    resetScrollTop();
    store.commandPaletteComposing.set(false);
    store.commandPaletteOpen.set(false);
  };

  // Serialize only stable session header fields so streaming assistant deltas in `store.snapshots()`
  // do not rebuild CommandPalette rows on every token.
  const hasActiveSession = computed(() => Boolean(store.activeSessionId() && store.activeSnapshot()));
  const pendingApprovalCount = computed(() => store.allPendingApprovals().length);
  const sessionEntriesKey = computed(() => {
    const snapshots = store.snapshots();
    const history = store.historySessions();
    const entries: PaletteSessionEntry[] = store.sessions().map((s) => {
      const snap = snapshots[s.session_id];
      const firstUser = snap?.committed_messages.find((m) => m.role === "user")?.text.trim() ?? "";
      const histTitle = history.find((h) => h.session_id === s.session_id)?.title ?? "";
      const title =
        firstUser ||
        histTitle ||
        t("palette.items.switchSession", {
          id: s.session_id.slice(0, 12),
          status: s.status,
        });
      return {
        sessionId: s.session_id,
        title,
        wsTail: pathTail(s.worktree_path || s.workspace_root || s.cwd),
        status: s.status,
      };
    });
    return JSON.stringify(entries);
  });
  const sessionEntries = computed<PaletteSessionEntry[]>(
    () => JSON.parse(sessionEntriesKey()) as PaletteSessionEntry[],
  );

  const rankedItems = computed<PaletteItem[]>(() => {
    const hasSession = hasActiveSession();

    const base: PaletteItem[] = [
      {
        id: "nav-chat",
        label: t("palette.items.navChat"),
        section: t("palette.sections.navigation"),
        icon: "message-square",
        shortcut: "mod+1",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("chat");
        },
      },
      {
        id: "nav-swarm",
        label: t("palette.items.navSwarm"),
        section: t("palette.sections.navigation"),
        icon: "kanban",
        shortcut: "mod+2",
        run: () => store.openSwarmBoard(),
      },
      {
        id: "nav-diff",
        label: t("palette.items.navDiff"),
        section: t("palette.sections.navigation"),
        icon: "git-compare",
        shortcut: "mod+3",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("diff");
        },
      },
      {
        id: "nav-approvals",
        label: t("palette.items.navApprovals", { count: pendingApprovalCount() }),
        section: t("palette.sections.navigation"),
        icon: "shield-check",
        shortcut: "mod+4",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("approvals");
        },
      },
      {
        id: "nav-settings",
        label: t("palette.items.navSettings"),
        section: t("palette.sections.navigation"),
        icon: "settings",
        shortcut: "mod+5",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("settings");
        },
      },
      {
        id: "session-new",
        label: t("palette.items.sessionNew"),
        section: t("palette.sections.session"),
        icon: "square-pen",
        shortcut: "mod+n",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("chat");
          void store.createSession();
        },
      },
      {
        id: "session-compact",
        label: t("palette.items.sessionCompact"),
        section: t("palette.sections.session"),
        icon: "minimize-2",
        run: () => {
          store.activeTab.set("chat");
          void store.compactActiveSession();
        },
      },
      {
        id: "session-btw",
        label: t("palette.items.sessionBtw"),
        section: t("palette.sections.session"),
        icon: "panel-right",
        shortcut: "mod+/",
        run: () => {
          store.activeTab.set("chat");
          const next = !store.btwOpen();
          if (next) store.chatSwarmPanelOpen.set(false);
          store.btwOpen.set(next);
        },
      },
      {
        id: "toggle-swarm-panel",
        label: t("palette.items.toggleSwarmPanel"),
        section: t("palette.sections.session"),
        icon: "columns-2",
        shortcut: "mod+shift+s",
        run: () => {
          store.setupWizardOpen.set(false);
          store.activeTab.set("chat");
          store.toggleChatSwarmPanel();
        },
      },
      {
        id: "session-cancel",
        label: t("palette.items.sessionCancel"),
        section: t("palette.sections.session"),
        icon: "square",
        shortcut: "mod+.",
        run: () => void store.cancelActiveTurn(),
      },
      ...(hasSession
        ? [
            {
              id: "mode-ask",
              label: t("palette.items.modeAsk"),
              section: t("palette.sections.mode"),
              icon: "shield-check" as IconName,
              run: () => void store.setActivePermissionMode("ask"),
            },
            {
              id: "mode-auto",
              label: t("palette.items.modeAuto"),
              section: t("palette.sections.mode"),
              icon: "zap" as IconName,
              run: () => void store.setActivePermissionMode("auto"),
            },
            {
              id: "mode-plan",
              label: t("palette.items.modePlan"),
              section: t("palette.sections.mode"),
              icon: "compass" as IconName,
              run: () => void store.setActivePermissionMode("plan"),
            },
          ]
        : []),
      {
        id: "workspace-terminal",
        label: t("palette.items.wsTerminal"),
        section: t("palette.sections.workspace"),
        icon: "terminal",
        run: () => void store.openActiveWorkspaceTerminal(),
      },
      {
        id: "workspace-ide",
        label: t("palette.items.wsIde"),
        section: t("palette.sections.workspace"),
        icon: "external-link",
        run: () => store.openActiveWorkspaceInIde("code"),
      },
      {
        id: "workspace-cursor",
        label: t("palette.items.wsCursor"),
        section: t("palette.sections.workspace"),
        icon: "external-link",
        run: () => store.openActiveWorkspaceInIde("cursor"),
      },
      {
        id: "workspace-zed",
        label: t("palette.items.wsZed"),
        section: t("palette.sections.workspace"),
        icon: "external-link",
        run: () => store.openActiveWorkspaceInIde("zed"),
      },
      {
        id: "view-sidebar",
        label: t("palette.items.viewSidebar"),
        section: t("palette.sections.view"),
        icon: "panel-left",
        shortcut: "mod+b",
        run: () => actions.toggleSidebar(),
      },
      {
        id: "view-avatar-studio",
        label: t("palette.items.avatarStudio"),
        section: t("palette.sections.view"),
        icon: "sparkles",
        run: () => store.openAvatarStudio({ tab: "presets" }),
      },
      {
        id: "view-companion-window",
        label: t("palette.items.companionWindow"),
        section: t("palette.sections.view"),
        icon: "sparkles",
        run: () => store.updateAvatarConfig({ window: !store.avatarConfig().window }),
      },
      {
        id: "appearance-light",
        label: t("palette.items.themeLight"),
        section: t("palette.sections.appearance"),
        icon: "sun",
        run: () => store.setAppearance("light"),
      },
      {
        id: "appearance-dark",
        label: t("palette.items.themeDark"),
        section: t("palette.sections.appearance"),
        icon: "moon",
        run: () => store.setAppearance("dark"),
      },
      {
        id: "appearance-system",
        label: t("palette.items.themeSystem"),
        section: t("palette.sections.appearance"),
        icon: "monitor",
        run: () => store.setAppearance("system"),
      },
      {
        id: "lang-system",
        label: t("palette.items.langSystem"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("system"),
      },
      {
        id: "lang-en",
        label: t("palette.items.langEn"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("en"),
      },
      {
        id: "lang-zh",
        label: t("palette.items.langZh"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("zh-CN"),
      },
      {
        id: "lang-ja",
        label: t("palette.items.langJa"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("ja"),
      },
      {
        id: "lang-ko",
        label: t("palette.items.langKo"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("ko"),
      },
      {
        id: "lang-fr",
        label: t("palette.items.langFr"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("fr"),
      },
      {
        id: "lang-es",
        label: t("palette.items.langEs"),
        section: t("palette.sections.language"),
        icon: "globe",
        run: () => store.setAppLocale("es"),
      },
      {
        id: "daemon-refresh",
        label: t("palette.items.daemonRefresh"),
        section: t("palette.sections.daemon"),
        icon: "refresh-cw",
        run: () => void store.refreshDaemonStatus(),
      },
      ...sessionEntries().map((s) => ({
        id: `switch-session-${s.sessionId}`,
        label: s.title,
        subtitle: `${s.wsTail} · ${stateLabel("session", s.status)}`,
        section: t("palette.sections.sessions"),
        icon: "message-square" as IconName,
        run: () => {
          void store.selectSession(s.sessionId);
          store.activeTab.set("chat");
        },
      })),
    ];

    const q = query().trim();
    if (!q) return base;
    return base
      .map((it) => ({
        it,
        score: scorePaletteMatch(q, [it.label, it.subtitle, it.section, it.id]),
      }))
      .filter((entry) => entry.score >= 0)
      .sort((a, b) => a.score - b.score)
      .map((entry) => entry.it);
  });

  const groupedPalette = computed<{ orderedItems: PaletteItem[]; rows: PaletteRow[] }>(() => {
    const { groups, orderedItems } = groupPaletteItems(rankedItems());
    const rows: PaletteRow[] = [];
    groups.forEach((group, gIdx) => {
      rows.push({
        kind: "header",
        key: `hdr:${group.section}`,
        section: group.section,
        isFirst: gIdx === 0,
      });
      for (const entry of group.entries) {
        rows.push({
          kind: "item",
          key: `item:${entry.item.id}`,
          item: entry.item,
          flatIndex: entry.flatIndex,
        });
      }
    });
    return { orderedItems, rows };
  });

  const execute = (item: PaletteItem) => {
    close();
    item.run();
  };

  // Keyboard Up/Down navigation while Command Palette is open (and not composing IME).
  let disposePaletteKeys: (() => void) | null = null;
  effect(() => {
    if (disposePaletteKeys) {
      try {
        disposePaletteKeys();
      } catch {
        // Ignore cleanup errors.
      }
      disposePaletteKeys = null;
    }
    if (!store.commandPaletteOpen() || store.commandPaletteComposing()) return;
    try {
      const bound = keymap.bind(
        {
          down: () => {
            const count = groupedPalette().orderedItems.length;
            if (count > 0) {
              const next = stepSelection(selectedIndex(), 1, count);
              selectedIndex.set(next);
              scrollPaletteIndexIntoView(next);
            }
          },
          up: () => {
            const count = groupedPalette().orderedItems.length;
            if (count > 0) {
              const next = stepSelection(selectedIndex(), -1, count);
              selectedIndex.set(next);
              scrollPaletteIndexIntoView(next);
            }
          },
        },
        { when: "always", overFocused: true, repeat: true },
      );
      if (typeof bound === "function") {
        disposePaletteKeys = bound;
      }
    } catch {
      // Ignore on restricted test hosts.
    }
  });
  cleanup(() => {
    try {
      disposePaletteKeys?.();
    } catch {
      // Ignore cleanup errors.
    }
    disposePaletteKeys = null;
  });

  return (
    <Dialog
      testID="command-palette"
      open={store.commandPaletteOpen()}
      accessibilityLabel={t("palette.title")}
      closeOnEscape
      closeOnBackdropPress
      backdropClass="bg-background/70"
      onOpenChange={({ open }) => {
        if (!open) close();
      }}
      onCancel={close}
      class="self-center mt-16 w-full max-w-xl rounded-2xl border border-border bg-popover p-0 shadow-lg overflow-hidden"
    >
      <View class="min-w-0">
        {/* Top Search Input Bar */}
        <View class="flex-row items-center gap-2.5 border-b border-border/80 px-4 py-3">
          <AppIcon name="search" size={15} class="tint-muted-foreground" />
          <ThemedInput
            testID="command-palette-input"
            accessibilityLabel={t("palette.searchA11y")}
            autoFocus
            value={query()}
            placeholder={t("palette.placeholder")}
            onChange={({ value }) => {
              query.set(value);
              selectedIndex.set(0);
              rowBounds.clear();
              resetScrollTop();
            }}
            onCompositionChange={({ composing }) => store.commandPaletteComposing.set(composing)}
            onSubmit={() => {
              const list = groupedPalette().orderedItems;
              const picked = list[clampSelection(selectedIndex(), list.length)];
              if (picked) execute(picked);
            }}
            class="flex-1 min-w-0 bg-transparent py-0.5 text-sm text-popover-foreground"
          />
          <Button
            testID="command-palette-close-btn"
            accessibilityLabel={t("common.close")}
            tooltip={<AppTooltip label={t("common.close")} shortcut="escape" placement="bottom" />}
            onPress={close}
            class={GHOST_ICON_BTN_TITLEBAR}
          >
            <AppIcon name="x" size={13} class="tint-muted-foreground" />
          </Button>
        </View>

        {/* Grouped Command List (keyed Each for zero flicker & direct scroll-into-view coords) */}
        <Scroll
          testID="command-palette-scroll"
          ref={(node) => {
            paletteScrollRef = node;
          }}
          onScroll={(e) => {
            paletteScrollY = e.offset.y;
            if (e.size.height > 0) paletteViewportH = e.size.height;
          }}
          onLayout={({ bounds }) => {
            if (bounds.size.height > 0) paletteViewportH = bounds.size.height;
          }}
          class="max-h-80 p-2"
          contentClass="gap-0.5"
        >
          <If when={groupedPalette().rows.length === 0}>
            <Text class="px-3 py-6 text-center text-xs text-muted-foreground">
              {t("palette.empty")}
            </Text>
          </If>
          <Each of={groupedPalette().rows} key={(row: PaletteRow) => row.key}>
            {(row) => {
              const isHeader = () => row().kind === "header";
              return (
                <>
                  <If when={isHeader()}>
                    <Text
                      testID={`cmd-section-${row().kind === "header" ? (row() as Extract<PaletteRow, { kind: "header" }>).section : ""}`}
                      class={
                        row().kind === "header" &&
                        (row() as Extract<PaletteRow, { kind: "header" }>).isFirst
                          ? "px-2.5 pt-1 pb-0.5 text-[11px] font-semibold text-muted-foreground"
                          : "px-2.5 pt-2.5 pb-0.5 text-[11px] font-semibold text-muted-foreground"
                      }
                    >
                      {row().kind === "header"
                        ? (row() as Extract<PaletteRow, { kind: "header" }>).section
                        : ""}
                    </Text>
                  </If>
                  <If when={!isHeader()}>
                    {() => {
                      const entry = () => row() as Extract<PaletteRow, { kind: "item" }>;
                      const highlighted = () =>
                        clampSelection(selectedIndex(), groupedPalette().orderedItems.length) ===
                        entry().flatIndex;
                      return (
                        <Button
                          testID={`cmd-item-${entry().item.id}`}
                          selected={highlighted()}
                          onLayout={({ bounds }) => {
                            rowBounds.set(entry().flatIndex, {
                              y: bounds.origin.y,
                              height: bounds.size.height,
                            });
                          }}
                          onPress={() => execute(entry().item)}
                          class={
                            highlighted()
                              ? "flex-row items-center justify-between gap-2.5 rounded-lg bg-accent px-2.5 py-2 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                              : "flex-row items-center justify-between gap-2.5 rounded-lg bg-transparent px-2.5 py-2 hover:bg-accent/70 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          }
                        >
                          <View class="flex-1 min-w-0 flex-row items-center gap-2.5">
                            <AppIcon
                              name={entry().item.icon}
                              size={13}
                              class={highlighted() ? "tint-foreground" : "tint-muted-foreground"}
                            />
                            <View class="flex-1 min-w-0 flex-row items-center gap-2">
                              <Text class="min-w-0 line-clamp-1 text-xs font-medium text-popover-foreground">
                                {entry().item.label}
                              </Text>
                              {entry().item.subtitle ? (
                                <Text class="shrink-0 line-clamp-1 text-[11px] text-muted-foreground">
                                  {entry().item.subtitle}
                                </Text>
                              ) : null}
                            </View>
                          </View>
                          {entry().item.shortcut ? (
                            <Text class={KBD_PILL_CLASS}>
                              {formatShortcut(entry().item.shortcut) ?? entry().item.shortcut}
                            </Text>
                          ) : highlighted() ? (
                            <AppIcon name="corner-down-left" size={11} class="tint-muted-foreground" />
                          ) : null}
                        </Button>
                      );
                    }}
                  </If>
                </>
              );
            }}
          </Each>
        </Scroll>

        {/* Subtle Keyboard Legend Footer */}
        <View class="flex-row items-center justify-between border-t border-border/70 bg-muted/40 px-4 py-1.5">
          <Text class="text-[11px] text-muted-foreground">{t("palette.navHint")}</Text>
          <Text class="text-[11px] font-medium text-muted-foreground">{t("palette.title")}</Text>
        </View>
      </View>
    </Dialog>
  );
}

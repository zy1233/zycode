import { appInfo, platform, Text, View } from "nsh";
import { Button } from "nsh/base";
import { isAvailable as desktopAvailable, Menu, type MenuItem } from "nsh/desktop";
import type { AdeStore } from "./store";

export interface DesktopActions {
  showMainWindow: () => void;
  hideMainWindow: () => void;
  toggleSidebar: () => void;
  quitApp: () => void;
}

export function buildMenuSections(
  store: AdeStore,
  actions: DesktopActions,
): { label: string; items: (MenuItem | null | undefined | false)[] }[] {
  const isDev = appInfo().development;
  const activeSnap = store.activeSnapshot();
  const activeMode = activeSnap?.session_meta.permission_mode ?? store.configSummary()?.permission ?? "ask";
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
            label: mode,
            checked: activeMode === mode,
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
          onSelect: () => store.activeTab.set("diff"),
        },
        {
          label: `HITL Approvals (${store.allPendingApprovals().length})`,
          shortcut: "mod+3",
          checked: store.activeTab() === "approvals",
          onSelect: () => store.activeTab.set("approvals"),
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
): (MenuItem | null | undefined | false)[] {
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
          { type: "separator" },
          {
            label: "Settings...",
            shortcut: "mod+,",
            onSelect: () => store.activeTab.set("settings"),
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
): (MenuItem | null | undefined | false)[] {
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

/**
 * In-window desktop menu bar shown on Windows and Linux (on macOS, the native system menu bar
 * at the top of the display is populated by `Menu.setApplicationMenu`).
 */
export function DesktopMenuBar(props: { store: AdeStore; actions: DesktopActions }) {
  const { store, actions } = props;
  if (platform.os === "macos") {
    return null;
  }

  const sections = () => buildMenuSections(store, actions);

  return (
    <View
      testID="desktop-menu-bar"
      role="menubar"
      class="flex-row items-center justify-between border-b border-sidebar-border bg-sidebar px-2.5 py-1"
    >
      <View class="flex-row items-center gap-0.5">
        {sections().map((sec) => (
          <Button
            testID={`menubar-${sec.label.toLowerCase()}`}
            role="menuitem"
            accessibilityLabel={`${sec.label} menu`}
            onPress={() => {
              if (desktopAvailable) {
                void Menu.popup(sec.items);
              } else if (sec.label === "File") {
                store.setupWizardOpen.set(true);
              }
            }}
            class="min-h-7 justify-center rounded-md bg-transparent px-2.5 py-1 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-sidebar-foreground">{sec.label}</Text>
          </Button>
        ))}
      </View>

      <View class="flex-row items-center gap-2 pr-1">
        {store.homeInfo()?.needs_migration ? (
          <Button
            testID="menubar-migrate-btn"
            onPress={() => void store.migrateLegacyHome(false)}
            class="min-h-7 justify-center rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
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
            class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-foreground">Setup Model</Text>
          </Button>
        ) : null}
      </View>
    </View>
  );
}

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
              <Text class={ws()!.trusted ? "text-xs font-medium text-ok" : "text-xs font-medium text-warn"}>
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

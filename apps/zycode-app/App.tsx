import {
  appInfo,
  effect,
  horizontalSizeClass,
  keymap,
  mount,
  platform,
  signal,
  Text,
  View,
} from "nsh";
import {
  type ColumnVisibility,
  createNavStack,
  NavPage,
  NavStack,
  Scrollbar,
  SplitView,
} from "nsh/base";
import {
  Application,
  isAvailable as desktopAvailable,
  Menu,
  Tray,
  Window,
  type WindowRef,
} from "nsh/desktop";
import trayIconPng from "./assets/tray-icon.png";
import trayIconSvg from "./assets/tray-icon.svg";
import { ApprovalCenter } from "./src/ade/ApprovalCenter";
import { ChatWorkspace } from "./src/ade/ChatWorkspace";
import {
  buildApplicationMenu,
  buildTrayMenu,
  CommandPalette,
  type DesktopActions,
  DesktopStatusBar,
  DesktopTitleBar,
} from "./src/ade/DesktopChrome";
import { DiffWorkbench } from "./src/ade/DiffWorkbench";
import { APP_FONT_FAMILIES } from "./src/ade/fonts";
import { SettingsPanel } from "./src/ade/SettingsPanel";
import { SetupWizard } from "./src/ade/SetupWizard";
import { Sidebar } from "./src/ade/Sidebar";
import { SpikeLab } from "./src/ade/SpikeLab";
import { createAdeStore } from "./src/ade/store";
import type { AdeTab } from "./src/ade/types";
import { createUpdater } from "./src/ade/updater";
import { UpdateBanner } from "./src/ade/UpdatePanel";

const TAB_TITLES: Record<AdeTab, { title: string; subtitle: string }> = {
  chat: {
    title: "Agent Chat",
    subtitle: "Conversation & Side Chat",
  },
  diff: {
    title: "Diff Reviewer",
    subtitle: "Workspace Git changes & worktrees",
  },
  approvals: {
    title: "Approvals",
    subtitle: "Inspect full tool payloads before execution",
  },
  settings: {
    title: "Settings",
    subtitle: "Appearance, model, computer use, project trust & daemon",
  },
  spike: {
    title: "Spike Lab",
    subtitle: "Rendering & bridge verification benchmarks",
  },
};

const sidebarNav = createNavStack(["sidebar"]);
const detailNav = createNavStack(["detail"]);

function HeaderBar(props: { title: string; subtitle?: string }) {
  return (
    <View class="flex-row items-center justify-between border-b border-border bg-card px-5 py-2.5">
      <View class="flex-row items-baseline gap-2.5">
        <Text role="header" accessibilityLevel={1} class="text-sm font-semibold text-foreground">
          {props.title}
        </Text>
        {props.subtitle ? (
          <Text class="text-xs text-muted-foreground">{props.subtitle}</Text>
        ) : null}
      </View>
    </View>
  );
}

function ZycodeAdeRoot() {
  const store = createAdeStore();
  // App updates: the daemon is stopped before the files are replaced (updater.ts).
  const updater = createUpdater({ stopDaemon: (force) => store.stopDaemonForUpdate(force) });
  const visibility = signal<ColumnVisibility>("automatic");
  let mainWindowRef: WindowRef | null = null;
  let quitting = false;

  const showMainWindow = () => {
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.show();
      win.focus();
    }
  };

  const hideMainWindow = () => {
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.hide();
    }
  };

  const toggleSidebar = () => {
    visibility.update((cur) => (cur === "detailOnly" ? "all" : "detailOnly"));
  };

  const quitApp = () => {
    if (quitting) return;
    quitting = true;
    void (async () => {
      try {
        await store.shutdownDaemonForAppExit(false);
      } finally {
        if (desktopAvailable) {
          Tray.set(null);
          Application.quit();
        }
      }
    })();
  };

  const handleWindowClosePress = () => {
    if (store.minimizeToTray()) {
      hideMainWindow();
      return;
    }
    quitApp();
  };

  const actions: DesktopActions = {
    showMainWindow,
    hideMainWindow,
    toggleSidebar,
    quitApp,
    checkForUpdates: updater.canUpdate()
      ? () => {
          showMainWindow();
          store.setupWizardOpen.set(false);
          store.activeTab.set("settings");
          void updater.checkNow();
        }
      : undefined,
  };

  const switchTab = (tab: AdeTab) => {
    store.setupWizardOpen.set(false);
    store.activeTab.set(tab);
  };

  const handleEscape = () => {
    if (store.activeMenu() !== null) {
      store.activeMenu.set(null);
      return;
    }
    if (store.commandPaletteOpen() && !store.commandPaletteComposing()) {
      store.commandPaletteOpen.set(false);
      return;
    }
    if (store.btwOpen() && !store.btwComposing()) {
      store.btwOpen.set(false);
    }
  };

  try {
    keymap.bind({
      "mod+k": () => store.commandPaletteOpen.update((v) => !v),
      "mod+b": () => toggleSidebar(),
      "mod+1": () => switchTab("chat"),
      "mod+2": () => switchTab("diff"),
      "mod+3": () => switchTab("approvals"),
      "mod+4": () => switchTab("settings"),
      "mod+,": () => switchTab("settings"),
      "mod+n": () => {
        switchTab("chat");
        void store.createSession();
      },
      "mod+/": () => {
        switchTab("chat");
        store.btwOpen.update((v) => !v);
      },
      "mod+.": () => void store.cancelActiveTurn(),
    });
  } catch {
    // Headless or restricted test hosts may omit global shortcut registration.
  }

  let disposeEscape: (() => void) | null = null;
  effect(() => {
    if (disposeEscape) {
      try {
        disposeEscape();
      } catch {
        // Ignore cleanup errors on test hosts.
      }
      disposeEscape = null;
    }
    const needsEscape =
      store.activeMenu() !== null ||
      (store.commandPaletteOpen() && !store.commandPaletteComposing()) ||
      (store.btwOpen() && !store.btwComposing());
    if (!needsEscape) return;
    try {
      const bound = keymap.bind("escape", handleEscape, { when: "always", overFocused: true });
      if (typeof bound === "function") {
        disposeEscape = bound;
      }
    } catch {
      // Ignore if test host omits keymap.bind.
    }
  });

  // Wire desktop menus, system tray, single-instance reopen, and clean daemon exit on quit.
  if (desktopAvailable) {
    Application.setQuitMode("explicit");

    Application.on("quitRequest", () => {
      quitApp();
    });

    Application.on("quit", () => {
      store.shutdownDaemonSync();
      Tray.set(null);
    });

    Application.on("reopen", () => {
      showMainWindow();
    });

    Application.on("secondInstance", () => {
      showMainWindow();
    });

    effect(() => {
      Menu.setApplicationMenu(buildApplicationMenu(store, actions));
    });

    effect(() => {
      const status = store.daemonStatus();
      const tooltip = store.connected()
        ? `zycode — Daemon Online (PID ${status?.pid ?? "?"})`
        : "zycode — Daemon Offline";
      Tray.set({
        icon: platform.os === "macos" ? trayIconSvg : trayIconPng,
        tooltip,
        onClick: () => showMainWindow(),
        menu: buildTrayMenu(store, actions),
      });
    });
  }

  // In packaged release builds, auto-connect to zycode-daemon on launch and show the first-run
  // wizard when no model is configured (or when an unmigrated dual-home needs attention).
  // Development/test builds keep initial boot manual so headless E2E tests can pick mock sandboxes.
  if (!appInfo().development) {
    const home = store.homeInfo();
    const cfg = store.configSummary();
    if ((cfg && !cfg.has_model) || Boolean(home?.dual_home_notice)) {
      store.setupWizardOpen.set(true);
    }
    void store.connectDaemon();
    // A check at start and every 6 hours while the setting is on (default on).
    void updater.start();
  }

  // Configure adaptive, uncluttered scrollbars across every scroll view and list.
  Scrollbar.setTheme({
    mode: "hover",
    motion: { idle: 1200, enter: 120, exit: 240, entrance: "fade" },
    minThumbLength: 40,
    vertical: {
      class: "w-2.5 p-0.5 bg-transparent",
      thumbClass: "rounded-full bg-muted-foreground/40 hover:bg-muted-foreground/70",
    },
    horizontal: {
      class: "h-2.5 p-0.5 bg-transparent",
      thumbClass: "rounded-full bg-muted-foreground/40 hover:bg-muted-foreground/70",
    },
  });

  const handleNavigate = () => {
    if (horizontalSizeClass() === "compact") {
      visibility.set("detailOnly");
    }
  };

  const showingWizard = () => store.setupWizardOpen();

  const tabMeta = () => {
    if (showingWizard()) {
      return {
        title: "Initial Setup",
        subtitle: "Configure your default model or migrate ~/.pi-python",
      };
    }
    return TAB_TITLES[store.activeTab()];
  };

  const showDetailHeader = () => showingWizard() || store.activeTab() !== "chat";

  return (
    <Window
      id="main"
      title="zycode — Agent Development Environment"
      titleBar={{ style: "hidden", height: 38 }}
      defaultSize={{ width: 1280, height: 820 }}
      minSize={{ width: 900, height: 600 }}
      defaultPosition="center"
      restoreBounds
      closeOnPress={false}
      onClosePress={handleWindowClosePress}
      ref={(win) => {
        mainWindowRef = win;
      }}
    >
      <View class="flex-1 flex-col bg-background">
        <DesktopTitleBar store={store} actions={actions} />
        <UpdateBanner updater={updater} />

        <View class="flex-1">
          <SplitView
            class="flex-1 bg-background"
            columnVisibility={visibility()}
            onColumnVisibilityChange={({ columnVisibility }) => visibility.set(columnVisibility)}
            sidebar={
              <NavStack state={sidebarNav} class="flex-1">
                {() => (
                  <NavPage title="zycode">
                    <Sidebar store={store} onNavigate={handleNavigate} />
                  </NavPage>
                )}
              </NavStack>
            }
            detail={
              <NavStack state={detailNav} class="flex-1">
                {() => (
                  <NavPage
                    title={tabMeta().title}
                    header={
                      showDetailHeader() ? (
                        <HeaderBar title={tabMeta().title} subtitle={tabMeta().subtitle} />
                      ) : undefined
                    }
                  >
                    <View class="flex-1 bg-background">
                      {showingWizard() ? (
                        <SetupWizard store={store} />
                      ) : (
                        <>
                          {store.activeTab() === "chat" ? <ChatWorkspace store={store} /> : null}
                          {store.activeTab() === "diff" ? <DiffWorkbench store={store} /> : null}
                          {store.activeTab() === "approvals" ? (
                            <ApprovalCenter store={store} />
                          ) : null}
                          {store.activeTab() === "settings" ? (
                            <SettingsPanel store={store} updater={updater} />
                          ) : null}
                          {store.activeTab() === "spike" ? <SpikeLab /> : null}
                        </>
                      )}
                    </View>
                  </NavPage>
                )}
              </NavStack>
            }
          />
        </View>

        <DesktopStatusBar store={store} />
        <CommandPalette store={store} actions={actions} />
      </View>
    </Window>
  );
}

// Importing the fonts registers them; nsh.json's theme names their families (font-sans, font-mono).
void APP_FONT_FAMILIES;

mount(() => <ZycodeAdeRoot />);

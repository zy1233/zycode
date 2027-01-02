import {
  appInfo,
  effect,
  horizontalSizeClass,
  keymap,
  lifecycle,
  mount,
  Notifications,
  platform,
  signal,
  Text,
  View,
} from "nsh";
import { ResizablePanel, ResizablePanelGroup, Scrollbar } from "nsh/base";
import {
  Application,
  type CloseReason,
  isAvailable as desktopAvailable,
  Menu,
  Tray,
  Window,
  type WindowRef,
} from "nsh/desktop";
import trayIconPng from "./assets/tray-icon.png";
import trayIconSvg from "./assets/tray-icon.svg";
import { ApprovalCenter } from "./src/ade/ApprovalCenter";
import { AvatarStudioDialog } from "./src/ade/AvatarStudio";
import { ChatWorkspace } from "./src/ade/ChatWorkspace";
import {
  buildApplicationMenu,
  buildTrayMenu,
  CommandPalette,
  type DesktopActions,
  DesktopStatusBar,
  DesktopTitleBar,
} from "./src/ade/DesktopChrome";
import { CompanionWindow } from "./src/ade/CompanionWindow";
import { DiffWorkbench } from "./src/ade/DiffWorkbench";
import { APP_FONT_FAMILIES } from "./src/ade/fonts";
import { t } from "./src/ade/i18n";
import { alertTarget, type PendingAlert, pendingAlerts } from "./src/ade/pendingAlerts";
import { SettingsPanel } from "./src/ade/SettingsPanel";
import { SetupWizard } from "./src/ade/SetupWizard";
import { Sidebar } from "./src/ade/Sidebar";
import { SpikeLab } from "./src/ade/SpikeLab";
import { createAdeStore, resolveWindowCloseAction } from "./src/ade/store";
import { SwarmBoard } from "./src/ade/SwarmBoard";
import type { AdeTab } from "./src/ade/types";
import { createUpdater } from "./src/ade/updater";
import { UpdateBanner } from "./src/ade/UpdatePanel";

function HeaderBar(props: { title: string; subtitle?: string }) {
  return (
    <View class="flex-row items-center justify-between border-b border-border/70 bg-background px-5 py-2.5">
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
  let mainWindowRef: WindowRef | null = null;
  let quitting = false;
  const mainWindowHidden = signal(false);
  const mainWindowFocused = signal(true);

  /** The approvals and the agent's questions that wait for the user, in all sessions. */
  const waitingAlerts = () =>
    pendingAlerts(store.allPendingApprovals(), store.allPendingQuestions());

  const sendDesktopNotification = async ({ id, title, body }: PendingAlert) => {
    try {
      let perm = await Notifications.permission();
      if (perm === "default") {
        perm = await Notifications.requestPermission();
      }
      if (perm === "granted") {
        await Notifications.show({ id, title, body });
      }
    } catch {
      // Headless or restricted hosts may omit or deny OS notifications.
    }
  };

  const showMainWindow = () => {
    mainWindowHidden.set(false);
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.show();
      win.focus();
    }
  };

  const hideMainWindow = () => {
    mainWindowHidden.set(true);
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.hide();
    }
  };

  const minimizeMainWindow = () => {
    const win = mainWindowRef ?? Window.get("main");
    if (win) {
      win.minimize();
    }
  };

  /** The session whose chat the user looks at now, for the companion window. */
  const watchedSession = () =>
    mainWindowFocused() &&
    !mainWindowHidden() &&
    !store.setupWizardOpen() &&
    store.activeTab() === "chat"
      ? store.activeSessionId()
      : null;

  const toggleSidebar = () => {
    store.toggleSidebar();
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

  const handleWindowClosePress = (event?: { reason?: CloseReason }) => {
    const action = resolveWindowCloseAction(
      store.minimizeToTray(),
      event?.reason,
      store.refreshTrayAvailable(),
    );
    if (action === "hide") {
      hideMainWindow();
      const first = waitingAlerts()[0];
      if (first) {
        void sendDesktopNotification(first);
      } else if (!store.trayHideNotified()) {
        store.markTrayHideNotified();
        void sendDesktopNotification({
          id: "tray-hidden",
          title: t("notifications.trayHiddenTitle"),
          body: t("notifications.trayHiddenBody"),
        });
      }
      return;
    }
    if (action === "minimize") {
      minimizeMainWindow();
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
    if (store.avatarStudioOpen()) {
      store.closeAvatarStudio();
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
    keymap.bind(
      {
        "mod+k": () => store.commandPaletteOpen.update((v) => !v),
        "mod+b": () => toggleSidebar(),
        "mod+1": () => switchTab("chat"),
        "mod+2": () => switchTab("swarm"),
        "mod+3": () => switchTab("diff"),
        "mod+4": () => switchTab("approvals"),
        "mod+5": () => switchTab("settings"),
        "mod+,": () => switchTab("settings"),
        "mod+n": () => {
          switchTab("chat");
          void store.createSession();
        },
        "mod+/": () => {
          switchTab("chat");
          const next = !store.btwOpen();
          if (next) store.chatSwarmPanelOpen.set(false);
          store.btwOpen.set(next);
        },
        "mod+shift+s": () => {
          switchTab("chat");
          store.toggleChatSwarmPanel();
        },
        "mod+.": () => void store.cancelActiveTurn(),
      },
      { when: "always", overFocused: true },
    );
    if (platform.os === "macos") {
      keymap.bind("ctrl+b", () => toggleSidebar(), { when: "notEditing" });
    }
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
      store.avatarStudioOpen() ||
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

    try {
      Notifications.on("press", ({ id }) => {
        showMainWindow();
        const target = alertTarget(id);
        if (target?.kind === "approval") {
          store.setupWizardOpen.set(false);
          store.activeTab.set("approvals");
        } else if (target?.kind === "question") {
          store.openPendingQuestion(target.requestId);
        }
      });
    } catch {
      // Ignore on hosts without notification support.
    }

    const notifiedIds = new Set<string>();
    effect(() => {
      const pending = waitingAlerts();
      const currentIds = new Set(pending.map((alert) => alert.id));
      for (const prevId of Array.from(notifiedIds)) {
        if (!currentIds.has(prevId)) {
          notifiedIds.delete(prevId);
          void Notifications.close(prevId).catch(() => {});
        }
      }
      void Notifications.setBadge(pending.length).catch(() => {});

      const inBackground = mainWindowHidden() || lifecycle() !== "active";
      for (const alert of pending) {
        if (notifiedIds.has(alert.id)) continue;
        notifiedIds.add(alert.id);
        if (inBackground) {
          void sendDesktopNotification(alert);
          const win = mainWindowRef ?? Window.get("main");
          win?.requestAttention({ critical: true });
        }
      }
    });

    effect(() => {
      const status = store.daemonStatus();
      const questionCount = store.allPendingQuestions().length;
      const pendingCount = store.allPendingApprovals().length + questionCount;
      const tooltip =
        pendingCount > 0
          ? t(questionCount > 0 ? "app.trayWaiting" : "app.trayApprovals", { count: pendingCount })
          : store.connected()
            ? t("app.trayOnline", { pid: status?.pid ?? "?" })
            : t("app.trayOffline");
      Tray.set({
        icon: platform.os === "macos" ? trayIconSvg : trayIconPng,
        tooltip,
        title: pendingCount > 0 ? [{ text: String(pendingCount) }] : undefined,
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

  // Configure Paper & Ink scrollbars across every scroll view, list, and multiline input.
  // NSH `Scrollbar` sizes thumbs only along the scroll axis; `w-full` / `h-full` keeps cross-axis
  // thickness visible. `mode: "always"` automatically stays hidden while content fits the viewport.
  Scrollbar.setTheme({
    mode: "always",
    minThumbLength: 36,
    vertical: {
      class: "absolute inset-y-0 right-0 w-3 p-0.5 group bg-transparent",
      thumbClass:
        "w-full rounded-full bg-muted-foreground/40 group-hover:bg-muted-foreground/70 active:bg-foreground/75 transition-colors",
    },
    horizontal: {
      class: "absolute inset-x-0 bottom-0 h-3 p-0.5 group bg-transparent",
      thumbClass:
        "h-full rounded-full bg-muted-foreground/40 group-hover:bg-muted-foreground/70 active:bg-foreground/75 transition-colors",
    },
  });

  const handleNavigate = () => {
    if (horizontalSizeClass() === "compact") {
      store.setSidebarCollapsed(true);
    }
  };

  const showingWizard = () => store.setupWizardOpen();

  const tabMeta = () => {
    if (showingWizard()) {
      return {
        title: t("tabs.wizard.title"),
        subtitle: t("tabs.wizard.subtitle"),
      };
    }
    const tab = store.activeTab();
    return {
      title: t(`tabs.${tab}.title`),
      subtitle: t(`tabs.${tab}.subtitle`),
    };
  };

  const showDetailHeader = () =>
    showingWizard() || (store.activeTab() !== "chat" && store.activeTab() !== "diff");

  return (
    <>
      <Window
        id="main"
        title={t("app.windowTitle")}
        titleBar={{ style: "hidden", height: 38 }}
        defaultSize={{ width: 1280, height: 820 }}
        minSize={{ width: 900, height: 600 }}
        defaultPosition="center"
        restoreBounds
        closeOnPress={false}
        onClosePress={handleWindowClosePress}
        onFocusChange={({ focused }) => mainWindowFocused.set(focused)}
        ref={(win) => {
          mainWindowRef = win;
        }}
      >
        <View class="flex-1 flex-col bg-background">
          <DesktopTitleBar store={store} actions={actions} />
          <UpdateBanner updater={updater} />

          <View class="flex-1 min-w-0">
            <ResizablePanelGroup
              axis="horizontal"
              class="flex-1 min-w-0 bg-background"
              handleClass="bg-transparent group-hover:bg-primary/60 group-active:bg-primary"
              handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-60 transition"
            >
              <ResizablePanel
                testID="main-sidebar-panel"
                visible={!store.sidebarCollapsed()}
                size={store.sidebarWidth()}
                minSize={200}
                maxSize={420}
                fixed
                onResize={({ size }) => store.setSidebarWidth(size)}
                class="flex-col min-w-0 overflow-hidden bg-sidebar"
              >
                <If when={!store.sidebarCollapsed()}>
                  {() => <Sidebar store={store} onNavigate={handleNavigate} />}
                </If>
              </ResizablePanel>

              <ResizablePanel
                testID="main-detail-panel"
                minSize={420}
                class="flex-col min-w-0 overflow-hidden bg-background"
              >
                {showDetailHeader() ? (
                  <HeaderBar title={tabMeta().title} subtitle={tabMeta().subtitle} />
                ) : null}
                <View class="flex-1 min-w-0 bg-background overflow-hidden">
                  {showingWizard() ? (
                    <SetupWizard store={store} />
                  ) : (
                    <>
                      {store.activeTab() === "chat" ? <ChatWorkspace store={store} /> : null}
                      {store.activeTab() === "swarm" ? <SwarmBoard store={store} /> : null}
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
              </ResizablePanel>
            </ResizablePanelGroup>
          </View>

          <DesktopStatusBar store={store} />
          <CommandPalette store={store} actions={actions} />
          <AvatarStudioDialog store={store} />
        </View>
      </Window>
      {desktopAvailable && store.avatarConfig().window ? (
        <CompanionWindow store={store} watched={watchedSession} showMainWindow={showMainWindow} />
      ) : null}
    </>
  );
}

// Importing the fonts registers them; nsh.json's theme names their families (font-sans, font-mono).
void APP_FONT_FAMILIES;

mount(() => <ZycodeAdeRoot />);

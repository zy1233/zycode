// App updates (docs/specs/2026-12-15-desktop-app-auto-update.md, section 4.4).
//
// The source, its signature key and the version check are nsh's (`nsh/updater`, configured by
// nsh.json's "updater"); this file adds what zycode needs around them:
// - a check at start and every 6 hours while "check for updates automatically" is on (default on);
// - nothing installs until the user asks for it;
// - before the files are replaced, zycode-daemon is stopped (its agent processes run from the
//   app's folder): an active turn or a pending approval stops the update unless the user chooses
//   to stop them.

import { batch, openUrl, signal, Storage } from "nsh";
import {
  type AppUpdate,
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  shellInfo,
  type UpdateProgress,
} from "nsh/updater";
import { currentLocaleTag, t } from "./i18n";

/** What `stopDaemonForUpdate` of `zycode-nshm` reports (Rust `zycode_client::StopOutcome`). */
export interface DaemonStopOutcome {
  was_running: boolean;
  drained: boolean;
  exited: boolean;
  active_turns: number;
  pending_approvals: number;
}

/** The parts of `nsh/updater` this module uses: the real module, or a test's stand-in. */
export interface UpdaterBackend {
  /** The installed app's version, `null` when this build cannot update (no "updater", a development run). */
  installedVersion(): string | null;
  check(): Promise<AppUpdate | null>;
  download(onProgress: (progress: UpdateProgress) => void): Promise<void>;
  /** Settles only on failure: on success the app quits and the new version starts. */
  installAndRestart(): Promise<void>;
  openDownloadPage(url: string): Promise<void>;
}

export const nshUpdaterBackend: UpdaterBackend = {
  installedVersion: () => shellInfo().version ?? null,
  check: () => checkForUpdate({ locale: currentLocaleTag() }),
  download: (onProgress) => downloadUpdate(onProgress),
  installAndRestart: () => installAndRestart(),
  openDownloadPage: async (url) => {
    await openUrl(url);
  },
};

export type UpdatePhase =
  /** This build cannot update itself. */
  | "unavailable"
  | "idle"
  | "checking"
  | "upToDate"
  | "available"
  | "downloading"
  | "ready"
  /** Stopping zycode-daemon before the files are replaced. */
  | "stopping"
  /** zycode-daemon has an active turn or a pending approval. */
  | "busy"
  | "installing"
  | "error";

export const AUTO_CHECK_KEY = "zycode.autoCheckUpdates";
export const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
/** The first automatic check waits for the start of the app (daemon connection, first paint). */
export const FIRST_CHECK_DELAY_MS = 15 * 1000;

export interface UpdaterOptions {
  backend?: UpdaterBackend;
  /** Stops zycode-daemon (see `DaemonStopOutcome`); `force` also stops active turns. */
  stopDaemon: (force: boolean) => Promise<DaemonStopOutcome>;
}

function message(err: unknown): string {
  if (err instanceof Error) return err.message;
  return String(err);
}

export function createUpdater(options: UpdaterOptions) {
  const backend = options.backend ?? nshUpdaterBackend;
  const installedVersion = backend.installedVersion();

  const phase = signal<UpdatePhase>(installedVersion ? "idle" : "unavailable");
  const update = signal<AppUpdate | null>(null);
  const progress = signal<UpdateProgress | null>(null);
  const error = signal<string | null>(null);
  const busyCounts = signal<{ turns: number; approvals: number } | null>(null);
  const autoCheck = signal(true);
  const lastChecked = signal<number | null>(null);
  /** The version the user put off with "Later": no banner for it until a manual check. */
  const dismissedVersion = signal<string | null>(null);

  let timer: ReturnType<typeof setTimeout> | null = null;
  // Promote an in-flight automatic check to manual when the user clicks "Check now" so errors or
  // previously dismissed updates are not silently swallowed.
  let manualCheckRequested = false;

  const canUpdate = () => installedVersion !== null;
  const working = () => {
    const p = phase();
    return p === "checking" || p === "downloading" || p === "stopping" || p === "installing";
  };

  const check = async (manual: boolean) => {
    if (!canUpdate()) return;
    if (phase() === "checking") {
      if (manual) manualCheckRequested = true;
      return;
    }
    if (working()) return;
    // A downloaded update stays ready; a new check would only find it again.
    if (phase() === "ready") return;
    manualCheckRequested = manual;
    batch(() => {
      phase.set("checking");
      error.set(null);
    });
    try {
      const found = await backend.check();
      const reportAsManual = manualCheckRequested;
      manualCheckRequested = false;
      batch(() => {
        lastChecked.set(Date.now());
        update.set(found);
        if (reportAsManual) dismissedVersion.set(null);
        phase.set(found ? "available" : "upToDate");
      });
    } catch (err) {
      const reportAsManual = manualCheckRequested;
      manualCheckRequested = false;
      batch(() => {
        lastChecked.set(Date.now());
        // A check the user did not ask for fails quietly: the next one tries again.
        if (reportAsManual) {
          error.set(message(err));
          phase.set("error");
        } else {
          phase.set(update() ? "available" : "idle");
        }
      });
    }
  };

  const schedule = (delay: number) => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    if (!canUpdate() || !autoCheck()) return;
    timer = setTimeout(() => {
      timer = null;
      void check(false).finally(() => schedule(CHECK_INTERVAL_MS));
    }, delay);
  };

  const setAutoCheck = (on: boolean) => {
    autoCheck.set(on);
    void Storage.setItem(AUTO_CHECK_KEY, on ? "true" : "false").catch(() => {});
    schedule(on ? FIRST_CHECK_DELAY_MS : 0);
  };

  /** Reads the saved preference and starts the automatic checks. */
  const start = async () => {
    try {
      const saved = await Storage.getItem(AUTO_CHECK_KEY);
      if (saved === "false") autoCheck.set(false);
    } catch {
      // No storage (a test host): keep the default.
    }
    schedule(FIRST_CHECK_DELAY_MS);
  };

  const stop = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };

  const download = async () => {
    const found = update();
    if (!found || working()) return;
    if (!found.canInstall) {
      await openDownloadPage();
      return;
    }
    batch(() => {
      phase.set("downloading");
      progress.set({ received: 0, total: null });
      error.set(null);
    });
    try {
      await backend.download((p) => progress.set(p));
      phase.set("ready");
    } catch (err) {
      batch(() => {
        error.set(message(err));
        phase.set("error");
      });
    }
  };

  /** Stops zycode-daemon, then replaces the app and restarts it. */
  const install = async (force = false) => {
    if (phase() !== "ready" && phase() !== "busy") return;
    batch(() => {
      phase.set("stopping");
      error.set(null);
    });
    let outcome: DaemonStopOutcome;
    try {
      outcome = await options.stopDaemon(force);
    } catch (err) {
      batch(() => {
        error.set(t("updates.errStopDaemon", { error: message(err) }));
        phase.set("error");
      });
      return;
    }
    if (!outcome.drained && outcome.was_running) {
      batch(() => {
        busyCounts.set({ turns: outcome.active_turns, approvals: outcome.pending_approvals });
        phase.set("busy");
      });
      return;
    }
    if (outcome.drained && !outcome.exited) {
      batch(() => {
        error.set(t("updates.errDaemonTimeout"));
        phase.set("error");
      });
      return;
    }
    phase.set("installing");
    try {
      await backend.installAndRestart();
      // It resolved without restarting: treat it as a failure.
      throw new Error(t("updates.errNotRestarted"));
    } catch (err) {
      batch(() => {
        error.set(t("updates.errNotInstalled", { error: message(err) }));
        phase.set("error");
      });
    }
  };

  const later = () => {
    const found = update();
    if (found) dismissedVersion.set(found.version);
    if (phase() === "busy") phase.set("ready");
  };

  const openDownloadPage = async () => {
    const url = update()?.url;
    if (!url) return;
    try {
      await backend.openDownloadPage(url);
    } catch (err) {
      error.set(message(err));
    }
  };

  /** Whether the banner shows: an update the user did not put off ("Later"), or one on its way
   * in. The settings page shows the update in every case. */
  const bannerVisible = () => {
    const p = phase();
    if (p === "downloading" || p === "stopping" || p === "busy" || p === "installing") return true;
    if (p === "available" || p === "ready" || p === "error") {
      const found = update();
      return found !== null && found.version !== dismissedVersion();
    }
    return false;
  };

  return {
    installedVersion,
    phase,
    update,
    progress,
    error,
    busyCounts,
    autoCheck,
    lastChecked,
    canUpdate,
    working,
    bannerVisible,
    start,
    stop,
    checkNow: () => check(true),
    checkInBackground: () => check(false),
    setAutoCheck,
    download,
    install,
    later,
    openDownloadPage,
  };
}

export type Updater = ReturnType<typeof createUpdater>;

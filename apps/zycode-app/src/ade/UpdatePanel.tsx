// The update banner (above the workspace) and the "Updates" card of Settings.
// The logic is in updater.ts; see docs/specs/2026-12-15-desktop-app-auto-update.md.

import { signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { Updater } from "./updater";

const PRIMARY_BTN =
  "min-h-7 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";
const SECONDARY_BTN =
  "min-h-7 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

function ActionButton(props: {
  testID: string;
  label: string;
  primary?: boolean;
  onPress: () => void;
}) {
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      class={props.primary ? PRIMARY_BTN : SECONDARY_BTN}
    >
      <Text
        class={
          props.primary
            ? "text-xs font-medium text-primary-foreground"
            : "text-xs font-medium text-foreground"
        }
      >
        {props.label}
      </Text>
    </Button>
  );
}

function percent(received: number, total?: number | null): string {
  if (!total || total <= 0) return "";
  return ` ${Math.min(100, Math.floor((received / total) * 100))}%`;
}

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

/** One line that says where the update is. */
export function updateStatusText(updater: Updater): string {
  const found = updater.update();
  const version = found?.version ?? "";
  switch (updater.phase()) {
    case "unavailable":
      return "This build cannot update itself. Download new versions from zycode.dev.";
    case "idle":
      return "No check yet.";
    case "checking":
      return "Checking for updates…";
    case "upToDate":
      return "zycode is up to date.";
    case "available":
      return found?.canInstall === false
        ? `zycode ${version} is available. This copy cannot replace itself: download it from the download page.`
        : `zycode ${version} is available.`;
    case "downloading": {
      const p = updater.progress();
      return `Downloading zycode ${version}…${p ? percent(p.received, p.total) : ""}`;
    }
    case "ready":
      return `zycode ${version} is ready. Restart zycode to update.`;
    case "stopping":
      return "Stopping zycode-daemon before the update…";
    case "busy": {
      const counts = updater.busyCounts();
      const detail = counts
        ? ` (${plural(counts.turns, "running turn")}, ${plural(counts.approvals, "pending approval")})`
        : "";
      return `An agent task is running or waits for approval${detail}. Update when it ends, or stop it now.`;
    }
    case "installing":
      return `Installing zycode ${version}. zycode restarts.`;
    case "error":
      return `The update failed: ${updater.error() ?? "unknown error"}`;
  }
}

/** The actions for the current phase; `confirmForce` is the two-step "stop tasks" button. */
function UpdateActions(props: { updater: Updater; idPrefix: string; withLater: boolean }) {
  const { updater, idPrefix } = props;
  const confirmForce = signal(false);
  const id = (name: string) => `${idPrefix}-${name}`;
  const found = () => updater.update();

  return (
    <View class="flex-row flex-wrap items-center gap-1.5">
      {updater.phase() === "available" && found()?.canInstall !== false ? (
        <ActionButton
          testID={id("download-btn")}
          label="Download"
          primary
          onPress={() => void updater.download()}
        />
      ) : null}
      {updater.phase() === "available" && found()?.canInstall === false ? (
        <ActionButton
          testID={id("open-page-btn")}
          label="Open download page"
          primary
          onPress={() => void updater.openDownloadPage()}
        />
      ) : null}
      {updater.phase() === "ready" ? (
        <ActionButton
          testID={id("install-btn")}
          label="Restart and update"
          primary
          onPress={() => void updater.install(false)}
        />
      ) : null}
      {updater.phase() === "busy" ? (
        <>
          <ActionButton
            testID={id("retry-btn")}
            label="Try again"
            primary
            onPress={() => {
              confirmForce.set(false);
              void updater.install(false);
            }}
          />
          <ActionButton
            testID={id("force-btn")}
            label={confirmForce() ? "Press again to stop the tasks" : "Stop tasks and update"}
            onPress={() => {
              if (!confirmForce()) {
                confirmForce.set(true);
                return;
              }
              confirmForce.set(false);
              void updater.install(true);
            }}
          />
        </>
      ) : null}
      {updater.phase() === "error" && found() ? (
        <>
          <ActionButton
            testID={id("check-again-btn")}
            label="Try again"
            primary
            onPress={() => void updater.checkNow()}
          />
          <ActionButton
            testID={id("open-page-btn")}
            label="Open download page"
            onPress={() => void updater.openDownloadPage()}
          />
        </>
      ) : null}
      {props.withLater &&
      (updater.phase() === "available" ||
        updater.phase() === "ready" ||
        updater.phase() === "busy" ||
        updater.phase() === "error") ? (
        <ActionButton testID={id("later-btn")} label="Later" onPress={() => updater.later()} />
      ) : null}
    </View>
  );
}

/** A strip above the workspace while an update is available or on its way in. */
export function UpdateBanner(props: { updater: Updater }) {
  const { updater } = props;
  const notes = () => updater.update()?.notes?.trim() ?? "";
  return (
    <>
      {updater.bannerVisible() ? (
        <View
          testID="update-banner"
          role="region"
          accessibilityLabel="App update"
          class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-secondary px-5 py-2"
        >
          <View class="flex-1 gap-0.5">
            <Text testID="update-banner-text" class="text-xs font-medium text-foreground">
              {updateStatusText(updater)}
            </Text>
            {notes() && updater.phase() === "available" ? (
              <Text class="text-xs text-muted-foreground">{notes().split("\n")[0]}</Text>
            ) : null}
          </View>
          <UpdateActions updater={updater} idPrefix="update-banner" withLater />
        </View>
      ) : null}
    </>
  );
}

/** The "Updates" card of Settings: the version, the automatic check, a manual check. */
export function UpdateSettingsCard(props: { updater: Updater }) {
  const { updater } = props;
  const lastChecked = () => {
    const at = updater.lastChecked();
    return at ? `Last check: ${new Date(at).toLocaleString()}` : "";
  };
  return (
    <View testID="settings-updates-card" class="rounded-xl border border-border bg-card p-4 gap-3">
      <View class="gap-0.5">
        <Text class="text-sm font-semibold text-foreground">Updates</Text>
        <Text class="text-xs text-muted-foreground">
          {updater.installedVersion
            ? `Installed version: ${updater.installedVersion}. A check sends one HTTPS request to dl.zycode.dev. An update installs only when you press "Restart and update".`
            : "Automatic updates are not available in this build."}
        </Text>
      </View>
      {updater.canUpdate() ? (
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="settings-updates-auto-btn"
            role="switch"
            selected={updater.autoCheck()}
            accessibilityLabel="Check for updates automatically"
            onPress={() => updater.setAutoCheck(!updater.autoCheck())}
            class={
              updater.autoCheck()
                ? "min-h-7 justify-center rounded-lg border border-primary/50 bg-secondary px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                : SECONDARY_BTN
            }
          >
            <Text class="text-xs font-medium text-foreground">
              {updater.autoCheck()
                ? "Check automatically: on"
                : "Check automatically: off"}
            </Text>
          </Button>
          <ActionButton
            testID="settings-updates-check-btn"
            label={updater.phase() === "checking" ? "Checking…" : "Check now"}
            onPress={() => void updater.checkNow()}
          />
        </View>
      ) : null}
      <Text testID="settings-updates-status" class="text-xs text-foreground">
        {updateStatusText(updater)}
      </Text>
      {lastChecked() ? (
        <Text class="text-xs text-muted-foreground">{lastChecked()}</Text>
      ) : null}
      <UpdateActions updater={updater} idPrefix="settings-updates" withLater={false} />
    </View>
  );
}

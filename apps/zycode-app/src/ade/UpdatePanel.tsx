// The update banner (above the workspace) and the "Updates" card of Settings.
// The logic is in updater.ts; see docs/specs/2026-12-15-desktop-app-auto-update.md.

import { signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import { AppTooltip } from "./tooltip";
import type { Updater } from "./updater";

const PRIMARY_BTN =
  "min-h-7 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";
const SECONDARY_BTN =
  "min-h-7 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

function ActionButton(props: {
  testID: string;
  label: string;
  icon?: IconName;
  primary?: boolean;
  onPress: () => void;
}) {
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      class={`flex-row items-center gap-1.5 ${props.primary ? PRIMARY_BTN : SECONDARY_BTN}`}
    >
      {props.icon ? (
        <AppIcon
          name={props.icon}
          size={12}
          class={props.primary ? "tint-primary-foreground" : "tint-foreground"}
        />
      ) : null}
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

/** One line that says where the update is. */
export function updateStatusText(updater: Updater): string {
  const found = updater.update();
  const version = found?.version ?? "";
  switch (updater.phase()) {
    case "unavailable":
      return t("updates.unavailable");
    case "idle":
      return t("updates.idle");
    case "checking":
      return t("updates.checking");
    case "upToDate":
      return t("updates.upToDate");
    case "available":
      return found?.canInstall === false
        ? t("updates.availableManual", { version })
        : t("updates.available", { version });
    case "downloading": {
      const p = updater.progress();
      return t("updates.downloading", {
        version,
        pct: p ? percent(p.received, p.total) : "",
      });
    }
    case "ready":
      return t("updates.ready", { version });
    case "stopping":
      return t("updates.stopping");
    case "busy": {
      const counts = updater.busyCounts();
      if (!counts) return t("updates.busyNoCounts");
      const turns = t(counts.turns === 1 ? "updates.turnOne" : "updates.turnOther", {
        count: counts.turns,
      });
      const approvals = t(
        counts.approvals === 1 ? "updates.approvalOne" : "updates.approvalOther",
        { count: counts.approvals },
      );
      return t("updates.busy", { turns, approvals });
    }
    case "installing":
      return t("updates.installing", { version });
    case "error":
      return t("updates.error", { error: updater.error() ?? t("updates.unknownError") });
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
          label={t("updates.download")}
          icon="download"
          primary
          onPress={() => void updater.download()}
        />
      ) : null}
      {updater.phase() === "available" && found()?.canInstall === false ? (
        <ActionButton
          testID={id("open-page-btn")}
          label={t("updates.openPage")}
          icon="external-link"
          primary
          onPress={() => void updater.openDownloadPage()}
        />
      ) : null}
      {updater.phase() === "ready" ? (
        <ActionButton
          testID={id("install-btn")}
          label={t("updates.installRestart")}
          icon="rotate-cw"
          primary
          onPress={() => void updater.install(false)}
        />
      ) : null}
      {updater.phase() === "busy" ? (
        <>
          <ActionButton
            testID={id("retry-btn")}
            label={t("common.tryAgain")}
            icon="refresh-cw"
            primary
            onPress={() => {
              confirmForce.set(false);
              void updater.install(false);
            }}
          />
          <ActionButton
            testID={id("force-btn")}
            label={confirmForce() ? t("updates.forceConfirm") : t("updates.forceStop")}
            icon="alert-triangle"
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
            label={t("common.tryAgain")}
            icon="refresh-cw"
            primary
            onPress={() => void updater.checkNow()}
          />
          <ActionButton
            testID={id("open-page-btn")}
            label={t("updates.openPage")}
            icon="external-link"
            onPress={() => void updater.openDownloadPage()}
          />
        </>
      ) : null}
      {props.withLater &&
      (updater.phase() === "available" ||
        updater.phase() === "ready" ||
        updater.phase() === "busy" ||
        updater.phase() === "error") ? (
        <Button
          testID={id("later-btn")}
          accessibilityLabel={t("common.later")}
          tooltip={<AppTooltip label={t("common.later")} placement="bottom" />}
          onPress={() => updater.later()}
          class="min-h-7 min-w-7 items-center justify-center rounded-lg border border-border bg-background px-1.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <AppIcon name="clock" size={12} class="tint-foreground" />
        </Button>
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
          accessibilityLabel={t("updates.bannerA11y")}
          class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border bg-secondary px-5 py-2"
        >
          <View class="flex-1 min-w-0 gap-0.5">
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
    return at
      ? t("updates.lastCheck", { time: new Date(at).toLocaleString(currentLocaleTag()) })
      : "";
  };
  return (
    <View testID="settings-updates-card" class="rounded-xl border border-border bg-card p-4 gap-3">
      <View class="gap-0.5">
        <Text class="text-sm font-semibold text-foreground">{t("updates.title")}</Text>
        <Text class="text-xs text-muted-foreground">
          {updater.installedVersion
            ? t("updates.installedLine", { version: updater.installedVersion })
            : t("updates.notAvailableShort")}
        </Text>
      </View>
      {updater.canUpdate() ? (
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="settings-updates-auto-btn"
            role="switch"
            selected={updater.autoCheck()}
            accessibilityLabel={t("updates.autoA11y")}
            onPress={() => updater.setAutoCheck(!updater.autoCheck())}
            class={
              updater.autoCheck()
                ? "min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg border border-primary/50 bg-secondary px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                : `flex-row items-center gap-1.5 ${SECONDARY_BTN}`
            }
          >
            <AppIcon name="refresh-cw" size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">
              {updater.autoCheck() ? t("updates.autoOn") : t("updates.autoOff")}
            </Text>
          </Button>
          <ActionButton
            testID="settings-updates-check-btn"
            label={updater.phase() === "checking" ? t("updates.checking") : t("updates.checkNow")}
            icon="refresh-cw"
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

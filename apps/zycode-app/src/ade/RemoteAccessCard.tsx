// The "Remote access" card of Settings: where the daemon listens for paired devices, a link to
// pair one, and the list with "Revoke". The logic is in remoteAccess.ts.

import { effect, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ThemedTextView as TextView } from "./ThemedTextView";
import { currentLocaleTag, t } from "./i18n";
import { AppIcon } from "./icons";
import { QrCode } from "./QrCode";
import type { RemoteAccess, RemoteNotice } from "./remoteAccess";
import type { RemoteDevice } from "./types";

/** How often the card asks the daemon while it is on the screen. */
const REFRESH_MS = 2000;

/** What the user writes into agent.toml. A file format, so it has no translation. */
const CONFIG_EXAMPLE = '```toml\n[daemon.remote]\nlisten = "100.64.0.10:47800"\n```';

const SECONDARY_BTN =
  "min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring";

function noticeText(notice: RemoteNotice): string {
  switch (notice.kind) {
    case "paired":
      return t("settings.remote.paired", { name: notice.name });
    case "revoked":
      return t("settings.remote.revoked", { name: notice.name });
    case "expired":
      return t("settings.remote.expired");
    case "error":
      return `⚠ ${notice.text}`;
  }
}

function deviceState(device: RemoteDevice): string {
  if (device.connected) return t("settings.remote.connected");
  if (device.last_seen_at_ms == null) return t("settings.remote.neverSeen");
  const time = new Date(device.last_seen_at_ms).toLocaleString(currentLocaleTag());
  return t("settings.remote.lastSeen", { time });
}

export function RemoteAccessCard(props: {
  remote: RemoteAccess;
  connected: () => boolean;
  copy: (text: string) => Promise<boolean>;
}) {
  const { remote } = props;
  /** The id of the device whose "Revoke" was pressed once. */
  const asked = signal<string | null>(null);
  const copied = signal(false);

  effect(() => {
    if (!props.connected()) return;
    void remote.refresh();
    const timer = setInterval(() => void remote.refresh(), REFRESH_MS);
    return () => clearInterval(timer);
  });

  /** The addresses that work: the port of this computer, and the relay. */
  const ways = () => [remote.shown()?.listen, remote.shown()?.relay].filter((way) => !!way);
  const states = () => {
    const shown = remote.shown();
    if (!props.connected() || !shown) return [t("settings.daemon.disconnected")];
    const { problem, relay_problem } = shown;
    const lines = [];
    if (ways().length > 0) lines.push(t("settings.remote.on", { address: ways().join(", ") }));
    if (problem) lines.push(t("settings.remote.problem", { reason: problem }));
    if (relay_problem) lines.push(t("settings.remote.relayProblem", { reason: relay_problem }));
    return lines.length > 0 ? lines : [t("settings.remote.off")];
  };
  const isOff = () => {
    const shown = remote.shown();
    if (!props.connected() || !shown) return false;
    return ways().length === 0 && !shown.problem && !shown.relay_problem;
  };
  const devices = () => (props.connected() ? (remote.shown()?.devices ?? []) : []);
  const link = () => (props.connected() ? remote.link() : null);
  const until = () =>
    new Date(link()?.expires_at_ms ?? 0).toLocaleTimeString(currentLocaleTag(), {
      hour: "2-digit",
      minute: "2-digit",
    });

  return (
    <View testID="settings-remote-card" class="rounded-xl border border-border bg-card p-4 gap-3">
      <View class="gap-0.5">
        <Text class="text-sm font-semibold text-foreground">{t("settings.remote.title")}</Text>
        <Text class="text-xs text-muted-foreground">{t("settings.remote.description")}</Text>
      </View>
      <Text testID="settings-remote-state" class="text-xs text-foreground">
        {states().join("\n")}
      </Text>
      {isOff() ? (
        <TextView
          markdown={CONFIG_EXAMPLE}
          selectable
          typography="compact"
          class="w-full min-w-0 text-foreground"
        />
      ) : null}
      {remote.notice() ? (
        <Text testID="settings-remote-notice" class="text-xs font-medium text-foreground">
          {noticeText(remote.notice()!)}
        </Text>
      ) : null}
      {link() ? (
        <View class="items-start gap-1.5 rounded-lg border border-border bg-background p-3">
          {link()!.qr ? (
            <QrCode
              testID="settings-remote-qr"
              rows={link()!.qr!}
              label={t("settings.remote.qrLabel")}
            />
          ) : null}
          <Text testID="settings-remote-link" class="font-mono text-xs text-foreground">
            {link()!.link}
          </Text>
          <Text testID="settings-remote-link-hint" class="text-xs text-warn">
            {t("settings.remote.linkHint", { time: until() })}
          </Text>
          <Button
            testID="settings-remote-copy-btn"
            onPress={() => void props.copy(link()?.link ?? "").then((ok) => copied.set(ok))}
            class={`self-start ${SECONDARY_BTN}`}
          >
            <AppIcon name={copied() ? "check" : "copy"} size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">
              {copied() ? t("common.copied") : t("settings.remote.copy")}
            </Text>
          </Button>
        </View>
      ) : null}
      {devices().map((device) => (
        <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
          <View class="flex-1 min-w-0 gap-0.5">
            <Text class="text-xs font-medium text-foreground">{device.name}</Text>
            <Text class="text-xs text-muted-foreground">{deviceState(device)}</Text>
          </View>
          <Button
            testID={`settings-remote-revoke-${device.id}`}
            onPress={() => {
              if (asked() !== device.id) {
                asked.set(device.id);
                return;
              }
              asked.set(null);
              void remote.revoke(device);
            }}
            class="shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="unplug" size={12} class="tint-destructive-foreground" />
            <Text class="text-xs font-medium text-destructive-foreground">
              {asked() === device.id
                ? t("settings.remote.revokeConfirm")
                : t("settings.remote.revoke")}
            </Text>
          </Button>
        </View>
      ))}
      {props.connected() && remote.shown() && devices().length === 0 ? (
        <Text class="text-xs text-muted-foreground">{t("settings.remote.none")}</Text>
      ) : null}
      <Button
        testID="settings-remote-pair-btn"
        disabled={!props.connected() || ways().length === 0}
        onPress={() => {
          copied.set(false);
          void remote.pair();
        }}
        class={`self-start ${SECONDARY_BTN}`}
      >
        <AppIcon name="plug" size={12} class="tint-foreground" />
        <Text class="text-xs font-medium text-foreground">{t("settings.remote.pair")}</Text>
      </Button>
    </View>
  );
}

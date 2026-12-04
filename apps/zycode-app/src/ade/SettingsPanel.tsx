import { colorScheme, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import type { AdeStore, ColorSchemePref } from "./store";

export function SettingsPanel(props: { store: AdeStore }) {
  const { store } = props;
  const selectedIde = signal<"code" | "cursor" | "zed">("code");
  const rawConfigOpen = signal(false);
  const activityOpen = signal(false);

  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();
  const status = () => store.daemonStatus();

  const appearanceOptions = (): { id: ColorSchemePref; label: string }[] => {
    const resolved = colorScheme() === "dark" ? "Dark" : "Light";
    return [
      { id: "system", label: `System (${resolved})` },
      { id: "light", label: "Light" },
      { id: "dark", label: "Dark" },
    ];
  };

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-5 gap-4">
      <View class="w-full max-w-3xl self-center gap-4">
        {/* Appearance (Light / Dark / Follow System) */}
        <View
          testID="settings-appearance-card"
          class="rounded-xl border border-border bg-card p-4 gap-3"
        >
          <View class="gap-0.5">
            <Text class="text-sm font-semibold text-foreground">Appearance</Text>
            <Text class="text-xs text-muted-foreground">
              Follows your OS light or dark preference by default using zycode's Paper & Ink palette.
            </Text>
          </View>
          <View
            role="radiogroup"
            class="self-start flex-row gap-1 rounded-lg border border-border bg-background p-1"
          >
            {appearanceOptions().map((opt) => {
              const active = () => store.colorSchemePref() === opt.id;
              return (
                <Button
                  testID={`settings-theme-${opt.id}`}
                  role="radio"
                  selected={active()}
                  accessibilityLabel={`Appearance: ${opt.label}`}
                  onPress={() => store.setAppearance(opt.id)}
                  class={
                    active()
                      ? "min-h-7 items-center justify-center rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-7 items-center justify-center rounded-md bg-transparent px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <Text
                    class={
                      active()
                        ? "text-xs font-medium text-primary-foreground"
                        : "text-xs text-foreground"
                    }
                  >
                    {opt.label}
                  </Text>
                </Button>
              );
            })}
          </View>
        </View>

        {/* Agent Config & Skills Summary */}
        <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground">
              Model Configuration & Skills
            </Text>
            <Button
              testID="settings-open-setup-btn"
              onPress={() => {
                store.setupWizardDismissed.set(false);
                store.setupWizardOpen.set(true);
                store.activeTab.set("chat");
              }}
              class="min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {cfg()?.has_model ? "Edit Model Setup" : "Open Setup Wizard"}
              </Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            {cfg()
              ? `agent.toml=${cfg()!.config_exists ? "present" : "missing"} | model=${cfg()!.has_model ? `${cfg()!.provider}/${cfg()!.model_id}` : "not set"} | api_key=${cfg()!.has_api_key ? "configured" : "missing"} | trusted_projects=${cfg()!.trusted_project_count} | skills=${cfg()!.skills_count}`
              : "No config summary loaded."}
          </Text>
          {cfg() && cfg()!.settings.length > 0 ? (
            <Collapsible
              open={rawConfigOpen()}
              reveal
              class="gap-1.5 pt-1"
              content={
                <View class="rounded-lg border border-border bg-background p-3 gap-0.5">
                  {cfg()!.settings.slice(0, 12).map(([k, v]) => (
                    <Text class="text-xs text-muted-foreground">{`${k} = ${v}`}</Text>
                  ))}
                </View>
              }
            >
              <View
                role="button"
                accessibilityLabel="Toggle agent.toml entries"
                accessibilityState={{ expanded: rawConfigOpen() }}
                onPress={() => rawConfigOpen.update((v) => !v)}
                class="self-start rounded-md bg-transparent px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-muted-foreground">
                  {`${rawConfigOpen() ? "▾" : "▸"} agent.toml entries (${cfg()!.settings.length})`}
                </Text>
              </View>
            </Collapsible>
          ) : null}
        </View>

        {/* Project Trust Management */}
        <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
          <View class="gap-0.5">
            <Text class="text-sm font-semibold text-foreground">Project Trust Management</Text>
            <Text class="text-xs text-muted-foreground">
              Untrusted repositories stay fail-closed with zero git subprocesses until explicitly trusted.
            </Text>
          </View>
          {store.workspaces().length === 0 ? (
            <Text class="text-xs text-muted-foreground">
              Register a workspace in the sidebar to manage its trust policy.
            </Text>
          ) : (
            store.workspaces().map((ws) => (
              <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
                <View class="flex-1 gap-0.5">
                  <Text class="text-xs font-medium text-foreground">{ws.path}</Text>
                  <Text class={ws.trusted ? "text-xs text-ok" : "text-xs text-warn"}>
                    {ws.trusted ? "✓ Trusted (git/worktree allowed)" : "⚠ Untrusted (fail-closed)"}
                  </Text>
                </View>
                <Button
                  testID={ws.trusted ? "settings-revoke-trust-btn" : "settings-grant-trust-btn"}
                  onPress={() => void store.setWorkspaceTrust(ws.path, !ws.trusted)}
                  class={
                    ws.trusted
                      ? "min-h-8 justify-center rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <Text
                    class={
                      ws.trusted
                        ? "text-xs font-medium text-destructive-foreground"
                        : "text-xs font-medium text-primary-foreground"
                    }
                  >
                    {ws.trusted ? "Revoke Trust" : "Grant Trust"}
                  </Text>
                </Button>
              </View>
            ))
          )}
        </View>

        {/* Daemon Lifecycle Controls */}
        <View class="rounded-xl border border-border bg-card p-4 gap-3">
          <View class="gap-0.5">
            <Text class="text-sm font-semibold text-foreground">Daemon & Window Lifecycle</Text>
            <Text testID="settings-daemon-status" class="text-xs text-muted-foreground">
              {status()
                ? `pid=${status()!.pid} | clients=${status()!.attached_clients} | sessions=${status()!.session_count} | active_turns=${status()!.active_turns} | pending_approvals=${status()!.pending_approvals}`
                : "Daemon disconnected."}
            </Text>
          </View>
          <View class="flex-row flex-wrap gap-2">
            <Button
              testID="settings-refresh-status-btn"
              onPress={() => void store.refreshDaemonStatus()}
              class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-foreground">Refresh Status</Text>
            </Button>
            <Button
              testID="settings-drain-btn"
              onPress={() => void store.drainAndRestartDaemon(false)}
              class="min-h-8 justify-center rounded-lg bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-secondary-foreground">
                Drain & Stop (Safe)
              </Text>
            </Button>
            <Button
              testID="settings-force-drain-btn"
              onPress={() => void store.drainAndRestartDaemon(true)}
              class="min-h-8 justify-center rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-destructive-foreground">Force Drain</Text>
            </Button>
            <Button
              testID="settings-tray-toggle-btn"
              selected={store.minimizeToTray()}
              onPress={() => store.minimizeToTray.update((v) => !v)}
              class={
                store.minimizeToTray()
                  ? "min-h-8 justify-center rounded-lg border border-primary/50 bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              }
            >
              <Text class="text-xs font-medium text-foreground">
                {store.minimizeToTray()
                  ? "Window Close: Hide to Tray"
                  : "Window Close: Quit & Stop Daemon"}
              </Text>
            </Button>
          </View>
        </View>

        {/* Configuration Home Directory Card */}
        <View
          testID="settings-home-card"
          class="rounded-xl border border-border bg-card p-4 gap-2"
        >
          <Text class="text-sm font-semibold text-foreground">Configuration Home</Text>
          <Text testID="settings-home-path" class="text-xs font-medium text-foreground">
            {home()
              ? `home=${home()!.read_path} (source=${home()!.source})`
              : "Unresolved"}
          </Text>
          {home() ? (
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">
                {`IPC endpoint: ${home()!.daemon_endpoint}`}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {`Trust store: ${home()!.trust_store_path}`}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {`Daemon binary: ${home()!.daemon_binary ?? "not found on PATH / bundle"}`}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {`Agent binary: ${home()!.agent_binary ?? "fallback: python -m pi_agent_cli"}`}
              </Text>
              {home()!.legacy_exists ? (
                <View class="gap-2 pt-2">
                  <Text class="text-xs text-warn">
                    {home()!.dual_home_notice
                      ? `⚠ Dual-home notice: both ~/.zycode and ${home()!.legacy_path} exist.`
                      : `⚠ Legacy home detected at ${home()!.legacy_path} (${home()!.legacy_config_exists ? "has agent.toml" : "no agent.toml"}).`}
                  </Text>
                  <View class="flex-row flex-wrap gap-2">
                    <Button
                      testID="settings-migrate-home-btn"
                      onPress={() => void store.migrateLegacyHome(false)}
                      class="min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-primary-foreground">
                        Migrate ~/.pi-python → ~/.zycode
                      </Text>
                    </Button>
                  </View>
                </View>
              ) : null}
              {store.setupMessage() ? (
                <Text testID="settings-setup-msg" class="text-xs font-medium text-ok">
                  {`✓ ${store.setupMessage()}`}
                </Text>
              ) : null}
              {store.setupError() ? (
                <Text testID="settings-setup-err" class="text-xs font-medium text-destructive">
                  {`⚠ ${store.setupError()}`}
                </Text>
              ) : null}
            </View>
          ) : null}
        </View>

        {/* External IDE Handoff */}
        <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
          <Text class="text-sm font-semibold text-foreground">External IDE Handoff</Text>
          <View class="flex-row flex-wrap gap-2">
            {(["code", "cursor", "zed"] as const).map((ide) => (
              <Button
                selected={selectedIde() === ide}
                onPress={() => selectedIde.set(ide)}
                class={
                  selectedIde() === ide
                    ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <Text
                  class={
                    selectedIde() === ide
                      ? "text-xs font-medium text-primary-foreground"
                      : "text-xs text-foreground"
                  }
                >
                  {ide}
                </Text>
              </Button>
            ))}
            <Button
              testID="settings-handoff-launch-btn"
              onPress={() => store.openActiveWorkspaceInIde(selectedIde())}
              class="min-h-8 justify-center rounded-lg bg-secondary px-3.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-secondary-foreground">
                Open Active Workspace
              </Text>
            </Button>
          </View>
          {store.handoffMessage() ? (
            <Text testID="settings-handoff-msg" class="text-xs text-muted-foreground">
              {store.handoffMessage()}
            </Text>
          ) : null}
        </View>

        {/* Collapsible Activity Log */}
        {store.activityLog().length > 0 ? (
          <View class="rounded-xl border border-border bg-card p-3.5">
            <Collapsible
              open={activityOpen()}
              reveal
              class="gap-2"
              content={
                <View class="rounded-lg border border-border bg-background p-3 gap-1">
                  {store.activityLog().map((line) => (
                    <Text class="text-xs text-muted-foreground">{line}</Text>
                  ))}
                </View>
              }
            >
              <View
                role="button"
                accessibilityLabel="Toggle recent daemon activity log"
                accessibilityState={{ expanded: activityOpen() }}
                onPress={() => activityOpen.update((v) => !v)}
                class="flex-row items-center justify-between rounded bg-transparent px-1 py-0.5 hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-semibold text-foreground">
                  {`${activityOpen() ? "▾" : "▸"} Recent Activity (${store.activityLog().length})`}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {activityOpen() ? "Hide" : "Show"}
                </Text>
              </View>
            </Collapsible>
          </View>
        ) : null}
      </View>
    </Scroll>
  );
}

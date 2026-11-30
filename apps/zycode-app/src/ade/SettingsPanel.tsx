import { Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { AdeStore } from "./store";

export function SettingsPanel(props: { store: AdeStore }) {
  const { store } = props;
  const selectedIde = signal<"code" | "cursor" | "zed">("code");
  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();
  const status = () => store.daemonStatus();

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-4 gap-4">
      {/* RM-7 Home Directory Card */}
      <View
        testID="settings-home-card"
        class="rounded-md border border-border bg-card p-3.5 gap-1.5"
      >
        <Text class="text-sm font-semibold text-foreground">
          Configuration Home (RM-7 Single Source of Truth)
        </Text>
        <Text testID="settings-home-path" class="text-xs text-foreground">
          {home()
            ? `home=${home()!.read_path} (source=${home()!.source})`
            : "Unresolved"}
        </Text>
        {home() ? (
          <>
            <Text class="text-xs text-muted-foreground">
              {`IPC endpoint: ${home()!.daemon_endpoint}`}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Trust store: ${home()!.trust_store_path}`}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Daemon binary: ${home()!.daemon_binary ?? "not found on PATH / crates/target"}`}
            </Text>
            {home()!.dual_home_notice ? (
              <Text class="text-xs text-destructive">
                Dual-home notice: both ~/.zycode and ~/.pi-python exist. Run `zycode migrate-home` to unify.
              </Text>
            ) : null}
          </>
        ) : null}
      </View>

      {/* Agent Config & Skills Summary */}
      <View class="rounded-md border border-border bg-card p-3.5 gap-1.5">
        <Text class="text-sm font-semibold text-foreground">Agent Config, Skills & Trust Store</Text>
        <Text class="text-xs text-muted-foreground">
          {cfg()
            ? `agent.toml=${cfg()!.config_exists ? "present" : "missing"} | trusted_projects=${cfg()!.trusted_project_count} | skills=${cfg()!.skills_count}`
            : "No config summary loaded."}
        </Text>
        {cfg() && cfg()!.settings.length > 0 ? (
          <View class="gap-0.5 pt-1">
            {cfg()!.settings.slice(0, 12).map(([k, v]) => (
              <Text class="text-xs text-muted-foreground">{`${k} = ${v}`}</Text>
            ))}
          </View>
        ) : null}
      </View>

      {/* RM-3 Project Trust Management */}
      <View class="rounded-md border border-border bg-card p-3.5 gap-2">
        <Text class="text-sm font-semibold text-foreground">Project Trust Management (RM-3)</Text>
        {store.workspaces().length === 0 ? (
          <Text class="text-xs text-muted-foreground">
            Register a workspace in the sidebar to manage its trust policy.
          </Text>
        ) : (
          store.workspaces().map((ws) => (
            <View class="flex-row items-center justify-between gap-2 rounded border border-border bg-background px-2.5 py-2">
              <View class="flex-1 gap-0.5">
                <Text class="text-xs font-medium text-foreground">{ws.path}</Text>
                <Text class="text-xs text-muted-foreground">
                  {ws.trusted ? "Trusted (git/worktree allowed)" : "Untrusted (fail-closed)"}
                </Text>
              </View>
              <Button
                testID={ws.trusted ? "settings-revoke-trust-btn" : "settings-grant-trust-btn"}
                onPress={() => void store.setWorkspaceTrust(ws.path, !ws.trusted)}
                class={
                  ws.trusted
                    ? "rounded bg-destructive px-2.5 py-1.5"
                    : "rounded bg-primary px-2.5 py-1.5"
                }
              >
                <Text
                  class={
                    ws.trusted
                      ? "text-xs text-white"
                      : "text-xs text-primary-foreground"
                  }
                >
                  {ws.trusted ? "Revoke Trust" : "Grant Trust"}
                </Text>
              </Button>
            </View>
          ))
        )}
      </View>

      {/* External IDE Handoff */}
      <View class="rounded-md border border-border bg-card p-3.5 gap-2">
        <Text class="text-sm font-semibold text-foreground">External IDE Handoff</Text>
        <View class="flex-row flex-wrap gap-2">
          {(["code", "cursor", "zed"] as const).map((ide) => (
            <Button
              onPress={() => selectedIde.set(ide)}
              class={
                selectedIde() === ide
                  ? "rounded bg-primary px-2.5 py-1.5"
                  : "rounded border border-border bg-background px-2.5 py-1.5"
              }
            >
              <Text
                class={
                  selectedIde() === ide
                    ? "text-xs text-primary-foreground"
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
            class="rounded bg-secondary px-3 py-1.5"
          >
            <Text class="text-xs text-secondary-foreground">Open Active Workspace</Text>
          </Button>
        </View>
        {store.handoffMessage() ? (
          <Text testID="settings-handoff-msg" class="text-xs text-muted-foreground">
            {store.handoffMessage()}
          </Text>
        ) : null}
      </View>

      {/* RM-2 Daemon Lifecycle Controls */}
      <View class="rounded-md border border-border bg-card p-3.5 gap-2">
        <Text class="text-sm font-semibold text-foreground">Daemon Lifecycle (RM-2)</Text>
        <Text testID="settings-daemon-status" class="text-xs text-muted-foreground">
          {status()
            ? `pid=${status()!.pid} | clients=${status()!.attached_clients} | sessions=${status()!.session_count} | active_turns=${status()!.active_turns} | pending_approvals=${status()!.pending_approvals}`
            : "Daemon disconnected."}
        </Text>
        <View class="flex-row flex-wrap gap-2">
          <Button
            testID="settings-refresh-status-btn"
            onPress={() => void store.refreshDaemonStatus()}
            class="rounded border border-border bg-background px-3 py-1.5"
          >
            <Text class="text-xs text-foreground">Refresh Status</Text>
          </Button>
          <Button
            testID="settings-drain-btn"
            onPress={() => void store.drainAndRestartDaemon(false)}
            class="rounded bg-secondary px-3 py-1.5"
          >
            <Text class="text-xs text-secondary-foreground">Drain & Stop (Safe)</Text>
          </Button>
          <Button
            testID="settings-force-drain-btn"
            onPress={() => void store.drainAndRestartDaemon(true)}
            class="rounded bg-destructive px-3 py-1.5"
          >
            <Text class="text-xs text-white">Force Drain</Text>
          </Button>
        </View>
      </View>

      {/* Activity Log */}
      {store.activityLog().length > 0 ? (
        <View class="rounded-md border border-border bg-card p-3 gap-1">
          <Text class="text-xs font-semibold text-foreground">Recent Activity</Text>
          {store.activityLog().map((line) => (
            <Text class="text-xs text-muted-foreground">{line}</Text>
          ))}
        </View>
      ) : null}
    </Scroll>
  );
}

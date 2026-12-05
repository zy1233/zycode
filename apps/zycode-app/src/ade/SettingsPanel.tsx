import { colorScheme, effect, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input } from "nsh/base";
import type { AdeStore, ColorSchemePref } from "./store";
import type {
  ComputerUseConfig,
  ComputerUseExposure,
  ComputerUsePermissionMode,
} from "./types";

const DEFAULT_COMPUTER_USE_CONFIG: ComputerUseConfig = {
  enabled: false,
  command: "",
  socket: "",
  direct: false,
  permission_mode: "standard",
  capability_manifest: "",
  approve_capability_manifest: false,
  text_only: null,
  overlay: null,
  native_wayland: false,
  telemetry: false,
  exposure: "curated",
  startup_timeout_seconds: 30,
  call_timeout_seconds: 60,
  max_screenshots_in_context: 4,
  save_screenshots: false,
};

function isAbsoluteOrTildePath(raw: string): boolean {
  return /^(~(?:[\\/].*)?|\/.*|[A-Za-z]:[\\/].*)$/.test(raw);
}

export function SettingsPanel(props: { store: AdeStore }) {
  const { store } = props;
  const selectedIde = signal<"code" | "cursor" | "zed">("code");
  const rawConfigOpen = signal(false);
  const activityOpen = signal(false);

  const initialCu = store.configSummary()?.computer_use ?? DEFAULT_COMPUTER_USE_CONFIG;
  const cuEnabled = signal(initialCu.enabled);
  const cuCommand = signal(initialCu.command);
  const cuSocket = signal(initialCu.socket);
  const cuDirect = signal(initialCu.direct);
  const cuPermissionMode = signal<ComputerUsePermissionMode>(initialCu.permission_mode);
  const cuManifest = signal(initialCu.capability_manifest);
  const cuApproveManifest = signal(initialCu.approve_capability_manifest);
  const cuTextOnly = signal<boolean | null>(initialCu.text_only);
  const cuOverlay = signal<boolean | null>(initialCu.overlay);
  const cuNativeWayland = signal(initialCu.native_wayland);
  const cuTelemetry = signal(initialCu.telemetry);
  const cuExposure = signal<ComputerUseExposure>(initialCu.exposure);
  const cuStartupTimeout = signal(String(initialCu.startup_timeout_seconds));
  const cuCallTimeout = signal(String(initialCu.call_timeout_seconds));
  const cuMaxScreenshots = signal(String(initialCu.max_screenshots_in_context));
  const cuSaveScreenshots = signal(initialCu.save_screenshots);
  const cuAdvancedOpen = signal(false);
  const cuSaving = signal(false);
  const cuValidationError = signal<string | null>(null);

  const syncComputerUseForm = (cu: ComputerUseConfig) => {
    cuEnabled.set(cu.enabled);
    cuCommand.set(cu.command);
    cuSocket.set(cu.socket);
    cuDirect.set(cu.direct);
    cuPermissionMode.set(cu.permission_mode);
    cuManifest.set(cu.capability_manifest);
    cuApproveManifest.set(cu.approve_capability_manifest);
    cuTextOnly.set(cu.text_only);
    cuOverlay.set(cu.overlay);
    cuNativeWayland.set(cu.native_wayland);
    cuTelemetry.set(cu.telemetry);
    cuExposure.set(cu.exposure);
    cuStartupTimeout.set(String(cu.startup_timeout_seconds));
    cuCallTimeout.set(String(cu.call_timeout_seconds));
    cuMaxScreenshots.set(String(cu.max_screenshots_in_context));
    cuSaveScreenshots.set(cu.save_screenshots);
    cuValidationError.set(null);
  };

  let lastSyncedCuKey = store.configSummary()
    ? `${store.configSummary()!.config_path}:${JSON.stringify(initialCu)}`
    : "";

  effect(() => {
    const summary = store.configSummary();
    if (!summary) return;
    const key = `${summary.config_path}:${JSON.stringify(summary.computer_use)}`;
    if (key === lastSyncedCuKey) return;
    lastSyncedCuKey = key;
    syncComputerUseForm(summary.computer_use);
  });

  const handleSaveComputerUse = async () => {
    if (cuSaving()) return;
    cuValidationError.set(null);
    store.computerUseMessage.set(null);

    const socket = cuSocket().trim();
    const manifest = cuManifest().trim();
    if (socket && cuDirect()) {
      cuValidationError.set("socket and direct cannot both be enabled (--socket and --direct are mutually exclusive).");
      return;
    }
    if (manifest && !isAbsoluteOrTildePath(manifest)) {
      cuValidationError.set("capability_manifest must be an absolute or ~/ path.");
      return;
    }
    if (cuPermissionMode() === "bounded") {
      if (socket) {
        cuValidationError.set(
          "permission_mode = 'bounded' cannot be enforced with socket (--socket connects to an external daemon that ignores child env vars).",
        );
        return;
      }
      if (!manifest || !cuApproveManifest()) {
        cuValidationError.set(
          "permission_mode = 'bounded' requires both an approved capability_manifest path and Approve Capability Manifest enabled.",
        );
        return;
      }
    }

    const startupTimeout = Number(cuStartupTimeout().trim());
    if (!cuStartupTimeout().trim() || !Number.isFinite(startupTimeout) || startupTimeout < 1 || startupTimeout > 300) {
      cuValidationError.set("Startup timeout must be a number between 1 and 300 seconds.");
      return;
    }
    const callTimeout = Number(cuCallTimeout().trim());
    if (!cuCallTimeout().trim() || !Number.isFinite(callTimeout) || callTimeout < 1 || callTimeout > 600) {
      cuValidationError.set("Call timeout must be a number between 1 and 600 seconds.");
      return;
    }
    const shotsRaw = cuMaxScreenshots().trim();
    const maxShots = Number(shotsRaw);
    if (!/^\d+$/.test(shotsRaw) || !Number.isInteger(maxShots) || maxShots < 0 || maxShots > 50) {
      cuValidationError.set("Screenshots in context must be an integer from 0 to 50.");
      return;
    }

    cuSaving.set(true);
    try {
      await store.saveComputerUseConfig({
        enabled: cuEnabled(),
        command: cuCommand().trim(),
        socket,
        direct: cuDirect(),
        permission_mode: cuPermissionMode(),
        capability_manifest: manifest,
        approve_capability_manifest: cuApproveManifest(),
        text_only: cuTextOnly(),
        overlay: cuOverlay(),
        native_wayland: cuNativeWayland(),
        telemetry: cuTelemetry(),
        exposure: cuExposure(),
        startup_timeout_seconds: startupTimeout,
        call_timeout_seconds: callTimeout,
        max_screenshots_in_context: maxShots,
        save_screenshots: cuSaveScreenshots(),
      });
    } finally {
      cuSaving.set(false);
    }
  };

  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();
  const status = () => store.daemonStatus();
  const cuErr = () => cuValidationError() ?? store.computerUseError();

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

        {/* Computer Use (cua-driver) */}
        <View
          testID="settings-computer-use-card"
          class="rounded-xl border border-border bg-card p-4 gap-3"
        >
          <View class="flex-row flex-wrap items-start justify-between gap-2">
            <View class="flex-1 gap-0.5">
              <Text class="text-sm font-semibold text-foreground">Computer Use (cua-driver)</Text>
              <Text class="text-xs text-muted-foreground">
                Background desktop automation via cua-driver (pi-computer-use-py). Stored in home agent.toml only and disabled by default. Observation tools send screenshots to your model provider without prompting in ask mode; session JSONL and ACP updates replace screenshots with placeholders.
              </Text>
              <Text class="text-xs text-muted-foreground">
                {`cua-driver: ${cfg()?.cua_driver_binary ?? "not found on PATH"}`}
              </Text>
            </View>
            <Button
              testID="settings-cu-enabled-btn"
              selected={cuEnabled()}
              onPress={() => cuEnabled.update((v) => !v)}
              class={
                cuEnabled()
                  ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              }
            >
              <Text
                class={
                  cuEnabled()
                    ? "text-xs font-medium text-primary-foreground"
                    : "text-xs font-medium text-foreground"
                }
              >
                {cuEnabled() ? "Enabled (requires agent session restart to apply)" : "Disabled (default)"}
              </Text>
            </Button>
          </View>

          <View class="flex-row flex-wrap gap-6">
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">Permission Mode</Text>
              <View class="flex-row gap-1.5">
                {(["standard", "bounded"] as const).map((mode) => (
                  <Button
                    testID={`settings-cu-perm-${mode}`}
                    selected={cuPermissionMode() === mode}
                    onPress={() => cuPermissionMode.set(mode)}
                    class={
                      cuPermissionMode() === mode
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        cuPermissionMode() === mode
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {mode}
                    </Text>
                  </Button>
                ))}
              </View>
            </View>

            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">Tool Exposure</Text>
              <View class="flex-row gap-1.5">
                {(["curated", "deferred", "all"] as const).map((exp) => (
                  <Button
                    testID={`settings-cu-exp-${exp}`}
                    selected={cuExposure() === exp}
                    onPress={() => cuExposure.set(exp)}
                    class={
                      cuExposure() === exp
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        cuExposure() === exp
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {exp}
                    </Text>
                  </Button>
                ))}
              </View>
            </View>
          </View>

          <View class="flex-row flex-wrap items-end gap-4">
            <View class="gap-1">
              <Text class="text-xs font-medium text-foreground">Screenshots in Context (0–50)</Text>
              <Input
                testID="settings-cu-max-shots-input"
                accessibilityLabel="Screenshots in context"
                value={cuMaxScreenshots()}
                placeholder="4"
                onChange={({ value }) => cuMaxScreenshots.set(value)}
                class="w-28 rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
              />
            </View>

            <Button
              testID="settings-cu-save-shots-btn"
              selected={cuSaveScreenshots()}
              onPress={() => cuSaveScreenshots.update((v) => !v)}
              class={
                cuSaveScreenshots()
                  ? "min-h-8 justify-center rounded-lg border border-primary/50 bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              }
            >
              <Text class="text-xs font-medium text-foreground">
                {cuSaveScreenshots()
                  ? "✓ Save PNG Copies to Cache (0600)"
                  : "Save PNG Copies to Cache: Off"}
              </Text>
            </Button>
          </View>

          {cuPermissionMode() === "bounded" ? (
            <View class="rounded-lg border border-border bg-background p-3 gap-2">
              <Text class="text-xs text-muted-foreground">
                Bounded mode only takes effect when cua-driver mcp owns its runtime (cannot be used with Daemon Socket). On macOS, enable macOS Direct (--direct) under Advanced; direct mode requires Accessibility and Screen Recording permissions on the host process instead of CuaDriver.app.
              </Text>
              <View class="gap-1">
                <Text class="text-xs font-medium text-foreground">
                  Capability Manifest Path (required for bounded mode)
                </Text>
                <Input
                  testID="settings-cu-manifest-input"
                  accessibilityLabel="Capability manifest path"
                  value={cuManifest()}
                  placeholder="~/.zycode/cua-manifest.yaml"
                  onChange={({ value }) => cuManifest.set(value)}
                  class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                />
              </View>
              <Button
                testID="settings-cu-approve-manifest-btn"
                selected={cuApproveManifest()}
                onPress={() => cuApproveManifest.update((v) => !v)}
                class={
                  cuApproveManifest()
                    ? "self-start min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "self-start min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <Text
                  class={
                    cuApproveManifest()
                      ? "text-xs font-medium text-primary-foreground"
                      : "text-xs text-foreground"
                  }
                >
                  {cuApproveManifest()
                    ? "✓ Capability Manifest Approved"
                    : "Approve Capability Manifest: Off"}
                </Text>
              </Button>
            </View>
          ) : null}

          <Collapsible
            open={cuAdvancedOpen()}
            reveal
            class="gap-2.5"
            content={
              <View class="rounded-lg border border-border bg-background p-3 gap-3">
                <View class="flex-row flex-wrap gap-3">
                  <View class="flex-1 gap-1">
                    <Text class="text-xs font-medium text-foreground">Driver Command (optional)</Text>
                    <Input
                      testID="settings-cu-command-input"
                      accessibilityLabel="cua-driver command path"
                      value={cuCommand()}
                      placeholder="cua-driver (or /abs/path)"
                      onChange={({ value }) => cuCommand.set(value)}
                      class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>
                  <View class="flex-1 gap-1">
                    <Text class="text-xs font-medium text-foreground">Daemon Socket (optional)</Text>
                    <Input
                      testID="settings-cu-socket-input"
                      accessibilityLabel="cua-driver socket path"
                      value={cuSocket()}
                      placeholder="/tmp/cua-driver.sock"
                      onChange={({ value }) => cuSocket.set(value)}
                      class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>
                </View>

                {cuPermissionMode() !== "bounded" ? (
                  <View class="gap-2">
                    <View class="gap-1">
                      <Text class="text-xs font-medium text-foreground">
                        Capability Manifest Path (optional extra ceiling)
                      </Text>
                      <Input
                        testID="settings-cu-manifest-input"
                        accessibilityLabel="Capability manifest path"
                        value={cuManifest()}
                        placeholder="~/.zycode/cua-manifest.yaml"
                        onChange={({ value }) => cuManifest.set(value)}
                        class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                      />
                    </View>
                    <Button
                      testID="settings-cu-approve-manifest-btn"
                      selected={cuApproveManifest()}
                      onPress={() => cuApproveManifest.update((v) => !v)}
                      class={
                        cuApproveManifest()
                          ? "self-start min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          : "self-start min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <Text
                        class={
                          cuApproveManifest()
                            ? "text-xs font-medium text-primary-foreground"
                            : "text-xs text-foreground"
                        }
                      >
                        {cuApproveManifest()
                          ? "✓ Capability Manifest Approved"
                          : "Approve Capability Manifest: Off"}
                      </Text>
                    </Button>
                  </View>
                ) : null}

                <View class="flex-row flex-wrap gap-6">
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-foreground">Text-Only Mode (--text-only)</Text>
                    <View class="flex-row gap-1.5">
                      {(
                        [
                          { id: "auto", val: null, label: "Auto" },
                          { id: "on", val: true, label: "Text-Only" },
                          { id: "off", val: false, label: "Allow Images" },
                        ] as const
                      ).map((opt) => (
                        <Button
                          testID={`settings-cu-text-only-${opt.id}`}
                          selected={cuTextOnly() === opt.val}
                          onPress={() => cuTextOnly.set(opt.val)}
                          class={
                            cuTextOnly() === opt.val
                              ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                              : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          }
                        >
                          <Text
                            class={
                              cuTextOnly() === opt.val
                                ? "text-xs font-medium text-primary-foreground"
                                : "text-xs text-foreground"
                            }
                          >
                            {opt.label}
                          </Text>
                        </Button>
                      ))}
                    </View>
                  </View>

                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-foreground">Cursor Overlay</Text>
                    <View class="flex-row gap-1.5">
                      {(
                        [
                          { id: "auto", val: null, label: "Auto" },
                          { id: "on", val: true, label: "On" },
                          { id: "off", val: false, label: "Off (--no-overlay)" },
                        ] as const
                      ).map((opt) => (
                        <Button
                          testID={`settings-cu-overlay-${opt.id}`}
                          selected={cuOverlay() === opt.val}
                          onPress={() => cuOverlay.set(opt.val)}
                          class={
                            cuOverlay() === opt.val
                              ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                              : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          }
                        >
                          <Text
                            class={
                              cuOverlay() === opt.val
                                ? "text-xs font-medium text-primary-foreground"
                                : "text-xs text-foreground"
                            }
                          >
                            {opt.label}
                          </Text>
                        </Button>
                      ))}
                    </View>
                  </View>
                </View>

                <View class="flex-row flex-wrap gap-2">
                  <Button
                    testID="settings-cu-direct-btn"
                    selected={cuDirect()}
                    onPress={() => cuDirect.update((v) => !v)}
                    class={
                      cuDirect()
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        cuDirect()
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {cuDirect() ? "macOS Direct (--direct): On" : "macOS Direct (--direct): Off"}
                    </Text>
                  </Button>

                  <Button
                    testID="settings-cu-wayland-btn"
                    selected={cuNativeWayland()}
                    onPress={() => cuNativeWayland.update((v) => !v)}
                    class={
                      cuNativeWayland()
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        cuNativeWayland()
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {cuNativeWayland() ? "Native Wayland: On" : "Native Wayland: Off"}
                    </Text>
                  </Button>

                  <Button
                    testID="settings-cu-telemetry-btn"
                    selected={cuTelemetry()}
                    onPress={() => cuTelemetry.update((v) => !v)}
                    class={
                      cuTelemetry()
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        cuTelemetry()
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {cuTelemetry() ? "Driver Telemetry: On" : "Driver Telemetry: Off"}
                    </Text>
                  </Button>
                </View>

                <View class="flex-row flex-wrap gap-3">
                  <View class="gap-1">
                    <Text class="text-xs font-medium text-foreground">
                      Startup Timeout (1–300s)
                    </Text>
                    <Input
                      testID="settings-cu-startup-timeout-input"
                      accessibilityLabel="Startup timeout in seconds"
                      value={cuStartupTimeout()}
                      placeholder="30"
                      onChange={({ value }) => cuStartupTimeout.set(value)}
                      class="w-32 rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>
                  <View class="gap-1">
                    <Text class="text-xs font-medium text-foreground">Call Timeout (1–600s)</Text>
                    <Input
                      testID="settings-cu-call-timeout-input"
                      accessibilityLabel="Call timeout in seconds"
                      value={cuCallTimeout()}
                      placeholder="60"
                      onChange={({ value }) => cuCallTimeout.set(value)}
                      class="w-32 rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>
                </View>
              </View>
            }
          >
            <View
              testID="settings-cu-advanced-toggle"
              role="button"
              accessibilityLabel="Toggle Computer Use advanced options"
              accessibilityState={{ expanded: cuAdvancedOpen() }}
              onPress={() => cuAdvancedOpen.update((v) => !v)}
              class="self-start rounded-md bg-transparent px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-muted-foreground">
                {`${cuAdvancedOpen() ? "▾" : "▸"} Advanced driver & platform options`}
              </Text>
            </View>
          </Collapsible>

          {store.computerUseMessage() ? (
            <Text testID="settings-cu-msg" class="text-xs font-medium text-ok">
              {`✓ ${store.computerUseMessage()}`}
            </Text>
          ) : null}
          {cuErr() ? (
            <Text testID="settings-cu-err" role="alert" class="text-xs font-medium text-destructive">
              {`⚠ ${cuErr()}`}
            </Text>
          ) : null}

          <View class="flex-row flex-wrap gap-2 border-t border-border pt-3">
            <Button
              testID="settings-cu-save-btn"
              busy={cuSaving()}
              disabled={cuSaving()}
              onPress={() => void handleSaveComputerUse()}
              class="min-h-8 justify-center rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {cuSaving() ? "Saving..." : "Save Computer Use Settings"}
              </Text>
            </Button>
            <Button
              testID="settings-cu-reset-btn"
              onPress={() => syncComputerUseForm(DEFAULT_COMPUTER_USE_CONFIG)}
              class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-medium text-foreground">Reset Defaults</Text>
            </Button>
          </View>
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

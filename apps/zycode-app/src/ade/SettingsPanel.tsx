import { colorScheme, effect, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible, Input } from "nsh/base";
import type { AdeStore, ColorSchemePref } from "./store";
import type { Updater } from "./updater";
import { UpdateSettingsCard } from "./UpdatePanel";
import type {
  ComputerUseConfig,
  ComputerUseExposure,
  ComputerUsePermissionMode,
  McpServerConfig,
  ModelEntryConfig,
} from "./types";

function parseOptionalTimeoutSeconds(
  raw: string,
): { ok: true; value: number | null } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, value: null };
  const n = Number(trimmed);
  if (!Number.isFinite(n) || n < 0 || n > 86_400) {
    return {
      ok: false,
      error: "Stream chunk timeout must be a number between 0 and 86400 seconds (or blank for default).",
    };
  }
  return { ok: true, value: n };
}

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

type SettingsCategory = "all" | "models" | "mcp" | "skills" | "computer_use" | "daemon";

const CATEGORIES: { id: SettingsCategory; label: string }[] = [
  { id: "all", label: "All" },
  { id: "models", label: "Models & Keys" },
  { id: "mcp", label: "MCP" },
  { id: "skills", label: "Skills" },
  { id: "computer_use", label: "Computer Use" },
  { id: "daemon", label: "Daemon & Trust" },
];

export function SettingsPanel(props: { store: AdeStore; updater?: Updater }) {
  const { store, updater } = props;
  const activeCat = signal<SettingsCategory>("all");
  const selectedIde = signal<"code" | "cursor" | "zed">("code");
  const rawConfigOpen = signal(false);
  const activityOpen = signal(false);

  // Models & Secrets state
  const initDoc = store.fullConfig();
  const primaryProvider = signal(initDoc?.primary_model?.provider ?? "openai");
  const primaryModelId = signal(initDoc?.primary_model?.id ?? "");
  const primaryBaseUrl = signal(initDoc?.primary_model?.base_url ?? "");
  const primaryKeyEnv = signal(initDoc?.primary_model?.api_key_env ?? "");
  const primaryWindow = signal(
    initDoc?.primary_model?.context_window ? String(initDoc.primary_model.context_window) : "",
  );
  const primaryTimeout = signal(
    initDoc?.primary_model?.stream_chunk_timeout_seconds !== undefined &&
      initDoc?.primary_model?.stream_chunk_timeout_seconds !== null
      ? String(initDoc.primary_model.stream_chunk_timeout_seconds)
      : "",
  );
  const extraModelId = signal("");
  const extraModelProvider = signal("");
  const extraModelKeyEnv = signal("");
  const extraModelBaseUrl = signal("");
  const extraModelTimeout = signal("");
  const primaryTimeoutError = signal<string | null>(null);
  const extraTimeoutError = signal<string | null>(null);
  const secretEnvName = signal("");
  const secretEnvValue = signal("");

  // MCP form state
  const mcpName = signal("");
  const mcpTransport = signal<"stdio" | "http">("stdio");
  const mcpTarget = signal("");
  const mcpArgs = signal("");

  // Skills form state
  const skillsPathsDraft = signal((store.skillsConfig().paths ?? []).join(", "));

  // Daemon idle timeout state
  const daemonIdleDraft = signal(
    initDoc?.daemon_idle_timeout_secs !== undefined && initDoc?.daemon_idle_timeout_secs !== null
      ? String(initDoc.daemon_idle_timeout_secs)
      : "1800",
  );

  let lastDocKey = initDoc ? JSON.stringify(initDoc) : "";
  effect(() => {
    const doc = store.fullConfig();
    if (!doc) return;
    const key = JSON.stringify(doc);
    if (key === lastDocKey) return;
    lastDocKey = key;
    if (doc.primary_model) {
      primaryProvider.set(doc.primary_model.provider ?? "openai");
      primaryModelId.set(doc.primary_model.id ?? "");
      primaryBaseUrl.set(doc.primary_model.base_url ?? "");
      primaryKeyEnv.set(doc.primary_model.api_key_env ?? "");
      primaryWindow.set(
        doc.primary_model.context_window ? String(doc.primary_model.context_window) : "",
      );
      primaryTimeout.set(
        doc.primary_model.stream_chunk_timeout_seconds !== undefined &&
          doc.primary_model.stream_chunk_timeout_seconds !== null
          ? String(doc.primary_model.stream_chunk_timeout_seconds)
          : "",
      );
    }
    skillsPathsDraft.set((doc.skills.paths ?? []).join(", "));
    if (doc.daemon_idle_timeout_secs !== undefined && doc.daemon_idle_timeout_secs !== null) {
      daemonIdleDraft.set(String(doc.daemon_idle_timeout_secs));
    }
  });

  effect(() => {
    if (store.connected() && store.activeTab() === "settings") {
      void store.refreshFullConfig();
      store.refreshEnvInfo();
    }
  });

  // Computer Use state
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

  const handleSavePrimaryModel = async () => {
    const id = primaryModelId().trim();
    if (!id) return;
    const parsedTimeout = parseOptionalTimeoutSeconds(primaryTimeout());
    if (!parsedTimeout.ok) {
      primaryTimeoutError.set(parsedTimeout.error);
      return;
    }
    primaryTimeoutError.set(null);
    const existing = store.fullConfig()?.primary_model;
    const winNum = primaryWindow().trim() ? Number(primaryWindow().trim()) : null;
    await store.updateAgentConfig({
      primary_model: {
        id,
        name: existing?.name ?? null,
        provider: primaryProvider().trim() || "openai",
        base_url: primaryBaseUrl().trim() || null,
        api_key_env: primaryKeyEnv().trim() || null,
        context_window: winNum && Number.isFinite(winNum) && winNum > 0 ? winNum : null,
        thinking_format: existing?.thinking_format ?? null,
        replay_reasoning: existing?.replay_reasoning ?? null,
        supports_images: existing?.supports_images ?? null,
        stream_chunk_timeout_seconds: parsedTimeout.value,
      },
    });
  };

  const handleAddExtraModel = async () => {
    const id = extraModelId().trim();
    if (!id) return;
    const parsedTimeout = parseOptionalTimeoutSeconds(extraModelTimeout());
    if (!parsedTimeout.ok) {
      extraTimeoutError.set(parsedTimeout.error);
      return;
    }
    extraTimeoutError.set(null);
    const latestResp = await store.refreshFullConfig();
    const current = latestResp?.document.models ?? store.fullConfig()?.models ?? [];
    const nextEntry: ModelEntryConfig = {
      id,
      provider: extraModelProvider().trim() || null,
      base_url: extraModelBaseUrl().trim() || null,
      api_key_env: extraModelKeyEnv().trim() || null,
      stream_chunk_timeout_seconds: parsedTimeout.value,
    };
    const updated = await store.updateAgentConfig({ models: [...current, nextEntry] });
    if (updated) {
      extraModelId.set("");
      extraModelProvider.set("");
      extraModelKeyEnv.set("");
      extraModelBaseUrl.set("");
      extraModelTimeout.set("");
    }
  };

  const handleRemoveExtraModel = async (idx: number) => {
    const latestResp = await store.refreshFullConfig();
    const current = latestResp?.document.models ?? store.fullConfig()?.models ?? [];
    await store.updateAgentConfig({ models: current.filter((_, i) => i !== idx) });
  };

  const handleSaveSecret = async () => {
    const name = secretEnvName().trim();
    const val = secretEnvValue();
    if (!name || !val) return;
    const ok = await store.setSecret(name, val);
    if (ok) {
      secretEnvValue.set("");
    }
  };

  const handleAddMcp = async () => {
    const name = mcpName().trim();
    const target = mcpTarget().trim();
    if (!name || !target) return;
    const entry: McpServerConfig =
      mcpTransport() === "stdio"
        ? {
            name,
            transport: "stdio",
            enabled: true,
            command: target,
            args: mcpArgs()
              .split(/\s+/)
              .map((s) => s.trim())
              .filter(Boolean),
            env: {},
            url: null,
            headers: {},
          }
        : {
            name,
            transport: "http",
            enabled: true,
            command: null,
            args: [],
            env: {},
            url: target,
            headers: {},
          };
    const next = [...store.mcpServers().filter((s) => s.name !== name), entry];
    const saved = await store.saveMcpServers(next);
    if (saved) {
      mcpName.set("");
      mcpTarget.set("");
      mcpArgs.set("");
    }
  };

  const handleToggleMcp = async (name: string) => {
    const next = store.mcpServers().map((s) =>
      s.name === name ? { ...s, enabled: !s.enabled } : s,
    );
    await store.saveMcpServers(next);
  };

  const handleRemoveMcp = async (name: string) => {
    const next = store.mcpServers().filter((s) => s.name !== name);
    await store.saveMcpServers(next);
  };

  const handleToggleBuiltinSkills = async () => {
    const cur = store.skillsConfig();
    await store.updateSkillsConfig({ ...cur, include_builtin: !cur.include_builtin });
  };

  const handleSaveSkillsPaths = async () => {
    const cur = store.skillsConfig();
    const paths = skillsPathsDraft()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    await store.updateSkillsConfig({ ...cur, paths });
  };

  const handleToggleSkillEnabled = async (name: string) => {
    const cur = store.skillsConfig();
    const disabledSet = new Set(cur.disabled);
    if (disabledSet.has(name)) {
      disabledSet.delete(name);
    } else {
      disabledSet.add(name);
    }
    await store.updateSkillsConfig({ ...cur, disabled: Array.from(disabledSet) });
  };

  const handleSaveDaemonIdle = async () => {
    const raw = daemonIdleDraft().trim();
    const parsed = Number(raw);
    if (!/^\d+$/.test(raw) || !Number.isFinite(parsed)) {
      store.configActionError.set("Idle timeout must be a non-negative integer (0 = never).");
      return;
    }
    await store.updateAgentConfig({ daemon_idle_timeout_secs: parsed });
  };

  const handleSaveComputerUse = async () => {
    if (cuSaving()) return;
    cuValidationError.set(null);
    store.computerUseMessage.set(null);

    const socket = cuSocket().trim();
    const manifest = cuManifest().trim();
    if (socket && cuDirect()) {
      cuValidationError.set(
        "socket and direct cannot both be enabled (--socket and --direct are mutually exclusive).",
      );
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
    if (
      !cuStartupTimeout().trim() ||
      !Number.isFinite(startupTimeout) ||
      startupTimeout < 1 ||
      startupTimeout > 300
    ) {
      cuValidationError.set("Startup timeout must be a number between 1 and 300 seconds.");
      return;
    }
    const callTimeout = Number(cuCallTimeout().trim());
    if (
      !cuCallTimeout().trim() ||
      !Number.isFinite(callTimeout) ||
      callTimeout < 1 ||
      callTimeout > 600
    ) {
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
  const show = (cat: SettingsCategory) => activeCat() === "all" || activeCat() === cat;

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
        {/* Category Switcher (defaults to All so every control is immediately accessible) */}
        <View class="flex-row flex-wrap items-center gap-1.5 rounded-xl border border-border bg-card p-2">
          {CATEGORIES.map((c) => {
            const active = () => activeCat() === c.id;
            return (
              <Button
                testID={`settings-cat-${c.id}`}
                selected={active()}
                onPress={() => activeCat.set(c.id)}
                class={
                  active()
                    ? "min-h-7 justify-center rounded-lg bg-primary px-3 py-1"
                    : "min-h-7 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent"
                }
              >
                <Text
                  class={
                    active() ? "text-xs font-medium text-primary-foreground" : "text-xs text-foreground"
                  }
                >
                  {c.label}
                </Text>
              </Button>
            );
          })}
        </View>

        {store.configActionMessage() ? (
          <Text testID="settings-action-msg" class="text-xs font-medium text-ok">
            {`✓ ${store.configActionMessage()}`}
          </Text>
        ) : null}
        {store.configActionError() ? (
          <Text testID="settings-action-err" role="alert" class="text-xs font-medium text-destructive">
            {`⚠ ${store.configActionError()}`}
          </Text>
        ) : null}

        {/* App updates (docs/specs/2026-12-15-desktop-app-auto-update.md) */}
        {updater && show("daemon") ? <UpdateSettingsCard updater={updater} /> : null}

        {/* Appearance (Light / Dark / Follow System) */}
        {show("models") ? (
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
        ) : null}

        {/* Agent Config Summary + Models & OS Keychain Secrets */}
        {show("models") ? (
          <>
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

            <View
              testID="settings-models-card"
              class="rounded-xl border border-border bg-card p-4 gap-3"
            >
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="text-sm font-semibold text-foreground">
                  Models & Credentials (OS Keychain / 0600 local.env)
                </Text>
                <Button
                  testID="settings-reload-config-btn"
                  disabled={!store.connected()}
                  onPress={() => {
                    primaryTimeoutError.set(null);
                    extraTimeoutError.set(null);
                    void store.refreshFullConfig();
                    store.refreshEnvInfo();
                  }}
                  class="min-h-7 justify-center rounded-md border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-50"
                >
                  <Text class="text-xs text-foreground">Reload from agent.toml</Text>
                </Button>
              </View>
              <View class="flex-row flex-wrap gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">Provider</Text>
                  <Input
                    testID="settings-primary-provider-input"
                    value={primaryProvider()}
                    placeholder="openai / deepseek / anthropic / gemini"
                    onChange={({ value }) => primaryProvider.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">Primary Model ID</Text>
                  <Input
                    testID="settings-primary-model-input"
                    value={primaryModelId()}
                    placeholder="model id (e.g. gpt-4.1)"
                    onChange={({ value }) => primaryModelId.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row flex-wrap gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">API Key Env Var</Text>
                  <Input
                    testID="settings-primary-env-input"
                    value={primaryKeyEnv()}
                    placeholder="API_KEY_ENV"
                    onChange={({ value }) => primaryKeyEnv.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-36 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">Context Window</Text>
                  <Input
                    testID="settings-primary-window-input"
                    value={primaryWindow()}
                    placeholder="context_window"
                    onChange={({ value }) => primaryWindow.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-36 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    Stream Chunk Timeout (s)
                  </Text>
                  <Input
                    testID="settings-primary-timeout-input"
                    value={primaryTimeout()}
                    placeholder="e.g. 600 (0=none)"
                    onChange={({ value }) => {
                      primaryTimeout.set(value);
                      primaryTimeoutError.set(null);
                    }}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="gap-1">
                <Text class="text-xs font-medium text-muted-foreground">Base URL (optional)</Text>
                <View class="flex-row flex-wrap items-center gap-2">
                  <Input
                    testID="settings-primary-baseurl-input"
                    value={primaryBaseUrl()}
                    placeholder="https://.../v1 (optional)"
                    onChange={({ value }) => primaryBaseUrl.set(value)}
                    class="flex-1 min-w-56 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                  <Button
                    testID="settings-primary-model-save-btn"
                    disabled={!store.connected()}
                    onPress={() => void handleSavePrimaryModel()}
                    class="min-h-8 justify-center rounded-lg bg-primary px-3 py-1 disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-primary-foreground">
                      Save Primary Model
                    </Text>
                  </Button>
                </View>
                {primaryTimeoutError() ? (
                  <Text testID="settings-primary-timeout-err" class="text-xs text-destructive">
                    {`⚠ ${primaryTimeoutError()}`}
                  </Text>
                ) : null}
              </View>

              {/* Extra [[models]] picker entries */}
              <View class="gap-2 border-t border-border pt-2.5">
                <View class="gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {`Extra Model Picker Entries (${(store.fullConfig()?.models ?? []).length})`}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    Model picker changes take effect in new sessions; existing sessions keep the model list loaded at start.
                  </Text>
                </View>
                {(store.fullConfig()?.models ?? []).map((m, idx) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background px-2.5 py-1.5">
                    <Text class="flex-1 text-xs text-foreground">
                      {`${m.provider ?? "inherit"}/${m.id}${m.api_key_env ? ` (${m.api_key_env})` : ""}${m.base_url ? ` · ${m.base_url}` : ""}${m.stream_chunk_timeout_seconds !== undefined && m.stream_chunk_timeout_seconds !== null ? ` · timeout=${m.stream_chunk_timeout_seconds}s` : ""}`}
                    </Text>
                    <Button
                      onPress={() => void handleRemoveExtraModel(idx)}
                      class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                    >
                      <Text class="text-xs text-destructive">Remove</Text>
                    </Button>
                  </View>
                ))}
                <View class="flex-row flex-wrap gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">Extra Model ID</Text>
                    <Input
                      testID="settings-extra-model-id-input"
                      value={extraModelId()}
                      placeholder="Extra model id..."
                      onChange={({ value }) => extraModelId.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-40 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">Provider</Text>
                    <Input
                      testID="settings-extra-model-provider-input"
                      value={extraModelProvider()}
                      placeholder="provider (optional)"
                      onChange={({ value }) => extraModelProvider.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-44 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">API Key Env Var</Text>
                    <Input
                      testID="settings-extra-model-env-input"
                      value={extraModelKeyEnv()}
                      placeholder="api_key_env (optional)"
                      onChange={({ value }) => extraModelKeyEnv.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                </View>
                <View class="flex-row flex-wrap items-end gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      Base URL (optional)
                    </Text>
                    <Input
                      testID="settings-extra-model-baseurl-input"
                      value={extraModelBaseUrl()}
                      placeholder="https://.../v1 (optional)"
                      onChange={({ value }) => extraModelBaseUrl.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="w-40 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      Chunk Timeout (s)
                    </Text>
                    <Input
                      testID="settings-extra-model-timeout-input"
                      value={extraModelTimeout()}
                      placeholder="optional (s)"
                      onChange={({ value }) => {
                        extraModelTimeout.set(value);
                        extraTimeoutError.set(null);
                      }}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <Button
                    testID="settings-extra-model-add-btn"
                    disabled={!store.connected()}
                    onPress={() => void handleAddExtraModel()}
                    class="min-h-7 justify-center rounded bg-secondary px-3 py-1 disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-secondary-foreground">+ Add Model</Text>
                  </Button>
                </View>
                {extraTimeoutError() ? (
                  <Text testID="settings-extra-timeout-err" class="text-xs text-destructive">
                    {`⚠ ${extraTimeoutError()}`}
                  </Text>
                ) : null}
              </View>

              {/* Secrets (write-only; values are never displayed or returned over RPC) */}
              <View class="gap-2 border-t border-border pt-2.5">
                <Text class="text-xs font-semibold text-foreground">API Keys & Secrets</Text>
                {store.secretStatuses().map((s) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background px-2.5 py-1.5">
                    <Text class="text-xs text-foreground">
                      {`${s.env_name}: ${s.configured ? `configured (${s.backend})` : "missing"}`}
                    </Text>
                    {s.configured ? (
                      <Button
                        testID={`settings-secret-delete-${s.env_name}`}
                        onPress={() => void store.deleteSecret(s.env_name)}
                        class="rounded border border-border bg-card px-2 py-0.5 hover:bg-accent"
                      >
                        <Text class="text-xs text-destructive">Delete</Text>
                      </Button>
                    ) : null}
                  </View>
                ))}
                <View class="flex-row flex-wrap items-end gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">Env Variable Name</Text>
                    <Input
                      testID="settings-secret-env-input"
                      value={secretEnvName()}
                      placeholder="ENV_VAR_NAME (e.g. OPENAI_API_KEY)"
                      onChange={({ value }) => secretEnvName.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">Secret Value</Text>
                    <Input
                      testID="settings-secret-val-input"
                      value={secretEnvValue()}
                      masked
                      placeholder="Secret value (never shown)"
                      onChange={({ value }) => secretEnvValue.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <Button
                    testID="settings-secret-save-btn"
                    disabled={!store.connected()}
                    onPress={() => void handleSaveSecret()}
                    class="min-h-7 justify-center rounded bg-primary px-3 py-1 disabled:opacity-50"
                  >
                    <Text class="text-xs font-medium text-primary-foreground">Save Secret</Text>
                  </Button>
                </View>
              </View>
            </View>
          </>
        ) : null}

        {/* MCP Servers (<home>/mcp.json) */}
        {show("mcp") ? (
          <View
            testID="settings-mcp-card"
            class="rounded-xl border border-border bg-card p-4 gap-3"
          >
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">
                {`MCP Servers (${store.mcpServers().length})`}
              </Text>
              <Text class="text-xs text-muted-foreground">
                Saved in private 0600 mcp.json. Reference secrets via {"${ENV_VAR}"} placeholders in env/headers; resolved only when spawning workers.
              </Text>
            </View>

            {store.mcpServers().map((srv) => (
              <View
                testID={`settings-mcp-item-${srv.name}`}
                class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2"
              >
                <View class="flex-1 gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {`${srv.name} (${srv.transport})`}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {srv.transport === "stdio"
                      ? `${srv.command ?? ""} ${(srv.args ?? []).join(" ")}`
                      : srv.url ?? ""}
                  </Text>
                </View>
                <View class="flex-row gap-1.5">
                  <Button
                    onPress={() => void handleToggleMcp(srv.name)}
                    class="min-h-7 justify-center rounded border border-border bg-card px-2 py-0.5"
                  >
                    <Text class="text-xs text-foreground">
                      {srv.enabled ? "Enabled" : "Disabled"}
                    </Text>
                  </Button>
                  <Button
                    onPress={() => void handleRemoveMcp(srv.name)}
                    class="min-h-7 justify-center rounded border border-border bg-card px-2 py-0.5"
                  >
                    <Text class="text-xs text-destructive">Remove</Text>
                  </Button>
                </View>
              </View>
            ))}

            <View class="gap-2.5 border-t border-border pt-2.5">
              <View class="flex-row flex-wrap items-end gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">Server Name</Text>
                  <Input
                    testID="settings-mcp-name-input"
                    value={mcpName()}
                    placeholder="Server name (e.g. filesystem)"
                    onChange={({ value }) => mcpName.set(value)}
                    class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                  />
                </View>
                <View class="gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">Transport</Text>
                  <View class="flex-row gap-1.5">
                    {(["stdio", "http"] as const).map((tr) => (
                      <Button
                        testID={`settings-mcp-transport-${tr}`}
                        selected={mcpTransport() === tr}
                        onPress={() => mcpTransport.set(tr)}
                        class={
                          mcpTransport() === tr
                            ? "min-h-7 justify-center rounded bg-primary px-2.5 py-1"
                            : "min-h-7 justify-center rounded border border-border bg-background px-2.5 py-1"
                        }
                      >
                        <Text
                          class={
                            mcpTransport() === tr
                              ? "text-xs font-medium text-primary-foreground"
                              : "text-xs text-foreground"
                          }
                        >
                          {tr}
                        </Text>
                      </Button>
                    ))}
                  </View>
                </View>
                <View class="flex-1 min-w-56 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {mcpTransport() === "stdio" ? "Command" : "Endpoint URL"}
                  </Text>
                  <Input
                    testID="settings-mcp-target-input"
                    value={mcpTarget()}
                    placeholder={mcpTransport() === "stdio" ? "command (e.g. npx)" : "https://..."}
                    onChange={({ value }) => mcpTarget.set(value)}
                    class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row flex-wrap items-end gap-3">
                {mcpTransport() === "stdio" ? (
                  <View class="flex-1 min-w-56 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">Arguments</Text>
                    <Input
                      testID="settings-mcp-args-input"
                      value={mcpArgs()}
                      placeholder="args (space separated, e.g. -y @modelcontextprotocol/server-filesystem .)"
                      onChange={({ value }) => mcpArgs.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                ) : null}
                <Button
                  testID="settings-mcp-add-btn"
                  disabled={!store.connected()}
                  onPress={() => void handleAddMcp()}
                  class="min-h-7 justify-center rounded bg-primary px-3 py-1 disabled:opacity-50"
                >
                  <Text class="text-xs font-medium text-primary-foreground">
                    + Add & Save MCP Server
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        ) : null}

        {/* Skills Management */}
        {show("skills") ? (
          <View
            testID="settings-skills-card"
            class="rounded-xl border border-border bg-card p-4 gap-3"
          >
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {`Skills (${store.skillsList().length})`}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  Project skills (.pi/skills) only appear when the active workspace is explicitly trusted.
                </Text>
              </View>
              <Button
                testID="settings-skills-builtin-btn"
                disabled={!store.connected()}
                onPress={() => void handleToggleBuiltinSkills()}
                class="min-h-7 justify-center rounded border border-border bg-background px-2.5 py-1 disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">
                  {store.skillsConfig().include_builtin
                    ? "Built-in Skills: On"
                    : "Built-in Skills: Off"}
                </Text>
              </Button>
            </View>

            <View class="flex-row flex-wrap gap-2">
              <Input
                testID="settings-skills-paths-input"
                value={skillsPathsDraft()}
                placeholder="Comma-separated skill paths (~/.zycode/skills, .pi/skills)"
                onChange={({ value }) => skillsPathsDraft.set(value)}
                class="flex-1 rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
              />
              <Button
                testID="settings-skills-save-btn"
                disabled={!store.connected()}
                onPress={() => void handleSaveSkillsPaths()}
                class="min-h-7 justify-center rounded bg-secondary px-3 py-1 disabled:opacity-50"
              >
                <Text class="text-xs font-medium text-secondary-foreground">Save Paths</Text>
              </Button>
            </View>

            {store.skillsList().map((sk) => (
              <View
                testID={`settings-skill-item-${sk.name}`}
                class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2"
              >
                <View class="flex-1 gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {`${sk.name} [${sk.source}]`}
                  </Text>
                  <Text class="line-clamp-1 text-xs text-muted-foreground">
                    {sk.description || sk.path}
                  </Text>
                </View>
                <Button
                  testID={`settings-skill-toggle-${sk.name}`}
                  onPress={() => void handleToggleSkillEnabled(sk.name)}
                  class={
                    sk.enabled
                      ? "min-h-7 justify-center rounded bg-secondary px-2.5 py-0.5"
                      : "min-h-7 justify-center rounded border border-border bg-card px-2.5 py-0.5"
                  }
                >
                  <Text class="text-xs text-foreground">
                    {sk.enabled ? "Enabled" : "Disabled"}
                  </Text>
                </Button>
              </View>
            ))}
          </View>
        ) : null}

        {/* Computer Use (cua-driver) */}
        {show("computer_use") ? (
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
                      : "Approve Capability Manifest"}
                  </Text>
                </Button>
              </View>
            ) : null}

            <Collapsible
              open={cuAdvancedOpen()}
              reveal
              class="gap-2 pt-1"
              content={
                <View class="rounded-lg border border-border bg-background p-3 gap-3">
                  <View class="gap-1">
                    <Text class="text-xs font-medium text-foreground">
                      Explicit cua-driver Executable Path (optional)
                    </Text>
                    <Input
                      testID="settings-cu-command-input"
                      accessibilityLabel="cua-driver command path"
                      value={cuCommand()}
                      placeholder="Leave empty for PATH / bundled lookup"
                      onChange={({ value }) => cuCommand.set(value)}
                      class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>

                  <View class="gap-1">
                    <Text class="text-xs font-medium text-foreground">
                      Existing Daemon Socket (cannot combine with bounded or Direct)
                    </Text>
                    <Input
                      testID="settings-cu-socket-input"
                      accessibilityLabel="cua-driver daemon socket"
                      value={cuSocket()}
                      placeholder="Leave empty for managed runtime"
                      onChange={({ value }) => cuSocket.set(value)}
                      class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>

                  <View class="flex-row flex-wrap gap-2">
                    <Button
                      testID="settings-cu-text-only-btn"
                      onPress={() =>
                        cuTextOnly.update((v) => (v === null ? true : v ? false : null))
                      }
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuTextOnly() === null
                          ? "Text Only: Auto"
                          : cuTextOnly()
                            ? "Text Only: Forced On"
                            : "Text Only: Forced Off"}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-overlay-btn"
                      onPress={() =>
                        cuOverlay.update((v) => (v === null ? true : v ? false : null))
                      }
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuOverlay() === null
                          ? "Overlay: Auto"
                          : cuOverlay()
                            ? "Overlay: On"
                            : "Overlay: Off"}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-direct-btn"
                      onPress={() => cuDirect.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuDirect() ? "macOS Direct (--direct): On" : "macOS Direct: Off"}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-wayland-btn"
                      onPress={() => cuNativeWayland.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuNativeWayland() ? "Native Wayland: On" : "Native Wayland: Off"}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-telemetry-btn"
                      onPress={() => cuTelemetry.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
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
        ) : null}

        {/* Project Trust, Daemon & Window Lifecycle, Home & Handoff */}
        {show("daemon") ? (
          <>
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

            <View class="rounded-xl border border-border bg-card p-4 gap-3">
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">Daemon & Window Lifecycle</Text>
                <Text testID="settings-daemon-status" class="text-xs text-muted-foreground">
                  {status()
                    ? `pid=${status()!.pid} | clients=${status()!.attached_clients} | sessions=${status()!.session_count} | active_turns=${status()!.active_turns} | pending_approvals=${status()!.pending_approvals}`
                    : "Daemon disconnected."}
                </Text>
              </View>
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-xs text-foreground">Idle timeout (sec, 0 = always on):</Text>
                <Input
                  testID="settings-daemon-idle-input"
                  value={daemonIdleDraft()}
                  placeholder="1800"
                  onChange={({ value }) => daemonIdleDraft.set(value)}
                  class="w-24 rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                />
                <Button
                  testID="settings-daemon-idle-save-btn"
                  disabled={!store.connected()}
                  onPress={() => void handleSaveDaemonIdle()}
                  class="min-h-7 justify-center rounded bg-secondary px-2.5 py-1 disabled:opacity-50"
                >
                  <Text class="text-xs font-medium text-secondary-foreground">Save Timeout</Text>
                </Button>
              </View>
              <Text class="text-xs text-muted-foreground">
                Background OS service CLI: zycode daemon install-service | status | stop
              </Text>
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

            <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
              <Text class="text-sm font-semibold text-foreground">External IDE & Terminal Handoff</Text>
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
                <Button
                  testID="settings-handoff-terminal-btn"
                  onPress={() => void store.openActiveWorkspaceTerminal()}
                  class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs font-medium text-foreground">Open External Terminal</Text>
                </Button>
              </View>
              {store.handoffMessage() ? (
                <Text testID="settings-handoff-msg" class="text-xs text-muted-foreground">
                  {store.handoffMessage()}
                </Text>
              ) : null}
            </View>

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
          </>
        ) : null}
      </View>
    </Scroll>
  );
}

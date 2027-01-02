import { colorScheme, effect, Scroll, signal, Text, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import { AvatarPortrait } from "./AvatarPortrait";
import { ThemedInput } from "./ThemedInput";
import type { TranslationKey } from "nsh/i18n";
import { type LocalePref, resolvedLocaleName, t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import { RemoteAccessCard } from "./RemoteAccessCard";
import type { AdeStore, ColorSchemePref } from "./store";
import { AppTooltip } from "./tooltip";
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
      error: t("settings.models.timeoutErr"),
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

const CATEGORY_IDS: { id: SettingsCategory; key: TranslationKey; icon: IconName }[] = [
  { id: "all", key: "settings.categories.all", icon: "sliders-horizontal" },
  { id: "models", key: "settings.categories.models", icon: "cpu" },
  { id: "mcp", key: "settings.categories.mcp", icon: "plug" },
  { id: "skills", key: "settings.categories.skills", icon: "sparkles" },
  { id: "computer_use", key: "settings.categories.computerUse", icon: "monitor" },
  { id: "daemon", key: "settings.categories.daemon", icon: "server" },
];

export function SettingsPanel(props: { store: AdeStore; updater?: Updater }) {
  const { store, updater } = props;
  const activeCat = signal<SettingsCategory>("all");
  const selectedIde = signal<"code" | "cursor" | "zed">("code");
  const rawConfigOpen = signal(false);
  const avatarError = signal<string | null>(null);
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
  const confirmDeleteSecret = signal<string | null>(null);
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
      store.configActionError.set(t("settings.daemon.idleTimeoutErr"));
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
      cuValidationError.set(t("settings.cu.errSocketDirect"));
      return;
    }
    if (manifest && !isAbsoluteOrTildePath(manifest)) {
      cuValidationError.set(t("settings.cu.errManifestPath"));
      return;
    }
    if (cuPermissionMode() === "bounded") {
      if (socket) {
        cuValidationError.set(t("settings.cu.errBoundedSocket"));
        return;
      }
      if (!manifest || !cuApproveManifest()) {
        cuValidationError.set(t("settings.cu.errBoundedManifest"));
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
      cuValidationError.set(t("settings.cu.errStartupTimeout"));
      return;
    }
    const callTimeout = Number(cuCallTimeout().trim());
    if (
      !cuCallTimeout().trim() ||
      !Number.isFinite(callTimeout) ||
      callTimeout < 1 ||
      callTimeout > 600
    ) {
      cuValidationError.set(t("settings.cu.errCallTimeout"));
      return;
    }
    const shotsRaw = cuMaxScreenshots().trim();
    const maxShots = Number(shotsRaw);
    if (!/^\d+$/.test(shotsRaw) || !Number.isInteger(maxShots) || maxShots < 0 || maxShots > 50) {
      cuValidationError.set(t("settings.cu.errMaxShots"));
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
    const resolved =
      colorScheme() === "dark" ? t("settings.appearance.dark") : t("settings.appearance.light");
    return [
      { id: "system", label: t("settings.appearance.system", { resolved }) },
      { id: "light", label: t("settings.appearance.light") },
      { id: "dark", label: t("settings.appearance.dark") },
    ];
  };

  const languageOptions = (): { id: LocalePref; testId: string; label: string }[] => [
    {
      id: "system",
      testId: "system",
      label: t("settings.language.system", { resolved: resolvedLocaleName() }),
    },
    { id: "en", testId: "en", label: t("settings.language.en") },
    { id: "zh-CN", testId: "zh", label: t("settings.language.zh") },
    { id: "ja", testId: "ja", label: t("settings.language.ja") },
    { id: "ko", testId: "ko", label: t("settings.language.ko") },
    { id: "fr", testId: "fr", label: t("settings.language.fr") },
    { id: "es", testId: "es", label: t("settings.language.es") },
  ];

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-5 gap-4">
      <View class="w-full max-w-3xl self-center gap-4 min-w-0">
        {/* Category Switcher (defaults to All so every control is immediately accessible) */}
        <View class="flex-row flex-wrap items-center gap-1 rounded-xl bg-muted/80 p-1">
          {CATEGORY_IDS.map((c) => {
            const active = () => activeCat() === c.id;
            return (
              <Button
                testID={`settings-cat-${c.id}`}
                selected={active()}
                onPress={() => activeCat.set(c.id)}
                class={
                  active()
                    ? "min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-card px-3 py-1 shadow-sm focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-transparent px-3 py-1 hover:bg-card/60 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name={c.icon}
                  size={12}
                  class={active() ? "tint-primary" : "tint-muted-foreground"}
                />
                <Text
                  class={
                    active()
                      ? "text-xs font-semibold text-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  {t(c.key)}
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
          <Text
            testID="settings-action-err"
            role="alert"
            class="text-xs font-medium text-destructive"
          >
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
              <Text class="text-sm font-semibold text-foreground">
                {t("settings.appearance.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("settings.appearance.description")}
              </Text>
            </View>
            <View
              role="radiogroup"
              class="self-start flex-row flex-wrap gap-1 rounded-lg border border-border bg-background p-1"
            >
              {appearanceOptions().map((opt) => {
                const active = () => store.colorSchemePref() === opt.id;
                return (
                  <Button
                    testID={`settings-theme-${opt.id}`}
                    role="radio"
                    selected={active()}
                    accessibilityLabel={t("settings.appearance.ariaLabel", { label: opt.label })}
                    onPress={() => store.setAppearance(opt.id)}
                    class={
                      active()
                        ? "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-transparent px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <AppIcon
                      name={opt.id === "system" ? "monitor" : opt.id === "light" ? "sun" : "moon"}
                      size={12}
                      class={active() ? "tint-primary-foreground" : "tint-foreground"}
                    />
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

        {/* Agent Companion & Avatar */}
        {show("models") ? (
          <View
            testID="settings-avatar-card"
            class="rounded-xl border border-border bg-card p-4 gap-3"
          >
            <View class="flex-row flex-wrap items-center justify-between gap-3">
              <View class="flex-row items-center gap-3 min-w-0">
                <AvatarPortrait
                  store={store}
                  mood="idle"
                  size={44}
                  showMoodDot
                  testID="settings-avatar-preview"
                />
                <View class="gap-0.5 min-w-0">
                  <Text class="text-sm font-semibold text-foreground">
                    {t("settings.avatar.title")}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.avatar.description", {
                      name: store.avatarConfig().name.trim() || "Pipi",
                    })}
                  </Text>
                </View>
              </View>
              <View class="flex-row items-center gap-2">
                <Button
                  testID="settings-avatar-toggle-btn"
                  selected={store.avatarConfig().enabled}
                  onPress={() => {
                    const res = store.updateAvatarConfig({
                      enabled: !store.avatarConfig().enabled,
                    });
                    avatarError.set(res.ok ? null : (res.error ?? t("avatar.studio.saveFailed")));
                  }}
                  class={
                    store.avatarConfig().enabled
                      ? "min-h-7 rounded-lg border border-primary/40 bg-primary/12 px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-7 rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <Text class="text-xs font-medium text-foreground">
                    {store.avatarConfig().enabled
                      ? t("avatar.studio.shownInChat")
                      : t("avatar.studio.hiddenInChat")}
                  </Text>
                </Button>
                <Button
                  testID="settings-avatar-studio-btn"
                  onPress={() => store.openAvatarStudio({ tab: "presets" })}
                  class="min-h-7 flex-row items-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="sparkles" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("settings.avatar.openStudio")}
                  </Text>
                </Button>
              </View>
            </View>
            {avatarError() ? (
              <Text testID="settings-avatar-error" role="alert" class="text-xs text-destructive">
                {avatarError()}
              </Text>
            ) : null}
          </View>
        ) : null}

        {/* Language (Follow System / English / Simplified Chinese / Japanese / Korean / French / Spanish) */}
        {show("models") ? (
          <View
            testID="settings-language-card"
            class="rounded-xl border border-border bg-card p-4 gap-3"
          >
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">
                {t("settings.language.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("settings.language.description")}
              </Text>
            </View>
            <View
              role="radiogroup"
              class="self-start flex-row flex-wrap gap-1 rounded-lg border border-border bg-background p-1"
            >
              {languageOptions().map((opt) => {
                const active = () => store.localePref() === opt.id;
                return (
                  <Button
                    testID={`settings-lang-${opt.testId}`}
                    role="radio"
                    selected={active()}
                    accessibilityLabel={t("settings.language.ariaLabel", { label: opt.label })}
                    onPress={() => store.setAppLocale(opt.id)}
                    class={
                      active()
                        ? "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-transparent px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    {opt.id === "system" ? (
                      <AppIcon
                        name="globe"
                        size={12}
                        class={active() ? "tint-primary-foreground" : "tint-foreground"}
                      />
                    ) : null}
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

        {/* Window Close Behavior (Hide to System Tray by default / Quit App) */}
        {show("models") || show("daemon") ? (
          <View
            testID="settings-window-close-card"
            class="rounded-xl border border-border bg-card p-4 gap-3"
          >
            <View class="gap-0.5">
              <Text class="text-sm font-semibold text-foreground">
                {t("settings.windowClose.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("settings.windowClose.description")}
              </Text>
            </View>
            <View
              role="radiogroup"
              class="self-start flex-row flex-wrap gap-1 rounded-lg border border-border bg-background p-1"
            >
              {(
                [
                  {
                    id: "tray",
                    value: true,
                    label: t("settings.windowClose.tray"),
                    icon: "panel-bottom" as IconName,
                  },
                  {
                    id: "quit",
                    value: false,
                    label: t("settings.windowClose.quit"),
                    icon: "power" as IconName,
                  },
                ] as const
              ).map((opt) => {
                const active = () => store.minimizeToTray() === opt.value;
                return (
                  <Button
                    testID={`settings-close-${opt.id}`}
                    role="radio"
                    selected={active()}
                    accessibilityLabel={t("settings.windowClose.ariaLabel", { label: opt.label })}
                    onPress={() => store.setMinimizeToTray(opt.value)}
                    class={
                      active()
                        ? "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-transparent px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <AppIcon
                      name={opt.icon}
                      size={12}
                      class={active() ? "tint-primary-foreground" : "tint-foreground"}
                    />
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
            {!store.trayAvailable() ? (
              <Text
                testID="settings-window-close-no-tray-note"
                class="text-xs text-muted-foreground"
              >
                {t("settings.windowClose.noTrayNote")}
              </Text>
            ) : null}
          </View>
        ) : null}

        {/* Agent Config Summary + Models & OS Keychain Secrets */}
        {show("models") ? (
          <>
            <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="text-sm font-semibold text-foreground">
                  {t("settings.summary.title")}
                </Text>
                <Button
                  testID="settings-open-setup-btn"
                  onPress={() => {
                    store.setupWizardDismissed.set(false);
                    store.setupWizardOpen.set(true);
                    store.activeTab.set("chat");
                  }}
                  class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="sliders-horizontal" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {cfg()?.has_model
                      ? t("settings.summary.editSetup")
                      : t("settings.summary.openSetup")}
                  </Text>
                </Button>
              </View>
              <Text class="text-xs text-muted-foreground">
                {cfg()
                  ? t("settings.summary.line", {
                      config: cfg()!.config_exists
                        ? t("settings.summary.present")
                        : t("settings.summary.missing"),
                      model: cfg()!.has_model
                        ? `${cfg()!.provider}/${cfg()!.model_id}`
                        : t("settings.summary.notSet"),
                      apiKey: cfg()!.has_api_key
                        ? t("settings.summary.configured")
                        : t("settings.summary.missing"),
                      trusted: cfg()!.trusted_project_count,
                      skills: cfg()!.skills_count,
                    })
                  : t("settings.summary.empty")}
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
                    accessibilityLabel={t("settings.summary.entriesA11y")}
                    accessibilityState={{ expanded: rawConfigOpen() }}
                    onPress={() => rawConfigOpen.update((v) => !v)}
                    class="self-start flex-row items-center gap-1.5 rounded-md bg-transparent px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon
                      name={rawConfigOpen() ? "chevron-down" : "chevron-right"}
                      size={12}
                      class="tint-muted-foreground"
                    />
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.summary.entriesToggle", {
                        chevron: "",
                        count: cfg()!.settings.length,
                      }).trim()}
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
                  {t("settings.models.title")}
                </Text>
                <Button
                  testID="settings-reload-config-btn"
                  accessibilityLabel={t("settings.models.reload")}
                  tooltip={<AppTooltip label={t("settings.models.reload")} />}
                  disabled={!store.connected()}
                  onPress={() => {
                    primaryTimeoutError.set(null);
                    extraTimeoutError.set(null);
                    void store.refreshFullConfig();
                    store.refreshEnvInfo();
                  }}
                  class="min-h-7 min-w-7 items-center justify-center rounded-md border border-border bg-background px-1.5 py-1 hover:bg-accent disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="refresh-cw" size={12} class="tint-foreground" />
                </Button>
              </View>
              <View class="flex-row flex-wrap gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.models.provider")}
                  </Text>
                  <ThemedInput
                    testID="settings-primary-provider-input"
                    value={primaryProvider()}
                    placeholder={t("settings.models.providerPlaceholder")}
                    onChange={({ value }) => primaryProvider.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.models.primaryModelId")}
                  </Text>
                  <ThemedInput
                    testID="settings-primary-model-input"
                    value={primaryModelId()}
                    placeholder={t("settings.models.primaryModelPlaceholder")}
                    onChange={({ value }) => primaryModelId.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row flex-wrap gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.models.apiKeyEnvVar")}
                  </Text>
                  <ThemedInput
                    testID="settings-primary-env-input"
                    value={primaryKeyEnv()}
                    placeholder="API_KEY_ENV"
                    onChange={({ value }) => primaryKeyEnv.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-36 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.models.contextWindow")}
                  </Text>
                  <ThemedInput
                    testID="settings-primary-window-input"
                    value={primaryWindow()}
                    placeholder="context_window"
                    onChange={({ value }) => primaryWindow.set(value)}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
                <View class="flex-1 min-w-36 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.models.streamTimeout")}
                  </Text>
                  <ThemedInput
                    testID="settings-primary-timeout-input"
                    value={primaryTimeout()}
                    placeholder={t("settings.models.streamTimeoutPlaceholder")}
                    onChange={({ value }) => {
                      primaryTimeout.set(value);
                      primaryTimeoutError.set(null);
                    }}
                    class="w-full rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="gap-1">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("settings.models.baseUrl")}
                </Text>
                <View class="flex-row flex-wrap items-center gap-2">
                  <ThemedInput
                    testID="settings-primary-baseurl-input"
                    value={primaryBaseUrl()}
                    placeholder={t("settings.models.baseUrlPlaceholder")}
                    onChange={({ value }) => primaryBaseUrl.set(value)}
                    class="flex-1 min-w-56 rounded-lg border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                  <Button
                    testID="settings-primary-model-save-btn"
                    disabled={!store.connected()}
                    onPress={() => void handleSavePrimaryModel()}
                    class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 disabled:opacity-50"
                  >
                    <AppIcon name="save" size={12} class="tint-primary-foreground" />
                    <Text class="text-xs font-medium text-primary-foreground">
                      {t("settings.models.savePrimary")}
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
                    {t("settings.models.extraTitle", {
                      count: (store.fullConfig()?.models ?? []).length,
                    })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.models.extraHint")}
                  </Text>
                </View>
                {(store.fullConfig()?.models ?? []).map((m, idx) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background px-2.5 py-1.5">
                    <Text class="flex-1 min-w-0 text-xs text-foreground">
                      {`${m.provider ?? t("settings.models.inherit")}/${m.id}${m.api_key_env ? ` (${m.api_key_env})` : ""}${m.base_url ? ` · ${m.base_url}` : ""}${m.stream_chunk_timeout_seconds !== undefined && m.stream_chunk_timeout_seconds !== null ? ` · timeout=${m.stream_chunk_timeout_seconds}s` : ""}`}
                    </Text>
                    <Button
                      accessibilityLabel={t("common.remove")}
                      tooltip={<AppTooltip label={t("common.remove")} />}
                      onPress={() => void handleRemoveExtraModel(idx)}
                      class="shrink-0 min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="trash-2" size={12} class="tint-destructive" />
                    </Button>
                  </View>
                ))}
                <View class="flex-row flex-wrap gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.extraModelId")}
                    </Text>
                    <ThemedInput
                      testID="settings-extra-model-id-input"
                      value={extraModelId()}
                      placeholder={t("settings.models.extraModelPlaceholder")}
                      onChange={({ value }) => extraModelId.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-40 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.provider")}
                    </Text>
                    <ThemedInput
                      testID="settings-extra-model-provider-input"
                      value={extraModelProvider()}
                      placeholder={t("settings.models.extraProviderPlaceholder")}
                      onChange={({ value }) => extraModelProvider.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-44 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.apiKeyEnvVar")}
                    </Text>
                    <ThemedInput
                      testID="settings-extra-model-env-input"
                      value={extraModelKeyEnv()}
                      placeholder={t("settings.models.extraEnvPlaceholder")}
                      onChange={({ value }) => extraModelKeyEnv.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                </View>
                <View class="flex-row flex-wrap items-end gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.baseUrl")}
                    </Text>
                    <ThemedInput
                      testID="settings-extra-model-baseurl-input"
                      value={extraModelBaseUrl()}
                      placeholder={t("settings.models.baseUrlPlaceholder")}
                      onChange={({ value }) => extraModelBaseUrl.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="w-40 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.chunkTimeout")}
                    </Text>
                    <ThemedInput
                      testID="settings-extra-model-timeout-input"
                      value={extraModelTimeout()}
                      placeholder={t("settings.models.chunkTimeoutPlaceholder")}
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
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded bg-secondary px-3 py-1 disabled:opacity-50"
                  >
                    <AppIcon name="plus" size={12} class="tint-secondary-foreground" />
                    <Text class="text-xs font-medium text-secondary-foreground">
                      {t("settings.models.addModel")}
                    </Text>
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
                <Text class="text-xs font-semibold text-foreground">
                  {t("settings.models.secretsTitle")}
                </Text>
                {store.secretStatuses().map((s) => (
                  <View class="flex-row items-center justify-between gap-2 rounded bg-background px-2.5 py-1.5">
                    <Text class="flex-1 min-w-0 text-xs text-foreground">
                      {s.configured
                        ? t("settings.models.secretConfigured", {
                            env: s.env_name,
                            backend: s.backend,
                          })
                        : t("settings.models.secretMissing", { env: s.env_name })}
                    </Text>
                    {s.configured ? (
                      confirmDeleteSecret() === s.env_name ? (
                        <View class="shrink-0 flex-row items-center gap-1.5">
                          <Text class="text-xs text-destructive">
                            {t("settings.models.confirmDeleteSecret")}
                          </Text>
                          <Button
                            testID={`settings-secret-delete-confirm-${s.env_name}`}
                            onPress={() => {
                              confirmDeleteSecret.set(null);
                              void store.deleteSecret(s.env_name);
                            }}
                            class="min-h-6 rounded bg-destructive px-2 py-0.5 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <Text class="text-xs font-medium text-destructive-foreground">
                              {t("common.delete")}
                            </Text>
                          </Button>
                          <Button
                            testID={`settings-secret-delete-cancel-${s.env_name}`}
                            onPress={() => confirmDeleteSecret.set(null)}
                            class="min-h-6 rounded border border-border bg-card px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <Text class="text-xs font-medium text-foreground">
                              {t("common.cancel")}
                            </Text>
                          </Button>
                        </View>
                      ) : (
                        <Button
                          testID={`settings-secret-delete-${s.env_name}`}
                          accessibilityLabel={t("common.delete")}
                          tooltip={<AppTooltip label={t("common.delete")} />}
                          onPress={() => confirmDeleteSecret.set(s.env_name)}
                          class="shrink-0 min-h-6 min-w-6 items-center justify-center rounded border border-border bg-card px-1 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="trash-2" size={12} class="tint-destructive" />
                        </Button>
                      )
                    ) : null}
                  </View>
                ))}
                <View class="flex-row flex-wrap items-end gap-3">
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.envVarName")}
                    </Text>
                    <ThemedInput
                      testID="settings-secret-env-input"
                      value={secretEnvName()}
                      placeholder={t("settings.models.envVarPlaceholder")}
                      onChange={({ value }) => secretEnvName.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-1 min-w-52 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.models.secretValue")}
                    </Text>
                    <ThemedInput
                      testID="settings-secret-val-input"
                      value={secretEnvValue()}
                      masked
                      placeholder={t("settings.models.secretValuePlaceholder")}
                      onChange={({ value }) => secretEnvValue.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <Button
                    testID="settings-secret-save-btn"
                    disabled={!store.connected()}
                    onPress={() => void handleSaveSecret()}
                    class="min-h-7 flex-row items-center justify-center gap-1.5 rounded bg-primary px-3 py-1 disabled:opacity-50"
                  >
                    <AppIcon name="save" size={12} class="tint-primary-foreground" />
                    <Text class="text-xs font-medium text-primary-foreground">
                      {t("settings.models.saveSecret")}
                    </Text>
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
                {t("settings.mcp.title", { count: store.mcpServers().length })}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("settings.mcp.description", { placeholder: "${ENV_VAR}" })}
              </Text>
            </View>

            {store.mcpServers().map((srv) => (
              <View
                testID={`settings-mcp-item-${srv.name}`}
                class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2"
              >
                <View class="flex-1 min-w-0 gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {`${srv.name} (${srv.transport})`}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {srv.transport === "stdio"
                      ? `${srv.command ?? ""} ${(srv.args ?? []).join(" ")}`
                      : srv.url ?? ""}
                  </Text>
                </View>
                <View class="shrink-0 flex-row gap-1.5">
                  <Button
                    onPress={() => void handleToggleMcp(srv.name)}
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded border border-border bg-card px-2 py-0.5"
                  >
                    <AppIcon
                      name={srv.enabled ? "plug" : "unplug"}
                      size={12}
                      class={srv.enabled ? "tint-ok" : "tint-muted-foreground"}
                    />
                    <Text class="text-xs text-foreground">
                      {srv.enabled ? t("common.enabled") : t("common.disabled")}
                    </Text>
                  </Button>
                  <Button
                    accessibilityLabel={t("common.remove")}
                    tooltip={<AppTooltip label={t("common.remove")} />}
                    onPress={() => void handleRemoveMcp(srv.name)}
                    class="min-h-7 min-w-7 items-center justify-center rounded border border-border bg-card px-1.5 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="trash-2" size={12} class="tint-destructive" />
                  </Button>
                </View>
              </View>
            ))}

            <View class="gap-2.5 border-t border-border pt-2.5">
              <View class="flex-row flex-wrap items-end gap-3">
                <View class="flex-1 min-w-52 gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.mcp.serverName")}
                  </Text>
                  <ThemedInput
                    testID="settings-mcp-name-input"
                    value={mcpName()}
                    placeholder={t("settings.mcp.serverNamePlaceholder")}
                    onChange={({ value }) => mcpName.set(value)}
                    class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                  />
                </View>
                <View class="gap-1">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("settings.mcp.transport")}
                  </Text>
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
                    {mcpTransport() === "stdio"
                      ? t("settings.mcp.command")
                      : t("settings.mcp.endpointUrl")}
                  </Text>
                  <ThemedInput
                    testID="settings-mcp-target-input"
                    value={mcpTarget()}
                    placeholder={
                      mcpTransport() === "stdio"
                        ? t("settings.mcp.commandPlaceholder")
                        : "https://..."
                    }
                    onChange={({ value }) => mcpTarget.set(value)}
                    class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row flex-wrap items-end gap-3">
                {mcpTransport() === "stdio" ? (
                  <View class="flex-1 min-w-56 gap-1">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.mcp.args")}
                    </Text>
                    <ThemedInput
                      testID="settings-mcp-args-input"
                      value={mcpArgs()}
                      placeholder={t("settings.mcp.argsPlaceholder")}
                      onChange={({ value }) => mcpArgs.set(value)}
                      class="w-full rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                ) : null}
                <Button
                  testID="settings-mcp-add-btn"
                  disabled={!store.connected()}
                  onPress={() => void handleAddMcp()}
                  class="min-h-7 flex-row items-center justify-center gap-1.5 rounded bg-primary px-3 py-1 disabled:opacity-50"
                >
                  <AppIcon name="plus" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("settings.mcp.addBtn")}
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
              <View class="flex-1 min-w-0 gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {t("settings.skills.title", { count: store.skillsList().length })}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("settings.skills.description")}
                </Text>
              </View>
              <Button
                testID="settings-skills-builtin-btn"
                disabled={!store.connected()}
                onPress={() => void handleToggleBuiltinSkills()}
                class="shrink-0 min-h-7 flex-row items-center justify-center gap-1.5 rounded border border-border bg-background px-2.5 py-1 disabled:opacity-50"
              >
                <AppIcon
                  name="sparkles"
                  size={12}
                  class={store.skillsConfig().include_builtin ? "tint-primary" : "tint-muted-foreground"}
                />
                <Text class="text-xs text-foreground">
                  {store.skillsConfig().include_builtin
                    ? t("settings.skills.builtinOn")
                    : t("settings.skills.builtinOff")}
                </Text>
              </Button>
            </View>

            <View class="flex-row flex-wrap gap-2">
              <ThemedInput
                testID="settings-skills-paths-input"
                value={skillsPathsDraft()}
                placeholder={t("settings.skills.pathsPlaceholder")}
                onChange={({ value }) => skillsPathsDraft.set(value)}
                class="flex-1 min-w-0 rounded border border-input bg-background px-2.5 py-1 text-xs text-foreground"
              />
              <Button
                testID="settings-skills-save-btn"
                disabled={!store.connected()}
                onPress={() => void handleSaveSkillsPaths()}
                class="shrink-0 min-h-7 flex-row items-center justify-center gap-1.5 rounded bg-secondary px-3 py-1 disabled:opacity-50"
              >
                <AppIcon name="save" size={12} class="tint-secondary-foreground" />
                <Text class="text-xs font-medium text-secondary-foreground">
                  {t("settings.skills.savePaths")}
                </Text>
              </Button>
            </View>

            {store.skillsList().map((sk) => (
              <View
                testID={`settings-skill-item-${sk.name}`}
                class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2"
              >
                <View class="flex-1 min-w-0 gap-0.5">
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
                      ? "shrink-0 min-h-7 flex-row items-center justify-center gap-1 rounded bg-secondary px-2.5 py-0.5"
                      : "shrink-0 min-h-7 flex-row items-center justify-center gap-1 rounded border border-border bg-card px-2.5 py-0.5"
                  }
                >
                  <AppIcon
                    name={sk.enabled ? "check" : "minus"}
                    size={11}
                    class={sk.enabled ? "tint-ok" : "tint-muted-foreground"}
                  />
                  <Text class="text-xs text-foreground">
                    {sk.enabled ? t("common.enabled") : t("common.disabled")}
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
              <View class="flex-1 min-w-0 gap-0.5">
                <Text class="text-sm font-semibold text-foreground">{t("settings.cu.title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.cu.description")}</Text>
                {store.daemonEngine() === "rust" ? (
                  <Text testID="settings-cu-engine-note" class="text-xs text-muted-foreground">
                    {t("settings.cu.pythonOnly")}
                  </Text>
                ) : null}
                <Text class="text-xs text-muted-foreground">
                  {t("settings.cu.binary", {
                    path: cfg()?.cua_driver_binary ?? t("settings.cu.notFound"),
                  })}
                </Text>
              </View>
              <Button
                testID="settings-cu-enabled-btn"
                selected={cuEnabled()}
                onPress={() => cuEnabled.update((v) => !v)}
                class={
                  cuEnabled()
                    ? "shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name="power"
                  size={12}
                  class={cuEnabled() ? "tint-primary-foreground" : "tint-foreground"}
                />
                <Text
                  class={
                    cuEnabled()
                      ? "text-xs font-medium text-primary-foreground"
                      : "text-xs font-medium text-foreground"
                  }
                >
                  {cuEnabled() ? t("settings.cu.enabled") : t("settings.cu.disabled")}
                </Text>
              </Button>
            </View>

            <View class="flex-row flex-wrap gap-6">
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.cu.permissionMode")}
                </Text>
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
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.cu.toolExposure")}
                </Text>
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
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.cu.maxShots")}
                </Text>
                <ThemedInput
                  testID="settings-cu-max-shots-input"
                  accessibilityLabel={t("settings.cu.maxShotsA11y")}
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
                    ? "min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-primary/50 bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name="image"
                  size={12}
                  class={cuSaveScreenshots() ? "tint-primary" : "tint-muted-foreground"}
                />
                <Text class="text-xs font-medium text-foreground">
                  {cuSaveScreenshots() ? t("settings.cu.saveShotsOn") : t("settings.cu.saveShotsOff")}
                </Text>
              </Button>
            </View>

            {cuPermissionMode() === "bounded" ? (
              <View class="rounded-lg border border-border bg-background p-3 gap-2">
                <Text class="text-xs text-muted-foreground">{t("settings.cu.boundedHint")}</Text>
                <View class="gap-1">
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.cu.manifestPath")}
                  </Text>
                  <ThemedInput
                    testID="settings-cu-manifest-input"
                    accessibilityLabel={t("settings.cu.manifestA11y")}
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
                      ? "self-start min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      : "self-start min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <AppIcon
                    name={cuApproveManifest() ? "shield-check" : "shield-alert"}
                    size={12}
                    class={cuApproveManifest() ? "tint-primary-foreground" : "tint-foreground"}
                  />
                  <Text
                    class={
                      cuApproveManifest()
                        ? "text-xs font-medium text-primary-foreground"
                        : "text-xs text-foreground"
                    }
                  >
                    {cuApproveManifest()
                      ? t("settings.cu.manifestApproved")
                      : t("settings.cu.manifestApprove")}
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
                      {t("settings.cu.commandPath")}
                    </Text>
                    <ThemedInput
                      testID="settings-cu-command-input"
                      accessibilityLabel={t("settings.cu.commandPathA11y")}
                      value={cuCommand()}
                      placeholder={t("settings.cu.commandPathPlaceholder")}
                      onChange={({ value }) => cuCommand.set(value)}
                      class="rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                    />
                  </View>

                  <View class="gap-1">
                    <Text class="text-xs font-medium text-foreground">
                      {t("settings.cu.socket")}
                    </Text>
                    <ThemedInput
                      testID="settings-cu-socket-input"
                      accessibilityLabel={t("settings.cu.socketA11y")}
                      value={cuSocket()}
                      placeholder={t("settings.cu.socketPlaceholder")}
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
                          ? t("settings.cu.textOnlyAuto")
                          : cuTextOnly()
                            ? t("settings.cu.textOnlyOn")
                            : t("settings.cu.textOnlyOff")}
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
                          ? t("settings.cu.overlayAuto")
                          : cuOverlay()
                            ? t("settings.cu.overlayOn")
                            : t("settings.cu.overlayOff")}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-direct-btn"
                      onPress={() => cuDirect.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuDirect() ? t("settings.cu.directOn") : t("settings.cu.directOff")}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-wayland-btn"
                      onPress={() => cuNativeWayland.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuNativeWayland()
                          ? t("settings.cu.waylandOn")
                          : t("settings.cu.waylandOff")}
                      </Text>
                    </Button>
                    <Button
                      testID="settings-cu-telemetry-btn"
                      onPress={() => cuTelemetry.update((v) => !v)}
                      class="min-h-7 justify-center rounded-md border border-border bg-card px-2.5 py-1 hover:bg-accent"
                    >
                      <Text class="text-xs text-foreground">
                        {cuTelemetry()
                          ? t("settings.cu.telemetryOn")
                          : t("settings.cu.telemetryOff")}
                      </Text>
                    </Button>
                  </View>

                  <View class="flex-row flex-wrap gap-3">
                    <View class="gap-1">
                      <Text class="text-xs font-medium text-foreground">
                        {t("settings.cu.startupTimeout")}
                      </Text>
                      <ThemedInput
                        testID="settings-cu-startup-timeout-input"
                        accessibilityLabel={t("settings.cu.startupTimeoutA11y")}
                        value={cuStartupTimeout()}
                        placeholder="30"
                        onChange={({ value }) => cuStartupTimeout.set(value)}
                        class="w-32 rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
                      />
                    </View>
                    <View class="gap-1">
                      <Text class="text-xs font-medium text-foreground">
                        {t("settings.cu.callTimeout")}
                      </Text>
                      <ThemedInput
                        testID="settings-cu-call-timeout-input"
                        accessibilityLabel={t("settings.cu.callTimeoutA11y")}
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
                accessibilityLabel={t("settings.cu.advancedA11y")}
                accessibilityState={{ expanded: cuAdvancedOpen() }}
                onPress={() => cuAdvancedOpen.update((v) => !v)}
                class="self-start flex-row items-center gap-1.5 rounded-md bg-transparent px-1.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon
                  name={cuAdvancedOpen() ? "chevron-down" : "chevron-right"}
                  size={12}
                  class="tint-muted-foreground"
                />
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("settings.cu.advancedToggle", { chevron: "" }).trim()}
                </Text>
              </View>
            </Collapsible>

            {store.computerUseMessage() ? (
              <Text testID="settings-cu-msg" class="text-xs font-medium text-ok">
                {`✓ ${store.computerUseMessage()}`}
              </Text>
            ) : null}
            {cuErr() ? (
              <Text
                testID="settings-cu-err"
                role="alert"
                class="text-xs font-medium text-destructive"
              >
                {`⚠ ${cuErr()}`}
              </Text>
            ) : null}

            <View class="flex-row flex-wrap gap-2 border-t border-border pt-3">
              <Button
                testID="settings-cu-save-btn"
                busy={cuSaving()}
                disabled={cuSaving()}
                onPress={() => void handleSaveComputerUse()}
                class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="save" size={12} class="tint-primary-foreground" />
                <Text class="text-xs font-medium text-primary-foreground">
                  {cuSaving() ? t("common.saving") : t("settings.cu.saveBtn")}
                </Text>
              </Button>
              <Button
                testID="settings-cu-reset-btn"
                accessibilityLabel={t("settings.cu.resetBtn")}
                tooltip={<AppTooltip label={t("settings.cu.resetBtn")} />}
                onPress={() => syncComputerUseForm(DEFAULT_COMPUTER_USE_CONFIG)}
                class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="undo-2" size={13} class="tint-foreground" />
              </Button>
            </View>
          </View>
        ) : null}

        {/* Project Trust, Daemon & Window Lifecycle, Home & Handoff */}
        {show("daemon") ? (
          <>
            <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {t("settings.trust.title")}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("settings.trust.description")}
                </Text>
              </View>
              {store.workspaces().length === 0 ? (
                <Text class="text-xs text-muted-foreground">{t("settings.trust.empty")}</Text>
              ) : (
                store.workspaces().map((ws) => (
                  <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
                    <View class="flex-1 min-w-0 gap-0.5">
                      <Text class="text-xs font-medium text-foreground">{ws.path}</Text>
                      <Text class={ws.trusted ? "text-xs text-ok" : "text-xs text-warn"}>
                        {ws.trusted ? t("settings.trust.trusted") : t("settings.trust.untrusted")}
                      </Text>
                    </View>
                    <Button
                      testID={ws.trusted ? "settings-revoke-trust-btn" : "settings-grant-trust-btn"}
                      onPress={() => void store.setWorkspaceTrust(ws.path, !ws.trusted)}
                      class={
                        ws.trusted
                          ? "shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          : "shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <AppIcon
                        name={ws.trusted ? "lock" : "shield-check"}
                        size={12}
                        class={ws.trusted ? "tint-destructive-foreground" : "tint-primary-foreground"}
                      />
                      <Text
                        class={
                          ws.trusted
                            ? "text-xs font-medium text-destructive-foreground"
                            : "text-xs font-medium text-primary-foreground"
                        }
                      >
                        {ws.trusted ? t("settings.trust.revoke") : t("settings.trust.grant")}
                      </Text>
                    </Button>
                  </View>
                ))
              )}
            </View>

            <View class="rounded-xl border border-border bg-card p-4 gap-3">
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {t("settings.daemon.title")}
                </Text>
                <Text testID="settings-daemon-status" class="text-xs text-muted-foreground">
                  {status()
                    ? t("settings.daemon.statusLine", {
                        pid: status()!.pid,
                        clients: status()!.attached_clients,
                        sessions: status()!.session_count,
                        turns: status()!.active_turns,
                        approvals: status()!.pending_approvals,
                      })
                    : t("settings.daemon.disconnected")}
                </Text>
                {Boolean(store.activeSnapshot()) ? (
                  <Text testID="settings-active-session-seq" class="text-xs text-muted-foreground">
                    {t("approvals.sessionSeq", {
                      session: store.activeSnapshot()?.session_meta.session_id.slice(0, 12) ?? "",
                      seq: store.activeSnapshot()?.snapshot_seq ?? 0,
                    })}
                  </Text>
                ) : null}
              </View>
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-xs text-foreground">{t("settings.daemon.idleTimeout")}</Text>
                <ThemedInput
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
                  class="min-h-7 flex-row items-center justify-center gap-1.5 rounded bg-secondary px-2.5 py-1 disabled:opacity-50"
                >
                  <AppIcon name="save" size={12} class="tint-secondary-foreground" />
                  <Text class="text-xs font-medium text-secondary-foreground">
                    {t("settings.daemon.saveTimeout")}
                  </Text>
                </Button>
              </View>
              <Text class="text-xs text-muted-foreground">{t("settings.daemon.serviceHint")}</Text>
              <View class="flex-row flex-wrap gap-2">
                <Button
                  testID="settings-refresh-status-btn"
                  accessibilityLabel={t("settings.daemon.refreshStatus")}
                  tooltip={<AppTooltip label={t("settings.daemon.refreshStatus")} />}
                  onPress={() => void store.refreshDaemonStatus()}
                  class="min-h-8 min-w-8 items-center justify-center rounded-lg border border-border bg-background px-2 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="refresh-cw" size={13} class="tint-foreground" />
                </Button>
                <Button
                  testID="settings-drain-btn"
                  onPress={() => void store.drainAndRestartDaemon(false)}
                  class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="rotate-cw" size={12} class="tint-secondary-foreground" />
                  <Text class="text-xs font-medium text-secondary-foreground">
                    {t("settings.daemon.drainSafe")}
                  </Text>
                </Button>
                <Button
                  testID="settings-force-drain-btn"
                  onPress={() => void store.drainAndRestartDaemon(true)}
                  class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-destructive px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="power" size={12} class="tint-destructive-foreground" />
                  <Text class="text-xs font-medium text-destructive-foreground">
                    {t("settings.daemon.forceDrain")}
                  </Text>
                </Button>
                <Button
                  testID="settings-tray-toggle-btn"
                  selected={store.minimizeToTray()}
                  onPress={() => store.setMinimizeToTray(!store.minimizeToTray())}
                  class={
                    store.minimizeToTray()
                      ? "min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-primary/50 bg-secondary px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <AppIcon name="panel-bottom" size={12} class="tint-foreground" />
                  <Text class="text-xs font-medium text-foreground">
                    {store.minimizeToTray()
                      ? t("settings.daemon.trayHide")
                      : t("settings.daemon.trayQuit")}
                  </Text>
                </Button>
              </View>
            </View>

            <RemoteAccessCard
              remote={store.remoteAccess}
              connected={() => store.connected()}
              copy={store.copyTextToClipboard}
            />

            <View
              testID="settings-home-card"
              class="rounded-xl border border-border bg-card p-4 gap-2"
            >
              <Text class="text-sm font-semibold text-foreground">{t("settings.home.title")}</Text>
              <Text testID="settings-home-path" class="text-xs font-medium text-foreground">
                {home()
                  ? t("settings.home.pathLine", {
                      path: home()!.read_path,
                      source: home()!.source,
                    })
                  : t("settings.home.unresolved")}
              </Text>
              {home() ? (
                <View class="gap-1">
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.home.ipcEndpoint", { endpoint: home()!.daemon_endpoint })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.home.trustStore", { path: home()!.trust_store_path })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.home.daemonBinary", {
                      path: home()!.daemon_binary ?? t("settings.home.daemonBinaryMissing"),
                    })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.home.agentBinary", {
                      path: home()!.agent_binary ?? t("settings.home.agentBinaryFallback"),
                    })}
                  </Text>
                  {home()!.legacy_exists ? (
                    <View class="gap-2 pt-2">
                      <Text class="text-xs text-warn">
                        {home()!.dual_home_notice
                          ? t("settings.home.dualHomeNotice", {
                              path: home()!.legacy_path ?? "~/.pi-python",
                            })
                          : t("settings.home.legacyHomeNotice", {
                              path: home()!.legacy_path ?? "~/.pi-python",
                              status: home()!.legacy_config_exists
                                ? t("settings.home.hasAgentToml")
                                : t("settings.home.noAgentToml"),
                            })}
                      </Text>
                      <View class="flex-row flex-wrap gap-2">
                        <Button
                          testID="settings-migrate-home-btn"
                          onPress={() => void store.migrateLegacyHome(false)}
                          class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <AppIcon name="folder-input" size={12} class="tint-primary-foreground" />
                          <Text class="text-xs font-medium text-primary-foreground">
                            {t("setup.migrateBtn")}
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
                    <Text
                      testID="settings-setup-err"
                      role="alert"
                      class="text-xs font-medium text-destructive"
                    >
                      {`⚠ ${store.setupError()}`}
                    </Text>
                  ) : null}
                </View>
              ) : null}
            </View>

            <View class="rounded-xl border border-border bg-card p-4 gap-2.5">
              <Text class="text-sm font-semibold text-foreground">
                {t("settings.handoff.title")}
              </Text>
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
                  class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-secondary px-3.5 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="external-link" size={12} class="tint-secondary-foreground" />
                  <Text class="text-xs font-medium text-secondary-foreground">
                    {t("settings.handoff.openWorkspace")}
                  </Text>
                </Button>
                <Button
                  testID="settings-handoff-terminal-btn"
                  onPress={() => void store.openActiveWorkspaceTerminal()}
                  class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="terminal" size={12} class="tint-foreground" />
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.handoff.openTerminal")}
                  </Text>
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
                    accessibilityLabel={t("settings.activity.ariaLabel")}
                    accessibilityState={{ expanded: activityOpen() }}
                    onPress={() => activityOpen.update((v) => !v)}
                    class="flex-row items-center justify-between rounded bg-transparent px-1 py-0.5 hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <View class="flex-row items-center gap-1.5">
                      <AppIcon
                        name={activityOpen() ? "chevron-down" : "chevron-right"}
                        size={12}
                        class="tint-muted-foreground"
                      />
                      <Text class="text-xs font-semibold text-foreground">
                        {t("settings.activity.toggle", {
                          chevron: "",
                          count: store.activityLog().length,
                        }).trim()}
                      </Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">
                      {activityOpen() ? t("common.hide") : t("common.show")}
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

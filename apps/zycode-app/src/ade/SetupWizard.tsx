import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";

type ProviderId = "openai" | "deepseek" | "anthropic" | "gemini";

const PROVIDER_DEFAULTS: Record<
  ProviderId,
  { apiKeyEnv: string; modelId: string; baseUrl: string }
> = {
  openai: {
    apiKeyEnv: "OPENAI_API_KEY",
    modelId: "gpt-4.1",
    baseUrl: "https://api.openai.com/v1",
  },
  deepseek: {
    apiKeyEnv: "DEEPSEEK_API_KEY",
    modelId: "deepseek-chat",
    baseUrl: "https://api.deepseek.com/v1",
  },
  anthropic: {
    apiKeyEnv: "ANTHROPIC_API_KEY",
    modelId: "claude-sonnet-4-5",
    baseUrl: "",
  },
  gemini: {
    apiKeyEnv: "GEMINI_API_KEY",
    modelId: "gemini-2.5-pro",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai/",
  },
};

function validateModelId(value: string): string | null {
  if (!value.trim()) return t("setup.modelIdErr");
  return null;
}

function validateBaseUrl(value: string): string | null {
  const v = value.trim();
  if (!v) return null;
  if (!/^https?:\/\/[^/\s]+(\/\S*)?$/i.test(v)) {
    return t("setup.baseUrlErr");
  }
  return null;
}

function validateEnvVar(value: string): string | null {
  const v = value.trim();
  if (!v) return t("setup.keyEnvEmptyErr");
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(v)) {
    return t("setup.keyEnvFormatErr");
  }
  return null;
}

export function OnboardingBanner(props: { store: AdeStore }) {
  const { store } = props;
  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();

  const needsMigration = () => Boolean(home()?.needs_migration);
  const needsModel = () => Boolean(cfg() && !cfg()!.has_model);
  const visible = () => !store.bannerDismissed() && (needsMigration() || needsModel());

  return (
    <>
      {visible() ? (
        <View
          testID="onboarding-banner"
          class="border-b border-border bg-card px-5 py-2 gap-1.5"
        >
          <View class="w-full max-w-3xl self-center gap-1.5 min-w-0">
            {needsMigration() && home() ? (
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="flex-1 min-w-0 text-xs text-foreground">
                  {home()!.dual_home_notice
                    ? t("setup.dualHomeBanner", { path: home()!.read_path })
                    : t("setup.legacyHomeBanner", { path: home()!.read_path })}
                </Text>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    testID="banner-migrate-home-btn"
                    onPress={() => void store.migrateLegacyHome(false)}
                    class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="folder-input" size={12} class="tint-primary-foreground" />
                    <Text class="text-xs font-medium text-primary-foreground">
                      {t("setup.migrateBtn")}
                    </Text>
                  </Button>
                  <Button
                    testID="banner-dismiss-btn"
                    accessibilityLabel={t("setup.dismissOnboardingA11y")}
                    onPress={() => store.bannerDismissed.set(true)}
                    class="min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-border bg-background px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="x" size={12} class="tint-muted-foreground" />
                    <Text class="text-xs text-muted-foreground">{t("common.dismiss")}</Text>
                  </Button>
                </View>
              </View>
            ) : null}

            {needsModel() ? (
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text class="flex-1 min-w-0 text-xs text-foreground">
                  {t("setup.noModelBanner", {
                    path: home()?.config_path ?? "~/.zycode/agent.toml",
                  })}
                </Text>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    testID="banner-open-setup-btn"
                    onPress={() => store.setupWizardOpen.set(true)}
                    class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="sliders-horizontal" size={12} class="tint-primary-foreground" />
                    <Text class="text-xs font-medium text-primary-foreground">
                      {t("setup.openSetupWizard")}
                    </Text>
                  </Button>
                  {!needsMigration() ? (
                    <Button
                      testID="banner-dismiss-btn"
                      accessibilityLabel={t("setup.dismissSetupA11y")}
                      onPress={() => store.bannerDismissed.set(true)}
                      class="min-h-7 flex-row items-center justify-center gap-1 rounded-md border border-border bg-background px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="x" size={12} class="tint-muted-foreground" />
                      <Text class="text-xs text-muted-foreground">{t("common.dismiss")}</Text>
                    </Button>
                  ) : null}
                </View>
              </View>
            ) : null}

            {store.setupMessage() ? (
              <Text testID="onboarding-setup-msg" class="text-xs font-medium text-ok">
                {`✓ ${store.setupMessage()}`}
              </Text>
            ) : null}
            {store.setupError() ? (
              <Text testID="onboarding-setup-err" class="text-xs font-medium text-destructive">
                {`⚠ ${store.setupError()}`}
              </Text>
            ) : null}
          </View>
        </View>
      ) : null}
    </>
  );
}

export function SetupWizard(props: { store: AdeStore; onClose?: () => void }) {
  const { store } = props;
  const existingCfg = store.configSummary();
  const initialProvider: ProviderId =
    existingCfg?.provider === "deepseek" ||
    existingCfg?.provider === "anthropic" ||
    existingCfg?.provider === "gemini"
      ? existingCfg.provider
      : "openai";

  const provider = signal<ProviderId>(initialProvider);
  const modelId = signal(existingCfg?.model_id ?? PROVIDER_DEFAULTS[initialProvider].modelId);
  const baseUrl = signal(existingCfg?.base_url ?? PROVIDER_DEFAULTS[initialProvider].baseUrl);
  const apiKeyEnv = signal(
    existingCfg?.api_key_env ?? PROVIDER_DEFAULTS[initialProvider].apiKeyEnv,
  );
  const apiKey = signal("");
  type PermissionChoice = "ask" | "auto" | "always-approve";
  const initialPermission: PermissionChoice =
    existingCfg?.permission === "auto" || existingCfg?.permission === "always-approve"
      ? existingCfg.permission
      : "ask";
  const permission = signal<PermissionChoice>(initialPermission);
  const initialThinking = existingCfg?.thinking_level?.trim() || "";
  const thinkingLevel = signal<string>(initialThinking || "off");
  const thinkingLevelTouched = signal(false);
  const saving = signal(false);

  // Validate fields only after interaction (blur) or submit attempt; clear immediately on fix.
  const touchedModel = signal(false);
  const touchedBaseUrl = signal(false);
  const touchedKeyEnv = signal(false);
  const submittedOnce = signal(false);

  const modelError = () =>
    touchedModel() || submittedOnce() ? validateModelId(modelId()) : null;
  const baseUrlError = () =>
    touchedBaseUrl() || submittedOnce() ? validateBaseUrl(baseUrl()) : null;
  const keyEnvError = () =>
    touchedKeyEnv() || submittedOnce() ? validateEnvVar(apiKeyEnv()) : null;

  const selectProvider = (next: ProviderId) => {
    const prevDefaults = PROVIDER_DEFAULTS[provider()];
    const nextDefaults = PROVIDER_DEFAULTS[next];
    provider.set(next);
    if (!modelId().trim() || modelId() === prevDefaults.modelId) {
      modelId.set(nextDefaults.modelId);
    }
    if (!baseUrl().trim() || baseUrl() === prevDefaults.baseUrl) {
      baseUrl.set(nextDefaults.baseUrl);
    }
    if (!apiKeyEnv().trim() || apiKeyEnv() === prevDefaults.apiKeyEnv) {
      apiKeyEnv.set(nextDefaults.apiKeyEnv);
    }
  };

  const handleSave = async () => {
    if (saving()) return;
    submittedOnce.set(true);
    if (
      validateModelId(modelId()) ||
      validateBaseUrl(baseUrl()) ||
      validateEnvVar(apiKeyEnv())
    ) {
      return;
    }

    // Always approve as the default of every new session: say what it does once more before it
    // is written to agent.toml (the menu asks for each session in the same words).
    if (permission() === "always-approve" && initialPermission !== "always-approve") {
      const confirm = await AlertDialog.show({
        title: t("dialogs.defaultAlwaysApprove.title"),
        description: t("dialogs.defaultAlwaysApprove.description"),
        actions: [
          { id: "cancel", label: t("common.cancel"), role: "cancel" },
          { id: "enable", label: t("dialogs.defaultAlwaysApprove.confirm"), role: "destructive" },
        ],
        closeOnEscape: true,
        closeOnBackdropPress: false,
      });
      if (confirm.action !== "enable") return;
    }

    saving.set(true);
    try {
      const saved = await store.saveInitialConfig({
        provider: provider(),
        model_id: modelId().trim(),
        base_url: baseUrl().trim() || null,
        api_key_env: apiKeyEnv().trim(),
        api_key: apiKey().trim() || null,
        permission: permission(),
        thinking_level:
          thinkingLevelTouched() || !initialThinking ? thinkingLevel() : null,
      });
      if (saved) {
        apiKey.set("");
        props.onClose?.();
      }
    } finally {
      saving.set(false);
    }
  };

  const home = () => store.homeInfo();

  return (
    <Scroll class="flex-1 bg-background" contentClass="p-6 gap-4">
      <View
        testID="setup-wizard-card"
        class="w-full max-w-2xl self-center rounded-xl border border-border bg-card p-6 gap-5"
      >
        <View class="flex-row items-start justify-between gap-3">
          <View class="flex-1 min-w-0 gap-1">
            <Text role="header" accessibilityLevel={2} class="text-base font-semibold text-foreground">
              {t("setup.title")}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {t("setup.activeHome", {
                path: home()?.read_path ?? "~/.zycode",
                source: home()?.source ?? "default",
              })}
            </Text>
          </View>
          <Button
            testID="setup-close-btn"
            accessibilityLabel={t("setup.skipA11y")}
            onPress={() => {
              store.setupWizardDismissed.set(true);
              store.setupWizardOpen.set(false);
              props.onClose?.();
            }}
            class="shrink-0 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="x" size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">{t("setup.skipBtn")}</Text>
          </Button>
        </View>

        {/* Step A: Legacy ~/.pi-python migration if detected */}
        {home()?.legacy_exists ? (
          <View
            testID="setup-migration-section"
            class="rounded-lg border border-warn/40 bg-background p-4 gap-2.5"
          >
            <Text class="text-sm font-semibold text-foreground">{t("setup.legacyTitle")}</Text>
            <Text class="text-xs text-muted-foreground">
              {t("setup.legacyBody", {
                path: home()!.legacy_path ?? "~/.pi-python",
                status: home()!.legacy_config_exists
                  ? t("setup.hasAgentToml")
                  : t("setup.noAgentToml"),
              })}
            </Text>
            <View class="flex-row flex-wrap gap-2">
              <Button
                testID="setup-migrate-btn"
                onPress={() => void store.migrateLegacyHome(false)}
                class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="folder-input" size={12} class="tint-primary-foreground" />
                <Text class="text-xs font-medium text-primary-foreground">
                  {t("setup.migrateBtn")}
                </Text>
              </Button>
            </View>
          </View>
        ) : null}

        {/* Step B: Model & API key setup */}
        <View class="gap-4">
          <View class="gap-0.5">
            <Text class="text-sm font-semibold text-foreground">
              {t("setup.defaultModelTitle")}
            </Text>
            <Text class="text-xs text-muted-foreground">{t("setup.defaultModelHint")}</Text>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("setup.providerLabel")}</Text>
            <View class="flex-row flex-wrap gap-2">
              {(["openai", "deepseek", "anthropic", "gemini"] as const).map((p) => (
                <Button
                  testID={`setup-provider-${p}`}
                  selected={provider() === p}
                  onPress={() => selectProvider(p)}
                  class={
                    provider() === p
                      ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <Text
                    class={
                      provider() === p
                        ? "text-xs font-medium text-primary-foreground"
                        : "text-xs text-foreground"
                    }
                  >
                    {t(`setup.providers.${p}.label`)}
                  </Text>
                </Button>
              ))}
            </View>
            <Text class="text-xs text-muted-foreground">
              {t(`setup.providers.${provider()}.hint`)}
            </Text>
          </View>

          <View class="gap-1">
            <Text class="text-xs font-medium text-foreground">{t("setup.modelIdLabel")}</Text>
            <Text class="text-xs text-muted-foreground">{t("setup.modelIdHint")}</Text>
            <Input
              autoCapitalize="none"
              autoCorrect={false}
              testID="setup-model-id-input"
              accessibilityLabel={t("setup.modelIdLabel")}
              value={modelId()}
              placeholder="gpt-4.1"
              onChange={({ value }) => modelId.set(value)}
              onBlur={() => touchedModel.set(true)}
              class={
                modelError()
                  ? "rounded-lg border border-destructive bg-background px-3 py-2 text-xs text-foreground focus:border-destructive"
                  : "rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
              }
            />
            {modelError() ? (
              <Text
                testID="setup-model-id-err"
                role="alert"
                class="text-xs font-medium text-destructive"
              >
                {`⚠ ${modelError()}`}
              </Text>
            ) : null}
          </View>

          <View class="gap-1">
            <Text class="text-xs font-medium text-foreground">{t("setup.baseUrlLabel")}</Text>
            <Text class="text-xs text-muted-foreground">{t("setup.baseUrlHint")}</Text>
            <Input
              autoCapitalize="none"
              autoCorrect={false}
              testID="setup-base-url-input"
              accessibilityLabel={t("setup.baseUrlLabel")}
              value={baseUrl()}
              placeholder="https://api.openai.com/v1"
              onChange={({ value }) => baseUrl.set(value)}
              onBlur={() => touchedBaseUrl.set(true)}
              class={
                baseUrlError()
                  ? "rounded-lg border border-destructive bg-background px-3 py-2 text-xs text-foreground focus:border-destructive"
                  : "rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
              }
            />
            {baseUrlError() ? (
              <Text
                testID="setup-base-url-err"
                role="alert"
                class="text-xs font-medium text-destructive"
              >
                {`⚠ ${baseUrlError()}`}
              </Text>
            ) : null}
          </View>

          <View class="flex-row gap-3">
            <View class="flex-1 min-w-0 gap-1">
              <Text class="text-xs font-medium text-foreground">{t("setup.keyEnvLabel")}</Text>
              <Text class="text-xs text-muted-foreground">{t("setup.keyEnvHint")}</Text>
              <Input
                autoCapitalize="none"
                autoCorrect={false}
                testID="setup-key-env-input"
                accessibilityLabel={t("setup.keyEnvA11y")}
                value={apiKeyEnv()}
                placeholder="OPENAI_API_KEY"
                onChange={({ value }) => apiKeyEnv.set(value)}
                onBlur={() => touchedKeyEnv.set(true)}
                class={
                  keyEnvError()
                    ? "rounded-lg border border-destructive bg-background px-3 py-2 text-xs text-foreground focus:border-destructive"
                    : "rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
                }
              />
              {keyEnvError() ? (
                <Text
                  testID="setup-key-env-err"
                  role="alert"
                  class="text-xs font-medium text-destructive"
                >
                  {`⚠ ${keyEnvError()}`}
                </Text>
              ) : null}
            </View>
            <View class="flex-1 min-w-0 gap-1">
              <Text class="text-xs font-medium text-foreground">{t("setup.apiKeyLabel")}</Text>
              <Text class="text-xs text-muted-foreground">{t("setup.apiKeyHint")}</Text>
              <Input
                autoCapitalize="none"
                autoCorrect={false}
                testID="setup-api-key-input"
                accessibilityLabel={t("setup.apiKeyLabel")}
                value={apiKey()}
                masked
                placeholder={
                  existingCfg?.has_api_key ? t("setup.apiKeyPlaceholderSet") : "sk-..."
                }
                onChange={({ value }) => apiKey.set(value)}
                class="rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
              />
            </View>
          </View>

          <View class="flex-row flex-wrap gap-6 pt-1">
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">{t("setup.defaultPermLabel")}</Text>
              <View class="flex-row gap-1.5">
                {(["ask", "auto", "always-approve"] as const).map((m) => (
                  <Button
                    testID={`setup-perm-${m}`}
                    selected={permission() === m}
                    onPress={() => permission.set(m)}
                    class={
                      permission() === m
                        ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        permission() === m
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {m}
                    </Text>
                  </Button>
                ))}
              </View>
              {permission() === "always-approve" ? (
                <Text
                  testID="setup-perm-always-approve-note"
                  class="max-w-xs text-xs text-destructive"
                >
                  {t("setup.alwaysApproveNote")}
                </Text>
              ) : null}
            </View>

            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">{t("setup.thinkingLabel")}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                {(["off", "minimal", "low", "medium", "high", "xhigh", "max"] as const).map(
                  (lvl) => (
                    <Button
                      testID={`setup-thinking-${lvl}`}
                      selected={thinkingLevel() === lvl}
                      onPress={() => {
                        thinkingLevel.set(lvl);
                        thinkingLevelTouched.set(true);
                      }}
                      class={
                        thinkingLevel() === lvl
                          ? "min-h-8 justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                          : "min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <Text
                        class={
                          thinkingLevel() === lvl
                            ? "text-xs font-medium text-primary-foreground"
                            : "text-xs text-foreground"
                        }
                      >
                        {lvl}
                      </Text>
                    </Button>
                  ),
                )}
              </View>
            </View>
          </View>

          {store.setupMessage() ? (
            <Text testID="setup-wizard-msg" class="text-xs font-medium text-ok">
              {`✓ ${store.setupMessage()}`}
            </Text>
          ) : null}
          {store.setupError() ? (
            <Text
              testID="setup-wizard-err"
              role="alert"
              class="text-xs font-medium text-destructive"
            >
              {`⚠ ${store.setupError()}`}
            </Text>
          ) : null}

          <View class="flex-row items-center gap-2 border-t border-border pt-4">
            <Button
              testID="setup-save-btn"
              busy={saving()}
              disabled={saving()}
              onPress={() => void handleSave()}
              class="min-h-9 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="save" size={13} class="tint-primary-foreground" />
              <Text class="text-xs font-semibold text-primary-foreground">
                {saving() ? t("common.saving") : t("setup.saveBtn")}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

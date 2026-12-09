import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";
import type { AdeStore } from "./store";

type ProviderId = "openai" | "deepseek" | "anthropic" | "gemini";

const PROVIDER_DEFAULTS: Record<
  ProviderId,
  { label: string; apiKeyEnv: string; modelId: string; baseUrl: string; hint: string }
> = {
  openai: {
    label: "OpenAI / Compatible",
    apiKeyEnv: "OPENAI_API_KEY",
    modelId: "gpt-4.1",
    baseUrl: "https://api.openai.com/v1",
    hint: "Works out-of-the-box with bundled zycode-agent (OpenAI, DeepSeek/OpenRouter/local gateways).",
  },
  deepseek: {
    label: "DeepSeek",
    apiKeyEnv: "DEEPSEEK_API_KEY",
    modelId: "deepseek-chat",
    baseUrl: "https://api.deepseek.com/v1",
    hint: "DeepSeek native provider (uses langchain-deepseek when Python agent is installed; or pick OpenAI / Compatible with DeepSeek base_url for the bundled agent).",
  },
  anthropic: {
    label: "Anthropic",
    apiKeyEnv: "ANTHROPIC_API_KEY",
    modelId: "claude-sonnet-4-5",
    baseUrl: "",
    hint: "Anthropic native provider (requires Python agent with langchain-anthropic).",
  },
  gemini: {
    label: "Google Gemini",
    apiKeyEnv: "GEMINI_API_KEY",
    modelId: "gemini-2.5-pro",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai/",
    hint: "Google Gemini via OpenAI-compatible gateway or native langchain-google-genai.",
  },
};

function validateModelId(value: string): string | null {
  if (!value.trim()) return "Enter a model ID (for example: gpt-4.1).";
  return null;
}

function validateBaseUrl(value: string): string | null {
  const v = value.trim();
  if (!v) return null;
  if (!/^https?:\/\/[^/\s]+(\/\S*)?$/i.test(v)) {
    return "Base URL must start with http:// or https:// followed by a host.";
  }
  return null;
}

function validateEnvVar(value: string): string | null {
  const v = value.trim();
  if (!v) return "Enter the environment variable name holding your API key.";
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(v)) {
    return "Use letters, numbers, and underscores only (for example: OPENAI_API_KEY).";
  }
  return null;
}

export function OnboardingBanner(props: { store: AdeStore }) {
  const { store } = props;
  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();

  const needsMigration = () => Boolean(home()?.needs_migration);
  const needsModel = () => Boolean(cfg() && !cfg()!.has_model);

  if (store.bannerDismissed() || (!needsMigration() && !needsModel())) {
    return null;
  }

  return (
    <View
      testID="onboarding-banner"
      class="border-b border-border bg-card px-5 py-2 gap-1.5"
    >
      <View class="w-full max-w-3xl self-center gap-1.5">
        {needsMigration() && home() ? (
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="flex-1 text-xs text-foreground">
              {home()!.dual_home_notice
                ? `⚠ Detected legacy ~/.pi-python alongside ${home()!.read_path} — migrate to copy config and sessions.`
                : `⚠ Using legacy home ${home()!.read_path} — migrate to ~/.zycode (original kept as backup).`}
            </Text>
            <View class="flex-row items-center gap-1.5">
              <Button
                testID="banner-migrate-home-btn"
                onPress={() => void store.migrateLegacyHome(false)}
                class="min-h-7 justify-center rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-primary-foreground">
                  Migrate ~/.pi-python → ~/.zycode
                </Text>
              </Button>
              <Button
                testID="banner-dismiss-btn"
                accessibilityLabel="Dismiss onboarding banner"
                onPress={() => store.bannerDismissed.set(true)}
                class="min-h-7 justify-center rounded-md border border-border bg-background px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs text-muted-foreground">Dismiss</Text>
              </Button>
            </View>
          </View>
        ) : null}

        {needsModel() ? (
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="flex-1 text-xs text-foreground">
              {`⚠ No default model configured yet (${home()?.config_path ?? "~/.zycode/agent.toml"}).`}
            </Text>
            <View class="flex-row items-center gap-1.5">
              <Button
                testID="banner-open-setup-btn"
                onPress={() => store.setupWizardOpen.set(true)}
                class="min-h-7 justify-center rounded-md bg-primary px-2.5 py-1 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-primary-foreground">Open Setup Wizard</Text>
              </Button>
              {!needsMigration() ? (
                <Button
                  testID="banner-dismiss-btn"
                  accessibilityLabel="Dismiss setup banner"
                  onPress={() => store.bannerDismissed.set(true)}
                  class="min-h-7 justify-center rounded-md border border-border bg-background px-2 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Text class="text-xs text-muted-foreground">Dismiss</Text>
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
        title: "Make Always-Approve the default?",
        description:
          "New sessions in a trusted workspace start in always-approve: shell commands, file writes, and file edits run without asking. Sessions in a workspace without Project Trust start in ask.",
        actions: [
          { id: "cancel", label: "Cancel", role: "cancel" },
          { id: "enable", label: "Make Always-Approve the Default", role: "destructive" },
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
          <View class="flex-1 gap-1">
            <Text role="header" accessibilityLevel={2} class="text-base font-semibold text-foreground">
              Configure zycode
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Active home: ${home()?.read_path ?? "~/.zycode"} (${home()?.source ?? "default"})`}
            </Text>
          </View>
          <Button
            testID="setup-close-btn"
            accessibilityLabel="Skip initial setup"
            onPress={() => {
              store.setupWizardDismissed.set(true);
              store.setupWizardOpen.set(false);
              props.onClose?.();
            }}
            class="min-h-8 justify-center rounded-lg border border-border bg-background px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Text class="text-xs font-medium text-foreground">Skip / Close</Text>
          </Button>
        </View>

        {/* Step A: Legacy ~/.pi-python migration if detected */}
        {home()?.legacy_exists ? (
          <View
            testID="setup-migration-section"
            class="rounded-lg border border-warn/40 bg-background p-4 gap-2.5"
          >
            <Text class="text-sm font-semibold text-foreground">
              Existing ~/.pi-python Directory Detected
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Found ${home()!.legacy_path} (${home()!.legacy_config_exists ? "contains agent.toml" : "no agent.toml"}). Migrating copies your config, local.env, sessions, skills, and project trust into ~/.zycode without modifying ~/.pi-python.`}
            </Text>
            <View class="flex-row flex-wrap gap-2">
              <Button
                testID="setup-migrate-btn"
                onPress={() => void store.migrateLegacyHome(false)}
                class="min-h-8 justify-center rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Text class="text-xs font-medium text-primary-foreground">
                  Migrate ~/.pi-python → ~/.zycode
                </Text>
              </Button>
            </View>
          </View>
        ) : null}

        {/* Step B: Model & API key setup */}
        <View class="gap-4">
          <View class="gap-0.5">
            <Text class="text-sm font-semibold text-foreground">Default Model</Text>
            <Text class="text-xs text-muted-foreground">
              Writes settings to agent.toml and keeps your API key in private local.env.
            </Text>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">Provider</Text>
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
                    {PROVIDER_DEFAULTS[p].label}
                  </Text>
                </Button>
              ))}
            </View>
            <Text class="text-xs text-muted-foreground">{PROVIDER_DEFAULTS[provider()].hint}</Text>
          </View>

          <View class="gap-1">
            <Text class="text-xs font-medium text-foreground">Model ID</Text>
            <Text class="text-xs text-muted-foreground">
              Exact identifier sent to your provider (for example: gpt-4.1, deepseek-chat).
            </Text>
            <Input
              testID="setup-model-id-input"
              accessibilityLabel="Model ID"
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
              <Text testID="setup-model-id-err" role="alert" class="text-xs font-medium text-destructive">
                {`⚠ ${modelError()}`}
              </Text>
            ) : null}
          </View>

          <View class="gap-1">
            <Text class="text-xs font-medium text-foreground">Base URL (optional)</Text>
            <Text class="text-xs text-muted-foreground">
              Include https:// when using a gateway, proxy, or OpenAI-compatible server.
            </Text>
            <Input
              testID="setup-base-url-input"
              accessibilityLabel="Base URL"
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
              <Text testID="setup-base-url-err" role="alert" class="text-xs font-medium text-destructive">
                {`⚠ ${baseUrlError()}`}
              </Text>
            ) : null}
          </View>

          <View class="flex-row gap-3">
            <View class="flex-1 gap-1">
              <Text class="text-xs font-medium text-foreground">API Key Env Variable</Text>
              <Text class="text-xs text-muted-foreground">
                Env var name (e.g. OPENAI_API_KEY).
              </Text>
              <Input
                testID="setup-key-env-input"
                accessibilityLabel="API key environment variable name"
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
                <Text testID="setup-key-env-err" role="alert" class="text-xs font-medium text-destructive">
                  {`⚠ ${keyEnvError()}`}
                </Text>
              ) : null}
            </View>
            <View class="flex-1 gap-1">
              <Text class="text-xs font-medium text-foreground">API Key</Text>
              <Text class="text-xs text-muted-foreground">
                Saved to OS Keychain or 0600 local.env; leave blank if set in env.
              </Text>
              <Input
                testID="setup-api-key-input"
                accessibilityLabel="API key"
                value={apiKey()}
                masked
                placeholder={
                  existingCfg?.has_api_key ? "Already configured (leave blank to keep)" : "sk-..."
                }
                onChange={({ value }) => apiKey.set(value)}
                class="rounded-lg border border-input bg-background px-3 py-2 text-xs text-foreground focus:border-ring"
              />
            </View>
          </View>

          <View class="flex-row flex-wrap gap-6 pt-1">
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">Default Permission Mode</Text>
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
                <Text testID="setup-perm-always-approve-note" class="max-w-xs text-xs text-destructive">
                  Every tool call runs with no question, bash too. Only in a workspace with Project
                  Trust; other sessions start in ask.
                </Text>
              ) : null}
            </View>

            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">Thinking Level</Text>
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
            <Text testID="setup-wizard-err" role="alert" class="text-xs font-medium text-destructive">
              {`⚠ ${store.setupError()}`}
            </Text>
          ) : null}

          <View class="flex-row items-center gap-2 border-t border-border pt-4">
            <Button
              testID="setup-save-btn"
              busy={saving()}
              disabled={saving()}
              onPress={() => void handleSave()}
              class="min-h-9 justify-center rounded-lg bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Text class="text-xs font-semibold text-primary-foreground">
                {saving() ? "Saving..." : "Save Configuration & Connect"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

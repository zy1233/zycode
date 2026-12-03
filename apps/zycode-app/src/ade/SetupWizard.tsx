import { Scroll, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
import type { AdeStore } from "./store";

type ProviderId = "openai" | "deepseek" | "anthropic";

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
};

export function OnboardingBanner(props: { store: AdeStore }) {
  const { store } = props;
  const home = () => store.homeInfo();
  const cfg = () => store.configSummary();

  const needsMigration = () => Boolean(home()?.needs_migration);
  const needsModel = () => Boolean(cfg() && !cfg()!.has_model);

  if (!needsMigration() && !needsModel()) {
    return null;
  }

  return (
    <View
      testID="onboarding-banner"
      class="border-b border-border bg-card px-4 py-2.5 gap-2"
    >
      {needsMigration() && home() ? (
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="flex-1 gap-0.5">
            <Text class="text-xs font-semibold text-foreground">
              {home()!.dual_home_notice
                ? `Detected legacy ~/.pi-python alongside ${home()!.read_path}`
                : `Using legacy home ${home()!.read_path} (${home()!.config_exists ? "agent.toml loaded" : "no agent.toml yet"})`}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {home()!.dual_home_notice && home()!.legacy_config_exists && !home()!.config_exists
                ? `Your existing config is in ${home()!.legacy_path}. Migrate now to copy agent.toml, local.env, sessions, and trust rules into ~/.zycode.`
                : `You can migrate ${home()!.legacy_path ?? "~/.pi-python"} into ~/.zycode with one click (original folder stays intact as backup).`}
            </Text>
          </View>
          <Button
            testID="banner-migrate-home-btn"
            onPress={() => void store.migrateLegacyHome(false)}
            class="rounded-md bg-primary px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-primary-foreground">
              Migrate ~/.pi-python → ~/.zycode
            </Text>
          </Button>
        </View>
      ) : null}

      {needsModel() ? (
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="flex-1 gap-0.5">
            <Text class="text-xs font-semibold text-foreground">
              Initial setup required: no model configured in agent.toml
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Config path: ${home()?.config_path ?? "~/.zycode/agent.toml"}`}
            </Text>
          </View>
          <Button
            testID="banner-open-setup-btn"
            onPress={() => store.setupWizardOpen.set(true)}
            class="rounded-md bg-primary px-3 py-1.5"
          >
            <Text class="text-xs font-medium text-primary-foreground">Open Setup Wizard</Text>
          </Button>
        </View>
      ) : null}

      {store.setupMessage() ? (
        <Text testID="onboarding-setup-msg" class="text-xs text-foreground">
          {store.setupMessage()}
        </Text>
      ) : null}
      {store.setupError() ? (
        <Text testID="onboarding-setup-err" class="text-xs text-destructive">
          {store.setupError()}
        </Text>
      ) : null}
    </View>
  );
}

export function SetupWizard(props: { store: AdeStore; onClose?: () => void }) {
  const { store } = props;
  const existingCfg = store.configSummary();
  const initialProvider: ProviderId =
    existingCfg?.provider === "deepseek" || existingCfg?.provider === "anthropic"
      ? existingCfg.provider
      : "openai";

  const provider = signal<ProviderId>(initialProvider);
  const modelId = signal(existingCfg?.model_id ?? PROVIDER_DEFAULTS[initialProvider].modelId);
  const baseUrl = signal(existingCfg?.base_url ?? PROVIDER_DEFAULTS[initialProvider].baseUrl);
  const apiKeyEnv = signal(
    existingCfg?.api_key_env ?? PROVIDER_DEFAULTS[initialProvider].apiKeyEnv,
  );
  const apiKey = signal("");
  const permission = signal<"ask" | "auto">(
    existingCfg?.permission === "auto" ? "auto" : "ask",
  );
  const thinkingLevel = signal<"off" | "medium" | "high" | "max">(
    existingCfg?.thinking_level === "medium" ||
      existingCfg?.thinking_level === "high" ||
      existingCfg?.thinking_level === "max"
      ? existingCfg.thinking_level
      : "off",
  );
  const saving = signal(false);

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
    saving.set(true);
    try {
      const saved = await store.saveInitialConfig({
        provider: provider(),
        model_id: modelId().trim(),
        base_url: baseUrl().trim() || null,
        api_key_env: apiKeyEnv().trim(),
        api_key: apiKey().trim() || null,
        permission: permission(),
        thinking_level: thinkingLevel(),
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
    <Scroll class="flex-1 bg-background" contentClass="p-5 gap-4">
      <View
        testID="setup-wizard-card"
        class="rounded-lg border border-border bg-card p-5 gap-4"
      >
        <View class="flex-row items-center justify-between gap-2">
          <View class="gap-0.5">
            <Text class="text-base font-semibold text-foreground">
              Welcome to zycode — Initial Setup & Home Migration
            </Text>
            <Text class="text-xs text-muted-foreground">
              {`Active home: ${home()?.read_path ?? "~/.zycode"} (source=${home()?.source ?? "default"})`}
            </Text>
          </View>
          <Button
            testID="setup-close-btn"
            onPress={() => {
              store.setupWizardDismissed.set(true);
              store.setupWizardOpen.set(false);
              props.onClose?.();
            }}
            class="rounded border border-border bg-background px-2.5 py-1.5"
          >
            <Text class="text-xs text-foreground">Skip / Close</Text>
          </Button>
        </View>

        {/* Step A: Legacy ~/.pi-python migration if detected */}
        {home()?.legacy_exists ? (
          <View
            testID="setup-migration-section"
            class="rounded-md border border-border bg-background p-3.5 gap-2"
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
                class="rounded-md bg-primary px-3 py-1.5"
              >
                <Text class="text-xs font-medium text-primary-foreground">
                  Migrate ~/.pi-python → ~/.zycode
                </Text>
              </Button>
            </View>
          </View>
        ) : null}

        {/* Step B: Model & API key setup */}
        <View class="gap-3">
          <Text class="text-sm font-semibold text-foreground">
            Configure Default Model (writes agent.toml & private local.env)
          </Text>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">Provider</Text>
            <View class="flex-row flex-wrap gap-2">
              {(["openai", "deepseek", "anthropic"] as const).map((p) => (
                <Button
                  testID={`setup-provider-${p}`}
                  onPress={() => selectProvider(p)}
                  class={
                    provider() === p
                      ? "rounded-md bg-primary px-3 py-1.5"
                      : "rounded-md border border-border bg-background px-3 py-1.5"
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
            <Input
              testID="setup-model-id-input"
              value={modelId()}
              placeholder="gpt-4.1"
              onChange={({ value }) => modelId.set(value)}
              class="rounded-md border border-border bg-background px-3 py-2 text-xs text-foreground"
            />
          </View>

          <View class="gap-1">
            <Text class="text-xs font-medium text-foreground">
              Base URL (optional — for gateways / proxies / OpenAI-compatible endpoints)
            </Text>
            <Input
              testID="setup-base-url-input"
              value={baseUrl()}
              placeholder="https://api.openai.com/v1"
              onChange={({ value }) => baseUrl.set(value)}
              class="rounded-md border border-border bg-background px-3 py-2 text-xs text-foreground"
            />
          </View>

          <View class="flex-row gap-3">
            <View class="flex-1 gap-1">
              <Text class="text-xs font-medium text-foreground">API Key Env Variable</Text>
              <Input
                testID="setup-key-env-input"
                value={apiKeyEnv()}
                placeholder="OPENAI_API_KEY"
                onChange={({ value }) => apiKeyEnv.set(value)}
                class="rounded-md border border-border bg-background px-3 py-2 text-xs text-foreground"
              />
            </View>
            <View class="flex-1 gap-1">
              <Text class="text-xs font-medium text-foreground">
                API Key (saved only to local.env; leave blank if already set in env)
              </Text>
              <Input
                testID="setup-api-key-input"
                value={apiKey()}
                masked
                placeholder={existingCfg?.has_api_key ? "Already configured (leave blank to keep)" : "sk-..."}
                onChange={({ value }) => apiKey.set(value)}
                class="rounded-md border border-border bg-background px-3 py-2 text-xs text-foreground"
              />
            </View>
          </View>

          <View class="flex-row flex-wrap gap-4">
            <View class="gap-1">
              <Text class="text-xs font-medium text-foreground">Default Permission Mode</Text>
              <View class="flex-row gap-1.5">
                {(["ask", "auto"] as const).map((m) => (
                  <Button
                    testID={`setup-perm-${m}`}
                    onPress={() => permission.set(m)}
                    class={
                      permission() === m
                        ? "rounded bg-primary px-2.5 py-1"
                        : "rounded border border-border bg-background px-2.5 py-1"
                    }
                  >
                    <Text
                      class={
                        permission() === m
                          ? "text-xs text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {m}
                    </Text>
                  </Button>
                ))}
              </View>
            </View>

            <View class="gap-1">
              <Text class="text-xs font-medium text-foreground">Thinking Level</Text>
              <View class="flex-row gap-1.5">
                {(["off", "medium", "high", "max"] as const).map((lvl) => (
                  <Button
                    testID={`setup-thinking-${lvl}`}
                    onPress={() => thinkingLevel.set(lvl)}
                    class={
                      thinkingLevel() === lvl
                        ? "rounded bg-primary px-2.5 py-1"
                        : "rounded border border-border bg-background px-2.5 py-1"
                    }
                  >
                    <Text
                      class={
                        thinkingLevel() === lvl
                          ? "text-xs text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {lvl}
                    </Text>
                  </Button>
                ))}
              </View>
            </View>
          </View>

          {store.setupMessage() ? (
            <Text testID="setup-wizard-msg" class="text-xs text-foreground">
              {store.setupMessage()}
            </Text>
          ) : null}
          {store.setupError() ? (
            <Text testID="setup-wizard-err" class="text-xs text-destructive">
              {store.setupError()}
            </Text>
          ) : null}

          <View class="flex-row items-center gap-2 pt-1">
            <Button
              testID="setup-save-btn"
              onPress={() => void handleSave()}
              class="rounded-md bg-primary px-4 py-2"
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {saving() ? "Saving..." : "Save Configuration & Connect"}
              </Text>
            </Button>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

// Avatar Studio modal dialog: browse built-in 6-mood mascots, customize assistant name &
// optional persona, generate 4 BYOK AI portrait candidates & 5 reference-edited mood poses
// (plus dress-up/outfit edits), and import local images/GIFs/short video loops.

import { effect, Image, linkedSignal, Scroll, signal, Text, View } from "nsh";
import { Button, Dialog } from "nsh/base";
import { AvatarPortrait } from "./AvatarPortrait";
import {
  ALL_AVATAR_MOODS,
  AVATAR_INSPIRATION_KEYS,
  AVATAR_STYLES,
  type AvatarFaceManifest,
  type AvatarMood,
  type AvatarStudioTab,
  type AvatarStyleId,
  BUILTIN_AVATAR_PRESETS,
  type CandidateBatchResult,
  isCustomFaceId,
} from "./avatarModel";
import type { TranslationKey } from "nsh/i18n";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import { ThemedInput } from "./ThemedInput";
import { GHOST_ICON_BTN } from "./uiStyles";

const IMAGE_PROVIDER_OPTIONS: readonly { id: string; labelKey: TranslationKey }[] = [
  { id: "", labelKey: "avatar.provider.auto" },
  { id: "openai", labelKey: "avatar.provider.openai" },
  { id: "gemini", labelKey: "avatar.provider.gemini" },
  { id: "dashscope", labelKey: "avatar.provider.dashscope" },
  { id: "openai-compatible", labelKey: "avatar.provider.openaiCompatible" },
];

function moodLabel(mood: AvatarMood): string {
  switch (mood) {
    case "thinking":
      return t("avatar.mood.thinking");
    case "working":
      return t("avatar.mood.working");
    case "waiting_approval":
      return t("avatar.mood.waitingApproval");
    case "done":
      return t("avatar.mood.done");
    case "error":
      return t("avatar.mood.error");
    default:
      return t("avatar.mood.idle");
  }
}

export function AvatarStudioDialog(props: { store: AdeStore }) {
  const store = props.store;

  const activeTab = linkedSignal<AvatarStudioTab>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarStudioTab();
  });
  const previewMood = signal<AvatarMood>("idle");

  // Header & persona drafts follow active config & studio open requests cleanly via linkedSignal
  const nameDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().name || "Pipi";
  });
  const personaDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().persona || "";
  });

  // Generate / Dress-up state
  const editMode = linkedSignal<boolean>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarStudioEditMode();
  });
  const genPrompt = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarStudioPrompt();
  });
  const genStyle = signal<AvatarStyleId>("plush-3d");
  const genRefPath = signal("");
  const generating = signal(false);
  const generatingPosesFor = signal<string | null>(null);
  const candidateBatch = signal<CandidateBatchResult | null>(null);
  const lastAdoptedFace = signal<AvatarFaceManifest | null>(null);

  // Collapsible BYOK image provider overrides
  const providerPanelOpen = signal(false);
  const providerDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().image_provider ?? "";
  });
  const modelDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().image_model ?? "";
  });
  const baseUrlDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().image_base_url ?? "";
  });
  const keyEnvDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarConfig().image_api_key_env ?? "";
  });

  // Import tab state
  const importPath = signal("");
  const importName = signal("");
  const importMood = signal<AvatarMood>("idle");
  const importIntoActiveFace = signal(false);

  // Feedback banners reset cleanly when Studio opens for a fresh request
  const statusNotice = linkedSignal<string | null>(() => {
    void store.avatarStudioRequestSeq();
    return null;
  });
  const statusError = linkedSignal<string | null>(() => {
    void store.avatarStudioRequestSeq();
    return null;
  });

  const clearFeedback = () => {
    statusNotice.set(null);
    statusError.set(null);
  };

  const syncFromConfig = () => {
    const cfg = store.avatarConfig();
    nameDraft.set(cfg.name || "Pipi");
    personaDraft.set(cfg.persona || "");
    providerDraft.set(cfg.image_provider ?? "");
    modelDraft.set(cfg.image_model ?? "");
    baseUrlDraft.set(cfg.image_base_url ?? "");
    keyEnvDraft.set(cfg.image_api_key_env ?? "");
  };

  const currentProviderOverride = () => {
    const p = providerDraft().trim();
    const m = modelDraft().trim();
    const b = baseUrlDraft().trim();
    const k = keyEnvDraft().trim();
    if (!p && !m && !b && !k) return null;
    return {
      image_provider: p || null,
      image_model: m || null,
      image_base_url: b || null,
      image_api_key_env: k || null,
    };
  };

  const runGenerateCandidates = async (overridePrompt?: string) => {
    const promptText = (overridePrompt ?? genPrompt()).trim();
    if (!promptText) {
      statusError.set(t("avatar.generate.promptRequired"));
      return;
    }
    if (generating()) return;
    clearFeedback();
    generating.set(true);
    try {
      const cfg = store.avatarConfig();
      const refPath = genRefPath().trim();
      const activeCustomId = isCustomFaceId(cfg.active_id) ? cfg.active_id : null;
      const res = await store.generateAvatarCandidates({
        description: promptText,
        style: genStyle(),
        count: 4,
        reference_image_path: refPath || null,
        reference_face_id: editMode() && !refPath ? activeCustomId : null,
        edit_mode: editMode(),
        provider_override: currentProviderOverride(),
      });
      if (!res.ok || !res.batch) {
        statusError.set(res.error || t("avatar.generate.failed"));
        return;
      }
      candidateBatch.set(res.batch);
      lastAdoptedFace.set(null);
      if (res.batch.warnings.length > 0) {
        statusNotice.set(
          t("avatar.generate.partialNotice", {
            count: res.batch.candidates.length,
            warnings: res.batch.warnings.length,
          }),
        );
      } else {
        statusNotice.set(
          t("avatar.generate.readyNotice", { count: res.batch.candidates.length }),
        );
      }
    } finally {
      generating.set(false);
    }
  };

  const runGenerateMoodPoses = async (faceId: string) => {
    if (generatingPosesFor()) return;
    clearFeedback();
    generatingPosesFor.set(faceId);
    try {
      const res = await store.generateAvatarMoodPoses({
        face_id: faceId,
        moods: null,
        provider_override: currentProviderOverride(),
      });
      if (!res.ok || !res.result) {
        statusError.set(res.error || t("avatar.poses.failed"));
        return;
      }
      const okCount = res.result.generated_moods.length;
      const failCount = res.result.failed_moods.length;
      if (failCount > 0) {
        statusNotice.set(
          t("avatar.poses.partialNotice", { generated: okCount, failed: failCount }),
        );
      } else {
        statusNotice.set(t("avatar.poses.doneNotice", { generated: okCount }));
      }
      if (lastAdoptedFace()?.id === faceId) {
        lastAdoptedFace.set(res.result.manifest);
      }
    } finally {
      generatingPosesFor.set(null);
    }
  };

  let lastHandledSeq = 0;
  effect(() => {
    const open = store.avatarStudioOpen();
    const seq = store.avatarStudioRequestSeq();
    if (!open || seq === lastHandledSeq) return;
    lastHandledSeq = seq;
    const requestedPrompt = store.avatarStudioPrompt();
    const shouldAutoGen = store.avatarStudioAutoGenerate();
    if (shouldAutoGen && requestedPrompt.trim().length > 0) {
      queueMicrotask(() => {
        if (!store.avatarStudioOpen()) return;
        store.avatarStudioAutoGenerate.set(false);
        const prov = store.avatarProvider();
        if (prov && prov.configured) {
          void runGenerateCandidates(requestedPrompt);
        } else {
          providerPanelOpen.set(true);
          statusNotice.set(t("avatar.generate.needProviderHint"));
        }
      });
    }
  });

  const handleSaveName = () => {
    clearFeedback();
    const cur = store.avatarConfig();
    const cleaned = nameDraft().trim() || "Pipi";
    const res = store.saveAvatarConfig({ ...cur, name: cleaned });
    if (res.ok) {
      nameDraft.set(cleaned);
      statusNotice.set(t("avatar.studio.savedNotice"));
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleToggleEnabled = () => {
    clearFeedback();
    const cur = store.avatarConfig();
    const res = store.saveAvatarConfig({ ...cur, enabled: !cur.enabled });
    if (!res.ok) {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleSavePersona = () => {
    clearFeedback();
    const cur = store.avatarConfig();
    const res = store.saveAvatarConfig({
      ...cur,
      name: nameDraft().trim() || cur.name || "Pipi",
      persona: personaDraft().trim(),
    });
    if (res.ok) {
      statusNotice.set(t("avatar.persona.savedNotice"));
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleSaveProvider = () => {
    clearFeedback();
    const cur = store.avatarConfig();
    const res = store.saveAvatarConfig({
      ...cur,
      image_provider: providerDraft().trim() || null,
      image_model: modelDraft().trim() || null,
      image_base_url: baseUrlDraft().trim() || null,
      image_api_key_env: keyEnvDraft().trim() || null,
    });
    if (res.ok) {
      statusNotice.set(t("avatar.provider.savedNotice"));
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleAdoptCandidate = (candidateIndex: number) => {
    const batch = candidateBatch();
    if (!batch) return;
    clearFeedback();
    const res = store.adoptAvatarCandidate({
      batch_id: batch.batch_id,
      candidate_index: candidateIndex,
      name: nameDraft().trim() || null,
      description: batch.description,
      style: batch.style,
      provider: batch.provider,
      model: batch.model,
      activate: true,
    });
    if (res.ok && res.face) {
      lastAdoptedFace.set(res.face);
      previewMood.set("idle");
      statusNotice.set(t("avatar.generate.adoptedNotice", { name: res.face.name }));
    } else {
      statusError.set(res.error || t("avatar.generate.adoptFailed"));
    }
  };

  const handleImportSubmit = () => {
    const path = importPath().trim();
    if (!path) {
      statusError.set(t("avatar.import.pathRequired"));
      return;
    }
    clearFeedback();
    const cfg = store.avatarConfig();
    const activeCustom = isCustomFaceId(cfg.active_id) ? cfg.active_id : null;
    const targetFaceId = importIntoActiveFace() && activeCustom ? activeCustom : null;
    const res = store.importAvatarMedia(path, {
      targetFaceId,
      mood: targetFaceId ? importMood() : "idle",
      displayName: importName().trim() || null,
      activate: true,
    });
    if (res.ok && res.face) {
      importPath.set("");
      importName.set("");
      previewMood.set(targetFaceId ? importMood() : "idle");
      statusNotice.set(t("avatar.import.successNotice", { name: res.face.name }));
    } else {
      statusError.set(res.error || t("avatar.import.failed"));
    }
  };

  const handlePickImportFile = async () => {
    const picked = await store.pickAvatarMedia();
    if (picked) {
      importPath.set(picked);
    }
  };

  const handlePickRefFile = async () => {
    const picked = await store.pickAvatarMedia();
    if (picked) {
      genRefPath.set(picked);
    }
  };

  const providerSummary = () => store.avatarProvider();
  const activeCustomFaceId = () => {
    const id = store.avatarConfig().active_id;
    return isCustomFaceId(id) ? id : null;
  };

  return (
    <Dialog
      testID="avatar-studio-dialog"
      open={store.avatarStudioOpen()}
      accessibilityLabel={t("avatar.studio.title")}
      closeOnEscape
      closeOnBackdropPress
      backdropClass="bg-background/75"
      onOpenChange={({ open }) => {
        if (!open) store.closeAvatarStudio();
      }}
      onCancel={() => store.closeAvatarStudio()}
      class="self-center my-8 w-full max-w-3xl max-h-[86%] rounded-2xl border border-border bg-popover p-0 shadow-xl overflow-hidden flex-col"
    >
      {/* Top Studio Header + Live Preview */}
      <View class="border-b border-border/80 bg-card/60 px-5 py-4 gap-3">
        <View class="flex-row items-start justify-between gap-3">
          <View class="flex-1 flex-row items-center gap-3.5 min-w-0">
            <AvatarPortrait
              store={store}
              mood={previewMood()}
              size={64}
              showMoodDot
              testID="avatar-studio-preview"
            />
            <View class="flex-1 min-w-0 gap-1">
              <Text
                role="header"
                accessibilityLevel={1}
                class="text-base font-semibold text-foreground"
              >
                {t("avatar.studio.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">{t("avatar.studio.subtitle")}</Text>
              <View class="flex-row flex-wrap items-center gap-1 pt-0.5">
                {ALL_AVATAR_MOODS.map((mood) => {
                  const selected = () => previewMood() === mood;
                  return (
                    <Button
                      testID={`avatar-studio-mood-${mood}`}
                      selected={selected()}
                      onPress={() => previewMood.set(mood)}
                      class={
                        selected()
                          ? "min-h-6 rounded-full bg-primary px-2.5 py-0.5 focus-visible:ring-2 focus-visible:ring-ring"
                          : "min-h-6 rounded-full border border-border/70 bg-background px-2.5 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <Text
                        class={
                          selected()
                            ? "text-[11px] font-medium text-primary-foreground"
                            : "text-[11px] text-muted-foreground"
                        }
                      >
                        {moodLabel(mood)}
                      </Text>
                    </Button>
                  );
                })}
              </View>
            </View>
          </View>

          <Button
            testID="avatar-studio-close-btn"
            accessibilityLabel={t("common.close")}
            onPress={() => store.closeAvatarStudio()}
            class={GHOST_ICON_BTN}
          >
            <AppIcon name="x" size={14} class="tint-muted-foreground" />
          </Button>
        </View>

        {/* Identity Row: Display Name + Visibility Toggle */}
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="text-xs font-medium text-muted-foreground">{t("avatar.studio.nameLabel")}</Text>
          <ThemedInput
            testID="avatar-studio-name-input"
            accessibilityLabel={t("avatar.studio.nameLabel")}
            value={nameDraft()}
            placeholder={t("avatar.studio.namePlaceholder")}
            onChange={({ value }) => nameDraft.set(value)}
            onSubmit={handleSaveName}
            class="w-44 rounded-lg border border-border bg-background px-2.5 py-1 text-xs text-foreground"
          />
          <Button
            testID="avatar-studio-save-name-btn"
            onPress={handleSaveName}
            class="min-h-7 flex-row items-center gap-1 rounded-lg border border-border bg-card px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="check" size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">{t("avatar.studio.saveName")}</Text>
          </Button>
          <View class="flex-1" />
          <Button
            testID="avatar-studio-enabled-toggle"
            selected={store.avatarConfig().enabled}
            onPress={handleToggleEnabled}
            class={
              store.avatarConfig().enabled
                ? "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary/40 bg-primary/12 px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            }
          >
            <AppIcon
              name="eye"
              size={12}
              class={store.avatarConfig().enabled ? "tint-primary" : "tint-muted-foreground"}
            />
            <Text class="text-xs font-medium text-foreground">
              {store.avatarConfig().enabled
                ? t("avatar.studio.shownInChat")
                : t("avatar.studio.hiddenInChat")}
            </Text>
          </Button>
        </View>

        {/* Tabs */}
        <View class="flex-row items-center gap-1 rounded-xl bg-muted/80 p-1">
          {(
            [
              { id: "presets", icon: "sparkles", label: t("avatar.tabs.presets") },
              { id: "generate", icon: "pencil", label: t("avatar.tabs.generate") },
              { id: "import", icon: "upload", label: t("avatar.tabs.import") },
            ] as const
          ).map((tab) => {
            const selected = () => activeTab() === tab.id;
            return (
              <Button
                testID={`avatar-studio-tab-${tab.id}`}
                selected={selected()}
                onPress={() => {
                  clearFeedback();
                  activeTab.set(tab.id);
                }}
                class={
                  selected()
                    ? "flex-1 min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-card px-3 py-1 shadow-sm focus-visible:ring-2 focus-visible:ring-ring"
                    : "flex-1 min-h-7 flex-row items-center justify-center gap-1.5 rounded-lg bg-transparent px-3 py-1 hover:bg-card/60 focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name={tab.icon}
                  size={12}
                  class={selected() ? "tint-primary" : "tint-muted-foreground"}
                />
                <Text
                  class={
                    selected()
                      ? "text-xs font-semibold text-foreground"
                      : "text-xs font-medium text-muted-foreground"
                  }
                >
                  {tab.label}
                </Text>
              </Button>
            );
          })}
        </View>
      </View>

      {/* Scrollable Body */}
      <Scroll class="flex-1 bg-popover" contentClass="p-5 gap-4">
        {statusNotice() ? (
          <View
            testID="avatar-studio-notice"
            class="rounded-xl border border-ok/40 bg-ok/10 px-3 py-2"
          >
            <Text class="text-xs font-medium text-ok">{`✓ ${statusNotice()}`}</Text>
          </View>
        ) : null}
        {statusError() ? (
          <View
            testID="avatar-studio-error"
            role="alert"
            class="rounded-xl border border-destructive/40 bg-destructive/10 px-3 py-2"
          >
            <Text class="text-xs font-medium text-destructive">{`⚠ ${statusError()}`}</Text>
          </View>
        ) : null}

        {/* TAB 1: Built-in Presets, Saved Custom Faces, and Optional Persona */}
        {activeTab() === "presets" ? (
          <View class="gap-4">
            <View class="gap-2">
              <Text class="text-xs font-semibold text-foreground">
                {t("avatar.presets.sectionTitle")}
              </Text>
              <View class="flex-row flex-wrap gap-2.5">
                {BUILTIN_AVATAR_PRESETS.map((preset) => {
                  const selected = () => store.avatarConfig().active_id === preset.activeId;
                  return (
                    <Button
                      testID={`avatar-preset-card-${preset.id}`}
                      selected={selected()}
                      onPress={() => {
                        clearFeedback();
                        const res = store.selectAvatarId(preset.activeId);
                        if (res.ok) {
                          syncFromConfig();
                        } else {
                          statusError.set(res.error || t("avatar.studio.saveFailed"));
                        }
                      }}
                      class={
                        selected()
                          ? "flex-1 min-w-44 flex-row items-center gap-3 rounded-xl border border-primary bg-primary/10 p-3 focus-visible:ring-2 focus-visible:ring-ring"
                          : "flex-1 min-w-44 flex-row items-center gap-3 rounded-xl border border-border bg-card p-3 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <AvatarPortrait
                        store={store}
                        activeId={preset.activeId}
                        mood={previewMood()}
                        size={48}
                        showRing={false}
                      />
                      <View class="flex-1 min-w-0 gap-0.5">
                        <View class="flex-row items-center gap-1.5">
                          <Text class="text-sm font-semibold text-foreground">
                            {t(preset.nameKey)}
                          </Text>
                          {selected() ? (
                            <AppIcon name="check" size={12} class="tint-primary" />
                          ) : null}
                        </View>
                        <Text class="text-[11px] text-muted-foreground">
                          {t(preset.taglineKey)}
                        </Text>
                      </View>
                    </Button>
                  );
                })}
              </View>
            </View>

            {/* Saved Custom Avatars */}
            <View class="gap-2">
              <View class="flex-row items-center justify-between">
                <Text class="text-xs font-semibold text-foreground">
                  {t("avatar.custom.sectionTitle")}
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  {t("avatar.custom.count", { count: store.avatarFaces().length })}
                </Text>
              </View>
              {store.avatarFaces().length === 0 ? (
                <View class="rounded-xl border border-dashed border-border bg-card/50 p-4 items-center gap-2">
                  <Text class="text-xs text-muted-foreground text-center">
                    {t("avatar.custom.empty")}
                  </Text>
                  <View class="flex-row items-center gap-2">
                    <Button
                      testID="avatar-custom-empty-generate-btn"
                      onPress={() => activeTab.set("generate")}
                      class="min-h-7 flex-row items-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="sparkles" size={12} class="tint-primary-foreground" />
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t("avatar.tabs.generate")}
                      </Text>
                    </Button>
                    <Button
                      testID="avatar-custom-empty-import-btn"
                      onPress={() => activeTab.set("import")}
                      class="min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <AppIcon name="upload" size={12} class="tint-foreground" />
                      <Text class="text-xs font-medium text-foreground">
                        {t("avatar.tabs.import")}
                      </Text>
                    </Button>
                  </View>
                </View>
              ) : (
                <View class="gap-2">
                  {store.avatarFaces().map((face) => {
                    const selected = () => store.avatarConfig().active_id === face.id;
                    const moodCount = Object.keys(face.moods ?? {}).length;
                    const posesBusy = () => generatingPosesFor() === face.id;
                    return (
                      <View
                        testID={`avatar-face-card-${face.id}`}
                        class={
                          selected()
                            ? "flex-row items-center gap-3 rounded-xl border border-primary bg-primary/8 p-3"
                            : "flex-row items-center gap-3 rounded-xl border border-border bg-card p-3"
                        }
                      >
                        <AvatarPortrait
                          store={store}
                          activeId={face.id}
                          mood={previewMood()}
                          size={48}
                        />
                        <View class="flex-1 min-w-0 gap-0.5">
                          <Text class="line-clamp-1 text-sm font-semibold text-foreground">
                            {face.name}
                          </Text>
                          <Text class="text-[11px] text-muted-foreground">
                            {t("avatar.custom.meta", {
                              source:
                                face.source === "generated"
                                  ? t("avatar.custom.sourceGenerated")
                                  : t("avatar.custom.sourceImported"),
                              moods: moodCount,
                            })}
                          </Text>
                        </View>
                        <View class="flex-row items-center gap-1.5">
                          {!selected() ? (
                            <Button
                              testID={`avatar-face-activate-${face.id}`}
                              onPress={() => {
                                clearFeedback();
                                store.selectAvatarId(face.id);
                              }}
                              class="min-h-7 rounded-lg bg-primary px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                            >
                              <Text class="text-xs font-medium text-primary-foreground">
                                {t("avatar.custom.useBtn")}
                              </Text>
                            </Button>
                          ) : (
                            <View class="rounded-full bg-primary/15 px-2.5 py-1">
                              <Text class="text-[11px] font-semibold text-primary">
                                {t("avatar.custom.activeBadge")}
                              </Text>
                            </View>
                          )}
                          {moodCount < 6 ? (
                            <Button
                              testID={`avatar-face-poses-${face.id}`}
                              busy={posesBusy()}
                              disabled={Boolean(generatingPosesFor())}
                              onPress={() => void runGenerateMoodPoses(face.id)}
                              class="min-h-7 flex-row items-center gap-1 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
                            >
                              <AppIcon name="sparkles" size={11} class="tint-primary" />
                              <Text class="text-xs font-medium text-foreground">
                                {posesBusy()
                                  ? t("avatar.poses.generating")
                                  : t("avatar.poses.generateBtn")}
                              </Text>
                            </Button>
                          ) : null}
                          <Button
                            testID={`avatar-face-delete-${face.id}`}
                            accessibilityLabel={t("avatar.custom.deleteA11y", { name: face.name })}
                            onPress={() => {
                              clearFeedback();
                              const res = store.deleteAvatarFace(face.id);
                              if (!res.ok) {
                                statusError.set(res.error || t("avatar.custom.deleteFailed"));
                              }
                            }}
                            class="min-h-7 min-w-7 items-center justify-center rounded-lg border border-border bg-background px-2 py-1 hover:bg-destructive/15 focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <AppIcon name="trash-2" size={12} class="tint-destructive" />
                          </Button>
                        </View>
                      </View>
                    );
                  })}
                </View>
              )}
            </View>

            {/* Optional Assistant Persona */}
            <View class="rounded-xl border border-border bg-card p-3.5 gap-2">
              <View class="gap-0.5">
                <Text class="text-xs font-semibold text-foreground">
                  {t("avatar.persona.title")}
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  {t("avatar.persona.description")}
                </Text>
              </View>
              <ThemedInput
                testID="avatar-studio-persona-input"
                accessibilityLabel={t("avatar.persona.title")}
                multiline
                value={personaDraft()}
                placeholder={t("avatar.persona.placeholder")}
                onChange={({ value }) => personaDraft.set(value)}
                class="min-h-20 rounded-lg border border-border bg-background px-3 py-2 text-xs text-foreground"
              />
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-[11px] text-muted-foreground">{t("avatar.persona.hint")}</Text>
                <Button
                  testID="avatar-studio-save-persona-btn"
                  onPress={handleSavePersona}
                  class="min-h-7 flex-row items-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="save" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("avatar.persona.saveBtn")}
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        ) : null}

        {/* TAB 2: AI Character Generation & Dress-Up (BYOK) */}
        {activeTab() === "generate" ? (
          <View class="gap-3.5">
            {/* Mode Switch: New Character vs Dress-Up Current */}
            <View class="flex-row items-center gap-2">
              <Button
                testID="avatar-gen-mode-new"
                selected={!editMode()}
                onPress={() => editMode.set(false)}
                class={
                  !editMode()
                    ? "flex-1 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                    : "flex-1 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name="sparkles"
                  size={12}
                  class={!editMode() ? "tint-primary-foreground" : "tint-muted-foreground"}
                />
                <Text
                  class={
                    !editMode()
                      ? "text-xs font-medium text-primary-foreground"
                      : "text-xs font-medium text-foreground"
                  }
                >
                  {t("avatar.generate.modeNew")}
                </Text>
              </Button>
              <Button
                testID="avatar-gen-mode-edit"
                selected={editMode()}
                onPress={() => editMode.set(true)}
                class={
                  editMode()
                    ? "flex-1 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                    : "flex-1 min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <AppIcon
                  name="pencil"
                  size={12}
                  class={editMode() ? "tint-primary-foreground" : "tint-muted-foreground"}
                />
                <Text
                  class={
                    editMode()
                      ? "text-xs font-medium text-primary-foreground"
                      : "text-xs font-medium text-foreground"
                  }
                >
                  {t("avatar.generate.modeDressUp")}
                </Text>
              </Button>
            </View>

            {/* Inspiration Chips */}
            <View class="gap-1.5">
              <Text class="text-[11px] font-medium text-muted-foreground">
                {t("avatar.generate.inspirationsLabel")}
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                {AVATAR_INSPIRATION_KEYS.map((item) => (
                  <Button
                    testID={`avatar-inspiration-${item.id}`}
                    onPress={() => genPrompt.set(t(item.promptKey))}
                    class="min-h-6 rounded-full border border-border bg-card px-2.5 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <Text class="text-[11px] text-foreground">{t(item.labelKey)}</Text>
                  </Button>
                ))}
              </View>
            </View>

            {/* Prompt Description */}
            <View class="gap-1.5">
              <Text class="text-xs font-semibold text-foreground">
                {editMode()
                  ? t("avatar.generate.dressUpLabel")
                  : t("avatar.generate.descriptionLabel")}
              </Text>
              <ThemedInput
                testID="avatar-gen-prompt-input"
                accessibilityLabel={t("avatar.generate.descriptionLabel")}
                multiline
                value={genPrompt()}
                placeholder={
                  editMode()
                    ? t("avatar.generate.dressUpPlaceholder")
                    : t("avatar.generate.descriptionPlaceholder")
                }
                onChange={({ value }) => genPrompt.set(value)}
                class="min-h-20 rounded-xl border border-border bg-background px-3 py-2 text-xs text-foreground"
              />
            </View>

            {/* Style Selector */}
            <View class="gap-1.5">
              <Text class="text-xs font-semibold text-foreground">
                {t("avatar.generate.styleLabel")}
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                {AVATAR_STYLES.map((style) => {
                  const selected = () => genStyle() === style.id;
                  return (
                    <Button
                      testID={`avatar-style-${style.id}`}
                      selected={selected()}
                      onPress={() => genStyle.set(style.id)}
                      class={
                        selected()
                          ? "min-h-7 rounded-lg bg-primary px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                          : "min-h-7 rounded-lg border border-border bg-card px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      }
                    >
                      <Text
                        class={
                          selected()
                            ? "text-xs font-medium text-primary-foreground"
                            : "text-xs text-foreground"
                        }
                      >
                        {t(style.labelKey)}
                      </Text>
                    </Button>
                  );
                })}
              </View>
            </View>

            {/* Optional Reference Image */}
            <View class="flex-row items-center gap-2">
              <ThemedInput
                testID="avatar-gen-ref-input"
                accessibilityLabel={t("avatar.generate.refImageLabel")}
                value={genRefPath()}
                placeholder={t("avatar.generate.refImagePlaceholder")}
                onChange={({ value }) => genRefPath.set(value)}
                class="flex-1 min-w-0 rounded-lg border border-border bg-background px-2.5 py-1.5 text-xs text-foreground"
              />
              <Button
                testID="avatar-gen-pick-ref-btn"
                onPress={() => void handlePickRefFile()}
                class="min-h-8 flex-row items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              >
                <AppIcon name="image" size={12} class="tint-foreground" />
                <Text class="text-xs font-medium text-foreground">
                  {t("avatar.generate.pickRefBtn")}
                </Text>
              </Button>
            </View>

            {/* BYOK Image Provider Status & Collapsible Overrides */}
            <View class="rounded-xl border border-border bg-card p-3 gap-2.5">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="flex-row items-center gap-2 min-w-0">
                  <View
                    class={
                      providerSummary()?.configured
                        ? "h-2 w-2 rounded-full bg-ok"
                        : "h-2 w-2 rounded-full bg-warn"
                    }
                  />
                  <Text
                    testID="avatar-provider-status"
                    class="text-xs font-medium text-foreground"
                  >
                    {providerSummary()?.configured
                      ? t("avatar.provider.readySummary", {
                          provider: providerSummary()!.provider,
                          model: providerSummary()!.model,
                        })
                      : t("avatar.provider.missingSummary", {
                          env: providerSummary()?.api_key_env || "OPENAI_API_KEY",
                        })}
                  </Text>
                </View>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    testID="avatar-open-settings-keys-btn"
                    onPress={() => {
                      store.closeAvatarStudio();
                      store.setupWizardOpen.set(false);
                      store.activeTab.set("settings");
                    }}
                    class="min-h-6 rounded-lg border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <Text class="text-[11px] font-medium text-foreground">
                      {t("avatar.provider.openApiKeys")}
                    </Text>
                  </Button>
                  <Button
                    testID="avatar-provider-toggle-btn"
                    onPress={() => providerPanelOpen.update((v) => !v)}
                    class="min-h-6 flex-row items-center gap-1 rounded-lg border border-border bg-background px-2 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="sliders-horizontal" size={11} class="tint-muted-foreground" />
                    <Text class="text-[11px] font-medium text-foreground">
                      {t("avatar.provider.configureBtn")}
                    </Text>
                  </Button>
                </View>
              </View>

              {providerPanelOpen() ? (
                <View class="gap-2 border-t border-border/60 pt-2.5">
                  <View class="flex-row flex-wrap gap-1.5">
                    {IMAGE_PROVIDER_OPTIONS.map((opt) => {
                      const selected = () => providerDraft() === opt.id;
                      return (
                        <Button
                          testID={`avatar-provider-opt-${opt.id || "auto"}`}
                          selected={selected()}
                          onPress={() => providerDraft.set(opt.id)}
                          class={
                            selected()
                              ? "min-h-6 rounded-md bg-primary px-2.5 py-0.5 focus-visible:ring-2 focus-visible:ring-ring"
                              : "min-h-6 rounded-md border border-border bg-background px-2.5 py-0.5 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                          }
                        >
                          <Text
                            class={
                              selected()
                                ? "text-[11px] font-medium text-primary-foreground"
                                : "text-[11px] text-foreground"
                            }
                          >
                            {t(opt.labelKey)}
                          </Text>
                        </Button>
                      );
                    })}
                  </View>
                  <View class="flex-row flex-wrap gap-2">
                    <View class="flex-1 min-w-40 gap-1">
                      <Text class="text-[11px] text-muted-foreground">
                        {t("avatar.provider.modelLabel")}
                      </Text>
                      <ThemedInput
                        testID="avatar-provider-model-input"
                        accessibilityLabel={t("avatar.provider.modelLabel")}
                        value={modelDraft()}
                        placeholder="gpt-image-1 / gemini-2.5-flash-image / qwen-image-plus"
                        onChange={({ value }) => modelDraft.set(value)}
                        class="rounded-lg border border-border bg-background px-2.5 py-1 text-xs text-foreground"
                      />
                    </View>
                    <View class="flex-1 min-w-40 gap-1">
                      <Text class="text-[11px] text-muted-foreground">
                        {t("avatar.provider.keyEnvLabel")}
                      </Text>
                      <ThemedInput
                        testID="avatar-provider-keyenv-input"
                        accessibilityLabel={t("avatar.provider.keyEnvLabel")}
                        value={keyEnvDraft()}
                        placeholder="OPENAI_API_KEY / GEMINI_API_KEY / DASHSCOPE_API_KEY"
                        onChange={({ value }) => keyEnvDraft.set(value)}
                        class="rounded-lg border border-border bg-background px-2.5 py-1 text-xs text-foreground"
                      />
                    </View>
                  </View>
                  <View class="gap-1">
                    <Text class="text-[11px] text-muted-foreground">
                      {t("avatar.provider.baseUrlLabel")}
                    </Text>
                    <ThemedInput
                      testID="avatar-provider-baseurl-input"
                      accessibilityLabel={t("avatar.provider.baseUrlLabel")}
                      value={baseUrlDraft()}
                      placeholder="https://api.openai.com/v1"
                      onChange={({ value }) => baseUrlDraft.set(value)}
                      class="rounded-lg border border-border bg-background px-2.5 py-1 text-xs text-foreground"
                    />
                  </View>
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-[11px] text-muted-foreground">
                      {t("avatar.provider.secretSafeHint")}
                    </Text>
                    <Button
                      testID="avatar-provider-save-btn"
                      onPress={handleSaveProvider}
                      class="min-h-7 rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t("avatar.provider.saveBtn")}
                      </Text>
                    </Button>
                  </View>
                </View>
              ) : null}
            </View>

            {/* Primary Draw 4 Candidates CTA */}
            <Button
              testID="avatar-gen-submit-btn"
              busy={generating()}
              disabled={generating()}
              onPress={() => void runGenerateCandidates()}
              class="min-h-9 w-full flex-row items-center justify-center gap-2 rounded-xl bg-primary px-4 py-2 hover:opacity-90 active:opacity-80 disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <AppIcon name="sparkles" size={14} class="tint-primary-foreground" />
              <Text class="text-sm font-semibold text-primary-foreground">
                {generating()
                  ? t("avatar.generate.generatingBtn")
                  : t("avatar.generate.drawFourBtn")}
              </Text>
            </Button>

            {/* 2x2 Candidate Grid */}
            {candidateBatch() ? (
              <View testID="avatar-candidate-grid" class="gap-2.5">
                <Text class="text-xs font-semibold text-foreground">
                  {t("avatar.generate.pickOneTitle")}
                </Text>
                {[
                  candidateBatch()!.candidates.slice(0, 2),
                  candidateBatch()!.candidates.slice(2, 4),
                ]
                  .filter((row) => row.length > 0)
                  .map((row) => (
                    <View class="flex-row gap-2.5">
                      {row.map((cand) => (
                        <View
                          testID={`avatar-candidate-card-${cand.index}`}
                          class="flex-1 items-center gap-2 rounded-xl border border-border bg-card p-3"
                        >
                          <Image
                            src={cand.data_uri}
                            style={{ width: 112, height: 112 }}
                            class="rounded-xl object-cover"
                          />
                          <Text class="text-xs font-medium text-foreground">
                            {cand.variation_label}
                          </Text>
                          <Button
                            testID={`avatar-candidate-adopt-${cand.index}`}
                            onPress={() => handleAdoptCandidate(cand.index)}
                            class="min-h-7 w-full items-center justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            <Text class="text-xs font-medium text-primary-foreground">
                              {t("avatar.generate.adoptBtn")}
                            </Text>
                          </Button>
                        </View>
                      ))}
                    </View>
                  ))}
              </View>
            ) : null}

            {/* Post-Adopt: Synthesize Remaining 5 Mood Poses */}
            {lastAdoptedFace() ? (
              <View
                testID="avatar-adopted-poses-banner"
                class="flex-row flex-wrap items-center justify-between gap-2 rounded-xl border border-primary/40 bg-primary/10 p-3"
              >
                <View class="flex-1 min-w-44 gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {t("avatar.poses.bannerTitle", { name: lastAdoptedFace()!.name })}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("avatar.poses.bannerDesc")}
                  </Text>
                </View>
                <Button
                  testID="avatar-generate-poses-btn"
                  busy={Boolean(generatingPosesFor())}
                  disabled={Boolean(generatingPosesFor())}
                  onPress={() => void runGenerateMoodPoses(lastAdoptedFace()!.id)}
                  class="min-h-8 flex-row items-center gap-1.5 rounded-lg bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="sparkles" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {generatingPosesFor()
                      ? t("avatar.poses.generating")
                      : t("avatar.poses.generateFiveBtn")}
                  </Text>
                </Button>
              </View>
            ) : null}
          </View>
        ) : null}

        {/* TAB 3: Local Image / GIF / Short Video Import */}
        {activeTab() === "import" ? (
          <View class="gap-3.5">
            <View class="rounded-xl border border-border bg-card p-4 gap-3">
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">
                  {t("avatar.import.title")}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("avatar.import.description")}
                </Text>
              </View>

              {activeCustomFaceId() ? (
                <View class="flex-row items-center gap-2">
                  <Button
                    testID="avatar-import-target-new"
                    selected={!importIntoActiveFace()}
                    onPress={() => importIntoActiveFace.set(false)}
                    class={
                      !importIntoActiveFace()
                        ? "min-h-7 rounded-lg bg-primary px-3 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-7 rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        !importIntoActiveFace()
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {t("avatar.import.asNewFace")}
                    </Text>
                  </Button>
                  <Button
                    testID="avatar-import-target-slot"
                    selected={importIntoActiveFace()}
                    onPress={() => importIntoActiveFace.set(true)}
                    class={
                      importIntoActiveFace()
                        ? "min-h-7 rounded-lg bg-primary px-3 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-7 rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <Text
                      class={
                        importIntoActiveFace()
                          ? "text-xs font-medium text-primary-foreground"
                          : "text-xs text-foreground"
                      }
                    >
                      {t("avatar.import.asMoodSlot")}
                    </Text>
                  </Button>
                </View>
              ) : null}

              {importIntoActiveFace() && activeCustomFaceId() ? (
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-foreground">
                    {t("avatar.import.moodSlotLabel")}
                  </Text>
                  <View class="flex-row flex-wrap gap-1.5">
                    {ALL_AVATAR_MOODS.map((mood) => {
                      const selected = () => importMood() === mood;
                      return (
                        <Button
                          testID={`avatar-import-mood-${mood}`}
                          selected={selected()}
                          onPress={() => importMood.set(mood)}
                          class={
                            selected()
                              ? "min-h-7 rounded-lg bg-primary px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                              : "min-h-7 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                          }
                        >
                          <Text
                            class={
                              selected()
                                ? "text-xs font-medium text-primary-foreground"
                                : "text-xs text-foreground"
                            }
                          >
                            {moodLabel(mood)}
                          </Text>
                        </Button>
                      );
                    })}
                  </View>
                </View>
              ) : (
                <View class="gap-1">
                  <Text class="text-xs font-medium text-foreground">
                    {t("avatar.import.faceNameLabel")}
                  </Text>
                  <ThemedInput
                    testID="avatar-import-name-input"
                    accessibilityLabel={t("avatar.import.faceNameLabel")}
                    value={importName()}
                    placeholder={t("avatar.import.faceNamePlaceholder")}
                    onChange={({ value }) => importName.set(value)}
                    class="rounded-lg border border-border bg-background px-3 py-1.5 text-xs text-foreground"
                  />
                </View>
              )}

              <View class="gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("avatar.import.filePathLabel")}
                </Text>
                <View class="flex-row items-center gap-2">
                  <ThemedInput
                    testID="avatar-import-path-input"
                    accessibilityLabel={t("avatar.import.filePathLabel")}
                    value={importPath()}
                    placeholder={t("avatar.import.filePathPlaceholder")}
                    onChange={({ value }) => importPath.set(value)}
                    onSubmit={handleImportSubmit}
                    class="flex-1 min-w-0 rounded-lg border border-border bg-background px-3 py-1.5 text-xs text-foreground"
                  />
                  <Button
                    testID="avatar-import-pick-btn"
                    onPress={() => void handlePickImportFile()}
                    class="min-h-8 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <AppIcon name="folder-open" size={12} class="tint-foreground" />
                    <Text class="text-xs font-medium text-foreground">
                      {t("avatar.import.browseBtn")}
                    </Text>
                  </Button>
                </View>
              </View>

              <View class="flex-row items-center justify-between gap-2 pt-1">
                <Text class="text-[11px] text-muted-foreground">
                  {t("avatar.import.formatsHint")}
                </Text>
                <Button
                  testID="avatar-import-submit-btn"
                  onPress={handleImportSubmit}
                  class="min-h-8 flex-row items-center gap-1.5 rounded-lg bg-primary px-4 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <AppIcon name="upload" size={12} class="tint-primary-foreground" />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("avatar.import.importBtn")}
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        ) : null}
      </Scroll>
    </Dialog>
  );
}

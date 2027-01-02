// Avatar Studio modal dialog: browse built-in 6-mood mascots, manage display-only name,
// configure the separate opt-in system prompt persona setting, and import local
// images/GIFs/short video loops. The page for clips of a provider is AvatarClipPanel.tsx.

import { effect, linkedSignal, platform, Scroll, signal, Text, untracked, View } from "nsh";
import { Button, Dialog } from "nsh/base";
import { AvatarClipPanel } from "./AvatarClipPanel";
import { AvatarPortrait } from "./AvatarPortrait";
import {
  ALL_AVATAR_MOODS,
  type AvatarMood,
  type AvatarStudioTab,
  BUILTIN_AVATAR_PRESETS,
  isCustomFaceId,
} from "./avatarModel";
import { t } from "./i18n";
import { AppIcon, type IconName } from "./icons";
import type { AdeStore } from "./store";
import { ThemedInput } from "./ThemedInput";
import { GHOST_ICON_BTN } from "./uiStyles";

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

function SwitchButton(props: {
  testID: string;
  icon: IconName;
  on: boolean;
  label: string;
  onPress: () => void;
}) {
  return (
    <Button
      testID={props.testID}
      selected={props.on}
      onPress={props.onPress}
      class={
        props.on
          ? "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary/40 bg-primary/12 px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
          : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
      }
    >
      <AppIcon
        name={props.icon}
        size={12}
        class={props.on ? "tint-primary" : "tint-muted-foreground"}
      />
      <Text class="text-xs font-medium text-foreground">{props.label}</Text>
    </Button>
  );
}

export function AvatarStudioDialog(props: { store: AdeStore }) {
  const store = props.store;

  const activeTab = linkedSignal<AvatarStudioTab>(() => {
    void store.avatarStudioRequestSeq();
    return store.avatarStudioTab();
  });
  const previewMood = signal<AvatarMood>("idle");

  // The drafts start from the saved values each time the Studio opens. They do not follow the
  // config after that: a change of look would throw away a persona that is typed but not saved.
  const savedName = () => store.avatarConfig().name || "Pipi";
  const nameDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return untracked(savedName);
  });
  const personaDraft = linkedSignal<string>(() => {
    void store.avatarStudioRequestSeq();
    return untracked(() => store.avatarConfig().persona || "");
  });
  /** The avatar whose deletion waits for a second press. */
  const deletingFaceId = linkedSignal<string | null>(() => {
    void store.avatarStudioRequestSeq();
    return null;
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
    const argument = store.avatarStudioUnknownArgument();
    return argument ? t("avatar.studio.unknownArgument", { argument }) : null;
  });

  const clearFeedback = () => {
    statusNotice.set(null);
    statusError.set(null);
  };

  /** Changes the look. The name field follows, unless it holds a name that is not saved yet. */
  const chooseLook = (activeId: string) => {
    clearFeedback();
    const nameIsSaved = nameDraft() === savedName();
    const res = store.selectAvatarId(activeId);
    if (!res.ok) {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    } else if (nameIsSaved) {
      nameDraft.set(savedName());
    }
  };

  const deleteFace = (faceId: string) => {
    clearFeedback();
    deletingFaceId.set(null);
    const nameIsSaved = nameDraft() === savedName();
    const res = store.deleteAvatarFace(faceId);
    if (!res.ok) {
      statusError.set(res.error || t("avatar.custom.deleteFailed"));
    } else if (nameIsSaved) {
      nameDraft.set(savedName());
    }
  };

  const handleSaveName = () => {
    clearFeedback();
    const cleaned = nameDraft().trim() || "Pipi";
    const res = store.updateAvatarConfig({ name: cleaned });
    if (res.ok) {
      nameDraft.set(cleaned);
      statusNotice.set(t("avatar.studio.savedNotice"));
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const toggle = (key: "enabled" | "motion" | "window") => {
    clearFeedback();
    const res = store.updateAvatarConfig({ [key]: !store.avatarConfig()[key] });
    if (!res.ok) {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleTogglePersonaEnabled = () => {
    clearFeedback();
    const nextEnabled = !store.avatarConfig().persona_enabled;
    const persona = personaDraft().trim();
    if (nextEnabled && !persona) {
      statusError.set(t("avatar.persona.textRequired"));
      return;
    }
    const res = store.updateAvatarConfig({ persona_enabled: nextEnabled, persona });
    if (res.ok) {
      statusNotice.set(
        nextEnabled ? t("avatar.persona.enabledNotice") : t("avatar.persona.disabledNotice"),
      );
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
    }
  };

  const handleSavePersona = () => {
    clearFeedback();
    const res = store.updateAvatarConfig({ persona: personaDraft().trim() });
    if (res.ok) {
      statusNotice.set(t("avatar.persona.savedNotice"));
    } else {
      statusError.set(res.error || t("avatar.studio.saveFailed"));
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
      // The name field belongs to a new avatar. It is hidden for a mood of an avatar that exists.
      displayName: targetFaceId ? null : importName().trim() || null,
    });
    if (res.ok && res.face) {
      nameDraft.set(savedName());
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

  const activeCustomFaceId = () => {
    const id = store.avatarConfig().active_id;
    return isCustomFaceId(id) ? id : null;
  };

  const activeCustomFace = () =>
    store.avatarFaces().find((face) => face.id === activeCustomFaceId()) ?? null;

  // The key store is read only when the page that needs it opens.
  effect(() => {
    void store.avatarStudioRequestSeq();
    if (!store.avatarStudioOpen() || activeTab() !== "clips") return;
    void store.loadAvatarClipOptions().then((res) => {
      if (!res.ok) statusError.set(res.error || t("avatar.studio.saveFailed"));
    });
  });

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
              animate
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

        {/* Display-Only Name + Visibility Toggle */}
        <View class="gap-1">
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="text-xs font-medium text-muted-foreground">
              {t("avatar.studio.nameLabel")}
            </Text>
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
            <SwitchButton
              testID="avatar-studio-motion-toggle"
              icon="sparkles"
              on={store.avatarConfig().motion}
              label={t(
                store.avatarConfig().motion ? "avatar.studio.motionOn" : "avatar.studio.motionOff",
              )}
              onPress={() => toggle("motion")}
            />
            <SwitchButton
              testID="avatar-studio-window-toggle"
              icon="monitor"
              on={store.avatarConfig().window}
              label={t(
                store.avatarConfig().window ? "avatar.studio.windowOn" : "avatar.studio.windowOff",
              )}
              onPress={() => toggle("window")}
            />
            <SwitchButton
              testID="avatar-studio-enabled-toggle"
              icon="eye"
              on={store.avatarConfig().enabled}
              label={t(
                store.avatarConfig().enabled
                  ? "avatar.studio.shownInChat"
                  : "avatar.studio.hiddenInChat",
              )}
              onPress={() => toggle("enabled")}
            />
          </View>
          <Text class="text-[11px] text-muted-foreground">{t("avatar.studio.displayOnlyHint")}</Text>
          {store.avatarConfig().enabled ? null : (
            <Text testID="avatar-studio-hidden-hint" class="text-[11px] font-medium text-foreground">
              {t("avatar.studio.hiddenHint")}
            </Text>
          )}
          {store.avatarConfig().window ? (
            <Text testID="avatar-studio-window-hint" class="text-[11px] text-muted-foreground">
              {platform.os === "linux"
                ? `${t("avatar.studio.windowHint")} ${t("avatar.studio.windowHintLinux")}`
                : t("avatar.studio.windowHint")}
            </Text>
          ) : null}
        </View>

        {/* Tabs */}
        <View class="flex-row items-center gap-1 rounded-xl bg-muted/80 p-1">
          {(
            [
              { id: "presets", icon: "sparkles", label: t("avatar.tabs.presets") },
              { id: "import", icon: "upload", label: t("avatar.tabs.import") },
              { id: "clips", icon: "play", label: t("avatar.tabs.clips") },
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
      <Scroll class="min-h-0 shrink bg-popover" contentClass="p-5 gap-4">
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

        {/* TAB 1: Built-in Presets, Saved Custom Faces, and Separate Opt-In Persona */}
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
                      onPress={() => chooseLook(preset.activeId)}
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
              ) : (
                <View class="gap-2">
                  {store.avatarFaces().map((face) => {
                    const selected = () => store.avatarConfig().active_id === face.id;
                    const moodCount = Object.keys(face.moods ?? {}).length;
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
                              source: t("avatar.custom.sourceImported"),
                              moods: moodCount,
                            })}
                          </Text>
                        </View>
                        <View class="flex-row items-center gap-1.5">
                          {!selected() ? (
                            <Button
                              testID={`avatar-face-activate-${face.id}`}
                              onPress={() => chooseLook(face.id)}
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
                          {deletingFaceId() === face.id ? (
                            <>
                              <Button
                                testID={`avatar-face-delete-confirm-${face.id}`}
                                accessibilityLabel={t("avatar.custom.deleteA11y", {
                                  name: face.name,
                                })}
                                onPress={() => deleteFace(face.id)}
                                class="min-h-7 items-center justify-center rounded-lg bg-destructive px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                              >
                                <Text class="text-xs font-medium text-destructive-foreground">
                                  {t("common.delete")}
                                </Text>
                              </Button>
                              <Button
                                testID={`avatar-face-delete-cancel-${face.id}`}
                                onPress={() => deletingFaceId.set(null)}
                                class="min-h-7 items-center justify-center rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                              >
                                <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
                              </Button>
                            </>
                          ) : (
                            <Button
                              testID={`avatar-face-delete-${face.id}`}
                              accessibilityLabel={t("avatar.custom.deleteA11y", {
                                name: face.name,
                              })}
                              onPress={() => {
                                clearFeedback();
                                deletingFaceId.set(face.id);
                              }}
                              class="min-h-7 min-w-7 items-center justify-center rounded-lg border border-border bg-background px-2 py-1 hover:bg-destructive/15 focus-visible:ring-2 focus-visible:ring-ring"
                            >
                              <AppIcon name="trash-2" size={12} class="tint-destructive" />
                            </Button>
                          )}
                        </View>
                      </View>
                    );
                  })}
                </View>
              )}
            </View>

            {/* Separate Opt-In Assistant Persona Setting */}
            <View class="rounded-xl border border-border bg-card p-3.5 gap-2.5">
              <View class="flex-row flex-wrap items-start justify-between gap-2">
                <View class="flex-1 min-w-44 gap-0.5">
                  <Text class="text-xs font-semibold text-foreground">
                    {t("avatar.persona.title")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("avatar.persona.description")}
                  </Text>
                </View>
                <Button
                  testID="avatar-studio-persona-enabled-toggle"
                  selected={store.avatarConfig().persona_enabled}
                  onPress={handleTogglePersonaEnabled}
                  class={
                    store.avatarConfig().persona_enabled
                      ? "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-primary/50 bg-primary/12 px-2.5 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring"
                      : "min-h-7 flex-row items-center gap-1.5 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                  }
                >
                  <AppIcon
                    name={store.avatarConfig().persona_enabled ? "check" : "sliders-horizontal"}
                    size={12}
                    class={
                      store.avatarConfig().persona_enabled
                        ? "tint-primary"
                        : "tint-muted-foreground"
                    }
                  />
                  <Text class="text-xs font-medium text-foreground">
                    {store.avatarConfig().persona_enabled
                      ? t("avatar.persona.enableToggleOn")
                      : t("avatar.persona.enableToggleOff")}
                  </Text>
                </Button>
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
                <Text class="flex-1 text-[11px] text-muted-foreground">
                  {t("avatar.persona.hint")}
                </Text>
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

        {/* TAB 2: Local Image / GIF / Short Video Import */}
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

        {/* TAB 3: Clips that a provider makes from the picture of the avatar */}
        {activeTab() === "clips" ? (
          <AvatarClipPanel
            store={store}
            face={activeCustomFace()}
            mood={previewMood()}
            moodLabel={moodLabel(previewMood())}
            onImport={() => activeTab.set("import")}
            onNotice={(text) => statusNotice.set(text)}
            onError={(text) => statusError.set(text)}
            onClearFeedback={clearFeedback}
          />
        ) : null}
      </Scroll>
    </Dialog>
  );
}

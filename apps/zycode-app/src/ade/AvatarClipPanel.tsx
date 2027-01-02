// The page "Clips" of Avatar Studio: a short loop that Google makes from a picture of the user.
// Each clip is one paid request, so a press only opens the question with the price and with what
// goes to the provider. The second press sends it. Never destructure `props` here.

import { linkedSignal, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { type AvatarFaceManifest, type AvatarMood, hasClipSource } from "./avatarModel";
import { t } from "./i18n";
import type { AdeStore } from "./store";
import { ThemedInput } from "./ThemedInput";

const PLAIN_BTN =
  "min-h-7 items-center justify-center rounded-lg border border-border bg-background px-3 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring";
const MAIN_BTN =
  "min-h-7 items-center justify-center rounded-lg bg-primary px-3 py-1 hover:opacity-90 focus-visible:ring-2 focus-visible:ring-ring";

/** `clip:<code>: <detail>` of the native module, in the language of the user. */
export function clipErrorText(raw: string): string {
  const match = /clip:(\w+)(?::\s*([\s\S]*))?$/.exec(raw);
  const detail = match?.[2] ? ` (${match[2]})` : "";
  switch (match?.[1]) {
    case "no_key":
      return t("avatar.clips.error.noKey");
    case "no_picture":
      return t("avatar.clips.needPicture");
    case "picture":
      return t("avatar.clips.error.picture") + detail;
    case "key_rejected":
      return t("avatar.clips.error.keyRejected") + detail;
    case "payment":
      return t("avatar.clips.error.payment") + detail;
    case "quota":
      return t("avatar.clips.error.quota") + detail;
    case "blocked":
      return t("avatar.clips.error.blocked") + detail;
    case "provider":
      return t("avatar.clips.error.provider") + detail;
    case "no_clip":
      return t("avatar.clips.error.noClip") + detail;
    case "network":
      return t("avatar.clips.error.network") + detail;
    case "timeout":
      return t("avatar.clips.error.timeout");
    case "save":
      return t("avatar.clips.error.save") + detail;
    case "busy":
      return t("avatar.clips.error.busy");
    case "cancelled":
      return t("avatar.clips.error.cancelled");
    default:
      return raw;
  }
}

function PanelButton(props: {
  testID: string;
  label: string;
  main?: boolean;
  onPress: () => void;
}) {
  return (
    <Button testID={props.testID} onPress={props.onPress} class={props.main ? MAIN_BTN : PLAIN_BTN}>
      <Text
        class={
          props.main
            ? "text-xs font-medium text-primary-foreground"
            : "text-xs font-medium text-foreground"
        }
      >
        {props.label}
      </Text>
    </Button>
  );
}

export function AvatarClipPanel(props: {
  store: AdeStore;
  /** The avatar in use, when it is one of the user. */
  face: AvatarFaceManifest | null;
  mood: AvatarMood;
  moodLabel: string;
  onImport: () => void;
  onNotice: (text: string) => void;
  onError: (text: string) => void;
  onClearFeedback: () => void;
}) {
  const keyDraft = signal("");
  const qualityId = signal<string | null>(null);

  const options = () => props.store.avatarClipOptions();
  const quality = () => {
    const all = options()?.qualities ?? [];
    return all.find((entry) => entry.id === qualityId()) ?? all[0];
  };
  const price = (usd: number) => usd.toFixed(2);
  /** The question with the price. It closes when it would no longer be about the same clip. */
  const asking = linkedSignal<boolean>(() => {
    void props.face?.id;
    void props.mood;
    void quality()?.id;
    void props.store.avatarStudioRequestSeq();
    return false;
  });
  const hasClip = () => props.face?.moods[props.mood]?.media_kind === "video";
  const canRemove = () =>
    hasClip() && (props.mood !== "idle" || Boolean(props.face?.moods.idle?.still));

  const chooseKey = async (choice: "own" | "chat" | "") => {
    props.onClearFeedback();
    asking.set(false);
    const res = await props.store.setAvatarClipKey(choice, choice === "own" ? keyDraft() : undefined);
    keyDraft.set("");
    if (!res.ok) props.onError(res.error || t("avatar.studio.saveFailed"));
  };

  const make = async () => {
    const face = props.face;
    const chosen = quality();
    if (!face || !chosen) return;
    const mood = props.moodLabel;
    props.onClearFeedback();
    asking.set(false);
    const res = await props.store.generateAvatarClip(face.id, props.mood, chosen.id);
    if (res.ok) props.onNotice(t("avatar.clips.made", { mood }));
    else props.onError(clipErrorText(res.error ?? ""));
  };

  const remove = () => {
    const face = props.face;
    if (!face) return;
    props.onClearFeedback();
    const res = props.store.removeAvatarClip(face.id, props.mood);
    if (res.ok) props.onNotice(t("avatar.clips.removed"));
    else props.onError(res.error || t("avatar.studio.saveFailed"));
  };

  const keyCard = () => {
    const key = options()?.key;
    return (
      <View class="gap-2 rounded-xl border border-border bg-card p-3.5">
        <Text class="text-xs font-semibold text-foreground">{t("avatar.clips.keyTitle")}</Text>
        {key?.chosen ? (
          <View class="flex-row items-center justify-between gap-2">
            <Text testID="avatar-clip-key-state" class="flex-1 text-[11px] text-muted-foreground">
              {t(key.chosen === "own" ? "avatar.clips.keyOwn" : "avatar.clips.keyChat")}
            </Text>
            <PanelButton
              testID="avatar-clip-key-forget"
              label={t("avatar.clips.keyForget")}
              onPress={() => void chooseKey("")}
            />
          </View>
        ) : (
          <>
            <Text testID="avatar-clip-key-state" class="text-[11px] text-muted-foreground">
              {t("avatar.clips.keyNone")}
            </Text>
            <View class="flex-row items-center gap-2">
              <ThemedInput
                testID="avatar-clip-key-input"
                accessibilityLabel={t("avatar.clips.keyTitle")}
                masked
                value={keyDraft()}
                placeholder={t("avatar.clips.keyPlaceholder")}
                onChange={({ value }) => keyDraft.set(value)}
                class="min-w-0 flex-1 rounded-lg border border-border bg-background px-3 py-1.5 text-xs text-foreground"
              />
              {keyDraft().trim() ? (
                <PanelButton
                  testID="avatar-clip-key-save"
                  main
                  label={t("avatar.clips.keySave")}
                  onPress={() => void chooseKey("own")}
                />
              ) : null}
            </View>
            {key?.chat_available ? (
              <View class="flex-row items-center justify-between gap-2">
                <Text class="flex-1 text-[11px] text-muted-foreground">
                  {t("avatar.clips.keyChatHint")}
                </Text>
                <PanelButton
                  testID="avatar-clip-key-chat"
                  label={t("avatar.clips.keyUseChat")}
                  onPress={() => void chooseKey("chat")}
                />
              </View>
            ) : null}
          </>
        )}
      </View>
    );
  };

  const question = () => (
    <View
      testID="avatar-clip-question"
      class="gap-2 rounded-lg border border-primary/50 bg-primary/8 p-3"
    >
      <Text class="text-xs font-semibold text-foreground">{t("avatar.clips.confirmTitle")}</Text>
      <Text class="text-xs text-foreground">
        {t("avatar.clips.confirmCost", {
          provider: options()?.provider ?? "",
          model: options()?.model ?? "",
          seconds: options()?.seconds ?? 0,
          quality: quality()?.id ?? "",
          usd: price(quality()?.usd ?? 0),
        })}
      </Text>
      <Text class="text-[11px] text-muted-foreground">{t("avatar.clips.confirmPrivacy")}</Text>
      <View class="flex-row items-center gap-2">
        <PanelButton
          testID="avatar-clip-confirm"
          main
          label={t("avatar.clips.confirmBtn", { usd: price(quality()?.usd ?? 0) })}
          onPress={() => void make()}
        />
        <PanelButton
          testID="avatar-clip-confirm-cancel"
          label={t("common.cancel")}
          onPress={() => asking.set(false)}
        />
      </View>
    </View>
  );

  const clipCard = () => (
    <View class="gap-2.5 rounded-xl border border-border bg-card p-3.5">
      <Text testID="avatar-clip-mood" class="text-xs font-semibold text-foreground">
        {t("avatar.clips.forMood", { mood: props.moodLabel })}
      </Text>
      {props.store.avatarClipJob() ? (
        <View testID="avatar-clip-working" class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 text-xs text-foreground">{t("avatar.clips.working")}</Text>
          <PanelButton
            testID="avatar-clip-stop"
            label={t("avatar.clips.stop")}
            onPress={() => props.store.cancelAvatarClip()}
          />
        </View>
      ) : !props.face || !hasClipSource(props.face, props.mood) ? (
        <Text class="text-xs text-muted-foreground">{t("avatar.clips.needPicture")}</Text>
      ) : (
        <>
          <View class="flex-row flex-wrap items-center gap-1.5">
            {(options()?.qualities ?? []).map((entry) => (
              <Button
                testID={`avatar-clip-quality-${entry.id}`}
                selected={quality()?.id === entry.id}
                onPress={() => qualityId.set(entry.id)}
                class={
                  quality()?.id === entry.id
                    ? "min-h-7 rounded-lg border border-primary bg-primary/12 px-2.5 py-1 focus-visible:ring-2 focus-visible:ring-ring"
                    : "min-h-7 rounded-lg border border-border bg-background px-2.5 py-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                }
              >
                <Text class="text-xs text-foreground">
                  {t("avatar.clips.quality", { quality: entry.id, usd: price(entry.usd) })}
                </Text>
              </Button>
            ))}
          </View>
          {hasClip() ? (
            <Text class="text-[11px] text-muted-foreground">{t("avatar.clips.replaceHint")}</Text>
          ) : null}
          {!options()?.key.chosen ? (
            <Text class="text-[11px] text-muted-foreground">{t("avatar.clips.needKey")}</Text>
          ) : asking() ? (
            question()
          ) : (
            <View class="flex-row">
              <PanelButton
                testID="avatar-clip-make"
                main
                label={t("avatar.clips.make")}
                onPress={() => {
                  props.onClearFeedback();
                  asking.set(true);
                }}
              />
            </View>
          )}
        </>
      )}
      {canRemove() && !props.store.avatarClipJob() ? (
        <View class="flex-row">
          <PanelButton
            testID="avatar-clip-remove"
            label={t("avatar.clips.remove")}
            onPress={remove}
          />
        </View>
      ) : null}
    </View>
  );

  return (
    <View class="gap-3.5">
      <View class="gap-0.5">
        <Text class="text-sm font-semibold text-foreground">{t("avatar.clips.title")}</Text>
        <Text class="text-xs text-muted-foreground">{t("avatar.clips.description")}</Text>
      </View>
      {props.face ? (
        <>
          {keyCard()}
          {clipCard()}
        </>
      ) : (
        <View class="items-center gap-2 rounded-xl border border-dashed border-border bg-card/50 p-4">
          <Text class="text-center text-xs text-muted-foreground">
            {t("avatar.clips.needAvatar")}
          </Text>
          <PanelButton
            testID="avatar-clip-import"
            label={t("avatar.tabs.import")}
            onPress={props.onImport}
          />
        </View>
      )}
    </View>
  );
}

// Reusable stateful agent portrait renderer supporting built-in 6-mood SVG mascots,
// custom imported images, and short looping video clips (`<Video>`).
// Never destructure `props` so NSH preserves fine-grained reactive signal tracking.

import { Image, reduceMotion, signal, Video, View } from "nsh";
import {
  type AvatarMood,
  type AvatarResolvedMedia,
  type CompanionActivity,
  moodDotClass,
  moodRingClass,
  presetIdFromActiveId,

} from "./avatarModel";
import { AvatarFigure } from "./AvatarFigure";
import { presetSvgUri } from "./avatarPresets";
import type { AdeStore } from "./store";

/** From this size (in points) on, a clip plays. The portrait in the chat header is 36. */
const MIN_PLAYING_SIZE = 32;

export interface AvatarPortraitProps {
  store: AdeStore;
  activeId?: string;
  mood: AvatarMood;
  activity?: CompanionActivity;
  size?: number;
  showRing?: boolean;
  showMoodDot?: boolean;
  /** The picture moves with the mood, unless the user or the system turned motion off. */
  animate?: boolean;
  testID?: string;
}

export function AvatarPortrait(props: AvatarPortraitProps) {
  const effectiveSize = () => props.size ?? 36;
  const effectiveActiveId = () => props.activeId ?? props.store.avatarConfig().active_id;
  const effectiveMood = () => props.mood;
  const effectiveActivity = () => props.activity;

  const failedClip = signal<string | null>(null);

  const resolvedMedia = (): AvatarResolvedMedia | null => {
    const id = effectiveActiveId();
    if (!id || id.startsWith("preset:")) return null;
    // Touch reactive version signal so imports/deletes trigger re-resolution.
    void props.store.avatarMediaVersion();
    return props.store.resolveAvatarMedia(id, effectiveMood());
  };

  // A small icon, or a user who asked for less motion, gets a still picture: the one beside the
  // clip, or else the first frame of the clip.
  const clipPaused = () => effectiveSize() < MIN_PLAYING_SIZE || reduceMotion();

  const clip = () => {
    const media = resolvedMedia();
    if (media?.media_kind !== "video" || media.file_url === failedClip()) return null;
    return clipPaused() && media.still_url ? null : media;
  };

  const imageSrc = (): string => {
    const id = effectiveActiveId();
    const preset = presetIdFromActiveId(id);
    if (preset) return presetSvgUri(preset, effectiveMood());
    const media = resolvedMedia();
    if (media?.media_kind === "image") return media.file_url;
    if (media?.still_url) return media.still_url;
    // A clip that this system cannot play: the still picture of the avatar, or a built-in one.
    const still = media ? props.store.resolveAvatarMedia(id, "idle") : null;
    const stillUrl = still?.media_kind === "image" ? still.file_url : still?.still_url;
    return stillUrl ?? presetSvgUri("pipi", effectiveMood());
  };

  const moves = () =>
    Boolean(props.animate) && props.store.avatarConfig().motion && !reduceMotion();
  // A GIF moves by itself.
  const figureMoves = () => moves() && resolvedMedia()?.mime_type !== "image/gif";
  const pictureSize = () => Math.max(16, effectiveSize() - (props.showRing !== false ? 4 : 0));

  const showRing = () => props.showRing !== false;
  const showDot = () => Boolean(props.showMoodDot);
  const frameRadius = () => (effectiveSize() >= 56 ? "rounded-2xl" : "rounded-xl");
  const innerRadius = () => (effectiveSize() >= 56 ? "rounded-[13px]" : "rounded-[9px]");

  return (
    <View
      testID={props.testID}
      style={{ width: effectiveSize(), height: effectiveSize() }}
      class={
        showRing()
          ? `relative shrink-0 items-center justify-center overflow-hidden border p-0.5 ${frameRadius()} ${moodRingClass(effectiveMood(), effectiveActivity())}`
          : `relative shrink-0 items-center justify-center overflow-hidden ${frameRadius()}`
      }
    >
      {clip() ? (
        <Video
          src={clip()!.file_url}
          muted
          repeat
          controls={false}
          paused={clipPaused()}
          onError={() => failedClip.set(clip()?.file_url ?? null)}
          style={{ width: pictureSize(), height: pictureSize() }}
          class={`pointer-events-none object-cover ${innerRadius()}`}
        />
      ) : figureMoves() ? (
        <View class={`overflow-hidden ${innerRadius()}`}>
          <AvatarFigure
            preset={presetIdFromActiveId(effectiveActiveId()) ?? (resolvedMedia() ? null : "pipi")}
            src={imageSrc()}
            mood={effectiveMood()}
            activity={effectiveActivity() ?? "idle"}
            size={pictureSize()}
          />
        </View>
      ) : (
        <Image
          src={imageSrc()}
          style={{ width: pictureSize(), height: pictureSize() }}
          class={`pointer-events-none object-cover ${innerRadius()}`}
        />
      )}
      {showDot() ? (
        <View
          class={`absolute bottom-0.5 right-0.5 h-2.5 w-2.5 rounded-full border border-background ${moodDotClass(effectiveMood(), effectiveActivity())}`}
        />
      ) : null}
    </View>
  );
}

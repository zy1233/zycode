// Reusable stateful agent portrait renderer supporting built-in 6-mood SVG mascots,
// custom imported images (`data:` URI), and short looping video clips (`<Video>`).
// Never destructure `props` so NSH preserves fine-grained reactive signal tracking.

import { Image, reduceMotion, Video, View } from "nsh";
import {
  type AvatarMood,
  type AvatarResolvedMedia,
  type CompanionActivity,
  moodDotClass,
  moodRingClass,
  presetIdFromActiveId,
  presetSvgUri,
} from "./avatarModel";
import type { AdeStore } from "./store";

export interface AvatarPortraitProps {
  store: AdeStore;
  activeId?: string;
  mood: AvatarMood;
  activity?: CompanionActivity;
  size?: number;
  showRing?: boolean;
  showMoodDot?: boolean;
  testID?: string;
}

export function AvatarPortrait(props: AvatarPortraitProps) {
  const effectiveSize = () => props.size ?? 36;
  const effectiveActiveId = () => props.activeId ?? props.store.avatarConfig().active_id;
  const effectiveMood = () => props.mood;
  const effectiveActivity = () => props.activity;

  const resolvedMedia = (): AvatarResolvedMedia | null => {
    const id = effectiveActiveId();
    if (!id || id.startsWith("preset:")) return null;
    // Touch reactive version signal so imports/deletes trigger re-resolution.
    void props.store.avatarMediaVersion();
    return props.store.resolveAvatarMedia(id, effectiveMood());
  };

  const canPlayVideo = () => {
    const media = resolvedMedia();
    if (!media || media.media_kind !== "video") return false;
    let reduced = false;
    try {
      reduced = reduceMotion();
    } catch {
      reduced = false;
    }
    return effectiveSize() >= 40 && !reduced;
  };

  const imageSrc = (): string => {
    const id = effectiveActiveId();
    const mood = effectiveMood();
    const preset = presetIdFromActiveId(id);
    if (preset) {
      return presetSvgUri(preset, mood);
    }
    const media = resolvedMedia();
    if (media && media.media_kind === "image" && media.data_uri) {
      return media.data_uri;
    }
    if (media && media.media_kind === "video") {
      // Compact badge or reduced-motion fallback: prefer idle still image if present.
      const fallbackIdle = props.store.resolveAvatarMedia(id, "idle");
      if (fallbackIdle && fallbackIdle.media_kind === "image" && fallbackIdle.data_uri) {
        return fallbackIdle.data_uri;
      }
    }
    return presetSvgUri("pipi", mood);
  };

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
      {canPlayVideo() ? (
        <Video
          src={resolvedMedia()!.file_url}
          muted
          repeat
          controls={false}
          paused={false}
          style={{
            width: Math.max(16, effectiveSize() - (showRing() ? 4 : 0)),
            height: Math.max(16, effectiveSize() - (showRing() ? 4 : 0)),
          }}
          class={`pointer-events-none object-cover ${innerRadius()}`}
        />
      ) : (
        <Image
          src={imageSrc()}
          style={{
            width: Math.max(16, effectiveSize() - (showRing() ? 4 : 0)),
            height: Math.max(16, effectiveSize() - (showRing() ? 4 : 0)),
          }}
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

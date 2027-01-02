// A companion that moves: the parts of a built-in one (`avatarPresets.ts`), or a picture of the
// user as one part. `avatarMotion.ts` says how they move; the platform plays it without JS.

import { cleanup, createMotion, effect, Image, type Motion, View } from "nsh";
import type { AvatarMood, AvatarPresetId, CompanionActivity } from "./avatarModel";
import { type RigPart, RIG_ORIGINS, rigFor } from "./avatarMotion";
import { type PartRole, presetParts, svgUri } from "./avatarPresets";

export interface AvatarFigureProps {
  /** A built-in companion, or `null` for the picture `src`. */
  preset: AvatarPresetId | null;
  src: string;
  mood: AvatarMood;
  activity: CompanionActivity;
  size: number;
}

const RIG_PARTS: readonly RigPart[] = ["figure", "top", "eyes", "paw", "prop"];

function PartImage(props: { svg: string; motion?: Motion; origin?: string }) {
  return (
    <View
      style={{
        position: "absolute",
        top: 0,
        left: 0,
        right: 0,
        bottom: 0,
        transformOrigin: props.origin,
        ...(props.motion ? props.motion.style : {}),
      }}
    >
      <Image
        src={svgUri(props.svg)}
        fadeDuration={0}
        style={{ width: "100%", height: "100%" }}
        class="pointer-events-none"
      />
    </View>
  );
}

export function AvatarFigure(props: AvatarFigureProps) {
  const rig = Object.fromEntries(RIG_PARTS.map((part) => [part, createMotion()])) as Record<
    RigPart,
    Motion
  >;

  effect(() => {
    const plan = rigFor(props.mood, props.activity, props.size);
    for (const part of RIG_PARTS) rig[part].reset();
    if (!plan) return;
    const play = () => {
      for (const part of RIG_PARTS) {
        const motion = plan.motions[part];
        if (motion) void rig[part].play(motion);
      }
    };
    play();
    if (plan.everyMs === null) return;
    const timer = setInterval(play, plan.everyMs);
    cleanup(() => clearInterval(timer));
  });

  const parts = (roles: readonly PartRole[]) =>
    props.preset
      ? presetParts(props.preset, props.mood).filter((part) => roles.includes(part.role))
      : [];
  const motionOf = (role: PartRole): RigPart | null =>
    role === "top" || role === "eyes" || role === "paw" || role === "prop" ? role : null;

  const draw = (roles: readonly PartRole[]) =>
    parts(roles).map((part) => {
      const moves = motionOf(part.role);
      return moves ? (
        <PartImage svg={part.svg} motion={rig[moves]} origin={RIG_ORIGINS[moves]} />
      ) : (
        <PartImage svg={part.svg} />
      );
    });

  return (
    <View style={{ width: props.size, height: props.size }} class="overflow-hidden">
      {draw(["backdrop"])}
      <View
        style={{
          position: "absolute",
          top: 0,
          left: 0,
          right: 0,
          bottom: 0,
          transformOrigin: RIG_ORIGINS.figure,
          ...rig.figure.style,
        }}
      >
        {props.preset ? (
          draw(["top", "body", "eyes", "face", "paw"])
        ) : (
          <Image
            src={props.src}
            style={{ width: "100%", height: "100%" }}
            class="pointer-events-none object-cover"
          />
        )}
      </View>
      {draw(["prop"])}
    </View>
  );
}

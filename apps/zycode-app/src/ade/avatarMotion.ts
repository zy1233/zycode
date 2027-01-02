// How the parts of a companion move in each mood. Data only: `AvatarFigure.tsx` plays it.
//
// Motions that can go on for hours (idle, waiting for the user) play once and then rest, so the
// app does not draw frames all day. Only the moods of a turn that runs loop.

import type { MotionSpec } from "nsh";
import type { AvatarMood, CompanionActivity } from "./avatarModel";
import type { PartRole } from "./avatarPresets";

/** `figure` moves all parts except the backdrop and the prop, as one. */
export type RigPart = "figure" | Extract<PartRole, "top" | "eyes" | "paw" | "prop">;

export interface Rig {
  motions: Partial<Record<RigPart, MotionSpec>>;
  /** Plays again after this time. `null`: the motions loop by themselves. */
  everyMs: number | null;
}

/** The point that each part turns and grows about. */
export const RIG_ORIGINS: Record<RigPart, string> = {
  figure: "50% 84%",
  top: "50% 30%",
  eyes: "50% 52%",
  paw: "28% 66%",
  prop: "80% 22%",
};

/** Enough for these small, slow moves. */
const FRAME_RATE = 30;

const loop = (duration: number, keyframes: MotionSpec["keyframes"]): MotionSpec => ({
  keyframes,
  duration,
  iterations: "infinite",
  easing: "easeInOut",
  frameRate: FRAME_RATE,
});

const once = (
  duration: number,
  keyframes: MotionSpec["keyframes"],
  iterations = 1,
): MotionSpec => ({
  keyframes,
  duration,
  iterations,
  easing: "easeInOut",
  frameRate: FRAME_RATE,
});

const BLINK = once(260, { scaleY: [1, 0.1, 1] });

/** The motions for a portrait of `size` points, or `null` for a state that stays still. */
export function rigFor(mood: AvatarMood, activity: CompanionActivity, size: number): Rig | null {
  if (activity === "offline") return null;
  // The pictures are 96 points wide; a distance follows the size that they have on the screen.
  const pt = (distance: number) => (distance * size) / 96;
  switch (mood) {
    case "thinking":
      return {
        everyMs: null,
        motions: {
          figure: loop(3600, { rotate: [-2, 2, -2] }),
          eyes: loop(3600, { translateX: [pt(-1.5), pt(1.5), pt(-1.5)] }),
          prop: loop(1800, { translateY: [pt(2), pt(-2), pt(2)], opacity: [0.45, 1, 0.45] }),
        },
      };
    case "working":
      return {
        everyMs: null,
        motions: {
          figure: loop(900, { translateY: [0, pt(-1.6), 0] }),
          top: loop(900, { rotate: [-2, 2, -2] }),
          prop: loop(900, { translateY: [0, pt(1), 0] }),
        },
      };
    case "waiting_approval":
      return {
        everyMs: 3500,
        motions: {
          figure: once(450, { translateY: [0, pt(-4), 0] }),
          paw: once(350, { rotate: [0, -16, 8, 0] }, 3),
          prop: once(600, { scale: [1, 1.18, 1] }),
        },
      };
    case "done":
      return {
        everyMs: 4000,
        motions: {
          figure: once(600, { translateY: [0, pt(-5), 0], rotate: [0, 4, 0] }),
          prop: once(800, { rotate: [0, 72], scale: [1, 1.25, 1] }),
        },
      };
    case "error":
      return {
        everyMs: 6000,
        motions: {
          figure: once(500, { translateX: [0, pt(-3), pt(3), pt(-2), pt(2), 0] }),
          top: once(900, { rotate: [0, 8, 0] }),
        },
      };
    default:
      return {
        everyMs: 5000,
        motions: {
          eyes: BLINK,
          top: once(1400, { rotate: [0, -5, 4, 0] }),
          figure: once(1400, { scaleY: [1, 1.025, 1] }),
        },
      };
  }
}

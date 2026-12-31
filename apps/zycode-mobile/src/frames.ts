// How smooth the screen is. The monitor of NSH does not measure on Android.

export interface Frames {
  /** Frames in a second. */
  rate: number;
  /** The part of the frames that came late: more than half a frame after its time. From 0 to 1. */
  slow: number;
  /** The longest time between two frames, in milliseconds. */
  worst: number;
}

/** Measures from now on, until the function that it gives is called. */
export function frames(): () => Frames {
  const times: number[] = [];
  let next = requestAnimationFrame(function frame(time) {
    times.push(time);
    next = requestAnimationFrame(frame);
  });
  return () => {
    cancelAnimationFrame(next);
    return summary(times);
  };
}

/** `times`: when each frame came, in milliseconds. */
export function summary(times: readonly number[]): Frames {
  const gaps = times.slice(1).map((time, index) => time - times[index]!);
  if (gaps.length === 0) return { rate: 0, slow: 0, worst: 0 };
  // Most frames come on time, so the middle one tells the rate of the display.
  const usual = [...gaps].sort((a, b) => a - b)[Math.floor(gaps.length / 2)]!;
  const whole = times.at(-1)! - times[0]!;
  return {
    rate: (gaps.length * 1000) / whole,
    slow: gaps.filter((gap) => gap > usual * 1.5).length / gaps.length,
    worst: Math.max(...gaps),
  };
}

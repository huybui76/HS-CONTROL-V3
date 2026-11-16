// Choosing how often a timeline ruler may print a label.
//
// A long song in a narrow window used to print a label every two seconds, which
// ran them into each other ("00:00:00:00:02:00:04…"). The step now grows until the
// labels have room, so the ruler stays readable at any width and span.

/** Label steps in seconds, smallest first. */
export const LABEL_STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600] as const;

/** Minimum pixels between two labels before they start reading as one word. */
export const MIN_LABEL_PX = 70;

/**
 * Seconds between ruler labels.
 *
 * `widthPx` is the usable width of the ruler (the track area, not the lane header)
 * and `spanSec` is how many seconds that width represents.
 */
export function labelStepSeconds(widthPx: number, spanSec: number): number {
  if (!(widthPx > 0) || !(spanSec > 0)) return LABEL_STEPS[LABEL_STEPS.length - 1];
  for (const step of LABEL_STEPS) {
    if ((widthPx * step) / spanSec >= MIN_LABEL_PX) return step;
  }
  return LABEL_STEPS[LABEL_STEPS.length - 1];
}

/**
 * Every step beyond the one that already has labels.
 *
 * Drawing a grid line every single second next to labels every fifteen gives the
 * busy graph-paper look the operator asked to remove; one line per label plus one
 * subdivision is enough to read a position.
 */
export function minorEvery(labels: number): number {
  return labels >= 60 ? 5 : labels >= 30 ? 3 : 2;
}

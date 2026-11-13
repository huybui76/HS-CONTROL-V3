// Mapping between slider position (0..100 %) and the two timeline scales.
//
// Kept out of the component so the ends of each range can be tested directly:
// the horizontal scale is logarithmic (0.2 .. 200 px per frame) because a linear
// slider spends most of its travel in the useless upper range, and the lane
// height is linear but clamped, because a lane below ~14 px cannot show a name.

export const MIN_PX_PER_FRAME = 0.2;
export const MAX_PX_PER_FRAME = 200;
export const MIN_ROW_H = 14;
export const MAX_ROW_H = 72;

export const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

/** Slider position -> pixels per frame. */
export const posToPx = (pos: number) => {
  const p = clamp(pos, 0, 100) / 100;
  return MIN_PX_PER_FRAME * Math.pow(MAX_PX_PER_FRAME / MIN_PX_PER_FRAME, p);
};

/** Pixels per frame -> slider position. Inverse of `posToPx`. */
export const pxToPos = (px: number) => {
  const v = clamp(px, MIN_PX_PER_FRAME, MAX_PX_PER_FRAME);
  return (Math.log(v / MIN_PX_PER_FRAME) / Math.log(MAX_PX_PER_FRAME / MIN_PX_PER_FRAME)) * 100;
};

/** Slider position -> lane height in px. */
export const posToRowH = (pos: number) =>
  Math.round(MIN_ROW_H + (clamp(pos, 0, 100) / 100) * (MAX_ROW_H - MIN_ROW_H));

/** Lane height -> slider position. */
export const rowHToPos = (h: number) =>
  ((clamp(h, MIN_ROW_H, MAX_ROW_H) - MIN_ROW_H) / (MAX_ROW_H - MIN_ROW_H)) * 100;

/** One click of the −/+ button, as a multiplier so it feels the same at any zoom. */
export const STEP_FACTOR = 1.3;

/** One click of the −/+ button for the lane height, in pixels. */
export const ROW_STEP = 3;

/** Two decimals is enough for a px/frame readout and keeps state comparable. */
export const round2 = (v: number) => Math.round(v * 100) / 100;

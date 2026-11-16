// Timecode formatting for the mini window.
//
// Kept out of the component so it can be tested without a DOM: the countdown in
// "CUE TIẾP THEO" is the number an operator reads under pressure, and getting the
// sign or the frame part wrong is worse than showing nothing.

/** `HH:MM:SS:FF`, optionally negated for a countdown. */
export function tcOf(frames: number, fps: number, negative = false): string {
  const f = Math.max(0, Math.round(frames));
  const r = Math.max(1, Math.round(fps));
  const total = Math.floor(f / r);
  const p = (n: number) => String(n).padStart(2, '0');
  const body =
    `${p(Math.floor(total / 3600))}:` +
    `${p(Math.floor(total / 60) % 60)}:` +
    `${p(total % 60)}:` +
    `${p(f % r)}`;
  return negative ? `−${body}` : body;
}

/** The placeholder shown when there is no next cue to count down to. */
export const NO_NEXT_CUE = '−:−:−:−';

/**
 * Frames of timeline the mini should show.
 *
 * `0` means the whole song: the furthest end of any appearance, so the last cue is
 * always on screen. A span in seconds is measured in frames at the project rate.
 */
export function visibleFramesFor(
  spanSeconds: number,
  fps: number,
  instances: { start_frame: number; duration_frames: number }[],
): number {
  const rate = Math.max(1, Math.round(fps));
  const whole = instances.reduce(
    (m, i) => Math.max(m, i.start_frame + i.duration_frames), 0);
  if (spanSeconds <= 0) {
    // "Cả bài" on an empty (or very short) song must still show a usable ruler.
    // One frame of span collapsed the ruler to a single label at 00:00:00:00.
    return Math.max(DEFAULT_WHOLE_FRAMES(rate), whole);
  }
  return Math.max(1, Math.round(spanSeconds * rate));
}

/** Shortest ruler shown for "cả bài": 30 seconds. */
export const WHOLE_SONG_MIN_SECONDS = 30;

function DEFAULT_WHOLE_FRAMES(fps: number): number {
  return WHOLE_SONG_MIN_SECONDS * fps;
}

/**
 * Snap a dragged frame to a whole second.
 *
 * The mini has no ruler fine enough to aim at a single frame, so a drag lands on
 * seconds; the main window remains the place for frame-exact work.
 */
export function snapToSecond(frames: number, fps: number): number {
  const r = Math.max(1, Math.round(fps));
  return Math.max(0, Math.round(frames / r) * r);
}

export interface MiniWindow {
  /** Frames visible for the chosen span. */
  frames: number;
  /** Frames the board may pan once the song is longer than the window. */
  maxScroll: number;
}

/**
 * The visible window for a span.
 *
 * "Cả bài" fits the whole song and never scrolls. A span is a fixed window, but a
 * span longer than the song collapses to the song so a three-minute setting on a
 * twenty-second song does not shrink it into a corner.
 */
export function miniWindowFrames(
  spanSeconds: number, fps: number, contentFrames: number,
): MiniWindow {
  const content = Math.max(1, Math.round(contentFrames));
  if (spanSeconds <= 0) return { frames: content, maxScroll: 0 };
  const rate = Math.max(1, Math.round(fps));
  const want = Math.max(1, Math.round(spanSeconds * rate));
  const frames = Math.min(want, content);
  return { frames, maxScroll: Math.max(0, content - frames) };
}

/** Keep a scroll position inside the song. */
export function clampScrollFrames(frames: number, maxScroll: number): number {
  return Math.max(0, Math.min(Math.max(0, maxScroll), frames));
}

/**
 * Scroll needed to keep `frame` inside the visible band.
 *
 * Returns the input unchanged while the playhead is comfortably on screen, so a
 * manual pan while paused is never yanked back. The window ends at 85% and the
 * playhead is re-seated at 35%, leaving room to read what is coming next.
 */
export function followScroll(
  scroll: number, frame: number, windowFrames: number, maxScroll: number,
): number {
  const max = Math.max(0, maxScroll);
  const s = clampScrollFrames(scroll, max);
  if (windowFrames <= 0) return s;
  if (frame > s + windowFrames * 0.85) {
    return Math.min(max, Math.max(0, Math.round(frame - windowFrames * 0.35)));
  }
  if (frame < s) {
    return Math.min(max, Math.max(0, Math.round(frame - windowFrames * 0.15)));
  }
  return s;
}

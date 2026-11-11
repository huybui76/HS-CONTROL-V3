// Timecode and transport arithmetic for the UI.
//
// Kept as pure functions in their own module so they can be unit tested. The UI
// previously carried this logic inline, which meant the only thing verifying it
// was a human reading the clock on screen.
//
// IMPORTANT: this is the UI's *optimistic* display only. The core is
// authoritative and applies the exact rational rate plus drop-frame rules.

/** Nominal integer frame rate for a reported rate string ("29.970" -> 30). */
export function nominalFps(rate: string | number): number {
  const n = typeof rate === 'number' ? rate : Number(rate);
  if (!Number.isFinite(n) || n <= 0) return 30;
  // LTC/SMPTE always counts whole frames per second nominally
  return Math.max(1, Math.round(n));
}

/**
 * True when the rate string denotes a 1001-based (drop-frame capable) rate.
 *
 * A rate belongs to that family when it is close to `k * 1000 / 1001` for some
 * integer k. Comparing against `n * 1.001` looks equivalent but is not: the
 * displayed value is already rounded (29.970), so 29.970 * 1.001 = 29.99997 and
 * the residual is 3e-5, which a strict tolerance rejects. The first version of
 * this function therefore returned false for every drop-frame rate.
 */
export function isDropFrameRate(rate: string | number): boolean {
  const n = typeof rate === 'number' ? rate : Number(rate);
  if (!Number.isFinite(n) || n <= 0) return false;
  const k = Math.round(n * 1001 / 1000);
  if (k <= 0) return false;
  return Math.abs(n - (k * 1000) / 1001) < 0.001;
}

const pad = (n: number) => String(n).padStart(2, '0');

/**
 * Format a frame number as a timecode label.
 *
 * `frames` is clamped at zero. Negative input must not produce "-1:59:59:29".
 */
export function formatTimecode(frames: number, fps: number): string {
  const nominal = Math.max(1, Math.round(fps || 30));
  const f = Math.max(0, Math.floor(frames || 0));
  const totalSeconds = Math.floor(f / nominal);
  const hh = Math.floor(totalSeconds / 3600) % 100;
  const mm = Math.floor(totalSeconds / 60) % 60;
  const ss = totalSeconds % 60;
  return `${pad(hh)}:${pad(mm)}:${pad(ss)}:${pad(f % nominal)}`;
}

/** Frames to nudge for a given number of seconds, at the given rate. */
export function secondsToFrames(seconds: number, fps: number): number {
  const nominal = Math.max(1, Math.round(fps || 30));
  return Math.round((seconds || 0) * nominal);
}

/**
 * Apply a nudge and return the new frame, never below zero.
 *
 * The UI used to compute `Math.max(0, frame + secs * fps)` inline and then
 * format the unclamped float, which could show a frame of drift at the boundary.
 */
export function applyNudge(frame: number, seconds: number, fps: number): number {
  return Math.max(0, Math.floor((frame || 0) + secondsToFrames(seconds, fps)));
}

/** Choose the next cue at or after `frame`, deterministic on ties by id. */
export function nextCue<T extends { id: string; trigger_frame: number; enabled: boolean }>(
  cues: T[], frame: number,
): T | null {
  const later = cues
    .filter((c) => c.enabled && c.trigger_frame >= frame)
    .sort((a, b) => a.trigger_frame - b.trigger_frame || a.id.localeCompare(b.id));
  return later[0] ?? null;
}

/** Choose the most recent cue strictly before `frame`. */
export function previousCue<T extends { id: string; trigger_frame: number; enabled: boolean }>(
  cues: T[], frame: number,
): T | null {
  const earlier = cues
    .filter((c) => c.enabled && c.trigger_frame < frame)
    .sort((a, b) => b.trigger_frame - a.trigger_frame || a.id.localeCompare(b.id));
  return earlier[0] ?? null;
}

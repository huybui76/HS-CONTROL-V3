// Timecode and transport arithmetic for the UI.
//
// Kept as pure functions in their own module so they can be unit tested. The UI
// previously carried this logic inline, which meant the only thing verifying it
// was a human reading the clock on screen.
//
// IMPORTANT: this is the UI's *optimistic* display only. The core is
// authoritative and applies the exact rational rate plus drop-frame rules.

export const PLAYHEAD_STEPS = [-1, -0.6, -0.4, -0.2, 0.2, 0.4, 0.6, 1].map(seconds => {
  const amount = String(Math.abs(seconds));
  const forward = seconds > 0;
  return {
    seconds,
    id: `${forward ? 'plus' : 'minus'}-${amount.replace('.', '-')}`,
    label: `${forward ? '+' : '−'}${amount}`,
    description: `${forward ? 'Tiến' : 'Lùi'} ${amount.replace('.', ',')} giây`,
  };
});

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

function framesDroppedPerMinute(fps: number): number {
  const nominal = nominalFps(fps);
  if ((nominal !== 30 && nominal !== 60) || !isDropFrameRate(fps)) return 0;
  return nominal === 60 ? 4 : 2;
}

/** Convert a full SMPTE label using the rules in showcore's time.rs. */
export function parseSmpte(text: string, fps: number): number | null {
  const parts = /^(\d{2}):(\d{2}):(\d{2})([:;])(\d{2})$/.exec(text.trim());
  if (!parts) return null;
  const hours = Number(parts[1]);
  const minutes = Number(parts[2]);
  const seconds = Number(parts[3]);
  const frames = Number(parts[5]);
  const nominal = nominalFps(fps);
  if (minutes >= 60 || seconds >= 60 || frames >= nominal) return null;
  const totalMinutes = hours * 60 + minutes;
  const label = (totalMinutes * 60 + seconds) * nominal + frames;
  if (parts[4] === ':') return label;

  const dropped = framesDroppedPerMinute(fps);
  if (!dropped || (minutes % 10 !== 0 && seconds === 0 && frames < dropped)) return null;
  return label - dropped * (totalMinutes - Math.floor(totalMinutes / 10));
}

/** Render stored frames as drop-frame labels when the project clock uses them. */
export function formatSmpte(frames: number, fps: number, dropFrame: boolean): string {
  const dropped = dropFrame ? framesDroppedPerMinute(fps) : 0;
  if (!dropped) return formatTimecode(frames, fps);
  const nominal = nominalFps(fps);
  const perMinute = nominal * 60 - dropped;
  const perTenMinutes = nominal * 600 - dropped * 9;
  const blocks = Math.floor(frames / perTenMinutes);
  const remainder = frames % perTenMinutes;
  const extra = Math.floor(Math.max(0, remainder - dropped) / perMinute);
  const label = frames + dropped * (9 * blocks + extra);
  const labelWithinDay = label % (nominal * 86400);
  return formatTimecode(labelWithinDay, fps).replace(/:(\d{2})$/, ';$1');
}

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
  const delta = seconds * (fps || 30);
  return Math.sign(delta) * Math.round(Math.abs(delta));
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

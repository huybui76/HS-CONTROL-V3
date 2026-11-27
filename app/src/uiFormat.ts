// Formatting and lane geometry shared by the UI and its tests.
//
// These live outside the components so they can be exercised without a DOM: the
// time format and the lane layout are behaviour, not decoration.

/** One timeline lane. Order is top-down and matches the reference. */
export interface TrackInfo {
  id: string;
  label: string;
  kind: 'video' | 'audio' | 'record';
}

/** Video lanes, the audio lane, then the reserved record lane. */
export const TRACKS: TrackInfo[] = [
  { id: 'v3', label: 'V3', kind: 'video' },
  { id: 'v2', label: 'V2', kind: 'video' },
  { id: 'v1', label: 'V1', kind: 'video' },
  { id: 'a1', label: 'A1', kind: 'audio' },
  { id: 'r1', label: 'R1', kind: 'record' },
];

/** Index of a lane id, case-insensitive. Unknown ids fall back to the top lane. */
export function laneIndexOf(track: string | undefined): number {
  const i = TRACKS.findIndex((t) => t.id === String(track ?? '').toLowerCase());
  return i < 0 ? 0 : i;
}

/**
 * Lane kind for any lane id, including lanes created at runtime.
 *
 * The five reference lanes are listed in `TRACKS`; everything else is a lane the
 * operator added with +V/+A/+R, and the model names those v{N}/a{N}/r{N}. Reading
 * the prefix is what makes drops and "Add Cue" work on a lane that was added
 * after load — the static table only knows the defaults.
 */
export function laneKindOf(track: string | undefined): TrackInfo['kind'] | null {
  const id = String(track ?? '').toLowerCase();
  const known = TRACKS.find((x) => x.id === id);
  if (known) return known.kind;
  if (/^v\d+$/.test(id)) return 'video';
  if (/^a\d+$/.test(id)) return 'audio';
  if (/^r\d+$/.test(id)) return 'record';
  return null;
}

/** True when a lane accepts cue appearances (everything except audio). */
export function isCueLane(track: string | undefined): boolean {
  const kind = laneKindOf(track);
  return kind !== null && kind !== 'audio';
}

/** True when a lane accepts audio clips. */
export function isAudioLane(track: string | undefined): boolean {
  return laneKindOf(track) === 'audio';
}

/** Ruler text: whole seconds, `HH:MM:SS`. The UI never shows frame numbers. */
export function rulerLabel(frames: number, fps: number): string {
  const n = Math.max(1, fps);
  const s = Math.max(0, Math.floor(frames / n));
  const p = (x: number) => String(x).padStart(2, '0');
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}`;
}

/** Inspector time text: `HH:MM:SS:FF`, so a cue can be placed on a frame. */
export function frameLabel(frames: number, fps: number): string {
  const n = Math.max(1, Math.round(fps));
  const f = Math.max(0, Math.floor(frames));
  const s = Math.floor(f / n);
  const p = (x: number) => String(x).padStart(2, '0');
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}:${p(f % n)}`;
}

/**
 * Inverse of `frameLabel`.
 *
 * Accepts `HH:MM:SS:FF`, `HH:MM:SS` and `MM:SS`, because an operator typing a
 * length should not have to know the frame field exists.
 */
export function parseTimeText(text: string, fps: number): number | null {
  const parts = text.trim().split(':').map((x) => x.trim());
  if (parts.length < 2 || parts.length > 4) return null;
  if (parts.some((p) => p === '' || Number.isNaN(Number(p)))) return null;
  const n = Math.max(1, Math.round(fps));
  let h = 0, m = 0, s = 0, f = 0;
  if (parts.length === 4) { [h, m, s, f] = parts.map(Number); }
  else if (parts.length === 3) { [h, m, s] = parts.map(Number); }
  else { [m, s] = parts.map(Number); }
  return Math.max(0, Math.round(((h * 60 + m) * 60 + s) * n + f));
}

/** Three seconds of real time, rounded to the nearest frame. */
export function secondsToFrames(secs: number, fps: number): number {
  return Math.max(1, Math.round(secs * Math.max(1, fps)));
}

/**
 * Ruler tick spacing in frames.
 *
 * The labels are whole seconds, so the tick interval must itself be a whole
 * number of seconds: a finer step would print the same label several times in a
 * row, which is what the first build did when zoomed in.
 */
export function rulerStepFrames(fps: number, pxPerFrame: number): number {
  const n = Math.max(1, fps);
  // Aim for a label roughly every 90 px.
  const wantedSeconds = 90 / Math.max(1e-9, pxPerFrame * n);
  const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800, 3600];
  for (const s of steps) if (s >= wantedSeconds) return Math.round(s * n);
  return Math.round(3600 * n);
}

/** The twelve song-card presets. A custom colour is chosen from the OS picker. */
export const SONG_COLORS = [
  '#4aa3e0', '#ff963a', '#ffd23f', '#b6e35b',
  '#3fbf6a', '#46d9c6', '#57b8e8', '#4a7bf0',
  '#8f6fe0', '#c86fe0', '#e85b9a', '#f24d45',
];

/**
 * Which frame the timeline and the PLAYHEAD readout should show.
 *
 * The operator may be looking at a song that is not the one playing. In that case
 * the show clock belongs to the *other* song: borrowing it would make the viewed
 * playhead drift as the show runs, and a seek would appear to jump the show. So
 * the viewed song shows its own remembered position, which stands still.
 */
export function viewedFrame(
  clockFrame: number,
  selectedSong: string,
  playingSong: string | null | undefined,
  selectedPlayhead: number | undefined,
): number {
  if (playingSong === selectedSong) return Math.max(0, clockFrame);
  return Math.max(0, selectedPlayhead ?? (playingSong ? 0 : clockFrame));
}

/**
 * Horizontal drag gain for items that already live on a lane.
 *
 * A bar dragged 1:1 across the canvas moved far too fast to place accurately, so
 * both cue instances and audio clips follow 30% of the pointer travel. Drops from
 * the library, trims, seeks and the playhead are unaffected: only an existing
 * item being dragged horizontally is scaled.
 */
export const ITEM_DRAG_SENSITIVITY = 0.3;

/** Old name kept for callers and tests that speak in terms of cue drags. */
export const CUE_DRAG_SENSITIVITY = ITEM_DRAG_SENSITIVITY;

/**
 * Which peak bin to draw for a point inside an audio block.
 *
 * Peaks are stored per MEDIA file, but a block shows one source window of it
 * (`source_in` … `source_out`). Mapping through that window is what makes a trimmed
 * clip show the part it actually plays instead of the whole file squeezed into the
 * new width — the "waveform never updates when I trim" bug.
 *
 * `t` is 0..1 across the block, `srcIn`/`srcSpan` are in seconds, `mediaSecs` is the
 * file length and `bins` the peak count.
 */
export function peakBinForClip(
  t: number, srcIn: number, srcSpan: number, mediaSecs: number, bins: number,
): number {
  if (bins <= 0) return 0;
  const media = mediaSecs > 0 ? mediaSecs : srcIn + srcSpan;
  const secs = srcIn + Math.max(0, Math.min(1, t)) * Math.max(0, srcSpan);
  const idx = Math.floor((secs / Math.max(1e-9, media)) * bins);
  return Math.max(0, Math.min(bins - 1, idx));
}

export function selectedCueId(
  selection: ReadonlySet<string>,
  cues: ReadonlyArray<{ id: string }>,
  instances: ReadonlyArray<{ id: string; cue_id: string }>,
): string | null {
  for (const id of selection) {
    const cueId = instances.find(instance => instance.id === id)?.cue_id ?? id;
    if (cues.some(cue => cue.id === cueId)) return cueId;
  }
  return null;
}

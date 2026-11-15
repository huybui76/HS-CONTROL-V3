// Pointer interaction logic for the timeline, extracted so it can be tested with
// real event sequences instead of being verified by eye on a canvas.
//
// The component keeps only the DOM plumbing (getBoundingClientRect, pointer
// capture); every decision — which object was hit, whether an edge started a trim,
// what frame a drag lands on — is a pure function here.

export const HEADER_W = 74;   // lane label column
export const RULER_H = 26;    // reference ruler band
export const ROW_H = 25;      // reference lane height
export const AUDIO_LANE = 3;   // A1 is the fourth lane in the reference order
export const TRIM_PX = 6;
export const MIN_CLIP_FRAMES = 1;
/** Audio lanes are 60% taller than cue/record lanes, so the waveform reads. */
export const AUDIO_LANE_FACTOR = 1.6;
/** Half-width of the strip that grabs the playhead. */
export const PLAYHEAD_GRAB_PX = 8;

export interface AudioClipGeom {
  id: string;
  startFrame: number;
  durationFrames: number;
  /** Lane index this clip is drawn on. Audio is not always lane 3 any more. */
  lane: number;
}

export interface CueLike {
  id: string;
  trigger_frame: number;
  duration_frames: number;
}

export interface View {
  pxPerFrame: number;
  scrollFrames: number;
  /** Lane height in px. Absent means the reference height; the UI can stretch it. */
  rowH?: number;
  /** Vertical scroll offset in px, so lanes can be panned out of view. */
  scrollY?: number;
}

export interface Rect { x0: number; x1: number; y0: number; y1: number }

/** Lane height for this view, falling back to the reference constant. */
export const rowHOf = (v?: View) => (v?.rowH && v.rowH > 0 ? v.rowH : ROW_H);

export const xOf = (f: number, v: View) => HEADER_W + (f - v.scrollFrames) * v.pxPerFrame;
export const fOf = (x: number, v: View) => (x - HEADER_W) / v.pxPerFrame + v.scrollFrames;
export const scrollYOf = (v?: View) => v?.scrollY ?? 0;

/** Lane index under a canvas y, honouring vertical scroll and row height. */
export const laneOf = (y: number, v?: View) =>
  Math.floor((y - RULER_H + scrollYOf(v)) / rowHOf(v));

/** Top edge of a lane in canvas pixels. */
export const laneTop = (lane: number, v?: View) =>
  RULER_H + lane * rowHOf(v) - scrollYOf(v);

export function audioRect(a: AudioClipGeom, v: View): Rect {
  const x0 = xOf(a.startFrame, v);
  const rh = rowHOf(v);
  const top = laneTop(a.lane, v);
  return {
    x0,
    x1: x0 + a.durationFrames * v.pxPerFrame,
    y0: top,
    y1: top + rh,
  };
}

/** Which audio clip covers this point, if any. */
export function hitAudio(x: number, y: number, clips: AudioClipGeom[], v: View): AudioClipGeom | null {
  if (x < HEADER_W) return null;
  const lane = laneOf(y, v);
  for (const a of clips) {
    if (a.lane !== lane) continue;
    const r = audioRect(a, v);
    if (x >= r.x0 && x <= r.x1) return a;
  }
  return null;
}

/**
 * What the pointer would do here, for cursor feedback.
 *
 * The operator must be able to see whether the next gesture moves or trims before
 * committing to it, so this mirrors `onPointerDown` exactly.
 */
export function cursorFor(
  x: number, y: number, clips: AudioClipGeom[], cues: CueLike[], v: View,
  laneOfCue: (c: CueLike) => number,
): 'default' | 'grab' | 'ew-resize' | 'text' {
  if (y < RULER_H) return 'text';
  const a = hitAudio(x, y, clips, v);
  if (a) {
    const r = audioRect(a, v);
    if (Math.abs(x - r.x0) <= TRIM_PX || Math.abs(x - r.x1) <= TRIM_PX) return 'ew-resize';
    return 'grab';
  }
  if (hitCue(x, y, cues, v, laneOfCue)) return 'grab';
  return 'default';
}

/** Which cue covers this point, using the lane the caller says it is drawn on. */
export function hitCue(
  x: number, y: number, cues: CueLike[], v: View, laneOfCue: (c: CueLike) => number,
): CueLike | null {
  if (x < HEADER_W) return null;
  const lane = laneOf(y, v);
  for (const c of cues) {
    if (laneOfCue(c) !== lane) continue;
    // The hit box is the rectangle that was DRAWN: the appearance spans its whole
    // duration. A narrower hit box would make the visible bar unclickable past a
    // few pixels, and a 3-second cue is hundreds of pixels wide when zoomed in.
    const cx = xOf(c.trigger_frame, v);
    const w = Math.max(3, c.duration_frames * v.pxPerFrame);
    if (x >= cx && x <= cx + w) return c;
  }
  return null;
}

export type PointerAction =
  | { kind: 'seek'; frame: number }
  | { kind: 'clear' }
  | { kind: 'select'; id: string; additive: boolean }
  | { kind: 'trim'; id: string; edge: 'left' | 'right'; additive: boolean }
  | { kind: 'move'; id: string; fromFrame: number };

/**
 * Decide what a pointer-down means.
 *
 * An edge of an AUDIO clip starts a trim. A cue is an instant event, so its edge
 * never trims — that is the rule the specification states and this function is
 * where it is enforced.
 */
export function onPointerDown(
  x: number, y: number,
  clips: AudioClipGeom[], cues: CueLike[], v: View,
  additive: boolean, laneOfCue: (c: CueLike) => number,
): PointerAction {
  if (y < RULER_H) return { kind: 'seek', frame: Math.max(0, Math.round(fOf(x, v))) };

  const a = hitAudio(x, y, clips, v);
  if (a) {
    const r = audioRect(a, v);
    if (Math.abs(x - r.x0) <= TRIM_PX) return { kind: 'trim', id: a.id, edge: 'left', additive };
    if (Math.abs(x - r.x1) <= TRIM_PX) return { kind: 'trim', id: a.id, edge: 'right', additive };
    // The body of an audio clip drags the clip; the timeline needs to know this is
    // a move, not a plain selection, or nothing happens on drag.
    return { kind: 'move', id: a.id, fromFrame: a.startFrame };
  }

  const c = hitCue(x, y, cues, v, laneOfCue);
  if (c) return { kind: 'select', id: c.id, additive };

  return { kind: 'clear' };
}

/**
 * Frame a drag lands on.
 *
 * Rounded to whole frames and never negative. `deltaPx` is measured from the
 * pointer-down position so a drag that returns to its origin is a no-op.
 */
export function dragFrame(startFrame: number, deltaPx: number, v: View): number {
  const d = Math.round(deltaPx / v.pxPerFrame);
  return Math.max(0, startFrame + d);
}

/** Frame a trim edge lands on: same rounding, clamped at zero. */
export function trimFrame(x: number, v: View): number {
  return Math.max(0, Math.round(fOf(x, v)));
}

// ---- drop / context-menu target resolution --------------------------------
//
// Both gestures must answer the same two questions from a pointer position: which
// *time* and which *lane*. They are computed here, once, so the context menu and
// the drop handler cannot disagree — an earlier build resolved the lane with a
// slightly different offset for each, which put cues on the wrong lane.

export interface DropTarget {
  /** Timeline frame under the pointer. */
  frame: number;
  /** Lane index, or -1 when the pointer is outside any lane. */
  lane: number;
  /** Lane id (`v1`, `a1`, …), or null when outside any lane. */
  track: string | null;
}

/** Resolve the (time, lane) a pointer position refers to inside the canvas. */
export function dropTarget(
  x: number,
  y: number,
  v: View,
  trackIds: readonly string[],
  rowH: number = rowHOf(v),
  rulerH: number = RULER_H,
): DropTarget {
  const frame = Math.max(0, Math.round(fOf(x, v)));
  // Same transform as drawing and hit-testing: stretched lanes and a vertical
  // scroll move the target with the picture. The previous version used the
  // reference lane height and ignored scrollY, so after a vertical zoom the drop
  // landed on a different lane than the one highlighted.
  const lane = Math.floor((y - rulerH + scrollYOf(v)) / Math.max(1, rowH));
  const inside = lane >= 0 && lane < trackIds.length && x >= HEADER_W;
  return { frame, lane: inside ? lane : -1, track: inside ? trackIds[lane] : null };
}

/** What is being dragged onto the timeline. */
export type DropKind = 'cue' | 'audio';

/** A lane as the UI knows it: its id is always present, kind/lock when known. */
export interface LaneArg {
  id: string;
  kind?: 'video' | 'audio' | 'record';
  locked?: boolean;
}

export type LaneAccept = string | LaneArg | null | undefined;

export function laneKindOfId(id: string): 'video' | 'audio' | 'record' | null {
  const t = id.toLowerCase();
  if (/^v\d+$/.test(t)) return 'video';
  if (/^a\d+$/.test(t)) return 'audio';
  if (/^r\d+$/.test(t)) return 'record';
  return null;
}

/**
 * Whether a lane accepts this kind of drop.
 *
 * Cues live on video and record lanes, audio on audio lanes. The answer must come
 * from the lane's *kind*, not from a hardcoded list: lanes are created at runtime,
 * and a locked lane accepts nothing at all. One predicate keeps the drag
 * highlight, the drop handler and the context menu in agreement.
 */
export function acceptsDrop(kind: DropKind, lane: LaneAccept): boolean {
  if (!lane) return false;
  const info: LaneArg = typeof lane === 'string' ? { id: lane } : lane;
  if (info.locked) return false;
  const k = info.kind ?? laneKindOfId(info.id);
  if (!k) return false;
  if (kind === 'audio') return k === 'audio';
  return k === 'video' || k === 'record';
}

/**
 * What the context menu should offer at a pointer position.
 *
 * Right-click → Add Cue is a two-step gesture: this resolves the lane and frame,
 * and the component only has to keep the menu open long enough for the click to
 * arrive. `canAddCue` is false on an audio lane and on a locked lane, so the item
 * is not offered where the model would refuse it.
 */
export interface ContextTarget extends DropTarget {
  canAddCue: boolean;
}

export function contextMenuTarget(
  x: number,
  y: number,
  v: View,
  lanes: readonly LaneArg[],
  rulerH: number = RULER_H,
): ContextTarget {
  const t = dropTarget(x, y, v, lanes.map((l) => l.id), rowHOf(v), rulerH);
  const lane = t.lane >= 0 ? lanes[t.lane] : null;
  return { ...t, canAddCue: acceptsDrop('cue', lane) };
}

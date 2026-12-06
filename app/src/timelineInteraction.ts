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
/**
 * Narrowest block that still offers trim handles.
 *
 * Below this the two 6 px strips would meet in the middle, so the block becomes
 * move/select only. 20 px leaves an 8 px body between the strips.
 */
export const MIN_TRIM_PX = 20;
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
  /** Per-lane heights, in lane order. Absent means every lane uses `rowH`. */
  rowHs?: number[];
}

export interface Rect { x0: number; x1: number; y0: number; y1: number }

/** Lane height for this view, falling back to the reference constant. */
export const rowHOf = (v?: View) => (v?.rowH && v.rowH > 0 ? v.rowH : ROW_H);

/** Heights for a lane list: audio lanes get the 60% extra, everything else `rowH`. */
export function laneHeights(kinds: Array<'audio' | 'other'>, rowH: number): number[] {
  const base = rowH > 0 ? rowH : ROW_H;
  return kinds.map((k) => (k === 'audio' ? Math.round(base * AUDIO_LANE_FACTOR) : base));
}

/** Height of one lane, honouring a per-lane table when the caller supplied one. */
export function heightOf(lane: number, v?: View): number {
  const hs = v?.rowHs;
  return hs && hs[lane] != null ? hs[lane] : rowHOf(v);
}

export const xOf = (f: number, v: View) => HEADER_W + (f - v.scrollFrames) * v.pxPerFrame;
export const fOf = (x: number, v: View) => (x - HEADER_W) / v.pxPerFrame + v.scrollFrames;
export const scrollYOf = (v?: View) => v?.scrollY ?? 0;

/** Lane index under a canvas y, honouring vertical scroll and per-lane heights. */
export function laneOf(y: number, v?: View): number {
  const hs = v?.rowHs;
  const top = RULER_H - scrollYOf(v);
  if (!hs) return Math.floor((y - top) / rowHOf(v));
  if (y < top) return -1;
  let edge = top;
  for (let i = 0; i < hs.length; i++) {
    edge += hs[i];
    if (y < edge) return i;
  }
  return hs.length;
}

/** Top edge of a lane in canvas pixels. */
export function laneTop(lane: number, v?: View): number {
  const hs = v?.rowHs;
  let y = RULER_H - scrollYOf(v);
  if (!hs) return y + lane * rowHOf(v);
  for (let i = 0; i < lane; i++) y += hs[i] ?? rowHOf(v);
  return y;
}

/**
 * Whether a pointer is on the playhead's grab strip.
 *
 * The whole visible line below the ruler is grabbable, not just its lower half:
 * the operator aims at the line they can see in the lanes. `totalH` is still
 * honoured so empty space below the last lane is not a grab zone — there is no
 * line drawn there to aim at.
 */
export function playheadHit(x: number, y: number, px: number, totalH: number): boolean {
  const bottom = RULER_H + Math.max(0, totalH - RULER_H);
  return y >= RULER_H && y <= bottom && Math.abs(x - px) <= PLAYHEAD_GRAB_PX;
}

/**
 * The grab strip directly under the timecode cards.
 *
 * The operator asked for a strip they can see and aim at, not the whole lower half
 * of the canvas: a 20px band that starts just below the ruler is both easier to hit
 * and leaves the rest of the timeline to normal selection.
 */
export const PLAYHEAD_HEAD_GRAB_PX = 20;

export function playheadHeadHit(x: number, y: number, px: number): boolean {
  return y >= RULER_H && y <= RULER_H + PLAYHEAD_HEAD_GRAB_PX
    && Math.abs(x - px) <= PLAYHEAD_GRAB_PX + 2;
}

export function audioRect(a: AudioClipGeom, v: View): Rect {
  const x0 = xOf(a.startFrame, v);
  const rh = heightOf(a.lane, v);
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
 * Which trim handle a pointer grabs on a block `width` pixels wide.
 *
 * Only the strip INSIDE the block is a handle. Testing a symmetric band around
 * the drawn edge promised a trim the press then refused, because a block's hit
 * box stops at its own edge: the cursor appeared outside the block and dragging
 * there did nothing.
 *
 * At `minPx` or narrower the two strips would meet in the middle, so the block
 * offers no handles at all: a very short cue can still be selected and moved,
 * but not trimmed.
 */
export function trimEdgeAt(
  x: number, width: number, trimPx = TRIM_PX, minPx = MIN_TRIM_PX,
): 'left' | 'right' | null {
  if (minPx <= 0 || !(width >= minPx)) return null;
  if (x < 0 || x > width) return null;
  if (x <= trimPx) return 'left';
  if (x >= width - trimPx) return 'right';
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
    return trimEdgeAt(x - r.x0, r.x1 - r.x0) ? 'ew-resize' : 'grab';
  }
  const c = hitCue(x, y, cues, v, laneOfCue);
  if (c) {
    const cx = xOf(c.trigger_frame, v);
    const cw = Math.max(3, c.duration_frames * v.pxPerFrame);
    return trimEdgeAt(x - cx, cw) ? 'ew-resize' : 'grab';
  }
  return 'default';
}

/** Paint from the earliest start, using ID to break a tie. */
export function compareCuePaintOrder(
  a: { start_frame: number; id: string }, b: { start_frame: number; id: string },
): number {
  return a.start_frame - b.start_frame || a.id.localeCompare(b.id);
}

/** Which cue covers this point, using the lane the caller says it is drawn on. */
export function hitCue(
  x: number, y: number, cues: CueLike[], v: View, laneOfCue: (c: CueLike) => number,
): CueLike | null {
  if (x < HEADER_W) return null;
  const lane = laneOf(y, v);
  // The caller walks this same array forward when painting.
  for (let index = cues.length - 1; index >= 0; index--) {
    const c = cues[index];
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

// ---- marquee selection -----------------------------------------------------

/** A rectangle in canvas coordinates, from two corner points. */
export function normaliseRect(x0: number, y0: number, x1: number, y1: number): Rect {
  return {
    x0: Math.min(x0, x1),
    x1: Math.max(x0, x1),
    y0: Math.min(y0, y1),
    y1: Math.max(y0, y1),
  };
}

/** True when two rectangles overlap at all (touching edges do not count). */
export function rectsIntersect(a: Rect, b: Rect): boolean {
  return a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0;
}

/**
 * Which blocks a marquee band covers.
 *
 * Overlap, not containment: dragging a band across a row should take the blocks
 * it touches, otherwise the operator has to draw a box larger than the timeline.
 * The band must also be a real drag — a stray click is a click, not a marquee.
 */
export function marqueeSelect(
  band: Rect, items: { id: string; rect: Rect }[], minPx = 3,
): string[] {
  if (band.x1 - band.x0 < minPx && band.y1 - band.y0 < minPx) return [];
  return items.filter((i) => rectsIntersect(band, i.rect)).map((i) => i.id);
}

/** Where a cue block is drawn, matching the canvas, for marquee hit-testing. */
export function cueRect(
  startFrame: number, durationFrames: number, lane: number, v: View,
): Rect {
  const x0 = xOf(startFrame, v);
  const top = laneTop(lane, v);
  const h = heightOf(lane, v);
  return {
    x0,
    x1: x0 + Math.max(3, durationFrames * v.pxPerFrame),
    y0: top + 4,
    y1: top + h - 4,
  };
}

export type PointerAction =
  | { kind: 'seek'; frame: number }
  | { kind: 'clear' }
  | { kind: 'select'; id: string; additive: boolean }
  | { kind: 'trim'; id: string; edge: 'left' | 'right'; additive: boolean }
  | { kind: 'move'; id: string; fromFrame: number; additive: boolean };

/**
 * Decide what a pointer-down means.
 *
 * Both audio clips and cue blocks trim from their edges: the operator asked to be
 * able to grab an edge and change the span quickly. A cue is an instant trigger but
 * it still occupies a duration on the timeline, so its edge is a legitimate handle.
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
    const edge = trimEdgeAt(x - r.x0, r.x1 - r.x0);
    if (edge) return { kind: 'trim', id: a.id, edge, additive };
    // The body of an audio clip drags the clip; the timeline needs to know this is
    // a move, not a plain selection, or nothing happens on drag.
    return { kind: 'move', id: a.id, fromFrame: a.startFrame, additive };
  }

  const c = hitCue(x, y, cues, v, laneOfCue);
  if (c) {
    const cx = xOf(c.trigger_frame, v);
    const cw = Math.max(3, c.duration_frames * v.pxPerFrame);
    const edge = trimEdgeAt(x - cx, cw);
    if (edge) return { kind: 'trim', id: c.id, edge, additive };
    return { kind: 'select', id: c.id, additive };
  }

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
  const frame = Math.max(0, Math.round(fOf(x, v)));
  const index = x >= HEADER_W ? laneOf(y - rulerH + RULER_H, v) : -1;
  const lane = lanes[index];
  return { frame, lane: lane ? index : -1, track: lane?.id ?? null, canAddCue: acceptsDrop('cue', lane ?? null) };
}

/**
 * Whether a press on a block should keep the current multi-selection.
 *
 * Pressing a block that is already selected, while several are selected, is how a
 * cluster drag begins: collapsing the selection to one block there would make the
 * group impossible to move.
 */
export function keepsSelectionOnPress(
  pressedId: string, selected: ReadonlySet<string>, additive: boolean,
): boolean {
  return !additive && selected.size > 1 && selected.has(pressedId);
}

/** Lane delta for a cluster drag, clamped so the group stays inside the lanes. */
export function clusterLaneDelta(
  baseLane: number, pointerLane: number, usedLanes: number[], laneCount: number,
): number {
  let dl = pointerLane - baseLane;
  const lo = Math.min(...usedLanes) + dl;
  const hi = Math.max(...usedLanes) + dl;
  if (lo < 0) dl -= lo;
  if (hi > laneCount - 1) dl -= hi - (laneCount - 1);
  return dl;
}

export interface Span { start: number; end: number }

/**
 * Shared spans between items that live on the same lane.
 *
 * Intersections are merged, so three overlapping cues produce one hatched band
 * instead of three strips painted on top of each other. Touching edges are not an
 * overlap: a block that ends exactly where the next starts is back-to-back, not
 * double-booked.
 */
export function overlapSpans(spans: { start: number; dur: number }[]): Span[] {
  const live = spans
    .filter((s) => s.dur > 0)
    .map((s) => ({ start: s.start, end: s.start + s.dur }))
    .sort((a, b) => a.start - b.start);
  // One sweep, not every pair: a song can carry thousands of appearances and this
  // runs on every timeline paint. `reach` is the furthest end seen so far; an
  // interval that starts before it overlaps the block that reaches there.
  const raw: Span[] = [];
  let reach = -Infinity;
  for (const s of live) {
    if (s.start < reach) raw.push({ start: s.start, end: Math.min(s.end, reach) });
    if (s.end > reach) reach = s.end;
  }
  const out: Span[] = [];
  for (const r of raw) {
    const last = out[out.length - 1];
    if (last && r.start <= last.end) last.end = Math.max(last.end, r.end);
    else out.push({ ...r });
  }
  return out;
}

/** How far a wheel may pull the content past the last lane while it springs back. */
export const WHEEL_BOUNCE_PX = 24;

export interface WheelScroll { pos: number; over: number }

/**
 * Vertical wheel position, clamped to the content and with a small elastic excess.
 *
 * `pos` stays inside `[0, max]` so the lanes can never be scrolled into empty
 * space; `over` is the visual overshoot the component animates away. A timeline
 * that fits the viewport does not move at all — no rubber band on content that is
 * not scrollable.
 */
export function wheelScroll(
  pos: number, delta: number, max: number, bounce = WHEEL_BOUNCE_PX,
): WheelScroll {
  const limit = Math.max(0, max);
  if (limit <= 0) return { pos: 0, over: 0 };
  const next = pos + delta;
  if (next < 0) return { pos: 0, over: Math.max(-bounce, next * 0.35) };
  if (next > limit) return { pos: limit, over: Math.min(bounce, (next - limit) * 0.35) };
  return { pos: next, over: 0 };
}

/** Compute a pointer move for an existing cue or audio clip. */
export function itemDragUpdate(
  last: { frame: number; track: string }, frame: number,
  target: { id: string; kind: string; locked?: boolean } | undefined, kind: 'cue' | 'audio',
): { frame: number; track: string } | null {
  const track = target && !target.locked && (kind === 'audio') === (target.kind === 'audio')
    ? target.id : last.track;
  return frame === last.frame && track === last.track ? null : { frame, track };
}

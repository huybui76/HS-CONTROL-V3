import { modalIsOpen } from './Modal';
// Canvas timeline. The Phase 2 benchmark proved DOM-per-cue cannot scale; this
// keeps a single canvas with binary-search culling and draws only what is visible.
//
// The canvas draws the *song being edited*. What is playing may be a different
// song, so the playhead is drawn red only when the two coincide.
import {
  useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
} from 'react';
import type { CSSProperties } from 'react';
import type { Cue, CueInstance, AudioClipDto, LaneInfo, EnvPointDto } from './api';
import { followScroll } from './miniTimecode';
import { TRACKS, CUE_DRAG_SENSITIVITY, ITEM_DRAG_SENSITIVITY, isCueLane, laneIndexOf, peakBinForClip, rulerLabel, rulerStepFrames } from './uiFormat';
import { overlapSpans, wheelScroll } from './timelineInteraction';
import { envelopeCurve, moveEnvelopePoint, normaliseEnvelope, trackEnvelopeDrag } from './envelope';
import { cueLabelMode, describeOscTarget } from './oscTarget';
import { currentDrag, DROP_EVENT, type DropEventDetail } from './dragPayload';
export { TRACKS, laneIndexOf, rulerLabel };
import {
  HEADER_W as TW_HEADER_W, RULER_H as TW_RULER_H, ROW_H as TW_ROW_H,
  audioRect as twAudioRect, contextMenuTarget as twContextMenu, dragFrame as twDragFrame,
  onPointerDown as twPointerDown, trimFrame as twTrimFrame,
  acceptsDrop, dropTarget, cursorFor as twCursor, itemDragUpdate, hitCue, compareCuePaintOrder,
  laneHeights, laneTop as twLaneTop, heightOf as twHeightOf, laneOf as twLaneOf,
  playheadHit, playheadHeadHit, marqueeSelect as twMarquee, normaliseRect as twNormaliseRect,
  cueRect as twCueRect, keepsSelectionOnPress, clusterLaneDelta,
  type AudioClipGeom, type DropKind,
} from './timelineInteraction';

const HEADER_W = TW_HEADER_W;
const RULER_H = TW_RULER_H;
/** Default lane height. The toolbar can stretch it at runtime. */
const ROW_H = TW_ROW_H;
/** Lane-header affordances, in the order the operator reads them: lock, name, delete. */
const LANE_LOCK_X = 8;
const LANE_DEL_X = 46;
const LANE_LOCK_W = 16;
const LANE_DEL_W = 16;

/**
 * Lane washes, deliberately faint: they identify a lane family without competing
 * with the cue colours drawn on top. V = đỏ nhạt, A = xanh lá nhạt, R = xanh lam nhạt.
 */
const laneWash = (t: LaneInfo) =>
  t.kind === 'audio' ? '#0e1516' : t.kind === 'record' ? '#0e131a' : '#141216';
const laneHeadWash = (t: LaneInfo) =>
  t.kind === 'audio' ? '#0e1415' : t.kind === 'record' ? '#0e131a' : '#131116';
const laneNameColour = (t: LaneInfo) =>
  t.kind === 'audio' ? '#9fe6c9' : t.kind === 'record' ? '#8fc4ff' : '#ff8a8a';

/** Shorten `text` with a trailing ellipsis until it fits `maxW` pixels. */
function clipText(ctx: CanvasRenderingContext2D, text: string, maxW: number): string {
  if (maxW <= 0) return '';
  if (ctx.measureText(text).width <= maxW) return text;
  let lo = 0, hi = text.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (ctx.measureText(`${text.slice(0, mid)}…`).width <= maxW) lo = mid;
    else hi = mid - 1;
  }
  return lo <= 0 ? '' : `${text.slice(0, lo)}…`;
}

/** Blend a hex colour toward white (target 255) or black (target 0). */
function mixHex(hex: string, target: number, t: number): string {
  const raw = hex.replace('#', '');
  const full = raw.length === 3 ? raw.split('').map((c) => c + c).join('') : raw.padEnd(6, '0').slice(0, 6);
  const n = Number.parseInt(full, 16);
  if (!Number.isFinite(n)) return hex;
  const mix = (c: number) => Math.round(c + (target - c) * t).toString(16).padStart(2, '0');
  return `#${mix((n >> 16) & 255)}${mix((n >> 8) & 255)}${mix(n & 255)}`;
}
/** Draw inside the trim handles and leave room for the name on taller lanes. */
function floatGraph(x: number, y: number, w: number, h: number, duration: number) {
  const pad = w >= 24 ? 8 : Math.min(3, w / 4);
  const left = x + pad, right = x + w - pad;
  const top = y + (w >= 24 ? 18 : 7), bottom = y + h - 7;
  const end = Math.max(0, duration - 1);
  return { left, right, top, bottom, end, handles: w >= 40 && bottom - top >= 9,
    px: (at: number) => left + Math.min(end, at) / Math.max(1, end) * (right - left),
    py: (value: number) => bottom - value / 1000 * (bottom - top),
  };
}

export { CUE_DRAG_SENSITIVITY, ITEM_DRAG_SENSITIVITY } from './uiFormat';

interface Props {
  cues: Cue[];
  instances: CueInstance[];
  clips: AudioClipDto[];
  /** media id -> reduced peaks; absent when the decode has not finished. */
  peaks?: Record<string, [number, number][]>;
  frame: number;
  fps: number;
  /** True when the song being drawn is the one actually playing. */
  isPlayingSong?: boolean;
  followPlayhead?: boolean;
  advanceCount?: number;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onSeek: (frame: number) => void;
  onEnvelopeChange?: (id: string, points: EnvPointDto[]) => void;
  clipboardCount?: number;
  /** Controlled horizontal zoom, in pixels per frame. */
  pxPerFrame?: number;
  onPxPerFrame?: (v: number) => void;
  /** Controlled lane height in px. */
  rowHeight?: number;
  /**
   * Trim one edge. `commit` is false for intermediate frames of a drag and true
   * for the last one, so a whole gesture is a single undo entry.
   */
  onTrim?: (id: string, edge: 'left' | 'right', frame: number, commit?: boolean) => void;
  onContextAction?: (action: 'copy' | 'paste' | 'cut' | 'duplicate' | 'delete',
    target: { id: string | null; frame: number; track: string | null }) => void;
  /** Create a cue and place it at the clicked frame and lane. */
  onAddCueAt?: (frame: number, track: string) => void;
  onMoveInstance?: (id: string, frame: number, track?: string) => void | Promise<void>;
  /** A cue definition dropped from the sidebar. */
  onDropCue?: (cueId: string, frame: number, track: string) => void;
  /** A Music-library file dropped from the library. */
  onDropAudio?: (mediaId: string, frame: number, track: string) => void;
  /**
   * Lanes of the song being drawn, in display order. Supplied by the project
   * because lanes are created at runtime; the default keeps standalone use
   * working (tests, the mini window).
   */
  lanes?: LaneInfo[];
  /** Show/hide a delete + lock affordance on each lane header. */
  onRemoveLane?: (id: string) => void;
  onToggleLaneLock?: (id: string, locked: boolean) => void;
  /** Move an audio clip: same lane keeps the lane, a new lane retracks it. */
  onMoveAudio?: (id: string, frame: number, lane?: string) => void;
  /**
   * Move a group of blocks by one delta, keeping their relative lane spacing.
   *
   * The timeline previews the move with ghosts and commits once on release; calling
   * the backend per pointermove would spam the document and the undo history.
   */
  onNudgeGroup?: (ids: string[], dFrames: number, dLanes: number) => void;
  /** Cut a block at a frame, keeping only what precedes it. */
  onSplit?: (id: string, frame: number) => void;
  onCutAfter?: (id: string, frame: number) => void;
  /** Armed tool, owned by the App layer. */
  tool?: 'select' | 'cut' | 'split';
  /** Trim a cue appearance from one edge (audio uses `onTrim`). */
  onTrimCue?: (id: string, edge: 'left' | 'right', frame: number, commit?: boolean) => void;
}

export default function Timeline({
  cues, instances, clips, peaks = {}, frame, fps, isPlayingSong = true, followPlayhead = false, advanceCount,
  selected, onSelect, onSeek, onEnvelopeChange,


  clipboardCount = 0, pxPerFrame: pxProp, onPxPerFrame, rowHeight: rowProp, onTrim,
  onTrimCue, onCutAfter, onSplit, tool: toolProp, onContextAction, onAddCueAt, onMoveInstance, onDropCue, onDropAudio,
  lanes, onRemoveLane, onToggleLaneLock, onMoveAudio, onNudgeGroup,
}: Props) {
  const cv = useRef<HTMLCanvasElement | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [pxLocal, setPxLocal] = useState(4);
  const [scrollFrames, setScrollFrames] = useState(0);
  useEffect(() => { setScrollFrames(0); }, [advanceCount]);
  /** Elastic overshoot while the wheel is past the first/last lane. */
  const [over, setOver] = useState(0);
  const overTimer = useRef<number | null>(null);
  /** The native scroll container. It is the only vertical scroll authority. */
  const scRef = useRef<HTMLDivElement | null>(null);
  const scrollBar = useRef<HTMLInputElement>(null);
  const [cursor, setCursor] = useState<'default' | 'grab' | 'ew-resize' | 'text' | 'grabbing' | 'not-allowed' | 'crosshair'>('default');
  /** Middle-button pan, in client space, with the viewport it started from. */
  const pan = useRef<{ x: number; y: number; frames: number; sy: number } | null>(null);
  /** A header click on a lane's delete/lock glyph. */
  const laneHit = useRef<{ lane: number; action: 'delete' | 'lock' } | null>(null);
  const pxPerFrame = pxProp ?? pxLocal;
  const setPxPerFrame = onPxPerFrame ?? setPxLocal;
  const rowH = rowProp && rowProp > 0 ? rowProp : ROW_H;
  // The lanes to draw. Ordered by the project (video, audio, record).
  const tracks: LaneInfo[] = lanes && lanes.length ? lanes
    : TRACKS.map((t) => ({ id: t.id, name: t.label, kind: t.kind, locked: false }));
  const trackIds = useMemo(() => tracks.map((t) => t.id), [tracks]);
  const laneOfTrack = useCallback(
    (id: string | undefined) => {
      const i = tracks.findIndex((t) => t.id === String(id ?? '').toLowerCase());
      return i < 0 ? 0 : i;
    },
    [tracks]);
  // The graph needs its own label strip even at the minimum row zoom.
  const laneHs = useMemo(() => {
    const heights = laneHeights(tracks.map(t => t.kind === 'audio' ? 'audio' : 'other'), rowH);
    const faders = new Set(instances.filter(i => i.mode === 'float' && i.envelope?.length).map(i => i.track));
    return heights.map((h, index) => faders.has(tracks[index].id) ? Math.max(h, 36) : h);
  }, [tracks, rowH, instances]);
  /** One geometry object for drawing and hit-testing, so they cannot disagree. */
  const view = useMemo(
    () => ({ pxPerFrame, scrollFrames, rowH, rowHs: laneHs }),
    [pxPerFrame, scrollFrames, rowH, laneHs]);
  /** Bottom of the last lane: the playhead is drawn only down to here. */
  const cueLaneIndices = useMemo(() => tracks.flatMap((t, i) => t.kind === "audio" ? [] : [i]), [tracks]);
  const lanesBottom = useMemo(() => {
    const n = tracks.length;
    if (n === 0) return RULER_H;
    return twLaneTop(n - 1, { pxPerFrame, scrollFrames, rowH, rowHs: laneHs })
      + twHeightOf(n - 1, { pxPerFrame, scrollFrames, rowH, rowHs: laneHs });
  }, [tracks.length, pxPerFrame, scrollFrames, rowH, laneHs]);
  const [size, setSize] = useState({ w: 800, h: 300 });
  const drag = useRef<{
    id: string; startX: number; track: string;
    /** Frame the item had when the press started; never mutated during the drag. */
    originFrame: number;
    kind: 'cue' | 'audio';
    /** Latest local destination. A cue is committed only on release. */
    lastFrame: number;
    lastTrack?: string;
    /** True once the pointer actually moved the item. */
    moved: boolean;
  } | null>(null);
  const cuePreview = useRef<HTMLDivElement>(null);
  // Swap canvas and overlay in one React commit, including cancel and failed drops.
  const [previewId, setPreviewId] = useState<string | null>(null);
  const previewSequence = useRef(0);
  const envelopeDragCleanup = useRef<(() => void) | null>(null);
  useEffect(() => () => envelopeDragCleanup.current?.(), []);
  const [envelopeDraft, setEnvelopeDraft] = useState<{
    id: string; index: number; points: EnvPointDto[];
  } | null>(null);
  const latestInstances = useRef(instances);
  useLayoutEffect(() => { latestInstances.current = instances; }, [instances]);
  /**
   * An in-flight trim. Commands are coalesced to one per animation frame and the
   * last frame is sent again on release with `commit: true`, which closes the
   * undo gesture. Sending a command per pointermove (up to 120/s) locked the
   * mixer often enough that the audio callback dropped blocks — audible clicks.
   */
  const trim = useRef<{
    id: string; edge: 'left' | 'right';
    /** Newest frame the pointer asked for, not yet sent. */
    pending: number | null;
    /** Frame of the last command actually sent, to skip duplicates. */
    sent: number | null;
    raf: number | null;
  } | null>(null);
  const trimIsCue = useRef(false);
  const [menu, setMenu] = useState<{
    x: number; y: number; track: string | null; frame: number;
    canAddCue: boolean; id: string | null;
  } | null>(null);
  // Where a drag would land, so the lane under the pointer can be highlighted and
  // the drop can be refused before the operator releases the mouse.
  const [dropHint, setDropHint] = useState<{ lane: number; frame: number; ok: boolean } | null>(null);
  const dragKind = useRef<DropKind | null>(null);
  /** True while the playhead itself is being dragged, so the seek path is exclusive. */
  const phDrag = useRef(false);
  /**
   * Marquee band, while the operator sweeps an empty area of the track.
   *
   * Started from empty track space only: a press on a block must keep moving it,
   * which is the gesture used far more often. Audio clips are not marquee targets.
   */
  const marquee = useRef<{ x0: number; y0: number; additive: boolean } | null>(null);
  const [band, setBand] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  /**
   * A drag of two or more selected blocks.
   *
   * Ghost rectangles stand in for the blocks while the pointer moves; the document
   * is touched once, on release. `dLanes` is expressed in cue lanes so a group that
   * spans several lanes keeps its shape.
   */
  const groupDrag = useRef<{
    ids: string[]; startX: number; baseLane: number;
    items: { id: string; frame: number; lane: number; dur: number }[];
    dFrames: number; dLanes: number; moved: boolean;
  } | null>(null);
  const [ghosts, setGhosts] = useState<{ lane: number; frame: number; dur: number }[] | null>(null);
  /**
   * The armed timeline tool.
   *
   * `cut` turns the pointer into a razor: hovering a block shows the part that will
   * be removed, and a click trims the block to that point. Selecting and dragging
   * are the default, because that is what the operator does most.
   */
  // The armed tool is owned by App so the toolbar buttons and the keyboard shortcut
  // act on the same state. A local copy would let the two disagree.
  const tool = toolProp ?? 'select';
  /** Where the razor would cut, while hovering in cut mode. */
  const [cutHint, setCutHint] = useState<{ id: string; x: number; w: number } | null>(null);
  const drawMetric = useRef<HTMLSpanElement>(null);

  /**
   * Cue definitions picked in the sidebar.
   *
   * The sidebar selects *definitions*; the timeline selects *appearances*. A picked
   * definition lights every block of that cue with a blue ring, so the operator can
   * see where it lands without changing the block selection (and therefore without
   * arming Delete over blocks they did not pick).
   */
  const linkedCues = useMemo(() => {
    const s2 = new Set<string>();
    for (const c of cues) if (selected.has(c.id)) s2.add(c.id);
    return s2;
  }, [selected, cues]);

  const cueById = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of cues) m.set(c.id, c);
    return m;
  }, [cues]);

  // Draw order: earlier starts below later starts, so an overlapping cue with a
  // larger start sits on top, as specified.
  const ordered = useMemo(
    () => [...instances].sort(compareCuePaintOrder),
    [instances]);

  const songEnd = useMemo(() => {
    let end = 0;
    for (const item of instances) end = Math.max(end, item.start_frame + item.duration_frames);
    for (const clip of clips) end = Math.max(end, clip.start_frame + clip.duration_frames);
    return end;
  }, [instances, clips]);
  const timeWidth = Math.max(0, size.w - HEADER_W);
  const visibleFrames = timeWidth / pxPerFrame;
  const maxScroll = Math.max(0, Math.ceil(Math.max(songEnd, frame + 1) - visibleFrames));
  const thumbWidth = Math.min(timeWidth - 12, Math.max(28,
    timeWidth * visibleFrames / (visibleFrames + maxScroll)));

  const cueGeoms = useMemo(() => ordered.map(inst => ({
    id: inst.id, trigger_frame: inst.start_frame, duration_frames: inst.duration_frames, track: inst.track,
  })), [ordered]);
  const laneOfCue = (cue: { id: string }) => {
    const track = (cue as { track?: string }).track;
    return laneOfTrack(track ?? 'v1');
  };

  const audioGeoms: AudioClipGeom[] = useMemo(
    () => clips.map((c) => ({
      id: c.id,
      startFrame: c.start_frame,
      durationFrames: c.duration_frames,
      lane: laneOfTrack(c.track),
    })),
    [clips, laneOfTrack]);

  useEffect(() => {
    const el = cv.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const r = el.getBoundingClientRect();
      setSize({ w: Math.max(1, r.width), h: Math.max(1, r.height) });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const xOf = useCallback((f: number) => HEADER_W + (f - scrollFrames) * pxPerFrame,
    [scrollFrames, pxPerFrame]);
  const fOf = useCallback((x: number) => (x - HEADER_W) / pxPerFrame + scrollFrames,
    [scrollFrames, pxPerFrame]);

  const draw = useCallback(() => {
    const el = cv.current;
    if (!el) return;
    const t0 = performance.now();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (el.width !== Math.floor(size.w * dpr) || el.height !== Math.floor(size.h * dpr)) {
      el.width = Math.max(1, Math.floor(size.w * dpr));
      el.height = Math.max(1, Math.floor(size.h * dpr));
    }
    const ctx = el.getContext('2d')!;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = '#0d1117';
    ctx.fillRect(0, 0, size.w, size.h);

    const viewFrames = (size.w - HEADER_W) / pxPerFrame;
    const f1 = scrollFrames + viewFrames;

    // Ruler.
    //
    // Two readings, chosen by how much room a second has:
    //  * zoomed out — a label per second step, with the frame offsets printed small
    //    underneath, so the operator can see the subdivisions without counting;
    //  * zoomed in — a tick per FRAME with the frame number between seconds, which
    //    is the only way to aim at a frame without reading the timecode.
    ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, size.w, RULER_H);
    const step = rulerStepFrames(fps, pxPerFrame);
    const pxPerSecond = fps * pxPerFrame;
    const frameTicks = pxPerSecond >= 60;
    ctx.strokeStyle = '#30363d'; ctx.fillStyle = '#8b949e'; ctx.font = '10px ui-monospace';
    ctx.beginPath();
    let lx = 0;
    for (let f = Math.floor(scrollFrames / step) * step; f < f1 && lx < 400; f += step, lx++) {
      const x = Math.round(xOf(f)) + 0.5;
      if (x < HEADER_W) continue;
      ctx.moveTo(x, 0); ctx.lineTo(x, RULER_H);
      ctx.fillText(rulerLabel(f, fps), x + 3, 14);
      // The "+8 +15…" frame counters were removed: at a zoomed-out view they said
      // nothing the label did not, and the operator asked for a clean ruler.
    }
    ctx.stroke();

    // Frame ticks, only when a frame is wide enough to see (>= 60 px per second).
    if (frameTicks) {
      ctx.strokeStyle = '#242a33';
      ctx.fillStyle = '#6c7787';
      ctx.font = '8px ui-monospace';
      ctx.beginPath();
      for (let f = Math.ceil(f1); f >= scrollFrames; f--) {
        const x = Math.round(xOf(f)) + 0.5;
        if (x < HEADER_W || x > size.w) continue;
        const inSecond = ((f % fps) + fps) % fps;
        if (inSecond === 0) continue;
        ctx.moveTo(x, RULER_H - 4); ctx.lineTo(x, RULER_H);
        if (pxPerFrame >= 14) ctx.fillText(String(inSecond), x + 1, RULER_H - 5);
      }
      ctx.stroke();
    }

    // Lane washes first, every rule after. Drawing each rule inside the same loop
    // as its fill let the next lane paint over it: only the boundaries between
    // differently coloured lanes (A and R) stayed visible.
    tracks.forEach((t, i) => {
      const y = twLaneTop(i, view);
      const h = twHeightOf(i, view);
      ctx.fillStyle = laneWash(t);
      ctx.fillRect(0, y, size.w, h);
    });

    // One clear horizontal rule per lane. Vertical second lines were removed:
    // they competed with the cue blocks and the lanes are already colour-coded.
    ctx.strokeStyle = '#39424f';
    ctx.beginPath();
    for (let i = 0; i < tracks.length; i++) {
      const y = twLaneTop(i, view) + twHeightOf(i, view);
      const ry = Math.round(y) + 0.5;
      ctx.moveTo(0, ry);
      ctx.lineTo(size.w, ry);
    }
    ctx.stroke();

    // cue appearances
    for (const inst of ordered) {
      if (inst.id === previewId) continue;
      if (inst.start_frame > f1) break;
      const cue = cueById.get(inst.cue_id);
      if (!cue) continue;
      const lane = laneOfTrack(inst.track);
      const y = twLaneTop(lane, view);
      const h = twHeightOf(lane, view);
      const x = xOf(inst.start_frame);
      const w = Math.max(3, inst.duration_frames * pxPerFrame);
      if (x + w < HEADER_W || x > size.w) continue;
      const isSel = selected.has(inst.id);
      // A block is muted when either gate is off: the cue's own switch ("Bật cue")
      // silences every appearance, and "Ẩn clip" silences just this one. Both are
      // drawn greyed; a hidden one is also hatched, so the two cases read apart.
      const cueOff = cue.cue_enabled === false;
      const muted = cueOff || inst.hidden === true || !inst.enabled;
      // A block may override the cue's colour, which is what makes a selected
      // group recolourable one block at a time.
      // A recorded block whose cue has no address yet is drawn hatched with a
      // "chưa gán" tag: the block exists and will fire nothing, which must be
      // visible without opening the inspector.
      const unbound = inst.recorded === true && !(cue.osc_address ?? '').trim();
      const colour = muted ? '#3a4048' : (inst.color || cue.color || '#46f0b0');
      const float = inst.mode === 'float';
      const points = envelopeDraft?.id === inst.id ? envelopeDraft.points : inst.envelope ?? [];
      ctx.globalAlpha = muted ? 0.55 : 0.95;
      // Light-to-dark wash with white lettering, as approved in the preview.
      const fill = ctx.createLinearGradient(0, y + 4, 0, y + h - 4);
      fill.addColorStop(0, mixHex(colour, float ? 0 : 255, float ? 0.77 : 0.32));
      fill.addColorStop(1, mixHex(colour, 0, float ? 0.86 : 0.12));
      ctx.fillStyle = fill;
      ctx.fillRect(x, y + 4, w, h - 8);
      if (float && points.length) {
        const g = floatGraph(x, y, w, h, inst.duration_frames);
        const ink = mixHex(colour, 255, 0.36);
        // Paint the line above the fill, without outlining the graph's floor.
        const graph = envelopeCurve(points, g.end)!;
        const curve = new Path2D();
        curve.moveTo(g.left, g.py(graph.first.value_milli));
        curve.lineTo(g.px(graph.first.at), g.py(graph.first.value_milli));
        for (const { control1, control2, end } of graph.segments) {
          curve.bezierCurveTo(g.px(control1.at), g.py(control1.value_milli),
            g.px(control2.at), g.py(control2.value_milli), g.px(end.at), g.py(end.value_milli));
        }
        const last = graph.segments.at(-1)?.end ?? graph.first;
        curve.lineTo(g.right, g.py(last.value_milli));
        const fillArea = new Path2D(curve);
        fillArea.lineTo(g.right, g.bottom);
        fillArea.lineTo(g.left, g.bottom);
        fillArea.closePath();
        ctx.fillStyle = mixHex(colour, 0, 0.42);
        ctx.fill(fillArea);
        ctx.strokeStyle = ink;
        ctx.lineWidth = 1.5;
        ctx.stroke(curve);
        ctx.lineWidth = 1;
        if (isSel && selected.size === 1 && g.handles && !tracks[lane]?.locked) {
          for (const [index, p] of points.entries()) {
            if (p.at > g.end) continue;
            const active = envelopeDraft?.id === inst.id && envelopeDraft.index === index;
            ctx.beginPath();
            ctx.arc(g.px(p.at), g.py(p.value_milli), active ? 4 : 2.6, 0, Math.PI * 2);
            ctx.fillStyle = active ? '#ffffff' : '#141b20';
            ctx.fill();
            ctx.strokeStyle = ink;
            ctx.stroke();
          }
        }
      }
      // Hatching is the visual grammar for "this block exists but sends nothing".
      const hatchLeft = Math.max(x, HEADER_W);
      const hatchRight = Math.min(x + w, size.w);
      if ((inst.hidden === true || unbound) && w > 6 && hatchRight > hatchLeft) {
        const stripe = unbound ? 'rgba(255,150,58,.55)' : 'rgba(255,215,102,.5)';
        ctx.save();
        ctx.beginPath(); ctx.rect(hatchLeft, y + 4, hatchRight - hatchLeft, h - 8); ctx.clip();
        ctx.strokeStyle = stripe;
        ctx.lineWidth = 1;
        // Keep the stripe phase anchored to the cue. A diagonal reaches h pixels
        // to its right, plus a pixel of allowance for the antialiased stroke.
        const step = 6;
        const first = x - h + Math.max(0, Math.ceil((hatchLeft - x - 1) / step)) * step;
        const stop = Math.min(x + w, hatchRight + 1);
        for (let hx = first; hx < stop; hx += step) {
          ctx.beginPath(); ctx.moveTo(hx, y + h - 4); ctx.lineTo(hx + h, y + 4); ctx.stroke();
        }
        ctx.restore();
      }
      ctx.globalAlpha = 1;
      // Draw inside the block: touching clips each contribute one dark edge.
      if (!isSel && w >= 3 && h > 10) {
        const left = Math.round(x), right = Math.round(x + w);
        ctx.strokeStyle = 'rgba(0, 0, 0, .42)';
        ctx.lineWidth = 1;
        ctx.strokeRect(left + .5, y + 4.5, right - left - 1, h - 9);
      }
      if (isSel) { ctx.strokeStyle = '#ffffff'; ctx.lineWidth = 2; ctx.strokeRect(x + 1, y + 5, Math.max(1, w - 2), h - 10); ctx.lineWidth = 1; }
      else if (linkedCues.has(inst.cue_id)) {
        // The cue is picked in the sidebar: ring its blocks so their position is
        // visible, without adding them to the block selection.
        ctx.strokeStyle = 'rgba(88,166,255,.85)';
        ctx.lineWidth = 2;
        ctx.strokeRect(x + 1, y + 5, Math.max(1, w - 2), h - 10);
        ctx.lineWidth = 1;
      }
      ctx.save();
      ctx.beginPath(); ctx.rect(x + 2, y + 3, Math.max(0, w - 4), h - 6); ctx.clip();
      if (!muted) {
        // The wash is light, so the text has to be white and lifted off it.
        ctx.shadowColor = 'rgba(0,0,0,.45)';
        ctx.shadowBlur = 3;
        ctx.shadowOffsetY = 1;
      }
      const info = describeOscTarget(cue.osc_address);
      const graphLabel = float && points.length > 0;
      const labelX = Math.max(x, HEADER_W) + 4;
      const fullTag = w >= 120;
      const tagSpace = !inst.recorded ? 0 : unbound ? (fullTag ? 44 : 10) : inst.mode === 'hold' ? 9 : 0;
      const room = Math.min(x + w - tagSpace, size.w) - labelX - 3;
      const layout = cueLabelMode(w, h, info);
      const twoLines = !graphLabel && cue.name !== info.full && (layout === 'two-full' || layout === 'two-short');
      const full = cue.name || info.full || cue.osc_address;
      const baseline = graphLabel ? y + 14 : y + Math.round(h / 2) + (twoLines ? -3 : 3);
      if (room >= 9 && (!graphLabel || w >= 24)) {
        ctx.font = '700 10px -apple-system, sans-serif';
        const compact = info.short && (layout === 'short-only' || ctx.measureText(full).width > room);
        if (compact) ctx.font = room < 20 ? '700 8px -apple-system, sans-serif' : '700 9px -apple-system, sans-serif';
        const text = compact ? info.short : clipText(ctx, full, room);
        const suffix = text.endsWith(' · Opacity') ? 'Opacity' : text.endsWith(' OP') ? 'OP' : '';
        const prefix = text.slice(0, text.length - suffix.length);
        const width = ctx.measureText(text).width;
        // Both parts share the same horizontal scale on narrow blocks.
        if (width > 0 && width <= room * 1.9) {
          ctx.save();
          ctx.translate(labelX, baseline);
          ctx.scale(Math.min(1, room / width), 1);
          ctx.fillStyle = muted ? '#7b787f' : '#ffffff';
          ctx.fillText(prefix, 0, 0);
          if (suffix) {
            ctx.fillStyle = muted ? '#778493' : '#99d5ff';
            ctx.fillText(suffix, ctx.measureText(prefix).width, 0);
          }
          ctx.restore();
        }
        if (twoLines && !compact) {
          ctx.fillStyle = muted ? '#7b787f' : 'rgba(255,255,255,.88)';
          ctx.font = '10px -apple-system, sans-serif';
          ctx.fillText(layout === 'two-full' ? info.full : info.short, labelX, baseline + 13, room);
        }
      }
      ctx.restore();
      if (inst.mode !== 'trigger' && !float) {
        ctx.fillStyle = inst.mode === 'hold' ? '#d29922' : '#58a6ff';
        ctx.fillRect(x, y + 4, 3, h - 8);
      }
      if (inst.recorded && w > 16) {
        // `P` is Piano (the block's length is the real hold). An unbound block
        // says so in words when there is room, `○` when there is not: it will fire
        // nothing, and that has to be readable without opening the inspector.
        const tag = unbound ? (fullTag ? 'chưa gán' : '○') : (inst.mode === 'hold' ? 'P' : null);
        if (tag) {
          ctx.save();
          ctx.font = '700 8px ui-monospace';
          ctx.textAlign = 'right';
          ctx.fillStyle = unbound ? '#ff963a' : '#d29922';
          ctx.fillText(tag, x + w - 4, y + 13);
          ctx.restore();
        }
      }
    }

    // audio appearances
    for (const a of clips) {
      const lane = laneOfTrack(a.track);
      const y = twLaneTop(lane, view);
      const h = twHeightOf(lane, view);
      const x0 = xOf(a.start_frame);
      const wpx = a.duration_frames * pxPerFrame;
      if (x0 + wpx < HEADER_W || x0 > size.w) continue;
      const cy = y + h / 2;
      const half = (h - 10) / 2;
      const visX = Math.max(x0, HEADER_W);
      const visW = Math.min(x0 + wpx, size.w) - visX;
      if (visW <= 0) continue;
      const isSel = selected.has(a.id);
      ctx.fillStyle = isSel ? 'rgba(88,166,255,.28)' : 'rgba(70,240,176,.14)';
      ctx.fillRect(x0, y + 4, wpx, h - 8);
      ctx.strokeStyle = 'rgba(140,220,255,.85)';
      ctx.beginPath();
      // Real reduced peaks when the file has been analysed; a symmetric envelope
      // while the decode is still in flight, so the clip is never invisible.
      const pk = a.media_id ? peaks[a.media_id] : undefined;
      // Peaks cover the WHOLE media file, so the block must be read through the
      // clip's source window: trimming an edge then slides the waveform instead of
      // squeezing the whole file into the new width.
      const mediaSecs = a.media_duration_secs && a.media_duration_secs > 0
        ? a.media_duration_secs
        : (a.source_out_secs ?? (a.source_in_secs + a.duration_frames / Math.max(1, fps)));
      const srcIn = Math.max(0, a.source_in_secs ?? 0);
      const srcSpan = Math.max(1e-6, (a.source_out_secs ?? srcIn + a.duration_frames / Math.max(1, fps)) - srcIn);
      for (let px = 0; px < visW; px++) {
        const t = (visX - x0 + px) / Math.max(1, wpx);
        const xx = visX + px;
        if (pk && pk.length) {
          const bi = peakBinForClip(t, srcIn, srcSpan, mediaSecs, pk.length);
          const [lo, hi] = pk[bi] ?? [0, 0];
          ctx.moveTo(xx + 0.5, cy - hi * half);
          ctx.lineTo(xx + 0.5, cy - lo * half);
        } else {
          const e = Math.sin(t * Math.PI);
          ctx.moveTo(xx + 0.5, cy - e * half);
          ctx.lineTo(xx + 0.5, cy + e * half);
        }
      }
      ctx.stroke();
      if (isSel) {
        ctx.fillStyle = 'rgba(88,166,255,.95)';
        ctx.fillRect(x0, y + 4, 2, h - 8);
        ctx.fillRect(x0 + wpx - 2, y + 4, 2, h - 8);
      }
      ctx.fillStyle = '#8b949e';
      ctx.font = '9px -apple-system';
      ctx.fillText(a.name || a.media_id || '', Math.max(x0 + 4, HEADER_W + 4), y + 12);
    }

    // Overlaps on one lane, drawn over both blocks so a double-booked lane reads
    // at a glance. The hatch covers exactly the shared span; whether the two items
    // are cues, audio, or one of each on the same lane does not matter.
    const laneSpans = new Map<number, { start: number; dur: number }[]>();
    const pushSpan = (track: string, start: number, dur: number) => {
      const lane = laneOfTrack(track);
      const arr = laneSpans.get(lane) ?? [];
      arr.push({ start, dur });
      laneSpans.set(lane, arr);
    };
    for (const i of instances) {
      if (i.id !== previewId) pushSpan(i.track, i.start_frame, i.duration_frames);
    }
    for (const c of clips) pushSpan(c.track, c.start_frame, c.duration_frames);
    for (const [lane, spans] of laneSpans) {
      const hits = overlapSpans(spans);
      if (!hits.length) continue;
      const y = twLaneTop(lane, view) + 4;
      const h = twHeightOf(lane, view) - 8;
      if (h <= 0) continue;
      for (const o of hits) {
        const visX = Math.max(xOf(o.start), HEADER_W);
        const visW = Math.min(xOf(o.end), size.w) - visX;
        if (visW <= 0) continue;
        ctx.save();
        ctx.beginPath(); ctx.rect(visX, y, visW, h); ctx.clip();
        ctx.strokeStyle = 'rgba(255,255,255,.34)';
        ctx.lineWidth = 1;
        for (let hx = visX - h; hx < visX + visW; hx += 7) {
          ctx.beginPath();
          ctx.moveTo(hx, y + h);
          ctx.lineTo(hx + h, y);
          ctx.stroke();
        }
        ctx.restore();
        ctx.strokeStyle = 'rgba(255,255,255,.45)';
        ctx.strokeRect(Math.round(visX) + 0.5, y + 0.5, Math.max(1, Math.round(visW) - 1), h - 1);
      }
    }

    // A locked lane is dimmed across the whole track, not only its header, with
    // the lock centred where the blocks would be read. The tint says "read-only"
    // before the operator tries to grab anything.
    tracks.forEach((t, i) => {
      if (!t.locked) return;
      const y = twLaneTop(i, view);
      const h = twHeightOf(i, view);
      const cx = HEADER_W + (size.w - HEADER_W) / 2;
      ctx.fillStyle = 'rgba(6,10,16,.55)';
      ctx.fillRect(HEADER_W, y, size.w - HEADER_W, h);
      ctx.save();
      ctx.textAlign = 'center';
      ctx.font = '15px -apple-system';
      ctx.fillStyle = 'rgba(240,179,46,.95)';
      ctx.fillText('\u{1F512}', cx, y + h / 2 + 5);
      if (h >= 42) {
        ctx.font = '800 8px ui-monospace';
        ctx.fillStyle = 'rgba(240,179,46,.72)';
        ctx.fillText('ĐÃ KHOÁ', cx, y + h / 2 + 17);
      }
      ctx.restore();
    });

    // Header column, but only as tall as the lanes. Filling the full height
    // painted #161b22 into the empty area below the last lane and left a lighter
    // rectangle against the #0d1117 canvas.
    const headsBottom = tracks.reduce(
      (b, _t, i) => Math.max(b, twLaneTop(i, view) + twHeightOf(i, view)), RULER_H);
    ctx.fillStyle = '#161b22';
    ctx.fillRect(0, 0, HEADER_W, Math.min(size.h, headsBottom));
    ctx.strokeStyle = '#262b33';
    // Same rule as the fill: the header divider must stop at the last lane, or it
    // reads as a leftover playhead tail in the empty area below the tracks.
    ctx.beginPath();
    ctx.moveTo(HEADER_W + 0.5, 0);
    ctx.lineTo(HEADER_W + 0.5, Math.min(size.h, headsBottom));
    ctx.stroke();
    tracks.forEach((t, i) => {
      const rowTop = twLaneTop(i, view);
      const h = twHeightOf(i, view);
      const ly = rowTop + h / 2 + 3;
      ctx.fillStyle = laneHeadWash(t);
      ctx.fillRect(0, rowTop, HEADER_W, h);
      if (t.locked) {
        // A locked lane is tinted so the read-only state is visible without
        // hunting for the glyph.
        ctx.fillStyle = 'rgba(240,179,46,.10)';
        ctx.fillRect(0, rowTop, HEADER_W, h);
      }
      // Order matches the eye and onPointerDown: lock, name, delete.
      ctx.font = '9px -apple-system';
      ctx.fillStyle = t.locked ? '#f0b32e' : '#5d6470';
      ctx.fillText(t.locked ? '\u{1F512}' : '\u{1F513}', LANE_LOCK_X, ly);
      ctx.fillStyle = laneNameColour(t);
      ctx.font = '700 10px ui-monospace';
      ctx.fillText(t.name, 24, ly);
      ctx.font = '9px -apple-system';
      ctx.fillStyle = '#7d8590';
      ctx.fillText('\u{1F5D1}', LANE_DEL_X, ly);
    });

    // Drop hint: highlight the lane the pointer is over, and refuse visibly when
    // the payload does not belong there.
    // Razor preview: shade the part of the block that a click would remove.
    if (cutHint && tool !== 'select') {
      const lane = laneOfTrack(
        (instances.find((i) => i.id === cutHint.id)?.track)
        ?? (clips.find((c) => c.id === cutHint.id)?.track) ?? '');
      const hy = twLaneTop(lane, view);
      const hh = twHeightOf(lane, view);
      ctx.fillStyle = 'rgba(255,150,58,.20)';
      if (tool === 'cut') ctx.fillRect(cutHint.x, hy + 4, cutHint.w, hh - 8);
      ctx.strokeStyle = tool === 'split' ? '#55c7ff' : '#ff963a';
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(Math.round(cutHint.x) + 0.5, hy + 4);
      ctx.lineTo(Math.round(cutHint.x) + 0.5, hy + hh - 4);
      ctx.stroke();
      ctx.lineWidth = 1;
    }

    if (dropHint && dropHint.lane >= 0) {
      // The highlight must use the same transform as the lanes it sits on.
      const hy = twLaneTop(dropHint.lane, view);
      const hh = twHeightOf(dropHint.lane, view);
      ctx.fillStyle = dropHint.ok ? 'rgba(255,150,58,.13)' : 'rgba(248,81,73,.15)';
      ctx.fillRect(HEADER_W, hy, size.w - HEADER_W, hh);
      const hx = Math.round(xOf(dropHint.frame)) + 0.5;
      ctx.strokeStyle = dropHint.ok ? '#ff963a' : '#f85149';
      ctx.beginPath(); ctx.moveTo(hx, hy); ctx.lineTo(hx, hy + hh); ctx.stroke();
    }

    // playhead: red when this song is the one playing, grey otherwise.
    //
    // It stops at the bottom of the last lane instead of running through empty
    // space: a line crossing a blank area reads as if tracks were missing there.
    // `px >= HEADER_W` is deliberate — at frame 0 the line sits exactly on the lane
    // boundary, and `>` made it vanish at the one position an operator checks most.
    const px = xOf(frame);
    const lanesBottom = twLaneTop(Math.max(0, tracks.length - 1), view)
      + (tracks.length ? twHeightOf(tracks.length - 1, view) : 0);
    if (px >= HEADER_W && px < size.w) {
      const col = isPlayingSong ? '#f85149' : '#6c6b70';
      ctx.strokeStyle = col; ctx.beginPath();
      ctx.moveTo(Math.round(px) + 0.5, 0); ctx.lineTo(Math.round(px) + 0.5, lanesBottom); ctx.stroke();
      ctx.fillStyle = col;
      ctx.beginPath(); ctx.moveTo(px - 4, 0); ctx.lineTo(px + 4, 0); ctx.lineTo(px, 6); ctx.closePath(); ctx.fill();
    }
    // Report timing without scheduling a render from inside the draw effect.
    if (drawMetric.current) drawMetric.current.textContent = (performance.now() - t0).toFixed(2);

  }, [size, scrollFrames, pxPerFrame, view, frame, selected, fps, xOf, ordered, previewId, cueById, linkedCues, cutHint, tool, clips, peaks, tracks, lanes, isPlayingSong, dropHint, envelopeDraft]);


  useLayoutEffect(() => {
    if (!followPlayhead || pan.current || phDrag.current || drag.current || trim.current
      || groupDrag.current || marquee.current || envelopeDragCleanup.current
      || scrollBar.current?.matches(':active')) return;
    // The main timeline can pan past the last cue, including during a live take.
    setScrollFrames((scroll) => followScroll(scroll, frame, visibleFrames, Infinity));
  }, [followPlayhead, frame, visibleFrames]);

  // The canvas backing store must match its CSS height BEFORE the browser paints.
  // As a passive effect the browser painted one frame that stretched the previous
  // bitmap over the new height — a one-frame jerk on every lane add/remove.
  useLayoutEffect(() => { draw(); }, [draw]);

  /**
   * Wheel handling is native so `preventDefault` is guaranteed to take effect.
   *
   * Vertical scrolling is owned by the `.tl-scroll` container — the same thing the
   * scrollbar moves — so the wheel can never pan the lanes into empty space. A
   * wheel past either end is clamped and only the 24 px elastic excess is shown
   * briefly, then snapped back.
   */
  useEffect(() => {
    const el = cv.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      setMenu(null);
      if (e.metaKey || e.ctrlKey) {
        const fAt = fOf(e.offsetX);
        const k = Math.exp(-e.deltaY * 0.0035);
        const next = Math.min(200, Math.max(0.2, pxPerFrame * k));
        setPxPerFrame(next);
        setScrollFrames(Math.max(0, fAt - (e.offsetX - HEADER_W) / next));
        return;
      }
      if (e.shiftKey) {
        const d = e.deltaY !== 0 ? e.deltaY : e.deltaX;
        setScrollFrames((s) => Math.max(0, s + d / pxPerFrame));
        return;
      }
      if (e.deltaX !== 0) setScrollFrames((s) => Math.max(0, s + e.deltaX / pxPerFrame));
      const sc = scRef.current;
      if (!sc || e.deltaY === 0) return;
      const max = Math.max(0, sc.scrollHeight - sc.clientHeight);
      const r = wheelScroll(sc.scrollTop, e.deltaY, max);
      if (r.pos !== sc.scrollTop) sc.scrollTop = r.pos;
      setOver(r.over);
      if (r.over !== 0) {
        if (overTimer.current) window.clearTimeout(overTimer.current);
        overTimer.current = window.setTimeout(() => setOver(0), 140);
      }
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      el.removeEventListener('wheel', onWheel);
      if (overTimer.current) window.clearTimeout(overTimer.current);
    };
  }, [fOf, pxPerFrame, setPxPerFrame]);

  useLayoutEffect(() => {
    const el = menuRef.current;
    const parent = el?.offsetParent;
    if (!menu || !el || !parent) return;
    const bounds = parent.getBoundingClientRect();
    const left = Math.max(0, -bounds.left);
    const top = Math.max(0, -bounds.top);
    const right = Math.min(bounds.width, window.innerWidth - bounds.left);
    const bottom = Math.min(bounds.height, window.innerHeight - bounds.top);
    el.style.maxWidth = `${Math.max(0, right - left)}px`;
    el.style.maxHeight = `${Math.max(0, bottom - top)}px`;
    el.style.minWidth = `${Math.min(150, Math.max(0, right - left))}px`;
    const { width, height } = el.getBoundingClientRect();
    const place = (anchor: number, size: number, min: number, max: number) => {
      const preferred = anchor + 8 + size <= max ? anchor + 8 : anchor - 8 - size;
      return Math.max(min, Math.min(max - size, preferred));
    };
    el.style.left = `${place(menu.x, width, left, right)}px`;
    el.style.top = `${place(menu.y, height, top, bottom)}px`;
  }, [menu]);

  // Escape must dismiss the menu, and so must a click anywhere else in the app.
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape' && !modalIsOpen()) setMenu(null); };
    // A press on the menu itself must reach the item's click handler. Closing on
    // every pointerdown unmounted the menu between pointerdown and click, so
    // right-click → Add Cue never ran.
    const onDown = (e: PointerEvent) => {
      const t = e.target as Element | null;
      if (t && t.closest('.ctxmenu')) return;
      setMenu(null);
    };
    const dismiss = () => setMenu(null);
    window.addEventListener('scroll', dismiss, true);
    window.addEventListener('resize', dismiss);
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onDown);
    return () => {
      window.removeEventListener('scroll', dismiss, true);
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onDown);
    };
  }, [menu]);

  /** Lane descriptor for predicates that care about kind or lock state. */
  const laneAt = (lane: number) => (lane >= 0 && lane < tracks.length ? tracks[lane] : null);

  /** The cue block under a canvas point, for the razor. */
  const hitCueUnder = (x: number, y: number) => {
    const hit = hitCue(x, y, cueGeoms, view, laneOfCue);
    return hit ? ordered.find(inst => inst.id === hit.id) ?? null : null;
  };

  const hitEnvelopePoint = (x: number, y: number) => {
    if (tool !== 'select' || !onEnvelopeChange || selected.size !== 1) return;
    const inst = hitCueUnder(x, y);
    if (!inst || inst.mode !== 'float' || !selected.has(inst.id) || !inst.envelope?.length) return;
    const lane = laneOfTrack(inst.track);
    if (tracks[lane]?.locked) return;
    const graph = floatGraph(xOf(inst.start_frame), twLaneTop(lane, view),
      inst.duration_frames * pxPerFrame, twHeightOf(lane, view), inst.duration_frames);
    if (!graph.handles || x < graph.left - 2 || x > graph.right + 2) return;
    const points = normaliseEnvelope(inst.envelope);
    let index = -1, nearest = 25;
    for (const [i, p] of points.entries()) {
      if (p.at > graph.end) continue;
      const distance = (x - graph.px(p.at)) ** 2 + (y - graph.py(p.value_milli)) ** 2;
      if (distance <= nearest) { nearest = distance; index = i; }
    }
    if (index >= 0) return { id: inst.id, graph, points, index };
  };

  /** The audio clip under a canvas point, for the razor. */
  const hitClipUnder = (x: number, y: number) => {
    const lane = twLaneOf(y, view);
    if (lane < 0) return null;
    const trackId = tracks[lane]?.id;
    return clips.find((c) => {
      if (c.track !== trackId) return false;
      const x0 = xOf(c.start_frame);
      const x1 = x0 + Math.max(3, c.duration_frames * pxPerFrame);
      return x >= x0 && x <= x1;
    }) ?? null;
  };

  const laneOfY = (y: number) => {
    const lane = twLaneOf(y, view);
    return lane >= 0 && lane < tracks.length ? lane : -1;
  };
  // Only the lightweight overlay moves. No document IPC or timeline redraw on pointermove.
  const previewCueMove = (x: number, y: number) => {
    const d = drag.current, el = cuePreview.current;
    if (!d || d.kind !== 'cue' || !el) return;
    const frame = twDragFrame(d.originFrame, (x - d.startX) * CUE_DRAG_SENSITIVITY, view);
    const update = itemDragUpdate({frame:d.lastFrame, track:d.lastTrack ?? d.track},
      frame, tracks[laneOfY(y)], 'cue');
    if (!update) return;
    const lane = laneOfTrack(update.track);
    if (!d.moved) {
      const inst = instances.find(i => i.id === d.id);
      if (!inst) return;
      const cue = cueById.get(inst.cue_id);
      const width = Math.max(3, inst.duration_frames * pxPerFrame);
      const color = inst.color || cue?.color || '#46f0b0';
      const short = describeOscTarget(cue?.osc_address ?? '').short;
      previewSequence.current++;
      el.textContent = width < 96 && short ? short : cue?.name ?? '';
      el.style.width = width + 'px';
      el.style.background = `linear-gradient(${mixHex(color,255,.32)},${mixHex(color,0,.12)})`;
      setPreviewId(d.id);
      if (cv.current) cv.current.title = '';
    }
    d.moved = true;
    d.lastFrame = update.frame;
    d.lastTrack = update.track;
    el.style.height = Math.max(1,twHeightOf(lane, view)-8) + 'px';
    el.style.transform = `translate3d(${xOf(update.frame)}px,${twLaneTop(lane, view)+4}px,0)`;
  };


  /**
   * External drops (sidebar cue / library music).
   *
   * `pointermove` only paints the hint; the drop itself arrives as an explicit
   * event from the drag source, so the result cannot depend on which of two
   * `pointerup` listeners happened to run first.
   */
  useEffect(() => {
    const move = (e: PointerEvent) => {
      const p = currentDrag();
      if (!p || p.kind === 'song') return;
      const el = cv.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      const x = e.clientX - r.left;
      const y = e.clientY - r.top;
      const inside = x >= 0 && x <= r.width && y >= 0 && y <= r.height;
      if (!inside) { setDropHint(null); return; }
      const t = dropTarget(x, y, view, trackIds);
      setDropHint({ lane: t.lane, frame: t.frame, ok: acceptsDrop(p.kind, laneAt(t.lane)) });
    };
    // Only clear the *hint*. The payload is owned by the drag source, which
    // clears it when it dispatches the drop — clearing here would race the source
    // and make drops intermittently do nothing.
    const up = () => { setDropHint(null); };
    const drop = (ev: Event) => {
      setDropHint(null);
      const { payload, clientX, clientY } = (ev as CustomEvent<DropEventDetail>).detail;
      if (payload.kind !== 'cue' && payload.kind !== 'audio') return;
      const el = cv.current;
      if (!el) return;
      const r = el.getBoundingClientRect();
      const x = clientX - r.left;
      const y = clientY - r.top;
      // Outside the canvas: nothing to do (the source may have another target).
      if (x < 0 || y < 0 || x > r.width || y > r.height) return;
      const t = dropTarget(x, y, view, trackIds);
      if (!t.track || !acceptsDrop(payload.kind, laneAt(t.lane))) return;
      if (payload.kind === 'cue') onDropCue?.(payload.id, t.frame, t.track);
      else onDropAudio?.(payload.id, t.frame, t.track);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', up);
    window.addEventListener(DROP_EVENT, drop);
    return () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', up);
      window.removeEventListener(DROP_EVENT, drop);
    };
  }, [view, tracks, onDropCue, onDropAudio]);

  /** Pointer position inside the canvas, independent of page scroll. */
  const localPoint = (e: React.DragEvent) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  /** Which kind of payload is being carried (set by the drag source). */
  const kindOf = (e: React.DragEvent): DropKind | null => {
    const t = e.dataTransfer.types;
    if (t.includes('text/audio-id') || t.includes('text/media-id')) return 'audio';
    if (t.includes('text/cue-id')) return 'cue';
    return dragKind.current;
  };

  return (
    <div className="timeline">
      <div className="tlhud" data-canvas-w={size.w} data-canvas-h={size.h}
           data-audio={clips.length} data-zoom={pxPerFrame} data-scroll={scrollFrames}
           data-rowh={rowH}>
        <span>{instances.length} lần · {cues.length} cue</span>
        <span data-testid="fps">{fps.toFixed(2)} fps</span>
        <span>{pxPerFrame.toFixed(2)} px/f</span>
        <span>{rowH} px/row</span>
        <span>{selected.size} selected</span>
      </div>
      <div className="tl-scroll" ref={scRef}>
      <canvas
        ref={cv}
        data-testid="timeline-canvas"
        /* The canvas is as tall as the lanes it draws. When the operator
           stretches the lanes past the panel, the wrapper scrolls instead of
           silently clipping the last track. */
        style={{
          width: '100%', display: 'block',
          // Lanes, plus exactly one lane of slack. Scrolling stopped being infinite
          // once the canvas stopped being `max(100%, …)`; the slack is what the
          // operator asked to keep so the last lane is not glued to the edge.
          height: `${RULER_H + laneHs.reduce((a, b) => a + b, 0)
                    + (laneHs.length ? laneHs[laneHs.length - 1] : ROW_H)}px`,
          // Elastic overshoot past either end; the container's scrollTop stays
          // clamped, so this is only a 24 px visual nudge that snaps back.
          transform: over !== 0 ? `translateY(${-over}px)` : undefined,
          cursor: drag.current ? 'grabbing' : phDrag.current ? 'ew-resize' : cursor,
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          // The menu is positioned against `.tlwrap`, not the canvas, and the
          // canvas scrolls inside it. Using canvas-local coordinates put the menu
          // at the wrong place (and the scroll container clipped it), which is why
          // "Add Cue" could be clicked without the handler ever seeing it.
          const wrap = cv.current?.parentElement?.parentElement;
          const cr = (e.currentTarget as HTMLElement).getBoundingClientRect();
          const wr = wrap ? wrap.getBoundingClientRect() : cr;
          const x = e.clientX - cr.left;
          const y = e.clientY - cr.top;
          const v = view;
          const target = twContextMenu(x, y, v, tracks);
          // Right-clicking an existing item keeps the item menu: Add Cue would
          // stack a second cue on top of it, which is never what was meant.
          const act = twPointerDown(
            x, y, audioGeoms,
            cueGeoms,
            v, false, laneOfCue,
          );
          const onItem = act.kind === 'select' || act.kind === 'move' || act.kind === 'trim';
          const id = onItem ? act.id : null;
          if (id) onSelect(new Set([id]));
          setMenu({
            x: e.clientX - wr.left,
            y: e.clientY - wr.top,
            track: target.track,
            frame: target.frame,
            canAddCue: target.canAddCue && !onItem,
            id,
          });
        }}
        onDragOver={(e) => {
          const kind = kindOf(e);
          if (!kind) return;
          // Only preventDefault() marks the element as a valid drop target; without
          // it the browser refuses the drop and nothing is ever delivered.
          e.preventDefault();
          e.dataTransfer.dropEffect = 'copy';
          const { x, y } = localPoint(e);
          const t = dropTarget(x, y, view, trackIds);
          setDropHint({ lane: t.lane, frame: t.frame, ok: acceptsDrop(kind, laneAt(t.lane)) });
        }}
        onDragLeave={() => setDropHint(null)}
        onDrop={(e) => {
          e.preventDefault();
          const kind = kindOf(e);
          setDropHint(null);
          if (!kind) return;
          const { x, y } = localPoint(e);
          const t = dropTarget(x, y, view, trackIds);
          if (!t.track || t.lane < 0) return;            // dropped outside a lane
          if (!acceptsDrop(kind, laneAt(t.lane))) return; // wrong or locked lane
          if (kind === 'cue') {
            const id = e.dataTransfer.getData('text/cue-id');
            if (id) onDropCue?.(id, t.frame, t.track);
          } else {
            const id = e.dataTransfer.getData('text/audio-id')
              || e.dataTransfer.getData('text/media-id');
            if (id) onDropAudio?.(id, t.frame, t.track);
          }
        }}
        onPointerDown={(e) => {
          // Any press dismisses an open context menu. Closing only on mouse-leave
          // left the menu on screen, so the next click could hit its items and
          // create an unintended cue.
          setMenu(null);
          // Middle button pans the view in both axes. It must not be confused with
          // any drag, so it is handled first and returns.
          if (e.button === 1) {
            e.preventDefault();
            pan.current = { x: e.clientX, y: e.clientY, frames: scrollFrames, sy: scRef.current?.scrollTop ?? 0 };
            setCursor('grabbing');
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            return;
          }
          if (e.button !== 0) return;
          const x = e.nativeEvent.offsetX, y = e.nativeEvent.offsetY;
          // Header glyphs: the lock sits right after the lane name, the delete
          // after it. Clicking either acts on that lane.
          if (x < HEADER_W) {
            const lane = laneOfY(y);
            if (lane >= 0) {
              if (x >= LANE_LOCK_X && x < LANE_LOCK_X + LANE_LOCK_W && onToggleLaneLock) {
                onToggleLaneLock(tracks[lane].id, !tracks[lane].locked);
                return;
              }
              if (x >= LANE_DEL_X && x < LANE_DEL_X + LANE_DEL_W && onRemoveLane) {
                onRemoveLane(tracks[lane].id);
                return;
              }
            }
          }
          if (!e.metaKey && !e.shiftKey) {
            const point = hitEnvelopePoint(x, y);
            if (point) {
              const { id, graph: g, index, points } = point;
              const { pointerId, clientX, clientY } = e;
              const p = points[index];
              let next: EnvPointDto[] | undefined;
              envelopeDragCleanup.current?.();
              envelopeDragCleanup.current = trackEnvelopeDrag(pointerId, event => {
                const dx = event.clientX - clientX, dy = event.clientY - clientY;
                const at = p.at + dx / (g.right - g.left) * g.end;
                const milli = p.value_milli - dy / (g.bottom - g.top) * 1000;
                next = moveEnvelopePoint(points, index, at, milli, g.end);
                setEnvelopeDraft({ id, index, points: next });
              }, commit => {
                envelopeDragCleanup.current = null;
                setEnvelopeDraft(null);
                setCursor('default');
                const after = next?.[index];
                if (!commit || !next || !after
                    || (p.at === after.at && p.value_milli === after.value_milli)) return;
                const current = latestInstances.current.find(inst => inst.id === id);
                if (current?.mode !== 'float' || current.duration_frames !== g.end + 1) return;
                const saved = normaliseEnvelope(current.envelope ?? []);
                if (saved.length === points.length
                    && saved.every((p, i) => p.at === points[i].at && p.value_milli === points[i].value_milli)) {
                  onEnvelopeChange?.(id, next);
                }
              });
              setCursor('crosshair');
              return;
            }
          }
          // The playhead is grabbable along its whole visible height, which is what
          // the operator expects from the line down the lanes; a 20px strip only
          // under the timecode cards was too easy to miss.
          //
          // A block body wins over the line: if the press lands on a cue or a clip,
          // the block is what the operator aimed at, and its trim edges keep their
          // own grab. `playheadHit` only claims space where there is no block under
          // the pointer, so a 1px line never steals a drag from a block.
          const onBlock = !!hitCueUnder(x, y) || !!hitClipUnder(x, y);
          const onLine = playheadHeadHit(x, y, xOf(frame))
            || playheadHit(x, y, xOf(frame), lanesBottom);
          if (x >= HEADER_W && onLine && !onBlock) {
            phDrag.current = true;
            setCursor('ew-resize');
            onSeek(Math.max(0, Math.round(fOf(x))));
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            return;
          }
          // A locked lane is read-only for edits: selecting is still allowed, but
          // trimming it is not (the razor is blocked in the cut branch below).
          const lockedLane = (trackId: string | undefined) =>
            !!tracks.find((t) => t.id === trackId)?.locked;
          const v = view;
          const act = twPointerDown(
            x, y, audioGeoms,
            cueGeoms,
            v, e.metaKey || e.shiftKey,
            laneOfCue,
          );
          if (act.kind === 'seek') { onSeek(act.frame); return; }
          if (tool === 'cut' || tool === 'split') {
            const x = e.nativeEvent.offsetX;
            const inst = hitCueUnder(x, y);
            const clip = inst ? null : hitClipUnder(x, y);
            const id = inst?.id ?? clip?.id ?? null;
            const startF = inst?.start_frame ?? clip?.start_frame ?? 0;
            const durF = inst?.duration_frames ?? clip?.duration_frames ?? 0;
            if (id) {
              if (lockedLane(inst?.track ?? clip?.track)) return;
              const f = Math.max(0, Math.round(fOf(x)));
              if (f > startF && f < startF + durF) {
                setCutHint(null);
                if (tool === 'split') onSplit?.(id, f);
                else onCutAfter?.(id, f);
              }
              return;
            }
          }
          if (act.kind === 'clear') {
            // Empty track space arms a marquee instead of clearing at once: a press
            // that sweeps becomes a multi-select, a press that does not becomes the
            // clear it always was (handled on pointerup).
            if (x >= HEADER_W) {
              marquee.current = { x0: x, y0: y, additive: e.shiftKey };
              setBand({ x, y, w: 0, h: 0 });
              (e.target as HTMLElement).setPointerCapture(e.pointerId);
              return;
            }
            onSelect(new Set());
            return;
          }
          const additive = act.kind === 'select' || act.kind === 'trim' ? act.additive : false;
          // Pressing a block that is ALREADY part of a multi-selection keeps the
          // selection: that press is how a cluster drag starts. Without this the
          // group collapsed to one block the moment the operator grabbed it.
          const keepGroup = act.kind === 'select'
            && keepsSelectionOnPress(act.id, selected, additive);
          const next = new Set(additive || keepGroup ? selected : []);
          next.add(act.id);
          if (!keepGroup) onSelect(next);
          if (act.kind === 'trim') {
            // Cues are trimmed in the document; audio goes through edit::trim_clip,
            // which also moves the source in/out point.
            const inst = instances.find((i) => i.id === act.id);
            const isCue = !!inst;
            const trimTrack = inst?.track ?? clips.find((c) => c.id === act.id)?.track;
            if (lockedLane(trimTrack)) return;
            trim.current = {
              id: act.id, edge: act.edge, pending: null, sent: null, raf: null,
            };
            trimIsCue.current = isCue;
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            return;
          }
          if (act.kind === 'select') {
            const inst = instances.find((i) => i.id === act.id);
            // Two or more blocks already selected, and the pressed block is one of
            // them: this is a cluster drag. The ghosts are computed locally and the
            // document is written once on release.
            if (inst && next.size > 1) {
              const laneOrder = tracks
                .filter((t) => t.kind !== 'audio')
                .map((t) => t.id);
              const hitLane = laneOrder.indexOf(inst.track);
              if (hitLane >= 0 && !lockedLane(inst.track)) {
                const picked = instances.filter((i) => next.has(i.id) && laneOrder.includes(i.track));
                groupDrag.current = {
                  ids: picked.map((i) => i.id),
                  startX: x,
                  baseLane: hitLane,
                  items: picked.map((i) => ({
                    id: i.id, frame: i.start_frame,
                    lane: laneOrder.indexOf(i.track), dur: i.duration_frames,
                  })),
                  dFrames: 0, dLanes: 0, moved: false,
                };
                (e.target as HTMLElement).setPointerCapture(e.pointerId);
                return;
              }
            }
            const clip = clips.find((c) => c.id === act.id);
            const track = inst?.track ?? clip?.track ?? 'a1';
            if (lockedLane(track)) return;
            const start = inst?.start_frame ?? clip?.start_frame ?? 0;
            drag.current = {
              id: act.id, startX: x,
              originFrame: start,
              track,
              kind: inst ? 'cue' : 'audio',
              lastFrame: start,
              moved: false,
            };
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
          }
          if (act.kind === 'move') {
            // Audio body: drag the clip. Source in/out are untouched by a move.
            const clip = clips.find((c) => c.id === act.id);
            const track = clip?.track ?? 'a1';
            // Selecting the clip is what makes the inspector show the music sheet.
            // Pressing an audio body used to start a drag without ever selecting, so
            // the panel kept showing the previous cue.
            const nextSel = new Set(act.additive ? selected : []);
            nextSel.add(act.id);
            onSelect(nextSel);
            if (lockedLane(track)) return;
            drag.current = {
              id: act.id, startX: x,
              originFrame: act.fromFrame,
              track,
              kind: 'audio',
              lastFrame: act.fromFrame,
              moved: false,
            };
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
          }
        }}
        onPointerLeave={() => setCutHint(null)}
        onPointerMove={(e) => {
          if (envelopeDragCleanup.current) return;
          // The marquee owns the gesture once it started.
          if (marquee.current) {
            const m = marquee.current;
            const x = e.nativeEvent.offsetX, y = e.nativeEvent.offsetY;
            const r = twNormaliseRect(m.x0, m.y0, x, y);
            setBand({ x: r.x0, y: r.y0, w: r.x1 - r.x0, h: r.y1 - r.y0 });
            return;
          }
          // Middle-button pan: both axes, independent of any item drag.
          const p = pan.current;
          if (p) {
            const dx = e.clientX - p.x;
            const dy = e.clientY - p.y;
            setScrollFrames(Math.max(0, p.frames - dx / pxPerFrame));
            const sc = scRef.current;
            if (sc) {
              const max = Math.max(0, sc.scrollHeight - sc.clientHeight);
              sc.scrollTop = Math.max(0, Math.min(max, p.sy - dy));
            }
            return;
          }
          // Scrubbing the playhead owns the gesture once it started.
          if (phDrag.current) {
            onSeek(Math.max(0, Math.round(fOf(e.nativeEvent.offsetX))));
            return;
          }
          // Hover feedback: the operator must see move vs trim before pressing.
          if (e.buttons === 0) {
            const x = e.nativeEvent.offsetX, y = e.nativeEvent.offsetY;
            const hovered = x >= HEADER_W ? hitCueUnder(x, y) : null;
            const target = hovered && cueById.get(hovered.cue_id);
            const title = target ? [...new Set([target.name, target.osc_address].filter(Boolean))].join('\n') : '';
            if (e.currentTarget.title !== title) e.currentTarget.title = title;
            if (x < HEADER_W) { setCursor('default'); setCutHint(null); return; }
            // A locked lane refuses every edit: no trim cursor, no razor preview.
            // The playhead head is exempt because scrubbing is not an edit.
            const lockLane = twLaneOf(y, view);
            if (lockLane >= 0 && tracks[lockLane]?.locked
                && !playheadHeadHit(x, y, xOf(frame))) {
              setCutHint(null);
              setCursor('not-allowed');
              return;
            }
            if (hitEnvelopePoint(x, y)) { setCursor('crosshair'); return; }
            // Edges of a block show the horizontal-resize cursor. The canvas has no
            // DOM nodes per block, so the edge is found geometrically — the same
            // `trimEdgeAt` rule `onPointerDown` uses, so the cursor and the gesture
            // can never disagree. Only the strip INSIDE the block is a handle.
            if (tool === 'cut' || tool === 'split') {
              setCursor('text');
              const inst = hitCueUnder(x, y);
              const clip = inst ? null : hitClipUnder(x, y);
              const id = inst?.id ?? clip?.id ?? null;
              const startF = inst?.start_frame ?? clip?.start_frame ?? 0;
              const durF = inst?.duration_frames ?? clip?.duration_frames ?? 0;
              if (!id) { setCutHint(null); return; }
              const f = Math.max(0, Math.round(fOf(x)));
              if (f <= startF || f >= startF + durF) { setCutHint(null); return; }
              setCutHint({ id, x: xOf(f), w: (startF + durF - f) * pxPerFrame });
              return;
            }
            setCutHint(null);
            if ((playheadHeadHit(x, y, xOf(frame))
                 || playheadHit(x, y, xOf(frame), lanesBottom))
                && !hitCueUnder(x, y) && !hitClipUnder(x, y)) {
              setCursor('ew-resize');
              return;
            }
            const v0 = view;
            setCursor(twCursor(
              x, y, audioGeoms,
              cueGeoms,
              v0, laneOfCue) as never);
            return;
          }
          if (e.button !== 0 && e.buttons !== 1) return;
          const v = view;
          // A cluster drag owns the gesture: ghosts only, no document writes.
          const gd = groupDrag.current;
          if (gd) {
            const dx = e.nativeEvent.offsetX - gd.startX;
            const df = Math.round(dx * CUE_DRAG_SENSITIVITY / v.pxPerFrame);
            const laneOrder = tracks.filter((t2) => t2.kind !== 'audio').map((t2) => t2.id);
            const laneUnder = laneOfY(e.nativeEvent.offsetY);
            let dl = 0;
            if (laneUnder >= 0 && tracks[laneUnder].kind !== 'audio') {
              dl = laneOrder.indexOf(tracks[laneUnder].id) - gd.baseLane;
            }
            // Clamp the whole group inside the cue lanes, so a group at the top
            // cannot be pushed off the timeline.
            dl = clusterLaneDelta(gd.baseLane, gd.baseLane + dl, gd.items.map((i) => i.lane), laneOrder.length);
            if (gd.dFrames === df && gd.dLanes === dl) return;
            gd.moved = true;
            gd.dFrames = df;
            gd.dLanes = dl;
            setGhosts(gd.items.map((i) => ({
              lane: Math.max(0, Math.min(laneOrder.length - 1, i.lane + dl)),
              frame: Math.max(0, i.frame + df),
              dur: i.dur,
            })));
            return;
          }
          const t = trim.current;
          if (t) {
            t.pending = twTrimFrame(e.nativeEvent.offsetX, v);
            if (t.raf === null) {
              t.raf = window.requestAnimationFrame(() => {
                if (!trim.current) return;
                trim.current.raf = null;
                const f = trim.current.pending;
                if (f === null || f === trim.current.sent) return;
                trim.current.sent = f;
                if (trimIsCue.current) onTrimCue?.(t.id, t.edge, f, false);
                else onTrim?.(t.id, t.edge, f, false);
              });
            }
            return;
          }
          const d = drag.current;
          if (!d) return;
          if (d.kind === 'cue') {
            previewCueMove(e.nativeEvent.offsetX, e.nativeEvent.offsetY);
            return;
          }
          const rawDelta = e.nativeEvent.offsetX - d.startX;
          const f = twDragFrame(d.originFrame, rawDelta * ITEM_DRAG_SENSITIVITY, v);
          const lane = laneOfY(e.nativeEvent.offsetY);
          const update = itemDragUpdate(
            { frame: d.lastFrame, track: d.lastTrack ?? d.track }, f, tracks[lane], d.kind,
          );
          if (!update) return;
          d.lastFrame = update.frame;
          d.lastTrack = update.track;
          d.moved = true;
          onMoveAudio?.(d.id, update.frame, update.track);
        }}
        onPointerUp={(e) => {
          if (envelopeDragCleanup.current) return;
          // A marquee commits the blocks it touched; a press that never moved is
          // the old "click empty space to clear the selection".
          const m = marquee.current;
          if (m) {
            marquee.current = null;
            setBand(null);
            const r = twNormaliseRect(m.x0, m.y0, e.nativeEvent.offsetX, e.nativeEvent.offsetY);
            const moved = r.x1 - r.x0 >= 3 || r.y1 - r.y0 >= 3;
            if (!moved) {
              if (!m.additive) onSelect(new Set());
              setCursor('default');
              return;
            }
            const items = ordered.map((inst) => ({
              id: inst.id,
              rect: twCueRect(inst.start_frame, inst.duration_frames, laneOfTrack(inst.track), view),
            }));
            const hits = twMarquee(r, items);
            const next = new Set(m.additive ? selected : []);
            for (const id of hits) next.add(id);
            onSelect(next);
            setCursor('default');
            return;
          }
          // A cluster drag commits once, here, with the final delta.
          const gd = groupDrag.current;
          if (gd) {
            groupDrag.current = null;
            setGhosts(null);
            if (gd.moved && (gd.dFrames !== 0 || gd.dLanes !== 0)) {
              onNudgeGroup?.(gd.ids, gd.dFrames, gd.dLanes);
            }
            setCursor('default');
            return;
          }
          // Close an in-flight trim: send the final frame and commit the undo
          // gesture as one entry. Without this the document would end one frame
          // behind the pointer and the whole drag would stay a no-op for Ctrl+Z.
          const t = trim.current;
          if (t) {
            if (t.raf !== null) { window.cancelAnimationFrame(t.raf); t.raf = null; }
            const f = t.pending ?? t.sent;
            if (f !== null) {
              if (trimIsCue.current) onTrimCue?.(t.id, t.edge, f, true);
              else onTrim?.(t.id, t.edge, f, true);
            }
          }
          trim.current = null;
          const d = drag.current;
          if (d?.moved && d.kind === 'cue') {
            previewCueMove(e.nativeEvent.offsetX, e.nativeEvent.offsetY);
            const seq = previewSequence.current;
            const changed = d.lastFrame !== d.originFrame || d.lastTrack !== d.track;
            const result = changed ? onMoveInstance?.(d.id, d.lastFrame, d.lastTrack) : undefined;
            // Keep the preview in place while the project snapshot is refreshed.
            void Promise.resolve(result).finally(() => {
              if (previewSequence.current === seq) setPreviewId(null);
            });
          } else if (d?.moved) {
            onMoveAudio?.(d.id, d.lastFrame, d.lastTrack);
          }
          drag.current = null; pan.current = null;
          phDrag.current = false;
          setCursor('default');
        }}
        onPointerCancel={() => {
          if (envelopeDragCleanup.current) return;
          // A cancelled gesture must still close its undo entry, or the next edit
          // would silently inherit this one's pre-drag snapshot.
          const t = trim.current;
          if (t) {
            if (t.raf !== null) { window.cancelAnimationFrame(t.raf); t.raf = null; }
            const f = t.pending ?? t.sent;
            if (f !== null) {
              if (trimIsCue.current) onTrimCue?.(t.id, t.edge, f, true);
              else onTrim?.(t.id, t.edge, f, true);
            }
          }
          trim.current = null;
          drag.current = null;
          setPreviewId(null);
          pan.current = null;
          groupDrag.current = null;
          marquee.current = null;
          setGhosts(null);
          setBand(null);
          phDrag.current = false;
          setCursor('default');
        }}
      />
      <div className="tl-preview-clip" style={{left:HEADER_W,height:lanesBottom,bottom:"auto"}}>
        <div ref={cuePreview} hidden={previewId === null} className="tl-cue-preview" data-testid="cue-drag-preview"
             aria-hidden="true" style={{left:-HEADER_W}} />
      </div>
      {/* Marquee band. It lives inside the scroll container, so the canvas-local
          coordinates from offsetX/offsetY apply unchanged; it is an overlay rather
          than a canvas draw because resizing the canvas mid-gesture would restart
          the draw and lose the pointer capture. */}
      {/* Ghosts for a cluster drag: dashed outlines where the blocks will land. */}
      {ghosts && ghosts.map((g, i) => {
        const index = cueLaneIndices[g.lane];
        if (index === undefined) return null;
        const gy = twLaneTop(index, view);
        const gh = twHeightOf(index, view);
        return (
          <div key={`g${i}`} className="tl-ghost" data-testid="timeline-ghost"
               style={{
                 left: xOf(g.frame), top: gy + 4,
                 width: Math.max(4, g.dur * pxPerFrame), height: Math.max(1, gh - 8),
               }} />
        );
      })}

      {band && (band.w >= 1 || band.h >= 1) && (
        <div className="tl-marquee" data-testid="timeline-marquee"
             style={{ left: band.x, top: band.y, width: band.w, height: band.h }} />
      )}
      </div>

      {maxScroll > 0 && timeWidth > 12 && (
        <input
          ref={scrollBar}
          className="tl-scroll-x"
          type="range"
          min={0}
          max={maxScroll}
          value={Math.min(maxScroll, Math.round(scrollFrames))}
          aria-label="Cuộn ngang timeline"
          data-testid="timeline-scroll-x"
          style={{ marginInlineStart: HEADER_W, width: timeWidth, '--tl-thumb-width': `${thumbWidth}px` } as CSSProperties}
          onChange={(e) => {
            setMenu(null);
            setScrollFrames(e.currentTarget.valueAsNumber);
          }}
        />
      )}

      {menu && (
        <div ref={menuRef} className="ctxmenu" data-testid="timeline-menu">
          {/* Add Cue is offered on cue lanes only. A1 is audio and R1 accepts cues
              as well, so both are tested rather than assumed. */}
          {menu.canAddCue && menu.track && (
            <button data-testid="menu-add-cue"
                    onClick={() => { if (menu.track) onAddCueAt?.(menu.frame, menu.track); setMenu(null); }}>
              Add Cue
            </button>
          )}
          {(['copy', 'cut', 'paste', 'duplicate', 'delete'] as const).map((action) => (
            <button key={action} data-testid={`menu-${action}`} className={action === 'delete' ? 'danger' : undefined}
              disabled={action === 'paste' ? clipboardCount === 0 || !menu.track : !menu.id}
              onClick={() => { onContextAction?.(action, menu); setMenu(null); }}>
              {action[0].toUpperCase() + action.slice(1)}
            </button>
          ))}
        </div>
      )}
      <span ref={drawMetric} data-testid="draw-ms" hidden />
    </div>
  );
}


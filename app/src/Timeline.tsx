// Canvas timeline. The Phase 2 benchmark proved DOM-per-cue cannot scale; this
// keeps a single canvas with binary-search culling and draws only what is visible.
//
// The canvas draws the *song being edited*. What is playing may be a different
// song, so the playhead is drawn red only when the two coincide.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { Cue, CueInstance, AudioClipDto, LaneInfo } from './api';
import { TRACKS, ITEM_DRAG_SENSITIVITY, isCueLane, laneIndexOf, rulerLabel, rulerStepFrames } from './uiFormat';
import { currentDrag, DROP_EVENT, type DropEventDetail } from './dragPayload';
export { TRACKS, laneIndexOf, rulerLabel };
import {
  HEADER_W as TW_HEADER_W, RULER_H as TW_RULER_H, ROW_H as TW_ROW_H,
  audioRect as twAudioRect, contextMenuTarget as twContextMenu, dragFrame as twDragFrame,
  onPointerDown as twPointerDown, trimFrame as twTrimFrame,
  acceptsDrop, dropTarget, cursorFor as twCursor,
  type AudioClipGeom, type DropKind,
} from './timelineInteraction';

const HEADER_W = TW_HEADER_W;
const RULER_H = TW_RULER_H;
/** Default lane height. The toolbar can stretch it at runtime. */
const ROW_H = TW_ROW_H;
/** Lane-header affordances. Both must sit inside HEADER_W to be clickable. */
const LANE_LOCK_X = 40;
const LANE_DEL_X = 58;
const LANE_LOCK_W = 17;
const LANE_DEL_W = 16;
export { CUE_DRAG_SENSITIVITY, ITEM_DRAG_SENSITIVITY } from './uiFormat';

interface Props {
  cues: Cue[];
  instances: CueInstance[];
  clips: AudioClipDto[];
  /** Recorded MIDI gestures. These are not audio clips: they live in their own
   *  table so a record lane can be drawn without pretending to be a file. */
  midi?: { id: string; lane_id: string; folder_id: string; start_frame: number;
           duration_frames: number; value_start: number; value_end: number;
           channel: number; kind: string }[];
  /** media id -> reduced peaks; absent when the decode has not finished. */
  peaks?: Record<string, [number, number][]>;
  frame: number;
  fps: number;
  /** True when the song being drawn is the one actually playing. */
  isPlayingSong?: boolean;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onSeek: (frame: number) => void;
  clipboardCount?: number;
  /** Controlled horizontal zoom, in pixels per frame. */
  pxPerFrame?: number;
  onPxPerFrame?: (v: number) => void;
  /** Controlled lane height in px. */
  rowHeight?: number;
  onTrim?: (id: string, edge: 'left' | 'right', frame: number) => void;
  onContextAction?: (action: 'copy' | 'paste' | 'cut' | 'duplicate' | 'delete') => void;
  /** Create a cue and place it at the clicked frame and lane. */
  onAddCueAt?: (frame: number, track: string) => void;
  onMoveInstance?: (id: string, frame: number, track?: string) => void;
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
  /** Lane id for each MIDI capture lane, so a capture finds its row. */
  midiLaneTracks?: Record<string, string>;
  /** Show/hide a delete + lock affordance on each lane header. */
  onRemoveLane?: (id: string) => void;
  onToggleLaneLock?: (id: string, locked: boolean) => void;
  /** Move an audio clip: same lane keeps the lane, a new lane retracks it. */
  onMoveAudio?: (id: string, frame: number, lane?: string) => void;
}

export default function Timeline({
  cues, instances, clips, midi = [], peaks = {}, frame, fps, isPlayingSong = true, selected, onSelect, onSeek,


  clipboardCount = 0, pxPerFrame: pxProp, onPxPerFrame, rowHeight: rowProp, onTrim,
  onContextAction, onAddCueAt, onMoveInstance, onDropCue, onDropAudio,
  lanes, midiLaneTracks = {}, onRemoveLane, onToggleLaneLock, onMoveAudio,
}: Props) {
  const cv = useRef<HTMLCanvasElement | null>(null);
  const [pxLocal, setPxLocal] = useState(4);
  const [scrollFrames, setScrollFrames] = useState(0);
  const [scrollY, setScrollY] = useState(0);
  const [cursor, setCursor] = useState<'default' | 'grab' | 'ew-resize' | 'text' | 'grabbing'>('default');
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
  const [size, setSize] = useState({ w: 800, h: 300 });
  const drag = useRef<{
    id: string; startX: number; track: string;
    /** Frame the item had when the press started; never mutated during the drag. */
    originFrame: number;
    /** Both cue and audio items are dragged at reduced horizontal gain. */
    kind: 'cue' | 'audio';
    /** Last frame the drag reached, committed again on release. */
    lastFrame: number;
    lastTrack?: string;
    /** True once the pointer actually moved the item. */
    moved: boolean;
  } | null>(null);
  const trim = useRef<{ id: string; edge: 'left' | 'right' } | null>(null);
  const [menu, setMenu] = useState<{
    x: number; y: number; lane: number; frame: number;
    canAddCue: boolean; hasSel: boolean;
  } | null>(null);
  // Where a drag would land, so the lane under the pointer can be highlighted and
  // the drop can be refused before the operator releases the mouse.
  const [dropHint, setDropHint] = useState<{ lane: number; frame: number; ok: boolean } | null>(null);
  const dragKind = useRef<DropKind | null>(null);
  const [drawMs, setDrawMs] = useState(0);

  const cueById = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of cues) m.set(c.id, c);
    return m;
  }, [cues]);

  // Draw order: earlier starts below later starts, so an overlapping cue with a
  // larger start sits on top, as specified.
  const ordered = useMemo(
    () => [...instances].sort((a, b) => a.start_frame - b.start_frame || a.id.localeCompare(b.id)),
    [instances]);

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

    // ruler: seconds, with a finer step when zoomed in
    ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, size.w, RULER_H);
    // Whole-second steps only: finer ticks would repeat the same HH:MM:SS label.
    const step = rulerStepFrames(fps, pxPerFrame);
    ctx.strokeStyle = '#30363d'; ctx.fillStyle = '#8b949e'; ctx.font = '10px ui-monospace';
    ctx.beginPath();
    let lx = 0;
    for (let f = Math.floor(scrollFrames / step) * step; f < f1 && lx < 400; f += step, lx++) {
      const x = Math.round(xOf(f)) + 0.5;
      if (x < HEADER_W) continue;
      ctx.moveTo(x, 0); ctx.lineTo(x, RULER_H);
      ctx.fillText(rulerLabel(f, fps), x + 3, 14);
    }
    ctx.stroke();

    tracks.forEach((t, i) => {
      const y = RULER_H + i * rowH - scrollY;
      ctx.fillStyle = i % 2 ? '#0f141b' : '#11161d';
      ctx.fillRect(0, y, size.w, rowH);
      ctx.strokeStyle = '#21262d';
      ctx.beginPath(); ctx.moveTo(0, Math.round(y + rowH) + 0.5); ctx.lineTo(size.w, Math.round(y + rowH) + 0.5); ctx.stroke();
    });

    // cue appearances
    for (const inst of ordered) {
      if (inst.start_frame > f1) break;
      const cue = cueById.get(inst.cue_id);
      if (!cue) continue;
      const lane = laneOfTrack(inst.track);
      const y = RULER_H + lane * rowH - scrollY;
      const x = xOf(inst.start_frame);
      const w = Math.max(3, inst.duration_frames * pxPerFrame);
      if (x + w < HEADER_W || x > size.w) continue;
      const isSel = selected.has(inst.id);
      // A block is muted when either gate is off: the cue's own switch ("Bật cue")
      // silences every appearance, and "Ẩn clip" silences just this one. Both are
      // drawn greyed; a hidden one is also hatched, so the two cases read apart.
      const cueOff = cue.cue_enabled === false;
      const muted = cueOff || inst.hidden === true || !inst.enabled;
      const colour = muted ? '#3a4048' : (cue.color || '#4aa3e0');
      ctx.globalAlpha = muted ? 0.55 : 0.92;
      ctx.fillStyle = colour;
      ctx.fillRect(x, y + 3, w, rowH - 6);
      // Hatching is the visual grammar for "this block exists but sends nothing".
      if (inst.hidden === true && w > 6) {
        ctx.save();
        ctx.beginPath(); ctx.rect(x, y + 3, w, rowH - 6); ctx.clip();
        ctx.strokeStyle = 'rgba(255,215,102,.5)';
        ctx.lineWidth = 1;
        for (let hx = x - rowH; hx < x + w; hx += 6) {
          ctx.beginPath(); ctx.moveTo(hx, y + rowH - 3); ctx.lineTo(hx + rowH, y + 3); ctx.stroke();
        }
        ctx.restore();
      }
      ctx.globalAlpha = 1;
      if (isSel) { ctx.strokeStyle = '#ffffff'; ctx.lineWidth = 2; ctx.strokeRect(x + 1, y + 4, Math.max(1, w - 2), rowH - 8); ctx.lineWidth = 1; }
      ctx.save();
      ctx.beginPath(); ctx.rect(x + 2, y + 2, Math.max(0, w - 4), rowH - 4); ctx.clip();
      ctx.fillStyle = muted ? '#7b787f' : '#08121c';
      ctx.font = '10px -apple-system';
      ctx.fillText(cue.name, x + 5, y + rowH / 2 + 3);
      ctx.restore();
      if (inst.mode !== 'trigger') {
        ctx.fillStyle = inst.mode === 'hold' ? '#d29922' : '#58a6ff';
        ctx.fillRect(x, y + 2, 3, rowH - 4);
      }
    }

    // audio appearances
    for (const a of clips) {
      const lane = laneOfTrack(a.track);
      const y = RULER_H + lane * rowH - scrollY;
      const x0 = xOf(a.start_frame);
      const wpx = a.duration_frames * pxPerFrame;
      if (x0 + wpx < HEADER_W || x0 > size.w) continue;
      const cy = y + rowH / 2;
      const half = (rowH - 8) / 2;
      const visX = Math.max(x0, HEADER_W);
      const visW = Math.min(x0 + wpx, size.w) - visX;
      if (visW <= 0) continue;
      const isSel = selected.has(a.id);
      ctx.fillStyle = isSel ? 'rgba(88,166,255,.28)' : 'rgba(70,240,176,.14)';
      ctx.fillRect(x0, y + 3, wpx, rowH - 6);
      ctx.strokeStyle = 'rgba(140,220,255,.85)';
      ctx.beginPath();
      // Real reduced peaks when the file has been analysed; a symmetric envelope
      // while the decode is still in flight, so the clip is never invisible.
      const pk = a.media_id ? peaks[a.media_id] : undefined;
      for (let px = 0; px < visW; px++) {
        const t = (visX - x0 + px) / Math.max(1, wpx);
        const xx = visX + px;
        if (pk && pk.length) {
          const bi = Math.min(pk.length - 1, Math.floor(t * pk.length));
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
        ctx.fillRect(x0, y + 3, 2, rowH - 6);
        ctx.fillRect(x0 + wpx - 2, y + 3, 2, rowH - 6);
      }
      ctx.fillStyle = '#8b949e';
      ctx.font = '9px -apple-system';
      ctx.fillText(a.name || a.media_id || '', Math.max(x0 + 4, HEADER_W + 4), y + 10);
    }

    // header column
    ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, HEADER_W, size.h);
    ctx.strokeStyle = '#30363d';
    ctx.beginPath(); ctx.moveTo(HEADER_W + 0.5, 0); ctx.lineTo(HEADER_W + 0.5, size.h); ctx.stroke();
    tracks.forEach((t, i) => {
      const ly = RULER_H + i * rowH + rowH / 2 + 4 - scrollY;
      const rowTop = RULER_H + i * rowH - scrollY;
      if (t.locked) {
        // A locked lane is tinted so the read-only state is visible without
        // hunting for the glyph.
        ctx.fillStyle = 'rgba(240,179,46,.10)';
        ctx.fillRect(0, rowTop, HEADER_W, rowH);
      }
      ctx.fillStyle = t.kind === 'audio' ? '#8b949e' : t.kind === 'record' ? '#c08bff' : '#7d8590';
      ctx.font = '10px ui-monospace';
      ctx.fillText(t.name, 8, ly);
      // Fixed hit boxes, matching onPointerDown: lock then delete.
      ctx.font = '9px -apple-system';
      ctx.fillStyle = t.locked ? '#f0b32e' : '#5d6470';
      ctx.fillText(t.locked ? '\u{1F512}' : '\u{1F513}', LANE_LOCK_X, ly);
      ctx.fillStyle = '#7d8590';
      ctx.fillText('\u2715', LANE_DEL_X, ly);
    });

    // Drop hint: highlight the lane the pointer is over, and refuse visibly when
    // the payload does not belong there.
    if (dropHint && dropHint.lane >= 0) {
      // The highlight must use the same transform as the lanes it sits on.
      const hy = RULER_H + dropHint.lane * rowH - scrollY;
      ctx.fillStyle = dropHint.ok ? 'rgba(255,150,58,.13)' : 'rgba(248,81,73,.15)';
      ctx.fillRect(HEADER_W, hy, size.w - HEADER_W, rowH);
      const hx = Math.round(xOf(dropHint.frame)) + 0.5;
      ctx.strokeStyle = dropHint.ok ? '#ff963a' : '#f85149';
      ctx.beginPath(); ctx.moveTo(hx, hy); ctx.lineTo(hx, hy + rowH); ctx.stroke();
    }

    // MIDI captures. Draw a block per gesture on its record lane, with a small
    // vertical stroke whose height shows the value, so a fader ramp is readable
    // at a glance without opening the MIDI tab.
    for (const m of midi) {
      const track = midiLaneTracks[m.lane_id];
      if (!track) continue;
      const lane = laneOfTrack(track);
      const y = RULER_H + lane * rowH - scrollY;
      const x = xOf(m.start_frame);
      const w = Math.max(2, m.duration_frames * pxPerFrame);
      if (x + w < HEADER_W || x > size.w) continue;
      const isSel = selected.has(m.id);
      const colour = m.kind === 'cc' ? '#f2d06f'
        : m.kind === 'pitch_bend' ? '#8f6fe0'
        : m.kind === 'program_change' ? '#57b8e8'
        : '#46f0b0';
      ctx.globalAlpha = 0.85;
      ctx.fillStyle = colour;
      ctx.fillRect(x, y + rowH * 0.28, w, rowH * 0.44);
      ctx.globalAlpha = 1;
      // The value at each end: a ramp is two heights, a note is on/off.
      const vh = (v: number) => (rowH - 8) * (Math.max(0, Math.min(127, v)) / 127);
      ctx.strokeStyle = colour;
      ctx.beginPath();
      ctx.moveTo(x, y + rowH - 4 - vh(m.value_start));
      ctx.lineTo(x + w, y + rowH - 4 - vh(m.value_end));
      ctx.stroke();
      if (isSel) {
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 2;
        ctx.strokeRect(x + 1, y + 4, Math.max(1, w - 2), rowH - 8);
        ctx.lineWidth = 1;
      }
    }

    // playhead: red when this song is the one playing, grey otherwise
    const px = xOf(frame);
    if (px > HEADER_W && px < size.w) {
      const col = isPlayingSong ? '#f85149' : '#6c6b70';
      ctx.strokeStyle = col; ctx.beginPath();
      ctx.moveTo(Math.round(px) + 0.5, 0); ctx.lineTo(Math.round(px) + 0.5, size.h); ctx.stroke();
      ctx.fillStyle = col;
      ctx.beginPath(); ctx.moveTo(px - 4, 0); ctx.lineTo(px + 4, 0); ctx.lineTo(px, 6); ctx.closePath(); ctx.fill();
    }
    setDrawMs(performance.now() - t0);

  }, [size, scrollFrames, scrollY, pxPerFrame, rowH, frame, selected, fps, xOf, ordered, cueById, clips, peaks, tracks, lanes, isPlayingSong, dropHint]);


  useEffect(() => { draw(); }, [draw]);

  // Escape must dismiss the menu, and so must a click anywhere else in the app.
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') setMenu(null); };
    // A press on the menu itself must reach the item's click handler. Closing on
    // every pointerdown unmounted the menu between pointerdown and click, so
    // right-click → Add Cue never ran.
    const onDown = (e: PointerEvent) => {
      const t = e.target as Element | null;
      if (t && t.closest('.ctxmenu')) return;
      setMenu(null);
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onDown);
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onDown);
    };
  }, [menu]);

  // The playhead deliberately does NOT scroll the view.
  //
  // Following it made the timeline jump while the operator was reading a later
  // part of the song, and fought any pan done during playback. If the playhead
  // leaves the viewport it simply goes off-screen until the operator pans back.

  /** Lane descriptor for predicates that care about kind or lock state. */
  const laneAt = (lane: number) => (lane >= 0 && lane < tracks.length ? tracks[lane] : null);

  const laneOfY = (y: number) => {
    const lane = Math.floor((y - RULER_H + scrollY) / rowH);
    return lane >= 0 && lane < tracks.length ? lane : -1;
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
      const t = dropTarget(x, y, { pxPerFrame, scrollFrames, rowH, scrollY }, trackIds);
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
      const t = dropTarget(x, y, { pxPerFrame, scrollFrames, rowH, scrollY }, trackIds);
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
  }, [pxPerFrame, scrollFrames, rowH, scrollY, tracks, onDropCue, onDropAudio]);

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
      <div className="tl-scroll">
      <canvas
        ref={cv}
        data-testid="timeline-canvas"
        /* The canvas is as tall as the lanes it draws. When the operator
           stretches the lanes past the panel, the wrapper scrolls instead of
           silently clipping the last track. */
        style={{
          width: '100%', display: 'block',
          height: `max(100%, ${RULER_H + tracks.length * rowH}px)`,
          cursor: drag.current ? 'grabbing' : 'default',
        }}
        onWheel={(e) => {
          if (e.metaKey || e.ctrlKey) {
            const fAt = fOf(e.nativeEvent.offsetX);
            const k = Math.exp(-e.deltaY * 0.0035);
            const next = Math.min(200, Math.max(0.2, pxPerFrame * k));
            setPxPerFrame(next);
            setScrollFrames(Math.max(0, fAt - (e.nativeEvent.offsetX - HEADER_W) / next));
          } else {
            // Trackpad/wheel pans both axes: horizontal gesture scrolls time,
            // vertical gesture scrolls lanes. Shift keeps the old horizontal-only
            // behaviour for a plain mouse wheel.
            e.preventDefault();
            if (e.shiftKey) {
              setScrollFrames((s) => Math.max(0, s + e.deltaY / pxPerFrame));
            } else {
              if (e.deltaX !== 0) setScrollFrames((s) => Math.max(0, s + e.deltaX / pxPerFrame));
              if (e.deltaY !== 0) setScrollY((s) => Math.max(0, s + e.deltaY));
            }
          }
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
          const v = { pxPerFrame, scrollFrames, rowH, scrollY };
          const target = twContextMenu(x, y, v, tracks);
          // Right-clicking an existing item keeps the item menu: Add Cue would
          // stack a second cue on top of it, which is never what was meant.
          const act = twPointerDown(
            x, y, audioGeoms,
            instances.map((i) => ({ id: i.id, trigger_frame: i.start_frame, duration_frames: i.duration_frames, track: i.track })),
            v, false, (c) => laneOfTrack((c as { track?: string }).track ?? 'v1'),
          );
          const onItem = act.kind === 'select' || act.kind === 'move' || act.kind === 'trim';
          setMenu({
            x: e.clientX - wr.left,
            y: e.clientY - wr.top,
            lane: target.lane,
            frame: target.frame,
            canAddCue: target.canAddCue && !onItem,
            hasSel: selected.size > 0,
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
          const t = dropTarget(x, y, { pxPerFrame, scrollFrames, rowH, scrollY }, trackIds);
          setDropHint({ lane: t.lane, frame: t.frame, ok: acceptsDrop(kind, laneAt(t.lane)) });
        }}
        onDragLeave={() => setDropHint(null)}
        onDrop={(e) => {
          e.preventDefault();
          const kind = kindOf(e);
          setDropHint(null);
          if (!kind) return;
          const { x, y } = localPoint(e);
          const t = dropTarget(x, y, { pxPerFrame, scrollFrames, rowH, scrollY }, trackIds);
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
            pan.current = { x: e.clientX, y: e.clientY, frames: scrollFrames, sy: scrollY };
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
          const v = { pxPerFrame, scrollFrames, rowH, scrollY };
          const act = twPointerDown(
            x, y, audioGeoms,
            instances.map((i) => ({ id: i.id, trigger_frame: i.start_frame, duration_frames: i.duration_frames, track: i.track })),
            v, e.metaKey || e.shiftKey,
            (c) => laneOfTrack((c as { track?: string }).track ?? 'v1'),
          );
          if (act.kind === 'seek') { onSeek(act.frame); return; }
          if (act.kind === 'clear') { onSelect(new Set()); return; }
          const additive = act.kind === 'select' || act.kind === 'trim' ? act.additive : false;
          const next = new Set(additive ? selected : []);
          next.add(act.id);
          onSelect(next);
          if (act.kind === 'trim' && onTrim) {
            trim.current = { id: act.id, edge: act.edge };
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            return;
          }
          // A locked lane is read-only: select is fine, moving is not.
          const lockedLane = (trackId: string | undefined) =>
            !!tracks.find((t) => t.id === trackId)?.locked;
          if (act.kind === 'select') {
            const inst = instances.find((i) => i.id === act.id);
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
        onPointerMove={(e) => {
          // Middle-button pan: both axes, independent of any item drag.
          const p = pan.current;
          if (p) {
            const dx = e.clientX - p.x;
            const dy = e.clientY - p.y;
            setScrollFrames(Math.max(0, p.frames - dx / pxPerFrame));
            setScrollY(Math.max(0, p.sy - dy));
            return;
          }
          // Hover feedback: the operator must see move vs trim before pressing.
          if (e.buttons === 0) {
            const x = e.nativeEvent.offsetX, y = e.nativeEvent.offsetY;
            if (x < HEADER_W) { setCursor('default'); return; }
            const v0 = { pxPerFrame, scrollFrames, rowH, scrollY };
            setCursor(twCursor(
              x, y, audioGeoms,
              instances.map((i) => ({ id: i.id, trigger_frame: i.start_frame, duration_frames: i.duration_frames, track: i.track })),
              v0, (c) => laneOfTrack((c as { track?: string }).track ?? 'v1')) as never);
            return;
          }
          if (e.button !== 0 && e.buttons !== 1) return;
          const v = { pxPerFrame, scrollFrames, rowH, scrollY };
          const t = trim.current;
          if (t && onTrim) {
            onTrim(t.id, t.edge, twTrimFrame(e.nativeEvent.offsetX, v));
            return;
          }
          const d = drag.current;
          if (!d) return;
          const rawDelta = e.nativeEvent.offsetX - d.startX;
          // Every existing item follows 30% of the pointer travel. The frame is
          // always derived from the press position: accumulating on the previous
          // move made the item accelerate and overshoot (each event re-added the
          // total pointer delta).
          const f = twDragFrame(d.originFrame, rawDelta * ITEM_DRAG_SENSITIVITY, v);
          if (f === d.lastFrame) return;
          const lane = laneOfY(e.nativeEvent.offsetY);
          const target = lane >= 0 ? tracks[lane] : null;
          const editable = (t: typeof target) => !!t && !t.locked;
          if (d.kind === 'audio') {
            // Audio stays on an audio lane; crossing lanes retracks it.
            const to = editable(target) && target!.kind === 'audio' ? target!.id : undefined;
            d.lastFrame = f;
            d.lastTrack = to ?? d.track;
            d.moved = true;
            onMoveAudio?.(d.id, f, to);
            return;
          }
          // Vertical movement across lanes changes the instance's track, and only
          // that instance's: siblings and the cue definition are untouched.
          const cueLane = editable(target) && target!.kind !== 'audio' ? target!.id : undefined;
          d.lastFrame = f;
          d.lastTrack = cueLane ?? d.track;
          d.moved = true;
          if (onMoveInstance) onMoveInstance(d.id, f, cueLane);
        }}
        onPointerUp={() => {
          // Commit the final position once more. The model was updated during the
          // drag, but a move can be refused (overlap, locked target) and then the
          // last accepted frame must still be what the document holds.
          const d = drag.current;
          if (d && d.moved) {
            if (d.kind === 'audio') onMoveAudio?.(d.id, d.lastFrame, d.lastTrack);
            else onMoveInstance?.(d.id, d.lastFrame, d.lastTrack);
          }
          drag.current = null; trim.current = null; pan.current = null; setCursor('default');
        }}
      />
      </div>

      {menu && (
        <div className="ctxmenu" style={{ left: menu.x + 8, top: menu.y + 8 }}
             data-testid="timeline-menu"
             onMouseLeave={() => setMenu(null)}>
          {/* Add Cue is offered on cue lanes only. A1 is audio and R1 accepts cues
              as well, so both are tested rather than assumed. */}
          {menu.canAddCue && menu.lane >= 0 && (
            <button data-testid="menu-add-cue"
                    onClick={() => { onAddCueAt?.(menu.frame, tracks[menu.lane].id); setMenu(null); }}>
              Add Cue
            </button>
          )}
          <button data-testid="menu-copy" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('copy'); setMenu(null); }}>Copy</button>
          <button data-testid="menu-cut" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('cut'); setMenu(null); }}>Cut</button>
          <button data-testid="menu-paste" disabled={clipboardCount === 0}
                  onClick={() => { onContextAction?.('paste'); setMenu(null); }}>Paste</button>
          <button data-testid="menu-duplicate" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('duplicate'); setMenu(null); }}>Duplicate</button>
          <button data-testid="menu-delete" disabled={!menu.hasSel} className="danger"
                  onClick={() => { onContextAction?.('delete'); setMenu(null); }}>Delete</button>
        </div>
      )}
      {drawMs > 0 && <span data-testid="draw-ms" style={{ display: 'none' }}>{drawMs.toFixed(2)}</span>}
    </div>
  );
}


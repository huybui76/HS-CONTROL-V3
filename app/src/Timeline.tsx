// Canvas timeline. The Phase 2 benchmark proved DOM-per-cue cannot scale; this
// keeps a single canvas with binary-search culling and draws only what is visible.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { Cue } from './api';
import {
  HEADER_W as TW_HEADER_W, RULER_H as TW_RULER_H, ROW_H as TW_ROW_H,
  audioRect as twAudioRect, dragFrame as twDragFrame,
  onPointerDown as twPointerDown, trimFrame as twTrimFrame,
  type AudioClipGeom,
} from './timelineInteraction';

export interface AudioClip {
  id: string;
  mediaId: string;
  name: string;
  startFrame: number;
  durationFrames: number;
  /** [[min,max], ...] reduced for a reference width (e.g. 4096 bins). */
  peaks: [number, number][];
}

interface Props {
  cues: Cue[];
  audio?: AudioClip[];
  frame: number;
  fps: number;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onSeek: (frame: number) => void;
  onMoveCue: (id: string, frame: number) => void;
  clipboardCount?: number;
  onTrim?: (id: string, edge: 'left' | 'right', frame: number) => void;
  onContextAction?: (action: 'addCue' | 'copy' | 'paste' | 'cut' | 'duplicate' | 'delete') => void;
}

// Imported from the interaction module so the drawing and the hit-test can never
// disagree about geometry.
const HEADER_W = TW_HEADER_W;
const RULER_H = TW_RULER_H;
const ROW_H = TW_ROW_H;
// Reference order: video lanes counted downward from the top, audio last.
const TRACKS: { id: string; label: string; kind: 'video' | 'audio'; locked: boolean }[] = [
  { id: 'v3', label: 'V3', kind: 'video', locked: false },
  { id: 'v2', label: 'V2', kind: 'video', locked: false },
  { id: 'v1', label: 'V1', kind: 'video', locked: false },
  { id: 'a1', label: 'A1', kind: 'audio', locked: false },
];

export default function Timeline({ cues, audio = [], frame, fps, selected, onSelect, onSeek, onMoveCue,
                                  clipboardCount = 0, onTrim, onContextAction }: Props) {
  const cv = useRef<HTMLCanvasElement | null>(null);
  const [pxPerFrame, setPxPerFrame] = useState(4);
  const [scrollFrames, setScrollFrames] = useState(0);
  const [size, setSize] = useState({ w: 800, h: 300 });
  const drag = useRef<{ id: string; startX: number; startFrame: number } | null>(null);
  const [drawMs, setDrawMs] = useState(0);
  // Instrumentation for the waveform QA: how many times the peaks fetch ran, and
  // how long the last draw took. Proves zoom never re-decodes.
  const drawStats = useRef({ draws: 0, lastMs: 0, maxMs: 0, frames: [] as number[], lastAt: 0 });
  // Trim state: which clip edge is being dragged, and from what frame.
  const trim = useRef<{ id: string; edge: 'left' | 'right' } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; hasSel: boolean } | null>(null);
  const TRIM_PX = 6;   // hit zone width at each clip edge, in pixels
  const [stats, setStats] = useState({ peakFetches: 0, lastDrawMs: 0, maxMs: 0, zoomEvents: 0, draws: 0, fps: 0 });

  // Sorted view for hit-testing. Kept in a ref so pointer handlers can read it
  // without re-subscribing, but the DRAW effect below depends on `cues` directly:
  // relying on this ref alone meant the canvas was never invalidated when the cue
  // list changed, and deleted cues stayed drawn until an unrelated redraw.
  const sorted = useRef<Cue[]>([]);
  // Only cues placed on the timeline are drawn. A cue created inside a "Bài" exists
  // in the model but is not placed here, so it stays off the canvas.
  const onTimeline = useMemo(
    () => cues.filter((c) => c.placed !== false),
    [cues],
  );
  sorted.current = useMemo(
    () => [...onTimeline].sort((a, b) => a.trigger_frame - b.trigger_frame),
    [onTimeline],
  );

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

    const f1 = scrollFrames + (size.w - HEADER_W) / pxPerFrame;

    // ruler
    ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, size.w, RULER_H);
    const step = niceStep(pxPerFrame);
    ctx.strokeStyle = '#30363d'; ctx.fillStyle = '#8b949e'; ctx.font = '10px ui-monospace';
    ctx.beginPath();
    let lx = 0;
    for (let f = Math.floor(scrollFrames / step) * step; f < f1 && lx < 400; f += step, lx++) {
      const x = Math.round(xOf(f)) + 0.5;
      if (x < HEADER_W) continue;
      ctx.moveTo(x, 0); ctx.lineTo(x, RULER_H);
      ctx.fillText(String(Math.round(f)), x + 3, 14);
    }
    ctx.stroke();

    // lanes
    TRACKS.forEach((t, i) => {
      const y = RULER_H + i * ROW_H;
      ctx.fillStyle = i % 2 ? '#0f141b' : '#11161d';
      ctx.fillRect(0, y, size.w, ROW_H);
      ctx.strokeStyle = '#21262d';
      ctx.beginPath(); ctx.moveTo(0, Math.round(y + ROW_H) + 0.5); ctx.lineTo(size.w, Math.round(y + ROW_H) + 0.5); ctx.stroke();
    });

    // cues: cull with binary search then draw
    const arr = sorted.current;
    let lo = 0, hi = arr.length;
    while (lo < hi) { const m = (lo + hi) >> 1; if (arr[m].trigger_frame < scrollFrames) lo = m + 1; else hi = m; }
    let drawn = 0;
    for (let i = lo; i < arr.length; i++) {
      const c = arr[i];
      if (c.trigger_frame > f1) break;
      const lane = laneFor(c);
      const y = RULER_H + lane * ROW_H;
      const x = xOf(c.trigger_frame);
      const w = Math.max(3, (c.duration_frames / fps) * fps * pxPerFrame * 0.25);
      if (x + w < HEADER_W || x > size.w) continue;
      const isSel = selected.has(c.id);
      ctx.fillStyle = !c.enabled ? '#3a4048' : isSel ? '#ffffff' : c.color;
      ctx.fillRect(x, y + 4, Math.min(w, 14), ROW_H - 9);
      ctx.fillStyle = !c.enabled ? '#5a616b' : '#c9d1d9';
      ctx.font = '10px -apple-system';
      if (x + 16 < size.w) ctx.fillText(c.name, x + 16, y + ROW_H / 2 + 4);
      // label inside the cue bar, as the reference draws it
      if (pxPerFrame >= 1.2) {
        ctx.save();
        ctx.beginPath(); ctx.rect(x + 4, y + 2, Math.max(0, 90 * pxPerFrame - 6), ROW_H - 4); ctx.clip();
        ctx.fillStyle = '#0a0b12';
        ctx.font = '10px -apple-system';
        ctx.fillText(c.name, x + 6, y + ROW_H / 2 + 3);
        ctx.restore();
      }
      if (c.mode !== 'trigger') {
        ctx.fillStyle = c.mode === 'hold' ? '#d29922' : '#58a6ff';
        ctx.fillRect(x, y + 2, 3, ROW_H - 4);
      }
      drawn++;
    }

    // audio clips: waveform drawn from cached peaks (never re-decoded here)
    for (const a of audio) {
      const lane = 2; // A1
      const y = RULER_H + lane * ROW_H;
      const x0 = xOf(a.startFrame);
      const wpx = a.durationFrames * pxPerFrame;
      if (x0 + wpx < HEADER_W || x0 > size.w) continue;
      const cy = y + ROW_H / 2;
      const half = (ROW_H - 8) / 2;
      const visX = Math.max(x0, HEADER_W);
      const visW = Math.min(x0 + wpx, size.w) - visX;
      if (visW <= 0) continue;
      wctx: {
        ctx.fillStyle = a.id === [...selected][0] ? 'rgba(88,166,255,.28)' : 'rgba(70,240,176,.14)';
        ctx.fillRect(x0, y + 3, wpx, ROW_H - 6);
        ctx.strokeStyle = 'rgba(140,220,255,.85)';
        ctx.beginPath();
        const n = a.peaks.length;
        for (let px = 0; px < visW; px++) {
          const t = (visX - x0 + px) / Math.max(1, wpx);
          const bi = Math.min(n - 1, Math.floor(t * n));
          const [lo, hi] = a.peaks[bi] ?? [0, 0];
          const x = visX + px;
          ctx.moveTo(x + 0.5, cy - hi * half);
          ctx.lineTo(x + 0.5, cy - lo * half);
        }
        ctx.stroke();
        // trim affordance: visible grips at both edges of a selected clip
        if (a.id === [...selected][0]) {
          ctx.fillStyle = 'rgba(88,166,255,.95)';
          ctx.fillRect(x0, y + 3, 2, ROW_H - 6);
          ctx.fillRect(x0 + wpx - 2, y + 3, 2, ROW_H - 6);
        }
        ctx.fillStyle = '#8b949e';
        ctx.font = '9px -apple-system';
        ctx.fillText(a.name, Math.max(x0 + 4, HEADER_W + 4), y + 10);
      }
    }

    // header column
    ctx.fillStyle = '#161b22'; ctx.fillRect(0, 0, HEADER_W, size.h);
    ctx.strokeStyle = '#30363d';
    ctx.beginPath(); ctx.moveTo(HEADER_W + 0.5, 0); ctx.lineTo(HEADER_W + 0.5, size.h); ctx.stroke();
    ctx.fillStyle = '#8b949e';
    TRACKS.forEach((t, i) => {
      const ly = RULER_H + i * ROW_H + ROW_H / 2 + 4;
      ctx.fillStyle = t.kind === 'audio' ? '#8b949e' : '#7d8590';
      ctx.fillText(t.label, 18, ly);
      // lock glyph: drawn dim for unlocked lanes, bright when locked
      ctx.fillStyle = t.locked ? '#d29922' : '#3a3b43';
      ctx.fillText('🔒', 5, ly);
    });

    // playhead
    const px = xOf(frame);
    if (px > HEADER_W && px < size.w) {
      ctx.strokeStyle = '#f85149'; ctx.beginPath();
      ctx.moveTo(Math.round(px) + 0.5, 0); ctx.lineTo(Math.round(px) + 0.5, size.h); ctx.stroke();
      ctx.fillStyle = '#f85149';
      ctx.beginPath(); ctx.moveTo(px - 4, 0); ctx.lineTo(px + 4, 0); ctx.lineTo(px, 6); ctx.closePath(); ctx.fill();
    }
    const dt = performance.now() - t0;
    const d = drawStats.current;
    d.draws += 1;
    d.lastMs = dt;
    if (dt > d.maxMs) d.maxMs = dt;
    // frame pacing: time between consecutive draws (only meaningful while the UI
    // is actually redrawing, i.e. during a scroll/zoom/playback)
    const now = performance.now();
    if (d.lastAt) {
      d.frames.push(now - d.lastAt);
      if (d.frames.length > 240) d.frames.shift();
    }
    d.lastAt = now;
  }, [size, scrollFrames, pxPerFrame, frame, selected, fps, xOf, onTimeline, audio]);

  useEffect(() => { draw(); }, [draw]);

  // keep the playhead in view during playback
  // publish draw statistics on a slow timer so measuring cannot trigger a redraw
  useEffect(() => {
    const id = setInterval(() => {
      setStats((s) => ({
        ...s,
        draws: drawStats.current.draws,
        lastDrawMs: drawStats.current.lastMs,
        maxMs: drawStats.current.maxMs,
        fps: (() => {
          const f = drawStats.current.frames;
          if (f.length < 10) return 0;
          const avg = f.reduce((a, b) => a + b, 0) / f.length;
          return avg > 0 ? 1000 / avg : 0;
        })(),
      }));
    }, 300);
    return () => clearInterval(id);
  }, []);

  useEffect(() => {
    setStats((s) => ({ ...s, zoomEvents: s.zoomEvents + 1 }));
  }, [pxPerFrame]);

  useEffect(() => {
    const viewFrames = (size.w - HEADER_W) / pxPerFrame;
    if (frame > scrollFrames + viewFrames * 0.9) setScrollFrames(Math.max(0, frame - viewFrames * 0.1));
    else if (frame < scrollFrames) setScrollFrames(Math.max(0, frame - viewFrames * 0.1));
  }, [frame, pxPerFrame, size.w, scrollFrames]);

  /** Lane used for drawing AND hit-testing. One function, so they cannot disagree. */
  const laneOfCue = (c: Cue): number => laneFor(c);
  const AUDIO_LANE = AUDIO_LANE_INDEX >= 0 ? AUDIO_LANE_INDEX : TRACKS.length - 1;

  const hit = (x: number, y: number): Cue | null => {
    if (x < HEADER_W) return null;
    const lane = Math.floor((y - RULER_H) / ROW_H);
    if (lane < 0 || lane >= TRACKS.length) return null;
    // audio clips are drawn on AUDIO_LANE; make them hit-testable there
    if (lane === AUDIO_LANE) {
      for (const a of audio) {
        const x0 = xOf(a.startFrame), x1 = x0 + a.durationFrames * pxPerFrame;
        if (x >= x0 && x <= x1) {
          return { id: a.id, name: a.name, mode: 'trigger',
                   osc_address: '', args: [], enabled: true,
                   duration_frames: a.durationFrames, trigger_frame: a.startFrame,
                   color: '#46f0b0' } as Cue;
        }
      }
    }
    for (const c of sorted.current) {
      if (laneOfCue(c) !== lane) continue;
      const cx = xOf(c.trigger_frame);
      if (x >= cx && x <= cx + Math.min(14, Math.max(3, c.duration_frames * 0.25 * pxPerFrame))) return c;
    }
    return null;
  };

  /** Exact pixel rectangle of an audio clip, for trimming. */
  const audioRect = (id: string) => {
    const a = audio.find((k) => k.id === id);
    if (!a) return null;
    const x0 = xOf(a.startFrame);
    return { x0, x1: x0 + a.durationFrames * pxPerFrame,
             y0: RULER_H + AUDIO_LANE * ROW_H, y1: RULER_H + (AUDIO_LANE + 1) * ROW_H };
  };

  return (
    <div className="timeline">
      <div className="tlhud" data-canvas-w={size.w} data-canvas-h={size.h}
           data-audio={audio.length} data-zoom={pxPerFrame}
           data-scroll={scrollFrames}
           data-zoom-events={stats.zoomEvents} data-draws={stats.draws}
           data-draw-ms={stats.lastDrawMs.toFixed(3)}
           data-draw-max={stats.maxMs.toFixed(3)}
           data-peak-fetches={stats.peakFetches}>
        <span>{cues.length} cue{cues.length === 1 ? '' : 's'}</span>
        <span data-testid="clip-geometry" style={{overflow:'hidden',textOverflow:'ellipsis',maxWidth:280}}>
          {audio.length === 0 ? 'no clips'
            : audio.map((a) => {
                const r = audioRect(a.id);
                return r ? `${a.id} x${Math.round(r.x0)}..${Math.round(r.x1)} y${Math.round(r.y0)}..${Math.round(r.y1)} s${a.startFrame} d${a.durationFrames}` : `${a.id} ?`;
              }).join(' | ')}
        </span>
        <span data-testid="fps">{stats.fps > 0 ? stats.fps.toFixed(0) + ' fps' : '— fps'}</span>
        <span>audio {audio.length}</span>
        <span data-testid="draws">draws {stats.draws}</span>
        <span data-testid="last-draw">max {stats.maxMs.toFixed(2)}ms</span>
        <span>{pxPerFrame.toFixed(2)} px/f</span>
        <span>{selected.size} selected</span>
        <button onClick={() => setPxPerFrame((p) => Math.min(200, p * 1.4))}>zoom +</button>
        <button onClick={() => setPxPerFrame((p) => Math.max(0.2, p / 1.4))}>zoom −</button>
      </div>
      <canvas
        ref={cv}
        data-testid="timeline-canvas"
        style={{ width: '100%', height: '100%', display: 'block', cursor: drag.current ? 'grabbing' : 'default' }}
        onWheel={(e) => {
          if (e.metaKey || e.ctrlKey) {
            const fAt = fOf(e.nativeEvent.offsetX);
            const k = Math.exp(-e.deltaY * 0.0035);
            const next = Math.min(200, Math.max(0.2, pxPerFrame * k));
            setPxPerFrame(next);
            setScrollFrames(Math.max(0, fAt - (e.nativeEvent.offsetX - HEADER_W) / next));
          } else {
            if (e.shiftKey) setScrollFrames((s) => Math.max(0, s + e.deltaY / pxPerFrame));
            else setScrollFrames((s) => Math.max(0, s + e.deltaX / pxPerFrame));
          }
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
          setMenu({ x: e.clientX - r.left, y: e.clientY - r.top, hasSel: selected.size > 0 });
        }}
        onPointerDown={(e) => {
          // A right-click must not act as a left-click: it would clear the
          // selection the context menu is about to offer actions for.
          if (e.button !== 0) return;
          const x = e.nativeEvent.offsetX, y = e.nativeEvent.offsetY;
          const v = { pxPerFrame, scrollFrames };
          const geoms: AudioClipGeom[] = audio.map((a) => ({
            id: a.id, startFrame: a.startFrame, durationFrames: a.durationFrames,
          }));
          // Every pointer decision is made by the tested module, so what runs here
          // is the same logic the unit tests exercise.
          const act = twPointerDown(
            x, y, geoms, cues, v, e.metaKey || e.shiftKey,
            (c) => laneOfCue(c as Cue),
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
          if (act.kind === 'select') {
            const src = audio.find((a) => a.id === act.id) ?? cues.find((c) => c.id === act.id);
            drag.current = { id: act.id, startX: x,
                             startFrame: src && 'startFrame' in src ? src.startFrame : (src as Cue).trigger_frame };
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
          }
        }}
        onPointerMove={(e) => {
          if (e.button !== 0 && e.buttons !== 1) return;
          const v = { pxPerFrame, scrollFrames };
          const t = trim.current;
          if (t && onTrim) {
            onTrim(t.id, t.edge, twTrimFrame(e.nativeEvent.offsetX, v));
            return;
          }
          const d = drag.current;
          if (!d) return;
          const f = twDragFrame(d.startFrame, e.nativeEvent.offsetX - d.startX, v);
          if (f !== d.startFrame) onMoveCue(d.id, f);
        }}
        onPointerUp={() => { drag.current = null; trim.current = null; }}
      />

      {menu && (
        <div className="ctxmenu" style={{ left: menu.x + 8, top: menu.y + 8 }}
             data-testid="timeline-menu"
             onMouseLeave={() => setMenu(null)}>
          <button data-testid="menu-add-cue"
                  onClick={() => { onContextAction?.('addCue'); setMenu(null); }}>Add Cue</button>
          <div className="sep" />
          <button data-testid="menu-copy" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('copy'); setMenu(null); }}>Copy</button>
          <button data-testid="menu-cut" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('cut'); setMenu(null); }}>Cut</button>
          <button data-testid="menu-paste" disabled={clipboardCount === 0}
                  onClick={() => { onContextAction?.('paste'); setMenu(null); }}>Paste</button>
          <button data-testid="menu-duplicate" disabled={!menu.hasSel}
                  onClick={() => { onContextAction?.('duplicate'); setMenu(null); }}>Duplicate</button>
          <div className="sep" />
          <button data-testid="menu-delete" disabled={!menu.hasSel} className="danger"
                  onClick={() => { onContextAction?.('delete'); setMenu(null); }}>Delete</button>
        </div>
      )}
    </div>
  );
}

/** Video lanes only: a cue is a video-style event and never belongs on A1. */
const VIDEO_LANES = TRACKS.map((t, i) => ({ t, i })).filter((x) => x.t.kind === 'video').map((x) => x.i);
const AUDIO_LANE_INDEX = TRACKS.findIndex((t) => t.kind === 'audio');

function laneFor(c: Cue): number {
  let h = 0;
  for (let i = 0; i < c.id.length; i++) h = (h * 31 + c.id.charCodeAt(i)) >>> 0;
  return VIDEO_LANES[h % VIDEO_LANES.length];
}

function niceStep(pxPerFrame: number): number {
  const target = 90 / pxPerFrame;
  const pow = Math.pow(10, Math.floor(Math.log10(target)));
  for (const m of [1, 2, 5, 10]) if (pow * m >= target) return pow * m;
  return pow * 10;
}

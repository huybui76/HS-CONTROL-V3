import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, type AudioClipDto, type Cue, type CueInstance, type LaneInfo, type LtcStatus, type Snapshot } from './api';
import { peakBinForClip, viewedFrame } from './uiFormat';
import { describeOscTarget } from './oscTarget';
import { NO_NEXT_CUE, clampScrollFrames, followScroll, miniWindowFrames, tcOf, visibleFramesFor } from './miniTimecode';
import { labelStepSeconds, minorEvery } from './rulerStep';
import { pressWithFlash } from './pressFlash';

// The show-operation window.
//
// This is a *second view* onto the single core engine — it never owns time and
// never starts its own playback. Everything it shows comes from the same
// snapshot the main window reads, so the two can never disagree.
//
// Layout follows the reference: three timecode cards, an LTC/audio strip, the
// transport, the Bài buttons and a working timeline. Every size is expressed in
// `em` of a `--u` unit computed from the window width, so stretching the window
// scales the text and the blocks together instead of only adding empty space.

/** Frames of timeline the mini shows when the operator picks a span. */
const SPANS = [0, 30, 60, 120, 180] as const;
type Span = (typeof SPANS)[number];

const FPS_FALLBACK = 30;

export default function Mini() {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [ltc, setLtc] = useState<LtcStatus | null>(null);
  const [pinned, setPinned] = useState(false);
  const [err, setErr] = useState('');
  const [span, setSpan] = useState<Span>(0);
  const [spanMenu, setSpanMenu] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [unit, setUnit] = useState(1);
  const [dragging, setDragging] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const pullSeq = useRef(0);

  const pull = useCallback(async () => {
    if (!api.isTauri) return;
    const seq = ++pullSeq.current;
    try {
      const [nextSnap, nextLtc] = await Promise.all([api.snapshot(), api.ltcStatus()]);
      if (seq !== pullSeq.current) return;
      setSnap(nextSnap);
      setLtc(nextLtc);
      setErr('');
    } catch (e) {
      if (seq === pullSeq.current) setErr(String(e));
    }
  }, []);

  useEffect(() => {
    void pull();
    const id = setInterval(() => void pull(), 33);
    return () => clearInterval(id);
  }, [pull]);

  /**
   * One scale unit from the window width.
   *
   * The mini is resizable and the operator sets its size to taste; scaling from a
   * single unit keeps the layout proportional (text, buttons, lane height and cue
   * blocks all grow together) instead of leaving a tiny UI in a big window.
   */
  useEffect(() => {
    const el = rootRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    let last = 0;
    const ro = new ResizeObserver(() => {
      const w = el.clientWidth;
      if (Math.abs(w - last) < 2) return;
      last = w;
      setUnit(Math.min(1.55, Math.max(0.8, w / 1000)));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const act = async (fn: () => Promise<unknown>) => {
    try { await fn(); setErr(''); await pull(); }
    catch (e) { setErr(String(e)); }
  };

  const fps = snap?.rate ? Number.parseFloat(snap.rate) || FPS_FALLBACK : FPS_FALLBACK;
  const clockFrame = snap?.frame ?? 0;
  const playing = snap?.state === 'playing';
  const paused = snap?.state === 'paused';
  const live = (snap?.transport_mode ?? 'safe') === 'live';

  // The mini shares the single core `active_folder` selection and `playing_song`
  // state with the main window. When viewing a song that is not the one playing,
  // its timeline and playhead stay at its own remembered position.
  const playingSong = snap?.playing_song ?? null;
  const song = snap?.active_folder ?? snap?.folders?.[0]?.id ?? null;
  const viewFrame = song ? viewedFrame(clockFrame, song, playingSong, snap?.playhead) : 0;
  const [scrubFrame, setScrubFrame] = useState<number | null>(null);
  const displayFrame = scrubFrame ?? viewFrame;
  const otherPlaying = Boolean(playingSong && song && playingSong !== song);
  const playingSongName = (snap?.folders ?? []).find((f) => f.id === playingSong)?.name ?? playingSong ?? '';

  const selectSong = (id: string) => {
    if (id === song) return;
    setSelected(new Set());
    void act(() => api.selectFolder(id));
  };

  const doPlay = () => act(async () => {
    try { await api.audioStart(null); } catch { /* audio device may be unavailable */ }
    await api.play();
  });

  const cues = useMemo(() => snap?.cues ?? [], [snap]);
  const cueById = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of cues) m.set(c.id, c);
    return m;
  }, [cues]);

  const instances = snap?.instances ?? [];
  const mine = useMemo(
    () => instances.filter((i) => !song || i.folder_id === song),
    [instances, song]);

  const nameOf = (cueId: string) => cueById.get(cueId)?.name ?? '—';
  const colourOf = (inst: CueInstance) =>
    inst.color || cueById.get(inst.cue_id)?.color || '#53b9dd';

  /** The next appearance that has not started yet. */
  const next = useMemo(
    () => mine.filter((i) => i.enabled && i.start_frame > displayFrame)
               .sort((a, b) => a.start_frame - b.start_frame)[0] ?? null,
    [mine, displayFrame]);

  /** Remaining show time, measured exactly the way the main window does. */
  const remaining = useMemo(() => {
    const last = mine.filter((i) => i.enabled)
      .reduce((m, i) => Math.max(m, i.start_frame + i.duration_frames), 0);
    return Math.max(0, last - displayFrame);
  }, [mine, displayFrame]);

  const lanes: LaneInfo[] = useMemo(() => {
    const f = (snap?.folders ?? []).find((x) => x.id === song);
    return f?.tracks ?? [];
  }, [snap, song]);

  const songName = (snap?.folders ?? []).find((f) => f.id === song)?.name ?? 'Chính';

  /**
   * Music on the song's lanes.
   *
   * The mini is its own Tauri window, so it cannot borrow the main window's peak
   * cache: it asks the engine for reduced peaks itself, once per media file.
   */
  const clips = useMemo(
    () => (snap?.clips ?? []).filter(
      // A clip with no folder belongs to the active song, exactly as the main
      // window resolves it; otherwise a freshly imported file never appears here.
      (c) => (!song || (c.folder_id ?? song) === song) && lanes.some((l) => l.id === c.track)),
    [snap, song, lanes]);
  const [peaks, setPeaks] = useState<Record<string, [number, number][]>>({});
  const peakAsked = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!api.isTauri) return;
    for (const c of clips) {
      const mid = c.media_id;
      if (!mid || peakAsked.current.has(mid)) continue;
      peakAsked.current.add(mid);
      api.waveform(mid, 1024)
        .then((p) => { if (p && p.length) setPeaks((m) => ({ ...m, [mid]: p })); })
        .catch(() => { peakAsked.current.delete(mid); });
    }
  }, [clips]);

  // ---- timeline geometry ----------------------------------------------------

  const [boardW, setBoardW] = useState(600);
  const boardRef = useRef<HTMLDivElement | null>(null);
  const laneRefs = useRef<(HTMLDivElement | null)[]>([]);
  const rulerRef = useRef<HTMLDivElement | null>(null);
  /** Measured heights, so the playhead can stop exactly at the last lane. */
  const [rulerH, setRulerH] = useState(0);
  const [lanesH, setLanesH] = useState(0);
  useEffect(() => {
    const el = boardRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      setBoardW(el.clientWidth);
      // Re-measure the vertical extent too: the lanes stretch with the window.
      setRulerH(rulerRef.current?.offsetHeight ?? 0);
      setLanesH(laneRefs.current.reduce((a, r) => a + (r?.offsetHeight ?? 0), 0));
    });
    ro.observe(el);
    setBoardW(el.clientWidth);
    setRulerH(rulerRef.current?.offsetHeight ?? 0);
    setLanesH(laneRefs.current.reduce((a, r) => a + (r?.offsetHeight ?? 0), 0));
    return () => ro.disconnect();
  }, [lanes.length]);

  const headerW = 60 * unit;

  /**
   * What the window shows, and where it starts.
   *
   * "Cả bài" fits everything (music included) and never scrolls. A span in seconds
   * is a fixed window: when the song is longer, the board pans inside it, which is
   * what lets the mini follow a whole show instead of squeezing the song flat.
   */
  const clipEnd = clips.reduce((m, c) => Math.max(m, c.start_frame + c.duration_frames), 0);
  // The song's real extent: cue appearances and music, never the span itself.
  const contentFrames = Math.max(visibleFramesFor(0, fps, mine), clipEnd);
  // A span longer than the song shows the song, not a mostly empty window.
  const { frames: windowFrames, maxScroll: maxScrollF } = miniWindowFrames(span, fps, contentFrames);
  const [scrollRaw, setScrollF] = useState(0);
  const scrollF = clampScrollFrames(scrollRaw, maxScrollF);
  const pxPerFrame = Math.max(0.01, (boardW - headerW) / windowFrames);

  const laneIndexOf = (track: string) => lanes.findIndex((l) => l.id === track);

  /**
   * Ruler labels and grid lines.
   *
   * The step grows with the span so a 60-second song does not print a label every
   * two seconds on top of the previous one, and the grid is one line per label plus
   * a single subdivision — the dense graph paper made the runway hard to read.
   */
  const spanSeconds = windowFrames / Math.max(1, fps);
  const scrollSeconds = scrollF / Math.max(1, fps);
  const labelStep = labelStepSeconds(Math.max(1, boardW - headerW), spanSeconds);
  const rulerLabels = useMemo(() => {
    const out: number[] = [];
    const from = Math.ceil(scrollSeconds / labelStep) * labelStep;
    for (let s = from; s <= scrollSeconds + spanSeconds + 1e-6; s += labelStep) out.push(s);
    return out;
  }, [scrollSeconds, spanSeconds, labelStep]);
  const gridLines = useMemo(() => {
    const stride = Math.max(1, labelStep * minorEvery(labelStep));
    const from = Math.ceil(scrollSeconds / stride) * stride;
    const out: number[] = [];
    for (let s = from; s <= scrollSeconds + spanSeconds + 1e-6; s += stride) out.push(s);
    return out;
  }, [scrollSeconds, spanSeconds, labelStep]);

  /**
   * Follow the playhead inside the window.
   *
   * It only moves when the playhead would leave the comfortable band, so a manual
   * pan while paused is never yanked back. "Cả bài" does not scroll at all.
   */
  useEffect(() => {
    if (span === 0) {
      setScrollF((s) => (s === 0 ? s : 0));
      return;
    }
    if (drag.current || phDrag.current) return;
    setScrollF((s) => followScroll(s, displayFrame, windowFrames, maxScrollF));
  }, [displayFrame, windowFrames, maxScrollF, span]);

  /** Picking a new span re-centres the window on the playhead once. */
  const spanRef = useRef(span);
  useEffect(() => {
    if (spanRef.current === span) return;
    spanRef.current = span;
    if (span === 0) { setScrollF(0); return; }
    setScrollF(clampScrollFrames(Math.round(displayFrame - windowFrames * 0.3), maxScrollF));
  }, [span, displayFrame, windowFrames, maxScrollF]);

  /** Switching songs resets block selection and aligns scroll to that song's playhead. */
  const songRef = useRef<string | null>(null);
  useEffect(() => {
    if (songRef.current === song) return;
    songRef.current = song;
    setSelected(new Set());
    setScrubFrame(null);
    if (span === 0) { setScrollF(0); return; }
    setScrollF(clampScrollFrames(Math.round(viewFrame - windowFrames * 0.3), maxScrollF));
  }, [song, span, viewFrame, windowFrames, maxScrollF]);

  /**
   * Which lane a pointer is over.
   *
   * Measured from the rows themselves rather than from index arithmetic: the lanes
   * share the board's height, so their height depends on the window and cannot be
   * computed from the scale unit alone.
   */
  const laneAt = (clientY: number): number => {
    const rows = laneRefs.current;
    for (let i = 0; i < rows.length; i++) {
      const r = rows[i]?.getBoundingClientRect();
      if (r && clientY >= r.top && clientY < r.bottom) return i;
    }
    return -1;
  };

  // ---- cue drag: snapped to whole seconds -----------------------------------
  //
  // Snapping to a second (not a frame) is what makes the mini usable for "move
  // this cue to the next beat" without a zoomed timeline to aim at.
  const drag = useRef<{
    id: string; x0: number; y0: number; frame0: number; lane0: number; track: string;
  } | null>(null);

  const onPointerDown = (e: React.PointerEvent, inst: CueInstance) => {
    const locked = lanes[laneIndexOf(inst.track)]?.locked;
    setSelected((s) => {
      const n = new Set(e.shiftKey ? s : []);
      if (n.has(inst.id) && e.shiftKey) n.delete(inst.id);
      else n.add(inst.id);
      return n;
    });
    if (locked) return;
    drag.current = {
      id: inst.id,
      x0: e.clientX,
      y0: e.clientY,
      frame0: inst.start_frame,
      lane0: laneIndexOf(inst.track),
      track: inst.track,
    };
    setDragging(inst.id);
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
  };

  const onPointerMove = (e: React.PointerEvent) => {
    const d = drag.current;
    if (!d) return;
    // Frame-exact, like the main timeline: the mini shows seconds on its ruler, but
    // a cue still has to land on the frame the operator aimed at.
    const snapped = Math.max(0, Math.round(d.frame0 + (e.clientX - d.x0) / pxPerFrame));
    // Vertical movement retargets the lane; audio lanes never accept a cue.
    const over = laneAt(e.clientY);
    const targetLane = over >= 0 && lanes[over] && lanes[over].kind !== 'audio'
      ? lanes[over] : null;
    const nextTrack = targetLane && !targetLane.locked ? targetLane.id : d.track;
    if (snapped === d.frame0 && nextTrack === d.track) return;
    d.frame0 = snapped;
    d.x0 = e.clientX;
    d.track = nextTrack;
    void act(() => api.moveInstance(d.id, snapped, nextTrack));
  };

  const endDrag = () => {
    drag.current = null;
    setDragging(null);
  };

  // ---- ruler seek & playhead scrub -----------------------------------------
  //
  // Matches the main timeline's rule: clicking/dragging on the ruler seeks, and
  // hovering or dragging the playhead shows `ew-resize` and scrubs horizontally.
  // Over the lanes, a cue block keeps priority over the 1 px playhead line; the
  // playhead head in the ruler always grabs.
  const phDrag = useRef(false);
  const [phHover, setPhHover] = useState(false);
  const [phScrubbing, setPhScrubbing] = useState(false);
  const lastSeekSent = useRef<number | null>(null);

  const frameFromClientX = (clientX: number): number => {
    const el = boardRef.current;
    if (!el) return 0;
    const rect = el.getBoundingClientRect();
    const x = Math.max(0, clientX - rect.left - headerW);
    return Math.max(0, Math.round(scrollF + x / pxPerFrame));
  };

  const sendSeek = (target: number) => {
    setScrubFrame(target);
    if (lastSeekSent.current === target) return;
    lastSeekSent.current = target;
    void api.seek(target).catch((e) => setErr(String(e)));
  };

  const isOnPlayhead = (e: React.PointerEvent): boolean => {
    const el = boardRef.current;
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    if (x < headerW) return false;
    const phX = headerW + (displayFrame - scrollF) * pxPerFrame;
    const effRulerH = rulerH || (rulerRef.current?.offsetHeight ?? 22);
    if (y >= 0 && y <= effRulerH + 6 && Math.abs(x - phX) <= 7) return true;
    if ((e.target as HTMLElement).closest('.m2-blk')) return false;
    const effLanesH = lanesH || laneRefs.current.reduce((a, r) => a + (r?.offsetHeight ?? 0), 0);
    return y > effRulerH && y <= effRulerH + effLanesH && Math.abs(x - phX) <= 6;
  };

  const isOnRulerTrack = (e: React.PointerEvent): boolean => {
    const el = boardRef.current;
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const effRulerH = rulerH || (rulerRef.current?.offsetHeight ?? 22);
    return x >= headerW && y >= 0 && y <= effRulerH;
  };

  const onBoardPointerDown = (e: React.PointerEvent) => {
    if (e.button !== 0 || drag.current) return;
    if (!isOnRulerTrack(e) && !isOnPlayhead(e)) return;
    e.preventDefault();
    phDrag.current = true;
    setPhScrubbing(true);
    setPhHover(true);
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    sendSeek(frameFromClientX(e.clientX));
  };

  const onBoardPointerMove = (e: React.PointerEvent) => {
    if (phDrag.current) {
      sendSeek(frameFromClientX(e.clientX));
      return;
    }
    if (e.buttons === 0 && !drag.current) {
      setPhHover(isOnPlayhead(e));
    }
  };

  const endPhDrag = () => {
    if (!phDrag.current) return;
    phDrag.current = false;
    setPhScrubbing(false);
    setPhHover(false);
    const finalFrame = lastSeekSent.current;
    lastSeekSent.current = null;
    setScrubFrame(null);
    if (finalFrame !== null) {
      void act(() => api.seek(finalFrame));
    }
  };

  // ---- clipboard on the selection ------------------------------------------
  const ids = [...selected];
  const clipIds = ids.filter((id) => (snap?.clips ?? []).some((c) => c.id === id));
  const instIds = ids.filter((id) => instances.some((i) => i.id === id));

  const doCopy = () => act(() => api.clipsCopy(ids));
  const doCut = () => act(async () => {
    await api.clipsCut(ids);
    setSelected(new Set());
  });
  const doDup = () => act(async () => {
    const made = await api.clipsDuplicate(ids);
    setSelected(new Set(made));
  });
  const doDelete = () => act(async () => {
    if (clipIds.length) await api.clipsDelete(clipIds);
    for (const id of instIds) await api.removeInstance(id);
    setSelected(new Set());
  });

  // ---- render --------------------------------------------------------------

  const tc = snap?.timecode ?? '00:00:00:00';

  return (
    <div
      className="mini"
      data-testid="mini-root"
      ref={rootRef}
      style={{ '--u': unit } as React.CSSProperties}
      onClick={() => setSpanMenu(false)}
    >
      {/* Row 1 — three timecode cards */}
      <div className="m2-tcrow">
        <div className={`m2-card now${otherPlaying ? ' other' : ''}`}>
          <span className="lbl">
            HIỆN TẠI
            {otherPlaying && (
              <span className="m2-now-tag" data-testid="mini-playing-other">
                · {paused ? 'TẠM DỪNG' : 'ĐANG PHÁT'}: {playingSongName}
              </span>
            )}
          </span>
          <span className="big" data-testid="mini-tc">{tc}</span>
        </div>
        <div className="m2-card next">
          <span className="lbl">CUE TIẾP THEO</span>
          <span className="big">
            <span data-testid="mini-next-eta">
              {next ? tcOf(Math.max(0, next.start_frame - displayFrame), fps) : NO_NEXT_CUE}
            </span>
            <span className="nm" data-testid="mini-next-name" title={next ? nameOf(next.cue_id) : undefined}>
              {next ? nameOf(next.cue_id) : 'không còn cue nào'}
            </span>
          </span>
        </div>
        <div className="m2-card rem">
          <span className="lbl">CÒN LẠI</span>
          <span className="big" data-testid="mini-remain">{tcOf(remaining, fps)}</span>
        </div>
      </div>

      {/* Row 2 — LTC, audio, transport, mode, pin */}
      <div className="m2-row2">
        <div className="m2-ltc">
          <span className="lbl">NGÕ VÀO LTC</span>
          <span className={`v ${ltc?.live ? 'on' : ''}`} data-testid="mini-ltc-state">
            <i />{ltc?.live ? 'LIVE' : ltc?.running ? 'ĐANG NGHE' : 'LTC TẮT'}
          </span>
        </div>

        <div className="m2-audio" data-testid="mini-ltc-wave">
          <span className="lbl">{ltc?.live ? 'CÓ TÍN HIỆU' : 'KHÔNG TÍN HIỆU'}</span>
          <LtcWave live={!!ltc?.live} level={ltc?.peak ?? 0} unit={unit} />
        </div>

        <div className="m2-tp">
          <button className="home" title="Về đầu" data-testid="mini-home"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'home', () => { void act(() => api.seek(0)); })}>⏮</button>
          <button className={`play ${playing ? 'on' : ''}`} title="Phát" data-testid="mini-play"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'play', () => { void doPlay(); })}>▶</button>
          <button className={`pause ${paused ? 'on' : ''}`} title="Tạm dừng" data-testid="mini-pause"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'pause', () => { void act(() => api.pause()); })}>❚❚</button>
          <button className="stop" title="Dừng" data-testid="mini-stop"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'stop', () => { void act(() => api.stop()); })}>■</button>
        </div>

        <div className={`m2-state ${live ? '' : 'safe'}`} data-testid="mini-mode"
             title="Bấm để đổi LIVE / SAFE"
             onClick={() => act(() => api.setMode(live ? 'safe' : 'live'))}>
          {live ? 'LIVE' : 'SAFE'}
        </div>

        <button className={`m2-pin ${pinned ? 'on' : ''}`} data-testid="mini-pin"
                title={pinned ? 'Đang ghim' : 'Ghim cửa sổ'}
                onClick={async () => {
                  const v = !pinned;
                  setPinned(v);
                  if (api.isTauri) await api.miniSetPinned(v);
                }}>📌</button>
      </div>

      {/* Row 3 — Bài buttons (two rows, scrolls) + tools */}
      <div className="m2-row3">
        <div className="m2-songs" data-testid="mini-songs">
          {(snap?.folders ?? []).map((f) => {
            const isSel = f.id === song;
            const isPlaying = f.id === playingSong && playing;
            const isPaused = f.id === playingSong && paused;
            return (
              <span key={f.id}
                    className={
                      'm2-song'
                      + (isSel ? ' sel' : '')
                      + (isPlaying ? ' playing' : isPaused ? ' paused' : '')
                    }
                    data-testid={`mini-song-${f.id}`}
                    title={
                      f.name
                      + (isPlaying ? ' · Đang phát' : isPaused ? ' · Tạm dừng' : '')
                      + (isSel ? ' · Đang xem' : '')
                    }
                    onClick={() => selectSong(f.id)}>
                {(isPlaying || isPaused || isSel) && (
                  <span className="m2-song-icons" aria-hidden="true">
                    {isPlaying && (
                      <span className="m2-sico play" data-testid={`mini-song-playing-${f.id}`}>▶</span>
                    )}
                    {isPaused && (
                      <span className="m2-sico pause" data-testid={`mini-song-paused-${f.id}`}>❚❚</span>
                    )}
                    {isSel && (
                      <span className="m2-sico view" data-testid={`mini-song-viewing-${f.id}`}>
                        <svg width="1em" height="1em" viewBox="0 0 16 16">
                          <path d="M1.5 8s2.4-4.2 6.5-4.2S14.5 8 14.5 8 12.1 12.2 8 12.2 1.5 8 1.5 8Z"
                                fill="none" stroke="currentColor" strokeWidth="1.5" />
                          <circle cx="8" cy="8" r="1.8" fill="currentColor" />
                        </svg>
                      </span>
                    )}
                  </span>
                )}
                <span className="m2-song-name">{f.name}</span>
              </span>
            );
          })}
        </div>

        <div className="m2-tools">
          <button title="Hoàn tác" onClick={() => act(() => api.undo())}>↶</button>
          <button title="Làm lại" onClick={() => act(() => api.redo())}>↷</button>
          <button title="Nhân bản" disabled={!ids.length} onClick={() => void doDup()}>NB</button>
          <button title="Cắt" disabled={!ids.length} onClick={() => void doCut()}>✂</button>
          <button title="Sao chép" disabled={!ids.length} onClick={() => void doCopy()}>SC</button>
          <button className="danger" title="Xoá" disabled={!ids.length}
                  onClick={() => void doDelete()}>🗑</button>
        </div>
      </div>

      {/* Timeline */}
      <div className="m2-tl">
        <div className="m2-tlhead">
          <span className={`nm${playing && playingSong === song ? ' live' : ''}`}
                data-testid="mini-song-name">{songName}</span>
          <span className="m2-vtc" data-testid="mini-view-tc">{tcOf(displayFrame, fps)}</span>
          <div className="m2-nudge" role="group" aria-label="Dịch playhead" data-testid="mini-nudge">
            <span className="nlbl">DỊCH</span>
            {([
              ['minus-1', '−1', -1, 'Lùi 1 giây'],
              ['minus-half', '−0.5', -0.5, 'Lùi 0,5 giây'],
              ['plus-half', '+0.5', 0.5, 'Tiến 0,5 giây'],
              ['plus-1', '+1', 1, 'Tiến 1 giây'],
            ] as const).map(([id, label, seconds, title]) => (
              <button
                key={id}
                type="button"
                data-testid={`mini-nudge-${id}`}
                title={title}
                onClick={() => { void act(() => api.nudge(seconds)); }}
              >
                {label}
              </button>
            ))}
          </div>
          {otherPlaying && (
            <span className={`m2-bgplay${paused ? ' paused' : ''}`} data-testid="mini-bg-playing">
              <span aria-hidden="true">{paused ? '❚❚' : '▶'}</span>
              <span>{playingSongName}</span>
            </span>
          )}
          <span className="sp" onClick={(e) => e.stopPropagation()}>
            <button className="m2-zbtn" data-testid="mini-span"
                    title="Chọn khung thời gian hiển thị"
                    onClick={() => setSpanMenu((v) => !v)}>
              {span === 0 ? 'cả bài' : `${span}s`} ▾
            </button>
            {spanMenu && (
              <div className="m2-zmenu" data-testid="mini-span-menu">
                {SPANS.map((s) => (
                  <button key={s} data-testid={`mini-span-${s}`}
                          onClick={() => { setSpan(s); setSpanMenu(false); }}>
                    {s === 0 ? 'Cả bài' : `${s} giây`}
                  </button>
                ))}
              </div>
            )}
          </span>
        </div>

        <div className={`m2-board${phHover || phScrubbing ? ' ph-hover' : ''}`}
             ref={boardRef}
             data-testid="mini-board"
             onPointerDown={onBoardPointerDown}
             onPointerMove={onBoardPointerMove}
             onPointerUp={endPhDrag}
             onPointerCancel={endPhDrag}
             onPointerLeave={() => { if (!phDrag.current) setPhHover(false); }}
             onWheel={(e) => {
               if (maxScrollF <= 0) return;
               const dx = e.deltaX !== 0 ? e.deltaX : e.deltaY;
               if (!dx) return;
               setScrollF((s) => Math.max(0, Math.min(maxScrollF, s + dx / pxPerFrame)));
             }}>
          <div className="m2-ruler" ref={rulerRef} data-testid="mini-ruler">
            <div className="rh" />
            <div className="rt" data-testid="mini-ruler-track" title="Bấm hoặc kéo để nhảy tới thời điểm này">
              {rulerLabels.map((s) => (
                <span key={s} className="tlab"
                      style={{ left: (s * fps - scrollF) * pxPerFrame }}>
                  {tcOf(s * fps, fps).slice(0, 8)}
                </span>
              ))}
            </div>
          </div>

          <div className="m2-lanes">
          {lanes.map((lane, i) => {
            const onLane = mine.filter((x) => x.track === lane.id);
            const laneClips = clips.filter((c) => c.track === lane.id);
            return (
              <div className={`m2-lane${lane.locked ? ' locked' : ''}`} key={lane.id}
                   ref={(el) => { laneRefs.current[i] = el; }}
                   style={lane.kind === 'audio' ? { flexGrow: 1.6 } : undefined}>
                <div className="ln" style={{ color: laneColor(lane) }}>
                  {lane.name}
                  {lane.locked && <span className="lk" title="làn khoá">🔒</span>}
                </div>
                <div className="tr">
                  {gridLines.map((s) => (
                    <i key={s} className={`gridline${s % (labelStep * minorEvery(labelStep)) === 0 ? ' major' : ''}`}
                       style={{ left: (s * fps - scrollF) * pxPerFrame }} />
                  ))}
                  {laneClips.map((c) => {
                    const left = (c.start_frame - scrollF) * pxPerFrame;
                    const w = Math.max(6, c.duration_frames * pxPerFrame);
                    const trackW = Math.max(1, boardW - headerW);
                    const visL = Math.max(0, left);
                    const visR = Math.min(trackW, left + w);
                    const visW = Math.max(0, visR - visL);
                    return (
                      <div className="m2-clip" key={c.id}
                           data-testid={`mini-clip-${c.id}`}
                           style={{ left, width: w }}>
                        {visW > 1 && (
                          <MiniWave peaks={c.media_id ? peaks[c.media_id] : undefined}
                                    clip={c} fps={fps}
                                    leftPx={visL - left} widthPx={visW}
                                    from={(visL - left) / w} span={visW / w} />
                        )}
                        <span className="n" style={{ left: Math.max(5, 5 - left) }}>
                          {c.name}
                        </span>
                      </div>
                    );
                  })}
                  {onLane.map((inst) => {
                    const cue = cueById.get(inst.cue_id);
                    const info = describeOscTarget(cue?.osc_address ?? '');
                    const w = Math.max(10 * unit, inst.duration_frames * pxPerFrame);
                    return (
                      <div key={inst.id}
                           className={
                             `m2-blk${lane.locked ? ' locked' : ''}`
                             + (selected.has(inst.id) ? ' sel' : '')
                             + (dragging === inst.id ? ' dragging' : '')
                           }
                           data-testid={`mini-block-${inst.id}`}
                           style={{
                             left: (inst.start_frame - scrollF) * pxPerFrame,
                             width: w,
                             background: lane.locked ? undefined : blockWash(colourOf(inst)),
                           }}
                           onPointerDown={(e) => onPointerDown(e, inst)}
                           onPointerMove={onPointerMove}
                           onPointerUp={endDrag}
                           onPointerCancel={endDrag}>
                        <span className="n">{cue?.name ?? inst.cue_id}</span>
                        {info.short && <span className="d">{info.short}</span>}
                      </div>
                    );
                  })}
                </div>
                {lane.locked && (
                  <div className="m2-lock" data-testid={`mini-lock-${lane.id}`}>
                    <span>🔒</span><span>ĐÃ KHOÁ</span>
                  </div>
                )}
              </div>
            );
          })}
          </div>

          {/* The playhead stops at the bottom of the last lane. It is drawn from a
              measured height, so it follows whatever the lanes actually became. */}
          <div className={`m2-ph${phHover || phScrubbing ? ' hover' : ''}`} data-testid="mini-playhead" style={{
            left: headerW + (displayFrame - scrollF) * pxPerFrame,
            height: rulerH + lanesH,
          }} />
        </div>

        {maxScrollF > 0 && (
          <div className="m2-hbar" data-testid="mini-hscroll"
               onPointerDown={(e) => {
                 const bar = e.currentTarget;
                 const frac = windowFrames / contentFrames;
                 const thumbW = bar.clientWidth * frac;
                 const travel = Math.max(1, bar.clientWidth - thumbW);
                 const start = {
                   x: e.clientX,
                   f: scrollF,
                   perPx: maxScrollF / travel,
                 };
                 const move = (ev: PointerEvent) => {
                   setScrollF(Math.max(0, Math.min(maxScrollF,
                     start.f + (ev.clientX - start.x) * start.perPx)));
                 };
                 const up = () => {
                   window.removeEventListener('pointermove', move);
                 };
                 bar.setPointerCapture(e.pointerId);
                 window.addEventListener('pointermove', move);
                 window.addEventListener('pointerup', up, { once: true });
               }}>
            <div className="m2-hthumb" style={{
              width: `${(windowFrames / contentFrames) * 100}%`,
              left: `${maxScrollF > 0
                ? (scrollF / maxScrollF) * (1 - windowFrames / contentFrames) * 100
                : 0}%`,
            }} />
          </div>
        )}
      </div>

      {err && <div className="m2-err" data-testid="mini-err">{err}</div>}
    </div>
  );
}

function laneColor(l: LaneInfo): string {
  if (l.kind === 'audio') return '#3ddc84';
  if (l.kind === 'record') return '#8fc4ff';
  return '#ff6b6b';
}

/**
 * The music waveform in the mini's audio lane.
 *
 * Same source window the main timeline reads (`source_in` … `source_out`), drawn
 * as SVG bars so it stretches with the zoom without a canvas redraw per frame.
 * Before the decode arrives it draws a symmetric envelope, so the clip is never
 * invisible just because the peaks are late.
 */
function MiniWave({ peaks, clip, fps, leftPx, widthPx, from, span }: {
  peaks?: [number, number][]; clip: AudioClipDto; fps: number;
  /** Where the visible slice starts inside the block, and how wide it is. */
  leftPx: number; widthPx: number; from: number; span: number;
}) {
  const srcIn = Math.max(0, clip.source_in_secs ?? 0);
  const srcOut = clip.source_out_secs ?? (srcIn + clip.duration_frames / Math.max(1, fps));
  const srcSpan = Math.max(1e-6, srcOut - srcIn);
  const mediaSecs = clip.media_duration_secs && clip.media_duration_secs > 0
    ? clip.media_duration_secs : srcOut;
  // One bar per ~3 screen pixels of the VISIBLE slice. Drawing the whole clip
  // would stretch 200 bars across a 6000 px block at a narrow span and the
  // waveform would read as blocks; this stays a waveform at any zoom.
  const bars = Math.max(8, Math.min(1200, Math.round(widthPx / 3)));
  const barW = 200 / bars;
  // The window re-renders whenever a snapshot arrives (33 ms); only the peak table
  // or the visible slice may change the bars, so those are the memo keys.
  const barsEls = useMemo(() => Array.from({ length: bars }, (_, i) => {
    const t = from + ((i + 0.5) / bars) * span;
    let lo = 0, hi = 0;
    if (peaks && peaks.length) {
      [lo, hi] = peaks[peakBinForClip(t, srcIn, srcSpan, mediaSecs, peaks.length)] ?? [0, 0];
    } else {
      const phase = t * 48;
      hi = 0.16 + 0.52 * Math.abs(Math.sin(phase));
      lo = -(0.16 + 0.52 * Math.abs(Math.sin(phase * 1.27 + 1)));
    }
    const up = Math.max(0.02, hi) * 46;
    const dn = Math.max(0.02, Math.abs(lo)) * 46;
    return <rect key={i} x={i * barW} y={50 - up} width={barW * 0.86} height={up + dn} />;
  }), [peaks, srcIn, srcSpan, mediaSecs, from, span, bars, barW]);
  return (
    <svg className="m2-wave" viewBox="0 0 200 100" preserveAspectRatio="none"
         style={{ left: leftPx, width: widthPx }} aria-hidden="true">
      {barsEls}
    </svg>
  );
}

/** The two-stop wash used for cue blocks, from the block's own colour. */
function blockWash(hex: string): string {
  const raw = hex.replace('#', '');
  const full = raw.length === 3 ? raw.split('').map((c) => c + c).join('') : raw.padEnd(6, '0').slice(0, 6);
  const n = Number.parseInt(full, 16);
  if (!Number.isFinite(n)) return 'linear-gradient(180deg,#ef9f45,#d8812f)';
  const mix = (c: number, to: number, t: number) =>
    Math.round(c + (to - c) * t).toString(16).padStart(2, '0');
  const hi = (v: number) => mix(v, 255, 0.22);
  const lo = (v: number) => mix(v, 0, 0.1);
  const r = (n >> 16) & 255, g = (n >> 8) & 255, b = n & 255;
  return `linear-gradient(180deg,#${hi(r)}${hi(g)}${hi(b)},#${lo(r)}${lo(g)}${lo(b)})`;
}

/**
 * The LTC input as a waveform.
 *
 * It is the inbound timecode signal, not the song's audio: a locked LTC draws a
 * moving trace, no signal draws a flat line. Nothing here is decorative — the
 * operator uses it to see whether the timecode box is actually feeding the app.
 */
function LtcWave({ live, level, unit }: { live: boolean; level: number; unit: number }) {
  const ref = useRef<HTMLCanvasElement | null>(null);
  const phase = useRef(0);

  useEffect(() => {
    const cv = ref.current;
    if (!cv) return;
    let raf = 0;
    const draw = () => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = cv.clientWidth || 300;
      const h = cv.clientHeight || 26;
      cv.width = Math.floor(w * dpr);
      cv.height = Math.floor(h * dpr);
      const ctx = cv.getContext('2d');
      if (!ctx) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);
      const cy = h / 2;
      const amp = Math.max(0.06, Math.min(1, level)) * (h * 0.42);
      // A faint centre line, so "no signal" still reads as a signal display rather
      // than as an empty box.
      ctx.strokeStyle = live ? 'rgba(90,110,140,.25)' : 'rgba(90,110,140,.35)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(0, cy + 0.5);
      ctx.lineTo(w, cy + 0.5);
      ctx.stroke();

      ctx.strokeStyle = live ? 'rgba(224,169,46,.9)' : 'rgba(120,132,150,.45)';
      ctx.beginPath();
      for (let x = 0; x < w; x++) {
        const t = x / w;
        const v = live
          ? Math.sin((t * 26 + phase.current) * Math.PI) * Math.sin(t * 97 + phase.current * 2)
          : 0;
        ctx.moveTo(x + 0.5, cy - v * amp);
        ctx.lineTo(x + 0.5, cy + v * amp);
      }
      ctx.stroke();
      if (live) phase.current += 0.14;
      raf = requestAnimationFrame(draw);
    };
    draw();
    return () => cancelAnimationFrame(raf);
  }, [live, level, unit]);

  return <canvas ref={ref} />;
}

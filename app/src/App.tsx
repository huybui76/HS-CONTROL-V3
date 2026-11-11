import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, makeMock, type Cue, type Snapshot } from './api';
import { formatTimecode, applyNudge, nextCue as pickNextCue } from './timecode';
import Timeline, { type AudioClip } from './Timeline';
import MediaLibrary from './MediaLibrary';
import OscPanel from './OscPanel';
import LtcPanel from './LtcPanel';
import ProjectBar from './ProjectBar';
import Inspector from './Inspector';

// Fallback only: the authoritative rate comes from the core snapshot.
const DEFAULT_FPS = 30;

export default function App() {
  const [snap, setSnap] = useState<Snapshot>(() => makeMock());
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [status, setStatus] = useState<string>(api.isTauri ? 'core connected' : 'browser mock (no core)');
  const [nextCue, setNextCue] = useState<Cue | null>(null);
  const [audioClips, setAudioClips] = useState<AudioClip[]>([]);
  const [level, setLevel] = useState(0);
  const [audioDiag, setAudioDiag] = useState<{ peak: number; blocks: number; voices: number; device: string } | null>(null);
  const [rates, setRates] = useState<import('./api').RateOption[]>([]);
  const [diag, setDiag] = useState<{ sent: number; held: number; epoch: number; uptime_s: number } | null>(null);
  const [clipboardCount, setClipboardCount] = useState(0);
  // left panel: cue search, mirroring the reference's "Tìm cue" box
  const [cueFilter, setCueFilter] = useState('');
  const [machine] = useState(() =>
    typeof navigator !== 'undefined' ? (navigator.platform || 'macOS') : 'macOS');
  const fps = useMemo(() => {
    const n = Number(snap.rate);
    return Number.isFinite(n) && n > 0 ? n : DEFAULT_FPS;
  }, [snap.rate]);
  const snapRef = useRef(snap);
  const peakFetchCount = useRef(0);
  const cueRev = useRef(-1);
  snapRef.current = snap;

  // Poll the core. Deliberately NOT the clock: the core owns time, this only reads it.
  useEffect(() => {
    let alive = true;
    const pull = async () => {
      if (!api.isTauri) {
        // advance the mock so the UI is exercised in a browser too
        setSnap((s) => s.state === 'playing'
          ? { ...s, frame: s.frame + 1, timecode: formatTimecode(s.frame + 1, fps) }
          : s);
        return;
      }
      try {
        const t = await api.transport();
        if (!alive) return;
        setSnap((prev) => ({ ...prev, ...t }));
        // The cue list is refetched only when the document revision changed.
        if (t.revision !== cueRev.current) {
          const c = await api.cues();
          if (!alive) return;
          // commit the revision only after a successful fetch, otherwise a single
          // failure would permanently stop the cue list from updating
          cueRev.current = c.revision;
          setSnap((prev) => ({ ...prev, cues: c.cues }));
        }
      } catch (e) { if (alive) setStatus(String(e)); }
    };
    // one full snapshot at startup for folders/media; then transport-only polls
    if (api.isTauri) {
      api.snapshot().then((s) => {
        if (!alive) return;
        setSnap((prev) => ({
          ...prev,
          // folders/media come from the full snapshot; the cue list is owned by
          // the revision-driven refetch and must not be clobbered by a late
          // startup response (that race froze the cue count in the release build)
          active_folder: s.active_folder,
          folders: s.folders,
          cues: prev.cues.length ? prev.cues : s.cues,
        }));
        if (cueRev.current < 0) cueRev.current = -1;
      }).catch((e) => setStatus(`startup snapshot failed: ${e}`));
    }
    const id = setInterval(pull, 33);
    pull();
    return () => { alive = false; clearInterval(id); };
  }, []);

  // next cue from the current frame
  useEffect(() => {
    const upcoming = snap.cues
      .filter((c) => c.enabled && c.trigger_frame >= snap.frame)
      .sort((a, b) => a.trigger_frame - b.trigger_frame);
    setNextCue(upcoming[0] ?? null);
  }, [snap.frame, snap.cues]);

  const refreshCues = useCallback(async () => {
    if (!api.isTauri) return;
    try {
      const c = await api.cues();
      cueRev.current = c.revision;
      setSnap((prev) => ({ ...prev, cues: c.cues }));
    } catch { /* transport poll will retry */ }
  }, []);

  const act = useCallback(async (fn: () => Promise<unknown>, label: string) => {
    try { await fn(); setStatus(label); await refreshCues(); }
    catch (e) { setStatus(`${label} failed: ${e}`); }
  }, [refreshCues]);

  const play = () => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'playing' })); return; }
    // The device must be attached before the clock advances, otherwise the first
    // cue/clip is silently missed. Idempotent on the Rust side.
    try { await api.audioStart(); } catch (e) { setStatus(`audio unavailable: ${e}`); }
    await api.play();
  }, 'play');

  const pause = () => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'paused' })); return; }
    await api.pause();
  }, 'pause');

  const stop = () => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'stopped', frame: 0, timecode: '00:00:00:00' })); return; }
    await api.stop();
  }, 'stop');

  const seek = (frame: number) => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, frame, timecode: formatTimecode(frame, fps) })); return; }
    await api.seek(frame);
  }, 'seek');

  const nudge = (secs: number) => act(async () => {
    if (!api.isTauri) {
      setSnap((s) => { const f = applyNudge(s.frame, secs, fps); return { ...s, frame: f, timecode: formatTimecode(f, fps) }; });
      return;
    }
    await api.nudge(secs);
  }, 'nudge');

  const setMode = () => act(async () => {
    const next = snap.transport_mode === 'safe' ? 'live' : 'safe';
    if (!api.isTauri) { setSnap((s) => ({ ...s, transport_mode: next })); return; }
    await api.setMode(next);
  }, `mode ${snap.transport_mode === 'safe' ? 'live' : 'safe'}`);

  // import/place: fetch the reduced waveform once and keep it in state
  const placeAudio = useCallback(async (mediaId: string, durationFrames: number) => {
    try {
      if (!api.isTauri) {
        const peaks: [number, number][] = Array.from({ length: 2048 }, (_, i) => {
          const env = Math.sin((i / 2048) * Math.PI);
          return [-env * 0.6, env * 0.6] as [number, number];
        });
        setAudioClips((c) => [...c, {
          id: `a${c.length}`, mediaId, name: `audio-${c.length + 1}`,
          startFrame: snapRef.current.frame, durationFrames, peaks,
        }]);
        setStatus('placed audio (mock)');
        return;
      }
      const clipId = await api.placeAudio(mediaId, 'a1', snapRef.current.frame);
      // If the show is already running the device is live; register the clip so
      // it becomes audible without restarting the stream.
      try { await api.audioAddClip(clipId); } catch { /* audio not started yet */ }
      peakFetchCount.current += 1;
      const peaks = await api.waveform(mediaId, 4096);
      setAudioClips((c) => [...c, {
        id: clipId, mediaId, name: clipId, startFrame: snapRef.current.frame,
        durationFrames, peaks: peaks as [number, number][],
      }]);
      setStatus(`placed ${clipId} (${peaks.length} peak bins)`);
    } catch (e) { setStatus(`place failed: ${e}`); }
  }, []);

  useEffect(() => {
    if (!api.isTauri) return;
    api.availableRates().then(setRates).catch(() => {});
  }, []);

  // Operational diagnostics: how many messages have actually gone out and how long
  // the core has been up. This is the "did it really send?" readout an operator
  // needs mid-show.
  useEffect(() => {
    if (!api.isTauri) return;
    const id = setInterval(() => {
      api.diagnostics().then((d) => setDiag(d as never)).catch(() => {});
    }, 1000);
    return () => clearInterval(id);
  }, []);

  // audio level meter
  useEffect(() => {
    const id = setInterval(async () => {
      if (!api.isTauri) { setLevel((l) => Math.max(0, l * 0.8)); return; }
      try {
        const d = await api.audioLevel();
        setLevel(d.peak);
        setAudioDiag(d);
      } catch { /* no device yet */ }
    }, 100);
    return () => clearInterval(id);
  }, []);

  // --- editing operations. Each one writes to the model through a command and
  // then refetches, so the UI never holds its own idea of the document.
  const doCopy = async () => {
    if (!api.isTauri || selected.size === 0) return;
    const n = await api.clipsCopy([...selected]);
    setStatus(`copied ${n}`);
    setClipboardCount(await api.clipboardSize());
  };
  const doCut = async () => {
    if (!api.isTauri || selected.size === 0) return;
    const n = await api.clipsCut([...selected]);
    setStatus(`cut ${n}`);
    setClipboardCount(await api.clipboardSize());
    setSelected(new Set());
    await refreshCues();
  };
  const doPaste = async () => {
    if (!api.isTauri) return;
    try {
      const ids = await api.clipsPaste(snapRef.current.frame);
      setStatus(`pasted ${ids.length}`);
      setSelected(new Set(ids));
      await refreshCues();
    } catch (e) { setStatus(`paste failed: ${e}`); }
  };
  const doDuplicate = async () => {
    if (!api.isTauri || selected.size === 0) return;
    try {
      const ids = await api.clipsDuplicate([...selected]);
      setStatus(`duplicated ${ids.length}`);
      setSelected(new Set(ids));
      await refreshCues();
    } catch (e) { setStatus(`duplicate failed: ${e}`); }
  };
  const doDelete = async () => {
    if (!api.isTauri || selected.size === 0) return;
    try {
      await api.clipsDelete([...selected]);
      setStatus(`deleted ${selected.size}`);
      setSelected(new Set());
      await refreshCues();
    } catch (e) { setStatus(`delete failed: ${e}`); }
  };

  const addCue = () => act(async () => {
    if (!api.isTauri) {
      setSnap((s) => {
        const id = `m${s.cues.length}`;
        return { ...s, cues: [...s.cues, { id, name: `Cue ${s.cues.length + 1}`, mode: 'trigger',
          osc_address: '/composition/layers/1/clips/1/connect', args: [{ type: 'int', value: 1 }],
          enabled: true, duration_frames: 90, trigger_frame: s.frame, color: '#46f0b0' }] };
      });
      return;
    }
    await api.addCue(snapRef.current.frame);
  }, 'add cue');

  // keyboard: mirrors the reference's verified shortcuts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement;
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA')) return;
      if (e.code === 'Space') { e.preventDefault(); snapRef.current.state === 'playing' ? pause() : play(); }
      else if (e.key === 'Home') { e.preventDefault(); seek(0); }
      else if (e.key === 'ArrowRight') { e.preventDefault(); nudge(e.shiftKey ? 5 : 1); }
      else if (e.key === 'ArrowLeft') { e.preventDefault(); nudge(e.shiftKey ? -5 : -1); }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'c') {
        e.preventDefault(); void doCopy();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'x') {
        e.preventDefault(); void doCut();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'v') {
        e.preventDefault(); void doPaste();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'd') {
        e.preventDefault(); void doDuplicate();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        if (api.isTauri) { (e.shiftKey ? api.redo() : api.undo()).then(() => { setStatus('history'); refreshCues(); }); }
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'y') {
        e.preventDefault();
        if (api.isTauri) api.redo().then(() => setStatus('redo'));
      }
      else if (e.key === 'Delete' || e.key === 'Backspace') {
        e.preventDefault();
        selected.forEach((id) => { if (api.isTauri) api.removeCue(id); });
        setSnap((s) => ({ ...s, cues: s.cues.filter((c) => !selected.has(c.id)) }));
        setSelected(new Set());
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const inspectedCue = useMemo(() => {
    const sel = [...selected][0];
    if (sel) return snap.cues.find((c) => c.id === sel) ?? null;
    return nextCue;
  }, [selected, snap.cues, nextCue]);

  // Remaining time = distance to the last enabled cue, like the reference's CÒN LẠI.
  const remaining = useMemo(() => {
    const last = snap.cues.filter((c) => c.enabled)
      .reduce((m, c) => Math.max(m, c.trigger_frame), 0);
    return Math.max(0, last - snap.frame);
  }, [snap.cues, snap.frame]);

  const shownCues = useMemo(() => {
    const q = cueFilter.trim().toLowerCase();
    const list = q ? snap.cues.filter((c) => c.name.toLowerCase().includes(q)) : snap.cues;
    return [...list].sort((a, b) => a.trigger_frame - b.trigger_frame);
  }, [snap.cues, cueFilter]);

  const upcoming = useMemo(
    () => snap.cues.filter((c) => c.enabled && c.trigger_frame > snap.frame)
      .sort((a, b) => a.trigger_frame - b.trigger_frame).slice(0, 5),
    [snap.cues, snap.frame]);

  return (
    <div className="app">
      {/* menu bar: the reference puts the document actions here, not in the toolbar */}
      <div className="menubar">
        <button onClick={addCue}>Cue</button>
        <button onClick={() => void doCopy()}>Copy</button>
        <button onClick={() => void doPaste()}>Paste</button>
        <button onClick={() => void doCut()}>Cut</button>
        <button onClick={() => void doDuplicate()}>Duplicate</button>
        <button onClick={() => void doDelete()}>Delete</button>
        <ProjectBar onChanged={() => setStatus('project changed')} />
        <div className="spacer" />
        <div className="chips">
          <span className="chip">FPS <b>{snap.rate}</b></span>
          <span className="chip"><b data-testid="timecode">{snap.timecode}</b></span>
          <span className="chip" data-testid="state">{snap.state}</span>
          <span className="chip">FWD <b>{snap.forwarded}</b></span>
          <span className="chip">HELD <b>{snap.held}</b></span>
          <button className={`mode ${snap.transport_mode}`} onClick={setMode}
                  title="SAFE sends nothing. LIVE sends real output.">
            {snap.transport_mode === 'safe' ? '◼ SAFE' : '● LIVE'}
          </button>
        </div>
      </div>

      <div className="main">
        {/* ---------- LEFT: folders, cue list, media ---------- */}
        <aside className="side-l">
          <div className="pane">
            <h4>DANH SÁCH CUE<span className="spacer" />
              <button className="chip" onClick={addCue} data-testid="add-cue">+ Cue</button>
            </h4>
            <input className="search" placeholder="Tìm cue — tên hoặc số…" value={cueFilter}
                   onChange={(e) => setCueFilter(e.target.value)} data-testid="cue-search" />
            <div className="btnrow">
              <button onClick={() => setSelected(new Set(shownCues.map((c) => c.id)))}
                      data-testid="select-all">1 đá chọn</button>
              <button onClick={() => void doCopy()} data-testid="list-copy">Sao chép</button>
              <button onClick={() => void doCut()} data-testid="list-cut">Cắt</button>
            </div>
            <div className="btnrow">
              <button onClick={() => void doPaste()} data-testid="list-paste">Dán</button>
              <button onClick={addCue} data-testid="list-add">+</button>
              <button onClick={() => void doDelete()} data-testid="list-del">Xoá</button>
            </div>
            <ul className="cuelist" data-testid="cue-list">
              {shownCues.map((c) => (
                <li key={c.id} className={selected.has(c.id) ? 'sel' : ''}
                    onClick={() => setSelected(new Set([c.id]))}
                    onDoubleClick={() => seek(c.trigger_frame)}>
                  <span className={`dot ${c.mode}`} />
                  <span className="nm">{c.name}</span>
                  <span className="fr">{c.trigger_frame}f</span>
                  <button className="rowdel" title="xoá cue"
                          onClick={(e) => { e.stopPropagation(); setSelected(new Set([c.id])); void doDelete(); }}
                          data-testid={`cue-del-${c.id}`}>×</button>
                </li>
              ))}
              {shownCues.length === 0 && <li><span className="nm" style={{ color: 'var(--dim)' }}>
                chưa có cue — nhấn + Cue</span></li>}
            </ul>
          </div>

          <div className="pane">
            <h4>FOLDERS</h4>
            <ul className="cuelist">
              {snap.folders.map((f) => (
                <li key={f.id}><span className="nm">{f.name}</span>
                  <span className="fr">{f.cue_count}</span></li>
              ))}
            </ul>
          </div>

          <div className="pane">
            <h4>NHẠC</h4>
            <MediaLibrary onPlace={placeAudio} frame={snap.frame} fps={fps} />
          </div>
        </aside>

        {/* ---------- CENTER: readouts, transport, timeline ---------- */}
        <section className="center">
          <div className="readouts">
            <div className="readout">
              <div className="lbl">HIỆN TẠI</div>
              <div className="val" data-testid="tc-big">{snap.timecode}</div>
            </div>
            <div className="readout">
              <div className="lbl">CÒN LẠI</div>
              <div className="val" data-testid="remaining">{formatTimecode(remaining, fps)}</div>
            </div>
            <div className="readout">
              <div className="lbl">CUE TIẾP THEO</div>
              <div className="val small" data-testid="next-cue">
                {nextCue ? nextCue.name : '—'}
              </div>
              <div className="sub">{nextCue ? `${nextCue.trigger_frame}f` : 'không có cue nào'}</div>
            </div>
          </div>

          <nav className="transport">
            <button onClick={() => nudge(-5)} title="-5 s">«</button>
            <button onClick={() => nudge(-1)} title="-1 s">‹</button>
            <button onClick={play} data-testid="play" title="Play (Space)">▶</button>
            <button onClick={pause} data-testid="pause" title="Pause (Space)">❚❚</button>
            <button onClick={stop} data-testid="stop" title="Stop">■</button>
            <button onClick={() => nudge(1)} title="+1 s">›</button>
            <button onClick={() => nudge(5)} title="+5 s">»</button>
            <button onClick={addCue} title="Add cue at playhead">+ Cue</button>
            <span className="hint">space · home · ←/→ (±1 s) · shift ±5 s</span>
            <span className="spacer" />
            <span className="hint" data-testid="status">{status}</span>
          </nav>

          <div className="tltools">
            <button onClick={() => setStatus('+ V')}>+ V</button>
            <button onClick={() => setStatus('+ A')}>+ A</button>
            <button onClick={() => setSelected(new Set(shownCues.map((c) => c.id)))}>1 đá chọn</button>
            <button onClick={() => void doCopy()}>Sao chép</button>
            <button onClick={() => void doCut()}>Cắt</button>
            <button onClick={() => void doPaste()}>Dán</button>
            <button onClick={() => void doDelete()}>Xoá</button>
            <span className="spacer" />
            <span className="hint">{snap.cues.length} cue · {audioClips.length} clip · {fps} fps</span>
          </div>

          <div className="tlwrap">
            <Timeline
              cues={snap.cues} audio={audioClips} frame={snap.frame} fps={fps}
              selected={selected} onSelect={setSelected} onSeek={seek}
              clipboardCount={clipboardCount}
              onTrim={async (id, edge, frame) => {
                if (!api.isTauri) return;
                try { await api.trimClip(id, edge, frame); await refreshCues(); }
                catch (e2) { setStatus(`trim failed: ${e2}`); }
              }}
              onContextAction={(a) => {
                if (a === 'copy') void doCopy();
                else if (a === 'paste') void doPaste();
                else if (a === 'cut') void doCut();
                else if (a === 'duplicate') void doDuplicate();
                else if (a === 'delete') void doDelete();
                else if (a === 'addCue') void addCue();
              }}
              onMoveCue={(id, f) => { if (api.isTauri) api.moveCueToFrame(id, f); }}
            />
          </div>
        </section>

        {/* ---------- RIGHT: cue inspector, OSC, LTC, system ---------- */}
        <aside className="side-r">
          <div className="pane"><Inspector cue={inspectedCue} onChanged={() => setStatus('cue edited')} /></div>
          <div className="pane"><OscPanel /></div>
          <div className="pane"><LtcPanel /></div>
          <div className="pane">
            <h4>AUDIO</h4>
            <div className="meter" data-testid="level">
              <div className="fill" style={{ width: `${Math.min(100, level * 100)}%` }} />
            </div>
            <div className="k" data-testid="audio-diag">
              {audioDiag
                ? `${audioDiag.device || 'no device'} · blocks ${audioDiag.blocks} · voices ${audioDiag.voices}`
                : 'audio not started'}
            </div>
            <div className="btnrow">
              <button data-testid="audio-start" onClick={() => act(async () => {
                if (!api.isTauri) return; await api.audioStart(); setStatus('audio started');
              }, 'audio start')}>Bật</button>
              <button data-testid="audio-stop" onClick={() => act(async () => {
                if (!api.isTauri) return; await api.audioStop(); setStatus('audio stopped');
              }, 'audio stop')}>Tắt</button>
            </div>
          </div>
          <div className="pane">
            <h4>HỆ THỐNG</h4>
            <div className="kv"><span>đã gửi</span><b data-testid="diag-sent">{diag ? diag.sent : '—'}</b></div>
            <div className="kv"><span>đang giữ</span><b>{diag ? diag.held : '—'}</b></div>
            <div className="kv"><span>epoch</span><b>{diag ? diag.epoch : '—'}</b></div>
            <div className="kv"><span>hoạt động</span><b>{diag ? Math.round(diag.uptime_s) + 's' : '—'}</b></div>
            <div className="kv"><span>đã chọn</span><b>{selected.size}</b></div>
          </div>

          <div className="pane">
            <h4>VAI TRÒ</h4>
            <div className="kv"><span>vai trò</span><b>Máy chính</b></div>
            <div className="kv"><span>tên máy</span><b>{machine}</b></div>
            <div className="kv"><span>nhóm</span><b>—</b></div>
            <div className="kv"><span>ip máy khác</span><b>—</b></div>
          </div>
        </aside>
      </div>
    </div>
  );

}


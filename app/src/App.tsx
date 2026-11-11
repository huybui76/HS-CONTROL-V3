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

  const upcoming = useMemo(
    () => snap.cues.filter((c) => c.enabled && c.trigger_frame > snap.frame)
      .sort((a, b) => a.trigger_frame - b.trigger_frame).slice(0, 5),
    [snap.cues, snap.frame]);

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">SHOW<span>CONTROL</span></div>
        <div className="field">PROJECT <b>Untitled</b></div>
        <div className="field">FPS <b>{snap.rate}</b></div>
        <div className="spacer" />
        <button className={`mode ${snap.transport_mode}`} onClick={setMode}
                title="SAFE sends nothing. LIVE sends real output.">
          {snap.transport_mode === 'safe' ? '◼ SAFE' : '● LIVE'}
        </button>
        <div className="status" data-testid="status">{status}</div>
      </header>

      <div className="clockline">
        <div className="tc" data-testid="timecode">{snap.timecode}</div>
        <div className="fsm" data-testid="state">{snap.state}</div>
        <div className="spacer" />
        <div className="field">FWD <b data-testid="forwarded">{snap.forwarded}</b></div>
        <div className="field">SAFE-DROP <b data-testid="dropped">{snap.dropped_safe}</b></div>
        <div className="field">HELD <b data-testid="held">{snap.held}</b></div>
      </div>

      <ProjectBar onChanged={() => setStatus('project changed')} />

      <nav className="transport">
        <button onClick={() => nudge(-5)} title="-5 s">«</button>
        <button onClick={() => nudge(-1)} title="-1 s">‹</button>
        <button onClick={play} data-testid="play" title="Play (Space)">▶</button>
        <button onClick={pause} data-testid="pause" title="Pause (Space)">❚❚</button>
        <button onClick={stop} data-testid="stop" title="Stop">■</button>
        <button onClick={() => nudge(1)} title="+1 s">›</button>
        <button onClick={() => nudge(5)} title="+5 s">»</button>
        <button onClick={addCue} data-testid="add-cue" title="Add cue at playhead">+ Cue</button>
        <span className="hint">space · home · ←/→ (±1 s) · shift ±5 s</span>
      </nav>

      <div className="main">
        <section className="tlwrap">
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
        </section>
        <aside className="inspector">
          <MediaLibrary onPlace={placeAudio} frame={snap.frame} fps={fps} />
          <h3>DIAGNOSTICS</h3>
          <div className="k" data-testid="diag">
            {diag
              ? `sent ${diag.sent} · held ${diag.held} · epoch ${diag.epoch} · up ${Math.round(diag.uptime_s)}s`
              : '—'}
          </div>
          <h3>AUDIO</h3>
          <div className="meter" data-testid="level">
            <div className="fill" style={{ width: `${Math.min(100, level * 100)}%` }} />
          </div>
          <div className="k" data-testid="audio-diag">
            {audioDiag
              ? `${audioDiag.device || 'no device'} · blocks ${audioDiag.blocks} · voices ${audioDiag.voices}`
              : 'audio not started'}
          </div>
          <div className="row2" style={{ display: 'flex', gap: 6, marginTop: 6 }}>
            <button data-testid="audio-start" style={{ flex: 1 }}
                    onClick={() => act(async () => {
                      if (!api.isTauri) return;
                      await api.audioStart();
                      setStatus('audio started');
                    }, 'audio start')}>Audio On</button>
            <button data-testid="audio-stop" style={{ flex: 1 }}
                    onClick={() => act(async () => {
                      if (!api.isTauri) return;
                      await api.audioStop();
                      setStatus('audio stopped');
                    }, 'audio stop')}>Audio Off</button>
          </div>
          <Inspector cue={inspectedCue} onChanged={() => setStatus('cue edited')} />
          <LtcPanel />
          <OscPanel />
          <h3>SELECTION</h3>
          <div className="k">{selected.size} selected</div>
          <h3>NEXT CUE</h3>
          <div className="k" data-testid="next-cue">
            {nextCue ? `${nextCue.name} @ ${nextCue.trigger_frame}f` : '—'}
          </div>
          <h3>UPCOMING</h3>
          <ul className="up">
            {upcoming.map((c) => (
              <li key={c.id} onClick={() => seek(c.trigger_frame)}>
                <span className={`dot ${c.mode}`} />
                <span className="n">{c.name}</span>
                <span className="f">{c.trigger_frame}f</span>
              </li>
            ))}
            {upcoming.length === 0 && <li className="none">no upcoming cues</li>}
          </ul>
          <h3>FOLDERS</h3>
          <ul className="up">
            {snap.folders.map((f) => (
              <li key={f.id}><span className="n">{f.name}</span><span className="f">{f.cue_count}</span></li>
            ))}
          </ul>
        </aside>
      </div>
    </div>
  );
}


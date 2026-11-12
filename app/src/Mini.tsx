import { useCallback, useEffect, useState } from 'react';
import { api, type Snapshot } from './api';

// The show-operation window.
//
// This is a *second view* onto the single core engine — it never owns time and
// never starts its own playback. Everything it shows comes from the same
// snapshot the main window reads, so the two can never disagree.
export default function Mini() {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [pinned, setPinned] = useState(true);
  const [err, setErr] = useState('');

  const pull = useCallback(async () => {
    if (!api.isTauri) return;
    try { setSnap(await api.snapshot()); }
    catch (e) { setErr(String(e)); }
  }, []);

  useEffect(() => {
    pull();
    const id = setInterval(pull, 33);
    return () => clearInterval(id);
  }, [pull]);

  const act = async (fn: () => Promise<unknown>) => {
    try { await fn(); setErr(''); await pull(); }
    catch (e) { setErr(String(e)); }
  };

  // The mini window shows the song that is actually playing, which is not
  // necessarily the song the main window has selected.
  const cues = snap?.cues ?? [];
  const frame = snap?.frame ?? 0;
  const playing = snap?.state === 'playing';
  const song = snap?.playing_song ?? snap?.active_folder ?? null;
  const nameOf = (cueId: string) => cues.find((c) => c.id === cueId)?.name ?? '—';
  const mine = (snap?.instances ?? []).filter((i) => !song || i.folder_id === song);
  const upcoming = mine.filter((i) => i.enabled && i.start_frame >= frame)
                       .sort((a, b) => a.start_frame - b.start_frame);
  const past = mine.filter((i) => i.enabled && i.start_frame < frame)
                   .sort((a, b) => b.start_frame - a.start_frame);
  const next = upcoming[0];
  const previous = past[0];
  const last = mine.reduce((m, i) => Math.max(m, i.start_frame), 0);
  const remaining = last ? Math.max(0, last - frame) : 0;
  const cueCount = mine.length;

  const goto = (f: number) => act(() => api.seek(Math.max(0, f)));

  return (
    <div className="mini" data-testid="mini-root">
      <div className="mini-head">
        <span className="mini-title" data-testid="mini-title">
          {snap ? `${cueCount} lần · ${song ?? '—'}` : '…'}
        </span>
        <span className="spacer" />
        <button data-testid="mini-pin" className={pinned ? 'on' : ''}
                title={pinned ? 'unpin (always-on-top)' : 'pin on top'}
                onClick={async () => {
                  const v = !pinned; setPinned(v);
                  if (api.isTauri) await api.miniSetPinned(v);
                }}>📌</button>
        <button data-testid="mini-close" title="close"
                onClick={() => act(() => api.miniToggle(false))}>×</button>
      </div>

      <div className="mini-tc" data-testid="mini-tc">{snap?.timecode ?? '00:00:00:00'}</div>
      <div className="mini-state" data-testid="mini-state">
        {snap ? snap.state : 'connecting to core…'}
      </div>

      <div className="mini-cues">
        <div className="mini-cue prev" data-testid="mini-prev-cue"
             onClick={() => previous && goto(previous.start_frame)}>
          <span className="lbl">PREV</span>
          <span className="val">{previous ? nameOf(previous.cue_id) : '—'}</span>
        </div>
        <div className="mini-cue next" data-testid="mini-next-cue"
             onClick={() => next && goto(next.start_frame)}>
          <span className="lbl">NEXT</span>
          <span className="val">{next ? nameOf(next.cue_id) : '—'}</span>
        </div>
        <div className="mini-cue rem">
          <span className="lbl">REMAIN</span>
          <span className="val">{fmt(remaining)}</span>
        </div>
      </div>

      <div className="mini-transport">
        <button data-testid="mini-prev" title="previous cue"
                onClick={() => previous && goto(previous.start_frame)}>⏮</button>
        <button data-testid="mini-play" title="play" className={playing ? 'active' : ''}
                onClick={() => act(() => api.play())}>▶</button>
        <button data-testid="mini-pause" title="pause"
                onClick={() => act(() => api.pause())}>❚❚</button>
        <button data-testid="mini-stop" title="stop"
                onClick={() => act(() => api.stop())}>■</button>
        <button data-testid="mini-next" title="next cue"
                onClick={() => next && goto(next.start_frame)}>⏭</button>
      </div>

      {err && <div className="mini-err" data-testid="mini-err">{err}</div>}
    </div>
  );
}

function fmt(frames: number): string {
  const s = Math.floor(frames / 30);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(Math.floor(s / 60))}:${pad(s % 60)}`;
}

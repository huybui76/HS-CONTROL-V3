import { useEffect, useState } from 'react';
import { api, type MediaItem } from './api';

interface Props {
  onPlace: (mediaId: string, durationFrames: number) => void;
  frame: number;
  fps: number;
}

export default function MediaLibrary({ onPlace, frame, fps }: Props) {
  const [items, setItems] = useState<MediaItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState('');

  const refresh = async () => {
    if (!api.isTauri) { setItems(DEMO); return; }
    try { setItems(await api.library()); } catch (e) { setMsg(String(e)); }
  };

  useEffect(() => { refresh(); }, []);

  const pick = async () => {
    setBusy(true);
    setMsg('');
    try {
      if (!api.isTauri) {
        // browser demo: synthesise one entry so the UI is testable
        setItems((it) => [...it, { id: `demo${it.length}`, name: `demo-${it.length + 1}.wav`, duration_secs: 30, sample_rate: 48000 }]);
        return;
      }
      const mod = await import('@tauri-apps/plugin-dialog');
      const sel = await (mod.open as (o: unknown) => Promise<string | string[] | null>)({
        multiple: false,
        filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'aiff', 'aif', 'flac', 'm4a', 'aac', 'ogg'] }],
      });
      if (!sel) { setMsg('cancelled'); return; }
      const m = await api.importMedia(String(sel));
      setMsg(`imported ${m.name} (${m.duration_secs.toFixed(1)}s)`);
      await refresh();
    } catch (e) {
      setMsg(`import failed: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  const fmt = (name: string) => (name.split('.').pop() || '').toUpperCase();
  const mmss = (secs: number) => {
    const s = Math.max(0, Math.floor(secs));
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  };

  return (
    <section className="library lc-lib" data-testid="media-library">
      <div className="lc-drop" onClick={pick} data-testid="import-media"
           role="button" tabIndex={0}
           onKeyDown={(e) => { if (e.key === 'Enter') void pick(); }}>
        <div className="lc-plus">+</div>
        <div>
          <b>{busy ? 'đang nhập…' : 'Thêm nhạc hoặc kéo vào'}</b>
          <small>MP3 · WAV · FLAC · M4A · AIFF</small>
        </div>
      </div>

      {msg && <div className="msg" data-testid="media-msg">{msg}</div>}

      <ul className="lc-songs">
        {items.map((m, i) => (
          <li key={m.id} className="lc-song" data-testid="media-item">
            <span className="lc-idx">{i + 1}.</span>
            <div className="lc-sinfo">
              <div className="lc-sname" title={m.name}>{m.name}</div>
              <div className="lc-smeta">
                <span className={`lc-fmt ${fmt(m.name).toLowerCase()}`}>{fmt(m.name)}</span>
                <span className="lc-len">
                  {mmss(m.duration_secs)} · {(m.sample_rate / 1000).toFixed(1)} kHz
                </span>
              </div>
            </div>
            <button className="lc-place" title={`đặt tại frame ${frame}`}
                    data-testid={`place-${m.name}`}
                    onClick={() => onPlace(m.id, Math.round(m.duration_secs * fps))}>+A1</button>
          </li>
        ))}
        {items.length === 0 && <li className="lc-none">chưa có nhạc — thêm một file</li>}
      </ul>
    </section>
  );
}

const DEMO: MediaItem[] = [
  { id: 'demo-a', name: 'intro.wav', duration_secs: 30, sample_rate: 48000 },
  { id: 'demo-b', name: 'song.mp3', duration_secs: 180, sample_rate: 44100 },
];

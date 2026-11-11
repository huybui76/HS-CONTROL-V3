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

  return (
    <section className="library" data-testid="media-library">
      <header>
        <h3>MEDIA</h3>
        <button onClick={pick} disabled={busy} data-testid="import-media">
          {busy ? 'importing…' : '+ Add audio'}
        </button>
      </header>
      {msg && <div className="msg" data-testid="media-msg">{msg}</div>}
      <ul>
        {items.map((m) => (
          <li key={m.id} data-testid="media-item">
            <span className="nm" title={m.name}>{m.name}</span>
            <span className="du">{m.duration_secs.toFixed(1)}s</span>
            <button
              title={`Place at frame ${frame}`}
              data-testid={`place-${m.name}`}
              onClick={() => onPlace(m.id, Math.round(m.duration_secs * fps))}
            >+A1</button>
          </li>
        ))}
        {items.length === 0 && <li className="none">no audio yet — add a file</li>}
      </ul>
    </section>
  );
}

const DEMO: MediaItem[] = [
  { id: 'demo-a', name: 'intro.wav', duration_secs: 30, sample_rate: 48000 },
  { id: 'demo-b', name: 'song.mp3', duration_secs: 180, sample_rate: 44100 },
];

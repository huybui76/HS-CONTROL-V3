import { useMemo, useState } from 'react';
import { api, type Cue, type Snapshot } from './api';
import MediaLibrary from './MediaLibrary';

// The left column, modelled on the user's own design: a branding block, a compact
// transport, a gold tab bar, then either the "Bài" (set) view or the "Nhạc" view.
// Colours are sampled from that design, not invented.

export type LeftView = 'bai' | 'nhac';

const CUE_COLORS = ['#d9a441', '#e0492f', '#e07b2f', '#3fbf6a', '#4aa3e0', '#b06fe0'];

function cueColor(i: number): string { return CUE_COLORS[i % CUE_COLORS.length]; }

/** Format a frame count as HH:MM:SS.FF for the folder OFFSET box. */
function offsetTC(frames: number, fps: number): string {
  const n = Math.max(1, Math.round(fps));
  const f = Math.max(0, Math.floor(frames));
  const s = Math.floor(f / n);
  const p = (x: number) => String(x).padStart(2, '0');
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}.${p(f % n)}`;
}

interface Props {
  snap: Snapshot;
  fps: number;
  view: LeftView;
  onView: (v: LeftView) => void;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onSeek: (f: number) => void;
  onAddCue: (folderId?: string) => void;
  onAddFolder: () => void;
  onCopy: () => void;
  onCut: () => void;
  onPaste: () => void;
  onDelete: () => void;
  onPlaceAudio: (mediaId: string, durationFrames: number) => void;
}

export default function LeftColumn({
  snap, fps, view, onView, selected, onSelect, onSeek,
  onAddCue, onAddFolder, onCopy, onCut, onPaste, onDelete, onPlaceAudio,
}: Props) {
  const [filter, setFilter] = useState('');
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());

  // cue id -> how many clips reference it (the design's ×N)
  const useCount = useMemo(() => {
    const m = new Map<string, number>();
    for (const c of snap.cues) m.set(c.id, 0);
    return m;
  }, [snap.cues]);

  const byId = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of snap.cues) m.set(c.id, c);
    return m;
  }, [snap.cues]);

  const q = filter.trim().toLowerCase();
  const match = (c: Cue) => !q || c.name.toLowerCase().includes(q);

  const toggle = (id: string) => {
    const n = new Set(collapsed);
    n.has(id) ? n.delete(id) : n.add(id);
    setCollapsed(n);
  };

  const folders = snap.folders.length ? snap.folders : [];

  return (
    <aside className="side-l lc">
      {/* branding lives inside the column, per the user's design */}
      <div className="lc-brand">
        <div className="lc-logo">HS <span>TIMECODE</span></div>
        <div className="lc-tag">HUY SHOW CONTROL</div>
      </div>

      <div className="lc-tp">
        <button onClick={() => onSeek(0)} title="về đầu">⏮</button>
        <button className="play" onClick={() => void api.play()} title="phát">▶</button>
        <button className="stop" onClick={() => void api.stop()} title="dừng">■</button>
        <button onClick={() => void api.pause()} title="tạm dừng">↻</button>
        <button className="speed" data-testid="lc-rate" title="tốc độ phát">1×</button>
      </div>

      <div className="lc-tabs" data-testid="lc-tabs">
        <button className={view === 'bai' ? 'on' : ''} data-testid="tab-bai"
                onClick={() => onView('bai')}>Bài</button>
        <button className={view === 'nhac' ? 'on' : ''} data-testid="tab-nhac"
                onClick={() => onView('nhac')}>Nhạc</button>
        {/* decorative per the specification: present, not wired */}
        <button disabled title="chưa dùng">Lưu</button>
        <button disabled title="chưa dùng">Mở</button>
      </div>

      {view === 'bai' ? (
        <>
          <div className="lc-tools">
            <button className="primary" data-testid="lc-add-cue"
                    onClick={() => onAddCue(snap.active_folder || snap.folders[0]?.id)}>+ Cue</button>
            <button onClick={onAddFolder} data-testid="lc-add-folder">+ Bài</button>
            <button onClick={onCopy} data-testid="lc-copy" title="sao chép">Chép</button>
            <button onClick={onCut} data-testid="lc-cut" title="cắt">Cắt</button>
            <button onClick={onPaste} data-testid="lc-paste" title="dán">Dán</button>
            <button onClick={onDelete} data-testid="lc-del" title="xoá">Xoá</button>
          </div>

          <div className="lc-body">
            {folders.map((f) => {
              const ids = f.children ?? [];
              const cues = ids.map((id) => byId.get(id)).filter((c): c is Cue => !!c && match(c));
              const isSel = ids.some((id) => selected.has(id));
              return (
                <section key={f.id} className={`lc-folder ${isSel ? 'sel' : ''}`}
                         data-testid={`folder-${f.id}`}>
                  <header className="lc-fhead">
                    <span className="lc-tri" onClick={() => toggle(f.id)}>
                      {collapsed.has(f.id) ? '▶' : '▼'}
                    </span>
                    <span className="lc-fname">{f.name}</span>
                    <span className="lc-pill">{f.cue_count}</span>
                    <span className="lc-ico" title="thêm cue vào bài này"
                          data-testid={`folder-add-${f.id}`}
                          onClick={() => onAddCue(f.id)}>＋</span>
                    <span className="lc-ico" title="màu bài">🎨</span>
                    <span className="lc-ico" title="xoá bài">🗑</span>
                  </header>

                  <div className="lc-offset">
                    <span className="lc-olbl">OFFSET</span>
                    <span className="lc-oval" data-testid={`offset-${f.id}`}>
                      {offsetTC(f.offset_frames ?? 0, fps)}
                    </span>
                  </div>

                  {!collapsed.has(f.id) && (
                    cues.length === 0
                      ? <div className="lc-empty">
                          Chưa có cue — bật REC và gõ MIDI, hoặc nhấn + Cue
                        </div>
                      : <ul className="lc-cues">
                          {cues.map((c, i) => (
                            <li key={c.id} className={selected.has(c.id) ? 'sel' : ''}
                                data-testid={`cue-row-${c.id}`}
                                onClick={() => onSelect(new Set([c.id]))}
                                onDoubleClick={() => onSeek(c.trigger_frame)}>
                              <i className="lc-bar" style={{ background: c.color || cueColor(i) }} />
                              <div className="lc-txt">
                                <b>{c.name}</b>
                                <small>{c.osc_address || 'chưa điền địa chỉ OSC'}</small>
                              </div>
                              <span className="lc-mult">×{useCount.get(c.id) ?? 0}</span>
                            </li>
                          ))}
                        </ul>
                  )}
                </section>
              );
            })}
            {folders.length === 0 && (
              <div className="lc-empty">Chưa có bài — nhấn + Bài</div>
            )}
          </div>
        </>
      ) : (
        <>
          <div className="lc-mhead">
            <span className="lc-mtitle">BÀI HÁT</span>
            <span className="spacer" />
            <button onClick={() => setFilter(filter ? '' : ' ')} title="tìm">🔍</button>
            <button title="s��p xếp">A→Z</button>
          </div>
          <MediaLibrary onPlace={onPlaceAudio} frame={snap.frame} fps={fps} />
        </>
      )}
    </aside>
  );
}

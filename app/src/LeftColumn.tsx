import { useEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent } from 'react';
import type { Cue, FolderInfo, Snapshot } from './api';
import { formatSmpte, parseSmpte } from './timecode';
import MediaLibrary, { type MusicOutput } from './MediaLibrary';
import { SONG_COLORS } from './uiFormat';
import { beginDrag, beginGesture, endedGesture, endGesture, finishDrag } from './dragPayload';

// The left column: a gold tab bar, then either the "Bài" (song) view or the
// "Nhạc" view. Branding and transport live in the top chrome (MenuBar), so the
// whole column below the tabs belongs to the lists.

export type LeftView = 'bai' | 'nhac';

/** Fallback swatch for a cue that has no colour of its own. */
const CUE_COLORS = ['#d9a441', '#e0492f', '#e07b2f', '#3fbf6a', '#4aa3e0', '#b06fe0'];

export { SONG_COLORS };

function cueColor(i: number): string { return CUE_COLORS[i % CUE_COLORS.length]; }

function measureSortRows(list: HTMLElement, selector: string) {
  return [...list.querySelectorAll<HTMLElement>(selector)].map((row) => {
    const b = row.getBoundingClientRect();
    return { id: row.dataset.sortId ?? '', mid: (b.top + b.bottom) / 2, top: b.top, bottom: b.bottom };
  });
}

function SongIcon({kind}:{kind:'lock'|'open'|'color'|'delete'}) {
  return <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {kind==='color' ? <>
      <path d="M12 3a9 9 0 1 0 0 18c3 0-1-5 3-5h2a5 5 0 0 0 4-5c0-4-4-8-9-8Z"/>
      <path strokeWidth="3" d="M7 12h0m3-4h0m5 0h0m2 4h0"/>
    </> : kind==='delete' ? <path d="M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15m-8 4v7m4-7v7"/> : <>
      <path d={kind==='lock'?'M7 11V8a5 5 0 0 1 10 0v3':'M12 11V7a5 5 0 0 1 10 0'}/>
      <rect x="4" y="11" width="16" height="11" rx="2" fill="currentColor" fillOpacity=".24"/>
      <path d="M12 15v3" strokeWidth="2.5"/>
    </>}
  </svg>;
}

function SongOffset({ song, fps, dropFrame, onSave }: {
  song: FolderInfo;
  fps: number;
  dropFrame: boolean;
  onSave: (id: string, timecode: string, frames: number) => Promise<void>;
}) {
  const saved = formatSmpte(song.offset_frames ?? 0, fps, dropFrame);
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const format = dropFrame ? 'HH:MM:SS;FF' : 'HH:MM:SS:FF';

  const commit = async () => {
    if (draft === null || saving) return;
    const timecode = draft.trim().replace(/[:.](?=\d{2}$)/, dropFrame ? ';' : ':');
    const frames = parseSmpte(timecode, fps);
    if (frames === null || Number(timecode.slice(0, 2)) >= 24 || (!dropFrame && timecode.includes(';'))) {
      setError(`Nhập ${format} hợp lệ ở ${fps} fps.`);
      return;
    }
    if (timecode === saved) { setDraft(null); return; }
    setSaving(true);
    try {
      await onSave(song.id, timecode, frames);
      setDraft(null);
    } catch (failure) {
      setError(String(failure));
    } finally {
      setSaving(false);
    }
  };

  return <>
    <div className="lc-offset" onClick={(event) => event.stopPropagation()}>
      <input
        className="lc-oval" data-testid={`offset-${song.id}`}
        aria-label={`OFFSET ${song.name}`} aria-invalid={!!error}
        aria-describedby={error ? `offset-error-${song.id}` : undefined}
        title={`Mốc LTC bắt đầu bài · ${format}`}
        type="text" spellCheck={false} disabled={saving || song.edit_locked} value={draft ?? saved}
        onChange={(event) => { setDraft(event.target.value); setError(''); }}
        onBlur={() => void commit()}
        onKeyDown={(event) => {
          event.stopPropagation();
          if (event.key === 'Enter') {
            event.preventDefault();
            event.currentTarget.blur();
          } else if (event.key === 'Escape') {
            event.preventDefault();
            setDraft(null);
            setError('');
          }
        }}
      />
    </div>
    {error && <div className="lc-offset-error" id={`offset-error-${song.id}`} role="alert">{error}</div>}
  </>;
}

interface Props {
  snap: Snapshot;
  fps: number;
  view: LeftView;
  onView: (v: LeftView) => void;
  selected: Set<string>;
  onSelect: (s: Set<string>) => void;
  onAddCue: (folderId?: string) => void;
  onAddFolder: () => void;
  onCopy: () => void;
  onCut: () => void;
  onPaste: () => void;
  onDelete: () => void;
  onPlaceAudio: (mediaId: string, atFrame: number) => void;
  audioFrame: number;
  audioOutput: MusicOutput;
  /** Choose the song being edited. Never starts or stops playback. */
  onSelectSong: (id: string) => void;
  onLockSong: (id:string, locked:boolean) => void;
  onSetSongColor: (id: string, color: string) => void;
  onSetSongOffset: (id: string, timecode: string, frames: number) => Promise<void>;
  onDeleteSong: (id: string) => void;
  /** Copy a cue into another song's list (no timeline change). */
  /** Rename a song. Duplicate names are allowed. */
  onRenameSong: (id: string, name: string) => void;
  onCopyCueToSong: (cueId: string, target: string) => void;
  /** Place a cue on the timeline of the song being edited. */
  onPlaceCue: (cueId: string, frame: number) => void;
  onReorderSong?: (id: string, toIndex: number) => void;
  /** Move a cue to a slot in its own folder's list (drag the ⠿ handle). */
  onReorderCue?: (folderId: string, cueId: string, toIndex: number) => void;
  /** Delete a whole cue definition, with every appearance (context menu). */
  onDeleteCue: (cueId: string) => void;
  onOpenCueLists: () => void;
  /** True once the user has pressed 📚; the drawer itself lives in App. */
  cueListsOpen?: boolean;
}

export default function LeftColumn({
  snap, fps, view, onView, selected, onSelect,
  onAddCue, onAddFolder, onCopy, onCut, onPaste, onDelete, onPlaceAudio, audioFrame, audioOutput,
  onSelectSong, onLockSong, onSetSongColor, onSetSongOffset, onDeleteSong, onRenameSong, onCopyCueToSong, onPlaceCue,
  onOpenCueLists, onDeleteCue, cueListsOpen = false, onReorderSong, onReorderCue,
}: Props) {
  const [filter, setFilter] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [palette, setPalette] = useState<string | null>(null);
  const [dragCue, setDragCue] = useState<string | null>(null);
  const [dropSong, setDropSong] = useState<string | null>(null);
  /** Song being renamed inline, and the draft text. */
  const [renaming, setRenaming] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  /** Song context menu (lock / color / delete). */
  const [songMenu, setSongMenu] = useState<{ id: string; x: number; y: number } | null>(null);
  /** Cue context menu. Deleting an *appearance* is the inspector's job; deleting
      the whole cue (every appearance) lives here, because it is destructive and
      should not sit one mis-click away from the block you were editing. */
  const [cueMenu, setCueMenu] = useState<{ id: string; x: number; y: number } | null>(null);

  /**
   * Drag-to-reorder state for the Bài list and for each cue list.
   *
   * Cue row geometry is snapshotted. Song cards are remeasured during sorting
   * because playback badges can change their height mid-gesture.
   */
  const sortRef = useRef<null | {
    kind: 'cue' | 'folder'; id: string; folder?: string; from: number;
    rows: ReturnType<typeof measureSortRows>; list: HTMLElement; selector: string;
    left: number; width: number; startY: number; moved: boolean; at: number | null;
  }>(null);
  const [dropLine, setDropLine] = useState<{ top: number; left: number; width: number } | null>(null);

  const active = snap.active_folder;
  const playing = snap.playing_song ?? null;

  /** cue id -> number of appearances *in its own song*. */
  const useCount = useMemo(() => {
    const m = new Map<string, number>();
    for (const i of snap.instances ?? []) m.set(i.cue_id, (m.get(i.cue_id) ?? 0) + 1);
    return m;
  }, [snap.instances]);

  /**
   * cue id -> that cue currently has at least one block selected on the timeline.
   *
   * The link is one-way by design: selecting blocks lights their cue rows, but
   * selecting a row never adds blocks to the selection, so Delete can never remove
   * appearances the operator did not pick.
   */
  const cuesWithSelectedBlocks = useMemo(() => {
    const s2 = new Set<string>();
    for (const i of snap.instances ?? []) if (selected.has(i.id)) s2.add(i.cue_id);
    return s2;
  }, [snap.instances, selected]);

  const byId = useMemo(() => {
    const m = new Map<string, Cue>();
    for (const c of snap.cues) m.set(c.id, c);
    return m;
  }, [snap.cues]);

  /** Search spans every song, because a cue belongs to one song only and the
   *  operator needs to find it wherever it lives. */
  const q = filter.trim().toLowerCase();
  const match = (c: Cue) => !q || c.name.toLowerCase().includes(q);
  const globalMatches = useMemo(() => {
    if (!q) return null;
    return snap.cues.filter((c) => c.name.toLowerCase().includes(q));
  }, [snap.cues, q]);

  const toggle = (id: string) => {
    const n = new Set(collapsed);
    if (n.has(id)) n.delete(id); else n.add(id);
    setCollapsed(n);
  };

  /** Start dragging one row to a new slot. `list` owns the rows being reordered. */
  const beginSort = (
    kind: 'cue' | 'folder', id: string, from: number,
    list: HTMLElement | null, selector: string, folder: string | undefined,
    e: ReactPointerEvent<HTMLElement>,
  ) => {
    if (!list) return;
    const rows = measureSortRows(list, selector);
    if (rows.length < 2) return;
    const lb = list.getBoundingClientRect();
    sortRef.current = {
      kind, id, folder, from, rows, list, selector, left: lb.left, width: lb.width,
      startY: e.clientY, moved: false, at: null,
    };
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const moveSort = (clientY: number) => {
    const s = sortRef.current;
    if (!s) return;
    if (!s.moved && Math.abs(clientY - s.startY) < 4) return;
    s.moved = true;
    // The dragged row is not a drop target for itself, so the index is measured
    // against the list without it — which is exactly the index `move_*_to` wants.
    const rows = s.kind === 'folder' ? measureSortRows(s.list, s.selector) : s.rows;
    const others = rows.filter((r) => r.id !== s.id);
    let at = others.length;
    for (let i = 0; i < others.length; i++) {
      if (clientY < others[i].mid) { at = i; break; }
    }
    s.at = at;
    const top = at < others.length
      ? others[at].top - 3
      : (others.length ? others[others.length - 1].bottom + 1 : s.rows[0].top);
    setDropLine({ top, left: s.left, width: s.width });
  };

  const endSort = (e: ReactPointerEvent<HTMLElement>) => {
    const s = sortRef.current;
    if (s?.kind === 'folder' && s.moved && e.type === 'pointerup') moveSort(e.clientY);
    sortRef.current = null;
    setDropLine(null);
    if (!s || !s.moved || s.at == null || s.at === s.from) return;
    if (s.kind === 'folder') onReorderSong?.(s.id, s.at);
    else if (s.folder) onReorderCue?.(s.folder, s.id, s.at);
  };

  const folders = snap.folders.length ? snap.folders : [];
  const menuSong = folders.find(f => f.id === songMenu?.id);
  useEffect(() => {
    if (!songMenu) return;
    const dismiss = (e:PointerEvent) => {
      if (!(e.target as HTMLElement).closest('.lc-songmenu')) setSongMenu(null);
    };
    const escape = (e:KeyboardEvent) => { if (e.key === 'Escape') setSongMenu(null); };
    window.addEventListener('pointerdown',dismiss);
    window.addEventListener('keydown',escape);
    return () => {
      window.removeEventListener('pointerdown',dismiss);
      window.removeEventListener('keydown',escape);
    };
  },[songMenu]);
  const allCollapsed = folders.length > 0 && folders.every((f) => collapsed.has(f.id));

  return (
    <aside className="side-l lc">
      {/* Only the two real views: the column has no duplicate logo or transport
          row any more, and no placeholder Save/Open buttons. */}
      <div className="lc-tabs" data-testid="lc-tabs">
        <button className={view === 'bai' ? 'on' : ''} data-testid="tab-bai"
                onClick={() => onView('bai')}>
          <span className="lc-tico">🎬</span>Bài
        </button>
        <button className={view === 'nhac' ? 'on' : ''} data-testid="tab-nhac"
                onClick={() => onView('nhac')}>
          <span className="lc-tico">🎵</span>Nhạc
        </button>
      </div>

      {view === 'bai' ? (
        <>
          <div className="lc-tools">
            <button className="primary" data-testid="lc-add-cue"
                    onClick={() => onAddCue(active || folders[0]?.id)}>+ Cue</button>
            <button onClick={onAddFolder} data-testid="lc-add-folder">+ Bài</button>
            <button onClick={() => setSearchOpen((v) => !v)} data-testid="lc-search-toggle"
                    title="tìm cue trong mọi bài">🔍</button>
            <button onClick={onOpenCueLists} data-testid="lc-cue-lists"
                    className={cueListsOpen ? 'on' : ''}
                    title="danh sách cue dùng lại được">📚</button>
            <div className="lc-cue-tools">
              <button type="button" data-testid="lc-toggle-cues" disabled={!folders.length || !!globalMatches}
                      title={globalMatches ? 'Xoá tìm kiếm để thu gọn hoặc mở Cue' :
                        allCollapsed ? 'Mở danh sách Cue của tất cả bài' : 'Thu gọn danh sách Cue của tất cả bài'}
                      onKeyDown={(e) => { if (e.code === 'Space') e.stopPropagation(); }}
                      onClick={() => setCollapsed(new Set(allCollapsed ? [] : folders.map((f) => f.id)))}>
                <svg aria-hidden="true" className={allCollapsed ? 'expand' : ''} width="12" height="12" viewBox="0 0 16 16"
                     fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
                  <path d="m4 10 4-4 4 4M4 13h8" />
                </svg>{allCollapsed ? 'Mở tất cả Cue' : 'Thu gọn Cue'}
              </button>
            </div>
          </div>

          {searchOpen && (
            <div className="lc-search">
              <span>🔍</span>
              <input
                autoFocus
                data-testid="lc-search"
                placeholder="Tìm cue — tên hoặc số…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Escape') { setFilter(''); setSearchOpen(false); } }}
              />
              {filter && <button onClick={() => setFilter('')} title="xoá lọc">×</button>}
            </div>
          )}

          <div className="lc-body">
            {/* Search results are grouped by owning song, because a cue cannot be
                shared between songs. Clicking one switches to that song. */}
            {globalMatches && (
              <div className="lc-searchres" data-testid="lc-search-results">
                {globalMatches.length === 0 && (
                  <div className="lc-empty">Không tìm thấy cue nào</div>
                )}
                {folders.map((f) => {
                  const hits = globalMatches.filter((c) => c.folder_id === f.id);
                  if (hits.length === 0) return null;
                  return (
                    <div key={`sr-${f.id}`} className="lc-srgroup">
                      <div className="lc-srhead">{f.name}</div>
                      {hits.map((c) => (
                        <div key={`sr-${c.id}`} className="lc-srrow" data-testid={`sr-${c.id}`}
                             onClick={() => { onSelectSong(f.id); onSelect(new Set([c.id])); }}>
                          <i className="lc-bar" style={{ background: c.color || '#4aa3e0' }} />
                          <span>{c.name}</span>
                        </div>
                      ))}
                    </div>
                  );
                })}
              </div>
            )}

            {!globalMatches && folders.map((f, fi) => {
              const ids = f.children ?? [];
              const cues = ids.map((id) => byId.get(id)).filter((c): c is Cue => !!c && match(c));
              const isSel = f.id === active;
              const isPlaying = f.id === playing && snap.state === 'playing';
              const isPaused = f.id === playing && snap.state === 'paused';
              const count = cues.reduce((n, c) => n + (useCount.get(c.id) ?? 0), 0);
              return (
                <section key={f.id}
                         className={`lc-folder ${f.edit_locked ? 'song-locked' : ''} ${isSel ? 'sel' : ''} ${isPlaying ? 'playing' : isPaused ? 'paused' : ''} ${dropSong === f.id ? 'drop' : ''}`}
                         style={f.color ? { '--song-color': f.color } as CSSProperties : undefined}
                         data-testid={`folder-${f.id}`}
                         data-sort-id={f.id}
                         onClick={() => onSelectSong(f.id)}
                         onContextMenu={(e) => {
                           e.preventDefault();
                           e.stopPropagation();
                           setCueMenu(null);
                           setPalette(null);
                           setSongMenu({ id: f.id, x: Math.max(4,Math.min(window.innerWidth-180,e.currentTarget.getBoundingClientRect().right+8)),
                             y: Math.max(4,Math.min(window.innerHeight-124,e.clientY)) });
                         }}
                         onDragOver={(e) => { if (dragCue && !f.edit_locked) { e.preventDefault(); setDropSong(f.id); } }}
                         onDragLeave={() => setDropSong((d) => (d === f.id ? null : d))}
                         onDrop={(e) => {
                           e.preventDefault();
                           const cueId = dragCue ?? e.dataTransfer.getData('text/cue-id');
                           setDropSong(null);
                           setDragCue(null);
                           // Dropping on the card copies the cue; nothing is placed
                           // on any timeline. Only the card is a copy target.
                           if (!f.edit_locked && cueId && cueId !== '' && f.id !== byId.get(cueId)?.folder_id) {
                             onCopyCueToSong(cueId, f.id);
                           }
                         }}>
                   <header className="lc-fhead">
                    <div className="lc-frow">
                    <span className="lc-grip" title="kéo để đổi thứ tự bài"
                          data-testid={`folder-grip-${f.id}`}
                          onPointerDown={(e) => {
                            // Only the handle starts a sort. The card body keeps its
                            // click (select the song) and its copy-drop target.
                            e.preventDefault();
                            e.stopPropagation();
                            const list = (e.currentTarget as HTMLElement).closest('.lc-body');
                            if (f.edit_locked) return;
                            beginSort('folder', f.id, fi, list as HTMLElement | null,
                                      ':scope > section.lc-folder', undefined, e);
                          }}
                          onPointerMove={(e) => moveSort(e.clientY)}
                          onPointerUp={endSort}
                          onPointerCancel={endSort}>⠿</span>
                    <span className="lc-tri" data-testid={`folder-tri-${f.id}`}
                           onClick={(e) => { e.stopPropagation(); toggle(f.id); }}>
                       {collapsed.has(f.id) ? '▶' : '▼'}
                     </span>
                    {renaming === f.id ? (
                      // Inline rename: Enter commits, Escape abandons.
                      <input
                        className="lc-rename"
                        data-testid={`folder-rename-${f.id}`}
                        autoFocus
                        value={draft}
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => setDraft(e.target.value)}
                        onBlur={() => {
                          const v = draft.trim();
                          if (v && v !== f.name) onRenameSong(f.id, v);
                          setRenaming(null);
                        }}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            const v = draft.trim();
                            if (v && v !== f.name) onRenameSong(f.id, v);
                            setRenaming(null);
                          } else if (e.key === 'Escape') {
                            setRenaming(null);
                          }
                        }}
                      />
                    ) : (
                      <span className="lc-fname"
                            title={f.edit_locked ? f.name + ' · Đã khóa' : f.name + ' · nhấp đúp để đổi tên'}
                            data-testid={`folder-name-${f.id}`}
                            onDoubleClick={(e) => {
                              e.stopPropagation();
                              if (f.edit_locked) return;
                              setDraft(f.name);
                              setRenaming(f.id);
                            }}>
                        {f.name}
                      </span>
                    )}
                    {f.edit_locked && <i className="lc-lock-mark"><SongIcon kind="lock"/></i>}
                    </div>
                    {(isPlaying || isPaused || isSel) && (
                      <div className="lc-fbadges">
                        {isPlaying && <span className="lc-fbadge live" data-testid={`folder-playing-${f.id}`}>
                          <span aria-hidden="true">▶</span>Đang phát
                        </span>}
                        {isPaused && <span className="lc-fbadge paused" data-testid={`folder-paused-${f.id}`}>
                          <span aria-hidden="true">❚❚</span>Tạm dừng
                        </span>}
                        {isSel && <span className="lc-fbadge viewing" data-testid={`folder-viewing-${f.id}`}>
                          <svg aria-hidden="true" width="11" height="11" viewBox="0 0 16 16">
                            <path d="M1.5 8s2.4-4.2 6.5-4.2S14.5 8 14.5 8 12.1 12.2 8 12.2 1.5 8 1.5 8Z"
                                  fill="none" stroke="currentColor" strokeWidth="1.3" />
                            <circle cx="8" cy="8" r="1.65" fill="currentColor" />
                          </svg>Đang xem
                        </span>}
                      </div>
                    )}
                    <div className="lc-song-actions">
                      <SongOffset song={f} fps={fps} dropFrame={snap.timecode?.includes(';') ?? false}
                        onSave={onSetSongOffset} />
                      <span className="lc-pill" title="số lần trên timeline">{count}</span>
                      <span className="lc-ico" role="img" data-testid={`folder-lock-${f.id}`}
                            aria-label={f.edit_locked ? 'Đã khóa' : 'Chưa khóa'}
                            title={f.edit_locked ? 'Đã khóa · Chuột phải để mở khóa' : 'Chuột phải để khóa bài'}>
                        <SongIcon kind={f.edit_locked ? 'lock' : 'open'}/>
                      </span>
                    </div>
                  </header>

                  {palette === f.id && !f.edit_locked && (
                    <div className="lc-palette" data-testid={`palette-${f.id}`}
                         onClick={(e) => e.stopPropagation()}>
                      {SONG_COLORS.map((c) => (
                        <i key={c} style={{ background: c }}
                           className={f.color === c ? 'on' : ''}
                           onClick={() => { onSetSongColor(f.id, c); setPalette(null); }} />
                      ))}
                      <input type="color" title="màu tuỳ chọn"
                             value={f.color || '#4aa3e0'}
                             onChange={(e) => onSetSongColor(f.id, e.target.value)} />
                    </div>
                  )}

                  {!collapsed.has(f.id) && (
                    cues.length === 0
                      ? <div className="lc-empty">Chưa có cue — nhấn + Cue</div>
                      : <ul className="lc-cues">
                          {cues.map((c, i) => (
                            <li key={c.id}
                                className={
                                  (selected.has(c.id) ? 'sel ' : '')
                                  + (cuesWithSelectedBlocks.has(c.id) ? 'linked' : '')}
                                data-testid={`cue-row-${c.id}`}
                                data-sort-id={c.id}
                                onPointerDown={(e) => {
                                  // A press may become a drag; only movement past the
                                  // threshold commits to one, so a plain click still
                                  // selects. Suppressing text selection is handled
                                  // globally in App while a gesture is live.
                                  e.preventDefault();
                                  const x0 = e.clientX, y0 = e.clientY;
                                  const id = c.id;
                                  setDragCue(id);
                                  beginGesture(x0, y0);
                                  let armed = false;
                                  const start = (ev: PointerEvent) => {
                                    if (endedGesture(ev.clientX, ev.clientY)) {
                                      armed = true;
                                      beginDrag({ kind: 'cue', id, label: c.name }, x0, y0);
                                      window.removeEventListener('pointermove', start);
                                    }
                                  };
                                  window.addEventListener('pointermove', start);
                                  window.addEventListener('pointerup', (ev) => {
                                    window.removeEventListener('pointermove', start);
                                    // A real drag announces itself so the timeline
                                    // can accept it; a plain click stays a click.
                                    if (armed) finishDrag(ev.clientX, ev.clientY);
                                    else endGesture();
                                    setDragCue(null);
                                    setDropSong(null);
                                  }, { once: true });
                                }}
                                onClick={(e) => { e.stopPropagation(); onSelectSong(f.id); onSelect(new Set([c.id])); }}
                                onContextMenu={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  onSelectSong(f.id);
                                  onSelect(new Set([c.id]));
                                  if (f.edit_locked) return;
                                  setCueMenu({ id: c.id, x: e.clientX, y: e.clientY });
                                }}
                                onDoubleClick={() => !f.edit_locked && onPlaceCue(c.id, snap.frame)}>
                              <i className="lc-grip lc-cue-grip"
                                 title="kéo để đổi thứ tự cue"
                                 data-testid={`cue-grip-${c.id}`}
                                 onPointerDown={(e) => {
                                   // Filtered lists are not the document order, so a
                                   // sort there would be a lie; only the handle can
                                   // start one, and only on the full list.
                                   if (q || f.edit_locked) return;
                                   e.preventDefault();
                                   e.stopPropagation();
                                   const list = (e.currentTarget as HTMLElement).closest('ul.lc-cues');
                                   beginSort('cue', c.id, i, list as HTMLElement | null,
                                             ':scope > li', f.id, e);
                                 }}
                                 onPointerMove={(e) => moveSort(e.clientY)}
                                 onPointerUp={endSort}
                                 onPointerCancel={endSort}>⠿</i>
                              <i className="lc-bar" style={{ background: c.color || cueColor(i) }} />
                              <div className="lc-txt">
                                <b>
                                  {c.name}
                                  {c.recorded_cue && <i className="lc-tag midi" title="cue ghi từ phím MIDI">MIDI</i>}
                                  {!c.recorded_cue && c.osc_address && <i className="lc-tag osc" title="cue tạo từ OSC">OSC</i>}
                                </b>
                                <small>{c.osc_address || 'chưa điền địa chỉ OSC'}</small>
                              </div>
                              <span className="lc-mult" title="số lần trên timeline của bài này"
                                    data-testid={`cue-count-${c.id}`}>×{useCount.get(c.id) ?? 0}</span>
                            </li>
                          ))}
                        </ul>
                  )}
                </section>
              );
            })}
            {songMenu && menuSong && (
              <div className="ctxmenu lc-songmenu" style={{left:songMenu.x,top:songMenu.y,position:'fixed'}}
                   data-testid="song-menu" onClick={e=>e.stopPropagation()}>
                <button data-testid="song-menu-lock" onClick={()=>{
                  setSongMenu(null);
                  setRenaming(null);
                  onLockSong(menuSong.id,!menuSong.edit_locked);
                }}>
                  <SongIcon kind={menuSong.edit_locked ? 'open':'lock'}/>
                  {menuSong.edit_locked ? 'Mở khóa bài' : 'Khóa bài'}
                </button>
                <button data-testid={`folder-color-${menuSong.id}`} disabled={menuSong.edit_locked}
                        onClick={()=>{setPalette(menuSong.id);setSongMenu(null);}}>
                  <SongIcon kind="color"/>Đổi màu
                </button>
                <div className="sep"/>
                <button className="danger" data-testid={`folder-del-${menuSong.id}`} disabled={menuSong.edit_locked}
                        onClick={()=>{setSongMenu(null);onDeleteSong(menuSong.id);}}>
                  <SongIcon kind="delete"/>Xóa bài
                </button>
              </div>
            )}
            {cueMenu && (
              <div className="ctxmenu lc-cuemenu"
                   style={{ left: cueMenu.x, top: cueMenu.y, position: 'fixed' }}
                   data-testid="cue-menu"
                   onMouseLeave={() => setCueMenu(null)}>
                <button data-testid="cue-menu-delete"
                        className="danger"
                        onClick={() => {
                          // The menu already made this cue the selection, so the
                          // ordinary delete path applies: the core deletes every
                          // appearance and any clip row that pointed at the cue.
                          onDeleteCue(cueMenu.id);
                          setCueMenu(null);
                        }}>Xoá cue (mọi lần xuất hiện)</button>
              </div>
            )}
            {folders.length === 0 && (
              <div className="lc-empty">Chưa có bài — nhấn + Bài</div>
            )}
          </div>
        </>
      ) : (
        <>
          <MediaLibrary onPlace={onPlaceAudio} frame={audioFrame} output={audioOutput}
                        mediaRevision={snap.media_revision ?? 0} clips={snap.clips}
                        showPlaying={snap.state === 'playing'} />
        </>
      )}
      {dropLine && (
        <div className="lc-dropline" data-testid="lc-dropline"
             style={{ top: dropLine.top, left: dropLine.left, width: dropLine.width }} />
      )}
    </aside>
  );
}

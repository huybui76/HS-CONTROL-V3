import { modalIsOpen } from './Modal';
// Two-row chrome: menus + status on top, transport/tools below.
//
// The toolbar row is deliberately thin. Anything that is not needed while the
// show is running lives in a menu, so a mis-click on the toolbar cannot reach it.
import { useEffect, useRef, useState } from 'react';
import { api, type Snapshot } from './api';
import ProjectBar from './ProjectBar';
import { pressWithFlash } from './pressFlash';
import {
  MAX_PX_PER_FRAME, MAX_ROW_H, MIN_PX_PER_FRAME, MIN_ROW_H,
  ROW_STEP, STEP_FACTOR, clamp, posToPx, posToRowH, pxToPos, round2, rowHToPos,
} from './viewScale';
import type { LeftView } from './LeftColumn';

export type ToolPanel = 'conv' | 'document-images' | null;

interface Props {
  snap: Snapshot;
  fps: number;
  pxPerFrame: number;
  onPxPerFrame: (v: number) => void;
  rowHeight: number;
  onRowHeight: (v: number) => void;
  /** Music bus trim, as a percentage of unity (0 = silence, 100 = 0 dB, 110 = +6 dB). */
  masterPct: number;
  onMasterPct: (pct: number) => void;
  /** Armed timeline tool. */
  tool: 'select' | 'cut';
  onTool: (t: 'select' | 'cut') => void;
  onAddCue: () => void;
  onCopy: () => void;
  onCut: () => void;
  onPaste: () => void;
  onDuplicate: () => void;
  onDelete: () => void;
  onSelectAll: () => void;
  onPlay: () => void;
  onPause: () => void;
  onStop: () => void;
  onHome: () => void;
  onToggleMode: () => void;
  onView: (v: LeftView) => void;
  onOpenCueLists: () => void;
  onQuit: () => void;
  onOpenPanel: (p: ToolPanel) => void;
  onOpenMonitor: () => void;
  onAfterChange: () => void;
  onStatus: (s: string) => void;
}

/* Scale maths lives in viewScale.ts so both ends of each range can be tested. */

export default function MenuBar(p: Props) {
  const [open, setOpen] = useState<string | null>(null);
  const [pinned, setPinned] = useState(false);
  const [pinPending, setPinPending] = useState(false);
  const [saveSlot, setSaveSlot] = useState<HTMLSpanElement | null>(null);
  const [rates, setRates] = useState<
    { num: number; den: number; label: string; df: boolean }[]
  >([]);
  const [hist, setHist] = useState({ undo: false, redo: false, depth: 0 });
  // Document properties the transport snapshot does not carry: whether the file
  // is dirty and which rate variant is armed.
  const [doc, setDoc] = useState({
    name: 'Untitled', dirty: false, df: false, package: null as string | null,
  });
  const root = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!api.isTauri || rates.length) return;
    api.availableRates().then((r) => {
      // Drop-frame is a property of 29.97 / 59.94. Offering it as a second menu
      // entry keeps the choice explicit without a modal inside a dropdown.
      const opts: { num: number; den: number; label: string; df: boolean }[] = [];
      for (const x of r) {
        opts.push({ num: x.num, den: x.den, label: x.label, df: false });
        if (x.drop_frame_capable) opts.push({ num: x.num, den: x.den, label: `${x.label} DF`, df: true });
      }
      setRates(opts);
    }).catch(() => {});
  }, [rates.length]);

  useEffect(() => {
    if (!api.isTauri) return;
    let alive = true;
    const poll = async () => {
      try {
        const h = await api.canUndo(); if (alive) setHist(h);
        const st = await api.projectStatus();
        if (alive) setDoc({
          name: st.name || 'Untitled', dirty: st.dirty, df: st.drop_frame,
          package: st.package,
        });
      } catch { /* core not ready */ }
    };
    poll();
    const id = setInterval(poll, 700);
    return () => { alive = false; clearInterval(id); };
  }, []);

  /**
   * Window title = document identity.
   *
   * The name used to sit in a chip in the toolbar; the title bar is the native
   * place for it. A project that has never been written has no name yet, so it
   * says so instead of showing the placeholder "Untitled" as if it were a file.
   */
  useEffect(() => {
    if (!api.isTauri) return;
    const title = doc.package
      ? `${doc.name} - HS Control`
      : 'Chưa đặt tên - HS Control';
    (async () => {
      try {
        const { getCurrentWindow } = await import('@tauri-apps/api/window');
        await getCurrentWindow().setTitle(title);
      } catch { /* dev server or missing permission */ }
    })();
  }, [doc.name, doc.package]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(null);
    };
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape' && !modalIsOpen()) setOpen(null); };
    document.addEventListener('pointerdown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const toggle = (id: string) => setOpen((cur) => (cur === id ? null : id));
  const pick = (fn: () => void) => { fn(); setOpen(null); };

  const doUndo = async () => {
    if (!api.isTauri) return;
    try { await api.undo(); p.onAfterChange(); p.onStatus('undo'); }
    catch (e) { p.onStatus(`undo failed: ${e}`); }
  };
  const doRedo = async () => {
    if (!api.isTauri) return;
    try { await api.redo(); p.onAfterChange(); p.onStatus('redo'); }
    catch (e) { p.onStatus(`redo failed: ${e}`); }
  };

  const rate = p.snap.rate;
  const rateSel = doc.df ? `${rate} DF` : rate;
  const songOffset = p.snap.folders.find((f) => f.id === p.snap.active_folder)?.offset_frames ?? 0;
  const rowItem = (
    label: string, hint: string, onClick: (() => void) | null, key?: string,
  ) => (
    <button key={key ?? label} className={`mi${onClick ? '' : ' off'}`}
            disabled={!onClick} onClick={onClick ?? undefined}>
      <span className="lbl">{label}{hint && <span className="sub">{hint}</span>}</span>
    </button>
  );

  return (
    <div className="topbars" ref={root}>
      {/* ---------------- row 1: brand, menus, status ---------------- */}
      <div className="row1">
        <div className="logo"><span className="hs">HS</span><span className="ctl">CONTROL</span></div>

        <div className="menus">
          <div className="mwrap">
            <button className={`mtop${open === 'file' ? ' open' : ''}`} onClick={() => toggle('file')}>File</button>
            <div className={`drop${open === 'file' ? ' show' : ''}`} data-testid="file-menu">
              <ProjectBar menuOpen={open === 'file'} saveSlot={saveSlot} onQuit={p.onQuit} onChanged={() => {
                p.onStatus('project changed');
                p.onAfterChange();
              }} />
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop${open === 'edit' ? ' open' : ''}`} onClick={() => toggle('edit')}>Chỉnh sửa</button>
            <div className={`drop${open === 'edit' ? ' show' : ''}`} data-testid="edit-menu">
              {rowItem('+ Cue', 'tạo định nghĩa cue mới', () => pick(p.onAddCue), 'add-cue')}
              <div className="msep" />
              {rowItem('Hoàn tác', 'Ctrl+Z', hist.undo ? () => pick(() => void doUndo()) : null, 'undo')}
              {rowItem('Làm lại', 'Ctrl+Y', hist.redo ? () => pick(() => void doRedo()) : null, 'redo')}
              <div className="msep" />
              {rowItem('Cắt clip', 'Ctrl+X', () => pick(p.onCut), 'cut')}
              {rowItem('Sao chép clip', 'Ctrl+C', () => pick(p.onCopy), 'copy')}
              {rowItem('Dán clip tại playhead', 'Ctrl+V', () => pick(p.onPaste), 'paste')}
              {rowItem('Nhân bản', 'Ctrl+D', () => pick(p.onDuplicate), 'dup')}
              {rowItem('Xóa clip', 'Del', () => pick(p.onDelete), 'del')}
              <div className="msep" />
              {rowItem('Chọn tất cả', 'mọi item của bài đang sửa', () => pick(p.onSelectAll), 'all')}
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop${open === 'view' ? ' open' : ''}`} onClick={() => toggle('view')}>Xem</button>
            <div className={`drop${open === 'view' ? ' show' : ''}`} data-testid="view-menu">
              {rowItem('Bảng bài', 'danh sách bài bên trái', () => pick(() => p.onView('bai')), 'v-bai')}
              {rowItem('Bảng nhạc', 'thư viện file audio', () => pick(() => p.onView('nhac')), 'v-nhac')}
              <div className="msep" />
              {rowItem('Danh sách Cue chính', 'lưu / nạp bộ cue dùng lại', () => pick(p.onOpenCueLists), 'v-lists')}
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop${open === 'win' ? ' open' : ''}`} onClick={() => toggle('win')}>Cửa sổ</button>
            <div className={`drop${open === 'win' ? ' show' : ''}`} data-testid="win-menu">
              {rowItem('Bảng điều khiển nhỏ (luôn trên cùng)', 'cửa sổ phụ, chung clock',
                () => pick(() => { if (api.isTauri) void api.miniToggle(true); }), 'w-mini')}
              <div className="msep" />
              {rowItem('Thu nhỏ', 'chưa có chức năng', null, 'w-min')}
              {rowItem('Phóng to / Tối đa hóa', 'chưa có chức năng', null, 'w-max')}
              {rowItem('Căn giữa', 'chưa có chức năng', null, 'w-center')}
              {rowItem('Xếp toàn màn hình', 'chưa có chức năng', null, 'w-full')}
              <div className="msep" />
              <div className="mhead">Bố cục màn hình</div>
              {rowItem('Lưới', 'chưa có chức năng', null, 'w-grid')}
              {rowItem('Màn hình phụ', 'chưa có chức năng', null, 'w-second')}
              {rowItem('Dạng sóng', 'chưa có chức năng', null, 'w-wave')}
              {rowItem('Màn hình chính', 'chưa có chức năng', null, 'w-main')}
              {rowItem('Mixer', 'chưa có chức năng', null, 'w-mixer')}
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop${open === 'lang' ? ' open' : ''}`} onClick={() => toggle('lang')}>Ngôn ngữ</button>
            <div className={`drop${open === 'lang' ? ' show' : ''}`} data-testid="lang-menu">
              {rowItem('Tiếng Việt', 'chưa có bảng chuỗi', null, 'l-vi')}
              {rowItem('English', 'chưa có bảng chuỗi', null, 'l-en')}
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop tool${open === 'tool' ? ' open' : ''}`} onClick={() => toggle('tool')}>
              Công cụ<span className="cnt">3</span>
            </button>
            <div className={`drop${open === 'tool' ? ' show' : ''}`} data-testid="tool-menu">
              <div className="mhead">Mở</div>
              {rowItem('Cửa sổ giám sát', 'MIDI + OSC — cửa sổ riêng, ghim được sang màn hình 2', () => pick(() => p.onOpenMonitor()), 't-mon')}
              {rowItem('Convert nhạc', 'panel trống — chuyển định dạng audio', () => pick(() => p.onOpenPanel('conv')), 't-conv')}
              {rowItem('Tài liệu thành ảnh', 'PDF, Word, PowerPoint → ảnh dùng trong Resolume', () => pick(() => p.onOpenPanel('document-images')), 't-document-images')}
            </div>
          </div>

          <div className="mwrap">
            <button className={`mtop khac${open === 'khac' ? ' open' : ''}`} onClick={() => toggle('khac')}>
              Khác<span className="cnt">6</span>
            </button>
            <div className={`drop${open === 'khac' ? ' show' : ''}`} data-testid="khac-menu">
              <div className="mhead">Không còn trên thanh</div>
              {rowItem('Auto trigger', 'chưa có chức năng', null, 'k-auto')}
              {rowItem('Bật / tắt LTC', 'điều khiển ở panel TIME CODE bên phải', null, 'k-ltc')}
              {rowItem('OFFSET bài', 'sửa trong danh sách Bài', null, 'k-offset')}
              {rowItem('Chọn FPS / RATE', 'đổi trong menu File', null, 'k-rate')}
              {rowItem('Thu phóng timeline', 'hai thanh trượt trên thanh công cụ', null, 'k-zoom')}
              <div className="msep" />
              <div className="mhead">Kiểm thử</div>
              {rowItem('Lưu / mở theo đường dẫn, clipboard, probe, autosave', 'nằm trong menu File', () => pick(() => setOpen('file')), 'k-file')}
              <div className="msep" />
              <div className="mhead">Chưa làm</div>
              {rowItem('Bảng Web Remote', '', null, 'k-web')}
              {rowItem('Backup (2–3 máy)', '', null, 'k-backup')}
              {rowItem('Mini TouchOSC', '', null, 'k-touch')}
              {rowItem('Dạng sóng LTC', '', null, 'k-wave')}
              {rowItem('Màu giao diện', '', null, 'k-theme')}
            </div>
          </div>
        </div>

        <span className="grow" />

        <div className="row1r">
          <span ref={setSaveSlot} />
          <span className="chip2 fps-chip" title="tốc độ khung hình (FPS)">
            <select className="rate-sel" data-testid="rate-select-2" value={rateSel}
                    onChange={async (e) => {
                      const r = rates.find((x) => (x.df ? `${x.label} DF` : x.label) === e.target.value);
                      if (!r || !api.isTauri) return;
                      try {
                        await api.setRate(r.num, r.den, r.df);
                        p.onStatus(`rate ${r.label}${r.df ? ' DF' : ''}`);
                        p.onAfterChange();
                      } catch (err) { p.onStatus(`rate failed: ${err}`); }
                    }}>
              {rates.length === 0 && <option value={rate}>{rate}</option>}
              {rates.map((r) => {
                const v = r.df ? `${r.label} DF` : r.label;
                return <option key={v} value={v}>{v}</option>;
              })}
            </select>
          </span>
          <button type="button" className={`m2-pin main-pin${pinned ? ' on' : ''}`}
                  data-testid="main-pin" aria-label="Ghim cửa sổ chính" aria-pressed={pinned}
                  title={pinned ? 'Bỏ ghim cửa sổ chính' : 'Ghim cửa sổ chính trên cùng'}
                  disabled={pinPending}
                  onClick={async () => {
                    const next = !pinned;
                    setPinPending(true);
                    try {
                      if (api.isTauri) await api.mainSetPinned(next);
                      setPinned(next);
                    } catch (error) {
                      p.onStatus(`Không đổi được chế độ ghim: ${error}`);
                    } finally {
                      setPinPending(false);
                    }
                  }}>📌</button>
          <button className="mini2" data-testid="mini-toggle"
                  onClick={() => { if (api.isTauri) void api.miniToggle(true); }}>
            <span className="sqm" />MINI
          </button>
          <button className={`mode2 ${p.snap.transport_mode}`} data-testid="mode-toggle"
                  onClick={p.onToggleMode}
                  title="SAFE không gửi gì ra thiết bị. LIVE gửi output thật.">
            {p.snap.transport_mode === 'safe' ? '◼ SAFE' : '● LIVE'}
          </button>
        </div>
      </div>

      {/* ---------------- row 2: toolbar ---------------- */}
      <div className="row2">
        <div className="transport2">
          <button className="tb2 home" title="về đầu (Home)"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'home', p.onHome)}>⏮</button>
          <button className={`tb2 play${p.snap.state === 'playing' ? ' on' : ''}`}
                  title="phát (Space)"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'play', p.onPlay)}>▶</button>
          <button className={`tb2 pause${p.snap.state === 'paused' ? ' on' : ''}`}
                  title="tạm dừng"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'pause', p.onPause)}>❚❚</button>
          <button className="tb2 stop" title="dừng"
                  onClick={(e) => pressWithFlash(e.currentTarget, 'stop', p.onStop)}>■</button>
        </div>

        <span className="pill3 off" title="chưa có chức năng">⚡ AUTO TRIGGER</span>
        <span className="pill3 off" title="LTC hiện điều khiển ở panel bên phải">◪ LTC</span>
        {/* The two tools, driven from here as well as from the timeline itself.
            V and C are the shortcuts; the buttons show which one is armed. */}
        <button className={`tb2 ${p.tool === 'select' ? 'blue' : 'dark'}`}
                data-testid="tool-select" title="chọn / kéo (V)"
                onClick={() => p.onTool('select')}>➤</button>
        <button className={`tb2 ${p.tool === 'cut' ? 'cut' : 'dark'}`}
                data-testid="tool-cut" title="cắt: bấm vào block để bỏ phần sau (C)"
                onClick={() => p.onTool('cut')}>✂</button>
        <span className="field3" title="offset của bài đang sửa">
          OFFSET <b>{frameText(songOffset, p.fps)}</b>
        </span>

        <div className="tvbar">
          {/* Two compact sliders and the music-bus trim. The rails are fixed at 120px
              so the toolbar does not grow into a full-width control strip. */}
          <span className="tv-ico h" title="thu phóng ngang (pixel mỗi frame)">⇔</span>
          <button className="step2" title="thu nhỏ"
                  onClick={() => p.onPxPerFrame(clamp(p.pxPerFrame / STEP_FACTOR, MIN_PX_PER_FRAME, MAX_PX_PER_FRAME))}>−</button>
          <div className="track2" data-testid="zoom-h"
               onPointerDown={(e) => {
                 const el = e.currentTarget;
                 const set = (ev: { clientX: number }) => {
                   const r = el.getBoundingClientRect();
                   const pos = Math.max(0, Math.min(100, ((ev.clientX - r.left) / r.width) * 100));
                   p.onPxPerFrame(round2(posToPx(pos)));
                 };
                 el.setPointerCapture(e.pointerId);
                 set(e);
                 const move = (ev: PointerEvent) => set(ev);
                 const up = () => {
                   el.removeEventListener('pointermove', move);
                   el.removeEventListener('pointerup', up);
                 };
                 el.addEventListener('pointermove', move);
                 el.addEventListener('pointerup', up);
               }}>
            <span className="fill h" style={{ width: `${pxToPos(p.pxPerFrame)}%` }} />
            <span className="thumb h" style={{ left: `${pxToPos(p.pxPerFrame)}%` }} />
          </div>
          <button className="step2" title="phóng to"
                  onClick={() => p.onPxPerFrame(clamp(p.pxPerFrame * STEP_FACTOR, MIN_PX_PER_FRAME, MAX_PX_PER_FRAME))}>+</button>
          <span className="tv-val">{round2(p.pxPerFrame).toFixed(2)} px/f</span>

          <span className="tvsep" />
          <span className="tv-ico v" title="thu phóng dọc (chiều cao làn)">⇕</span>
          <button className="step2" title="làn thấp hơn"
                  onClick={() => p.onRowHeight(clamp(p.rowHeight - ROW_STEP, MIN_ROW_H, MAX_ROW_H))}>−</button>
          <div className="track2" data-testid="zoom-v"
               onPointerDown={(e) => {
                 const el = e.currentTarget;
                 const set = (ev: { clientX: number }) => {
                   const r = el.getBoundingClientRect();
                   const pos = Math.max(0, Math.min(100, ((ev.clientX - r.left) / r.width) * 100));
                   p.onRowHeight(posToRowH(pos));
                 };
                 el.setPointerCapture(e.pointerId);
                 set(e);
                 const move = (ev: PointerEvent) => set(ev);
                 const up = () => {
                   el.removeEventListener('pointermove', move);
                   el.removeEventListener('pointerup', up);
                 };
                 el.addEventListener('pointermove', move);
                 el.addEventListener('pointerup', up);
               }}>
            <span className="fill v" style={{ width: `${rowHToPos(p.rowHeight)}%` }} />
            <span className="thumb v" style={{ left: `${rowHToPos(p.rowHeight)}%` }} />
          </div>
          <button className="step2" title="làn cao hơn"
                  onClick={() => p.onRowHeight(clamp(p.rowHeight + ROW_STEP, MIN_ROW_H, MAX_ROW_H))}>+</button>
          <span className="tv-val">{Math.round(p.rowHeight)} px</span>

          <span className="tvsep" />
          <span className="tv-ico vol" title="âm lượng nhạc ra">♪</span>
          <div className="track2 vol" data-testid="master-gain"
               onPointerDown={(e) => {
                 const el = e.currentTarget;
                 const set = (ev: { clientX: number }) => {
                   const r = el.getBoundingClientRect();
                   const pos = Math.max(0, Math.min(100, ((ev.clientX - r.left) / r.width) * 100));
                   // Percentage of unity: 0 % = silence, 100 % = 0 dB, 110 % = +6 dB.
                   p.onMasterPct(Math.round(pos * 1.1));
                 };
                 el.setPointerCapture(e.pointerId);
                 set(e);
                 const move = (ev: PointerEvent) => set(ev);
                 const up = () => {
                   el.removeEventListener('pointermove', move);
                   el.removeEventListener('pointerup', up);
                 };
                 el.addEventListener('pointermove', move);
                 el.addEventListener('pointerup', up);
               }}>
            <span className="fill vol" style={{ width: `${(p.masterPct / 110) * 100}%` }} />
            <span className="thumb vol" style={{ left: `${(p.masterPct / 110) * 100}%` }} />
          </div>
          <span className="tv-val vol">{p.masterPct === 0 ? '0%' : `${p.masterPct}%`}</span>
        </div>

      </div>
    </div>
  );
}

function frameText(frames: number, fps: number) {
  const n = Math.max(1, Math.round(fps));
  const f = Math.max(0, Math.floor(frames));
  const s = Math.floor(f / n);
  const z = (x: number) => String(x).padStart(2, '0');
  return `${z(Math.floor(s / 3600))}:${z(Math.floor(s / 60) % 60)}:${z(s % 60)}:${z(f % n)}`;
}

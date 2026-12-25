import { useEffect, useMemo, useRef, useState } from 'react';
import {
  api, type Cue, type CueInstance, type MidiModeLearnStatus, type OscArgValue, type OscOutputInfo,
} from './api';
import { frameLabel as tc, parseTimeText } from './uiFormat';
import { formatSmpte, parseSmpte } from './timecode';
import { PALETTE_70, normaliseHex } from './cuePalette';
import { describeOscTarget } from './oscTarget';
import type { AudioClipDto, EnvPointDto } from './api';
import EnvelopeEditor from './EnvelopeEditor';

export const parseTc = parseTimeText;
export { PALETTE_70, normaliseHex };

/**
 * A text field that follows the document but never fights the typist.
 *
 * The old trim inputs were uncontrolled (`defaultValue`): they rendered once and
 * kept whatever they were mounted with, so dragging a clip edge changed the
 * document while the sheet still showed the old seconds. Feeding `value` alone is
 * the opposite failure — a snapshot arrives every 33 ms and would rewrite the
 * field mid-keystroke. So: show the document while unfocused, hold a draft while
 * focused, commit on Enter/blur and discard on Esc.
 */
function SyncedInput({
  value, onCommit, className, testid, disabled, title, spellCheck,
}: {
  value: string;
  onCommit: (raw: string) => void;
  className?: string;
  testid?: string;
  disabled?: boolean;
  title?: string;
  spellCheck?: boolean;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? value;
  const cancelled = useRef(false);
  return (
    <input className={className} data-testid={testid} disabled={disabled} title={title}
           spellCheck={spellCheck}
           value={shown}
           onChange={(e) => setDraft(e.target.value)}
           onFocus={(e) => { setDraft(e.target.value); e.target.select(); }}
           onBlur={() => {
             if (cancelled.current) { cancelled.current = false; return; }
             if (draft === null) return;
             const raw = draft;
             setDraft(null);
             if (raw !== value) onCommit(raw);
           }}
           onKeyDown={(e) => {
             if (e.key === 'Enter') { (e.target as HTMLInputElement).blur(); }
             else if (e.key === 'Escape') {
               cancelled.current = true;
               // Abandon the draft: show the document again, change nothing.
               setDraft(null);
               (e.target as HTMLInputElement).blur();
             }
           }} />
  );
}

function ClipGain({ db, save, invalid }: {
  db: number; save: (value: number) => void; invalid: () => void;
}) {
  // Keep a drag local until release so it produces a single undo step.
  const [draft, setDraft] = useState<number | null>(null);
  const shown = draft ?? db;
  const commit = (value: number) => {
    setDraft(null);
    if (!Number.isFinite(value) || value < -60 || value > 12) return invalid();
    if (value !== db) save(value);
  };
  return (
    <div className="cueinsp-row clip-gain">
      <span className="cueinsp-lbl">Âm lượng</span>
      <input type="range" min="-60" max="12" step="0.1" value={shown}
             data-testid="audio-gain-slider" aria-label="Âm lượng clip nhạc"
             title="Thả để áp dụng · −60 dB tắt tiếng"
             onChange={e => setDraft(e.currentTarget.valueAsNumber)}
             onPointerUp={e => commit(e.currentTarget.valueAsNumber)}
             onPointerCancel={() => setDraft(null)}
             onKeyUp={e => { if (draft !== null) commit(e.currentTarget.valueAsNumber); }}
             onBlur={e => { if (draft !== null) commit(e.currentTarget.valueAsNumber); }} />
      <SyncedInput className="cueinsp-in" testid="audio-gain" value={shown.toFixed(1)}
                   title="Nhập từ −60 đến +12 dB"
                   onCommit={raw => commit(raw.trim() ? Number(raw.trim().replace(',', '.')) : NaN)} />
      <span className="cueinsp-dtext">{shown === -60 ? 'dB · Tắt tiếng' : 'dB'}</span>
      <button type="button" className="cueinsp-ghost" data-testid="audio-gain-reset"
              title="Trả về âm lượng gốc" onClick={() => commit(0)}>0 dB</button>
    </div>
  );
}

function formatOscFloat(value: number): string {
  if (Object.is(value, -0)) return '-0';
  // Nine significant digits suffice to reproduce any finite float32.
  for (let digits = 1; digits <= 9; digits++) {
    const candidate = Number(value.toPrecision(digits));
    if (Math.fround(candidate) === value) return String(candidate);
  }
  return String(value);
}

function OscFloatInput({ value, testid, onValueChange }: {
  value: number;
  testid: string;
  onValueChange: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <input type="number" step={0.01} data-testid={testid}
           value={draft ?? formatOscFloat(value)}
           onChange={({ currentTarget: input }) => {
             setDraft(input.value);
             if (!input.validity.badInput) onValueChange(Number(input.value));
           }}
           onBlur={() => setDraft(null)} />
  );
}

/**
 * Cue / instance editor, a compact band under the timeline.
 *
 * Three states, and the difference between them is what the operator may edit:
 *
 *   none      nothing selected: only the header line is drawn. The band collapses
 *             to one row so the timeline keeps the height.
 *   cue       a cue is selected but no appearance: shared fields (name, address,
 *             mode, colour, SMPTE, outputs, cue switch) are editable; position,
 *             length, hide and delete belong to an appearance, so they are locked.
 *   instance  one appearance is selected: everything above plus its own start,
 *             length, hide flag and delete.
 */
export type InspectorMode = 'none' | 'cue' | 'instance' | 'audio' | 'multi';

interface Props {
  midiModeLearn?: MidiModeLearnStatus | null;
  mode: InspectorMode;
  cue: Cue | null;
  instance: CueInstance | null;
  /** How many times `cue` appears in its own song. */
  count: number;
  /** Every configured OSC destination, for the per-cue routing selector. */
  outputs: OscOutputInfo[];
  /** The switches of the song being edited, and a way to set them. */
  song: { id: string; oscInEnabled: boolean; autoTrigger: boolean } | null;
  /** The audio clip whose properties are being edited, when one is selected. */
  audio?: AudioClipDto | null;
  /** Write one field of an audio clip (source in/out comes from trim). */
  onAudioField?: (id: string, field: string, value: number) => void | Promise<void>;
  /** Project frame rate: length and timecode rows must use the real rate. */
  fps?: number;
  dropFrame?: boolean;
  songLocked?: boolean;
  instanceLocked?: boolean;
  /** Blocks in the current multi-selection, for the colour row. */
  multi?: { ids: string[]; color: string | null };
  /** Recolour every block in `multi` (null clears the override). */
  onMultiColor?: (color: string | null) => void;
  onChanged: () => void;
}

/**
 * One line saying where a cue's mode came from.
 *
 * The distinction matters on stage: "chọn tay" is a decision, "suy ra từ
 * /connected" is the app reading Resolume back, and "kế thừa" means the app had no
 * evidence for the last press and deliberately left the mode alone. Showing a
 * count while a change is pending tells the operator the app is watching, which is
 * the difference between "it hasn't noticed" and "it isn't sure yet".
 */
function modeSourceText(cue: Cue): string {
  switch (cue.mode_source) {
    case 'manual':
      return 'chọn tay';
    case 'resolume':
      return 'từ file .avc đã lưu';
    case 'resolume_live':
      return 'từ Resolume đang chạy';
    case 'midi_learn':
      return 'đã xác nhận qua MIDI Learn';
    case 'state':
      return 'suy ra từ /connected, N lần quan sát'
        .replace('N', String(cue.mode_observations ?? '≥2'));
    case 'inherit':
      return 'kế thừa, chưa rõ';
    default:
      return cue.mode_observations
        ? `mặc định, đang chờ xác nhận (${cue.mode_observations} lần ${cue.observed_class === 'hold' ? 'Piano' : 'Trigger'})`
        : 'mặc định';
  }
}

export default function Inspector({
  mode, cue, instance, audio, midiModeLearn, onAudioField, count, outputs, song, multi, onMultiColor, onChanged, fps: fpsProp, songLocked, instanceLocked, dropFrame = false,
}: Props) {
  const [err, setErr] = useState('');
  const [name, setName] = useState('');
  const [addr, setAddr] = useState('');
  const [hex, setHex] = useState('#46f0b0');
  const [outPop, setOutPop] = useState(false);
  const [warnPop, setWarnPop] = useState(false);
  const [argsOpen, setArgsOpen] = useState(true);
  const [collapsed, setCollapsed] = useState(false);
  /** Address auto-save feedback: typing is enough, no Enter and no blur needed. */
  const [saveState, setSaveState] = useState<'idle' | 'saving' | 'saved'>('idle');
  const outWrap = useRef<HTMLDivElement | null>(null);

  useEffect(() => { setCollapsed(localStorage.getItem('insp.collapsed') === '1'); }, []);
  useEffect(() => { localStorage.setItem('insp.collapsed', collapsed ? '1' : '0'); }, [collapsed]);

  // The rate is the document's, not a constant: a 25 fps show was showing
  // lengths and timecodes computed for 30 fps.
  const fps = Number.isFinite(fpsProp) && (fpsProp ?? 0) > 0 ? fpsProp! : 30;

  useEffect(() => {
    if (cue) { setName(cue.name); setAddr(cue.osc_address); setHex(normaliseHex(cue.color) ?? '#46f0b0'); }
  }, [cue?.id, cue?.name, cue?.osc_address, cue?.color]);
  useEffect(() => { setErr(''); setOutPop(false); setWarnPop(false); setSaveState('idle'); }, [cue?.id, instance?.id, audio?.id]);

  // Click-away for both popovers. They are small and only ever one is open.
  useEffect(() => {
    if (!outPop && !warnPop) return;
    const away = (e: MouseEvent) => {
      if (outPop && !(e.target as Element)?.closest?.('.cueinsp-outwrap')) setOutPop(false);
      if (warnPop && !(e.target as Element)?.closest?.('.cueinsp-warnwrap')) setWarnPop(false);
    };
    document.addEventListener('mousedown', away);
    return () => document.removeEventListener('mousedown', away);
  }, [outPop, warnPop]);

  const write = async (fn: () => Promise<unknown>) => {
    if (!api.isTauri) return false;
    try { await fn(); setErr(''); onChanged(); return true; }
    catch (e) { setErr(String(e)); return false; }
  };

  /**
   * Where a shared field goes.
   *
   * When an appearance is selected the write is sent through it, so the core
   * knows which timeline is being edited; the field itself still lands on the cue,
   * which is what makes one edit update every appearance.
   */
  const setShared = (field: string, value: unknown) => write(async () => {
    if (mode === 'instance' && instance) return api.setInstanceField(instance.id, field, value);
    if (cue) return api.setCueField(cue.id, field, value);
  });

  const setOwn = (field: string, value: unknown) => write(async () => {
    if (mode === 'instance' && instance) return api.setInstanceField(instance.id, field, value);
    if (cue) return api.setCueField(cue.id, field, value);
  });

  /**
   * The address saves itself.
   *
   * Waiting for Enter or blur lost edits: the operator typed an address, pressed
   * a transport button, and the field was never committed. A short debounce keeps
   * typing cheap while making "type it and move on" enough.
   */
  useEffect(() => {
    if (!cue || addr === cue.osc_address) return;
    setSaveState('saving');
    const t = setTimeout(() => {
      void setShared('osc_address', addr).then((ok) => setSaveState(ok ? 'saved' : 'idle'));
    }, 450);
    return () => clearTimeout(t);
  }, [addr, cue?.id, cue?.osc_address]);

  const target = useMemo(() => describeOscTarget(addr), [addr]);

  const args: OscArgValue[] = (mode === 'instance' ? instance?.args : cue?.args) ?? [];
  const setArgs = (next: OscArgValue[]) => setOwn('args', next);

  const hasInstance = mode === 'instance' && !!instance;
  const cueEnabled = cue?.cue_enabled ?? true;
  const instEnabled = instance?.enabled ?? true;
  const hidden = instance?.hidden ?? false;

  /**
   * Routing selection. `null` means "a document from before per-cue routing": the
   * cue goes to every enabled output. An explicit empty list is the operator
   * saying "nowhere", and must be shown as such, not as "all".
   */
  const routed = useMemo(() => cue?.osc_out_ids ?? null, [cue?.osc_out_ids]);
  const outLabel = useMemo(() => {
    // `null` is the ordinary state, not a legacy quirk: the cue follows every
    // connected output, including ones added later. An explicit list is the
    // operator having narrowed it.
    if (routed === null) {
      const enabled = outputs.filter((o) => o.enabled).length;
      return enabled > 0 ? `Tất cả OSC out (${enabled})` : 'Tất cả OSC out';
    }
    if (routed.length === 0) return 'Tắt cả OSC out';
    if (outputs.length > 0 && routed.length === outputs.length) return `Tất cả OSC out (${routed.length})`;
    return `${routed.length} out`;
  }, [routed, outputs.length, outputs]);

  const toggleOutput = (id: string) => {
    const cur = routed ?? outputs.filter((o) => o.enabled).map((o) => o.id);
    const next = cur.includes(id) ? cur.filter((x) => x !== id) : [...cur, id];
    void setShared('osc_out_ids', next);
  };

  /** Warn when a press of "Phát ngay" would go nowhere the operator can see. */
  const warnings = useMemo(() => {
    const list: string[] = [];
    if (outputs.length === 0) {
      list.push('Chưa cấu hình OSC out nào — thêm trong panel OSC.');
    } else if (routed !== null && routed.length === 0) {
      list.push('Không có ngõ ra nào nhận cue này — chọn ít nhất một OSC out.');
    } else {
      const enabledRouted = outputs.filter((o) => o.enabled && (routed === null || routed.includes(o.id)));
      if (enabledRouted.length === 0) {
        list.push('Mọi OSC out của cue này đang TẮT — bấm Kết nối trong panel OSC để gửi.');
      }
    }
    if (!cue?.osc_address.trim()) list.push('Chưa có địa chỉ OSC — cue này sẽ không gửi gì.');
    if (!cueEnabled) list.push('Cue đang TẮT: không lần xuất hiện nào gửi, kể cả khi timeline chạy qua.');
    if (hidden) list.push('Lần xuất hiện này đang Ẩn: mờ trên timeline và không gửi.');
    return list;
  }, [outputs, routed, cue?.osc_address, cueEnabled, hidden]);

  const modeLabel = mode === 'instance' ? 'INSTANCE' : 'CUE';
  const startFrame = instance?.start_frame ?? 0;
  const durFrame = instance?.duration_frames ?? cue?.duration_frames ?? 0;
  const track = instance?.track ?? '';
  const curMode = mode === 'instance' ? (instance?.mode ?? cue?.mode ?? 'trigger') : (cue?.mode ?? 'trigger');

  // ---- an audio clip: its own sheet, not a cue's -------------------------
  //
  // A music clip has a name, a start and a length, plus the source in/out that trim
  // moves. Showing the cue rows for it was the bug: the operator selected the music
  // and the panel still claimed to be a cue.
  if (mode === 'audio' && audio) {
    const saveAudio = (field: string, value: number) => {
      setErr('');
      Promise.resolve(onAudioField?.(audio.id, field, value)).catch(e => setErr(String(e)));
    };
    const durSecs = audio.duration_frames / Math.max(1, fps);
    const inSecs = audio.source_in_secs ?? 0;
    const outSecs = audio.source_out_secs ?? inSecs + durSecs;
    return (
      <section inert={songLocked} className="cueinsp" data-testid="inspector" data-mode="audio">
        <div className="cueinsp-head">
          <span className="cueinsp-vbar audio" />
          <h3>THUỘC TÍNH CUE <span className="mode-badge audio">NHẠC</span></h3>
          <span className="spacer" />
          <button className="cueinsp-ghost" data-testid="insp-collapse"
                  onClick={() => setCollapsed((v) => !v)}>
            {collapsed ? '▾ mở' : '▴ thu gọn'}
          </button>
        </div>

        {!collapsed && (
          <div className="cueinsp-rows" key={audio.id}>
            <div className="cueinsp-row">
              <span className="cueinsp-lbl">Tên clip nhạc</span>
              <input className="cueinsp-in grow" data-testid="audio-name" readOnly
                     value={audio.name || '(chưa đặt tên)'} />
            </div>
            <div className="cueinsp-row">
              <span className="cueinsp-lbl">Thời điểm kích hoạt</span>
              <SyncedInput className="cueinsp-in" testid="audio-start"
                           value={formatSmpte(audio.start_frame, fps, dropFrame)}
                           title="Nhập HH:MM:SS:FF hoặc MM:SS · Enter để áp dụng"
                           onCommit={raw => {
                             const parts = raw.trim().split(/[:;]/);
                             if (parts.length < 2 || parts.length > 4 || parts.some(p => !/^\d{1,2}$/.test(p))) {
                               setErr('Nhập HH:MM:SS:FF, HH:MM:SS hoặc MM:SS.');
                               return;
                             }
                             if (parts.length === 2) parts.unshift('00');
                             if (parts.length === 3) parts.push('00');
                             const fields = parts.map(p => p.padStart(2, '0'));
                             const label = fields.slice(0, 3).join(':') + (dropFrame ? ';' : ':') + fields[3];
                             const frame = parseSmpte(label, fps);
                             if (frame === null) { setErr('Thời điểm kích hoạt không hợp lệ.'); return; }
                             saveAudio('start_frame', frame);
                           }} />
              <span className="cueinsp-lbl">Độ dài</span>
              <input className="cueinsp-in" data-testid="audio-duration" readOnly
                     value={tc(audio.duration_frames, fps)} />
            </div>
            <div className="cueinsp-row">
              <span className="cueinsp-lbl">TRIM IN</span>
              {/* Driven by the document, so dragging an edge moves these numbers
                  in the same frame the timeline redraws. */}
              <SyncedInput className="cueinsp-in" testid="audio-trim-in"
                           value={inSecs.toFixed(2)}
                           onCommit={(raw) => {
                             const v = Number.parseFloat(raw);
                             if (Number.isFinite(v)) saveAudio('source_in_secs', Math.max(0, v));
                           }} />
              <span className="cueinsp-lbl">TRIM OUT</span>
              <SyncedInput className="cueinsp-in" testid="audio-trim-out"
                           value={outSecs.toFixed(2)}
                           onCommit={(raw) => {
                             const v = Number.parseFloat(raw);
                             if (!Number.isFinite(v) || v <= inSecs) {
                               setErr('TRIM OUT phải sau TRIM IN.');
                               return;
                             }
                             const limit = audio.media_duration_secs ?? 0;
                             if (limit > 0 && v > limit) {
                               setErr(`TRIM OUT vượt thời lượng tệp (${limit.toFixed(3)} s).`);
                               return;
                             }
                             setErr('');
                             saveAudio('source_out_secs', v);
                           }} />
            </div>
            <ClipGain db={audio.gain_db ?? 0} save={v => saveAudio('gain_db', v)}
                      invalid={() => setErr('Âm lượng phải từ −60 đến +12 dB.')} />
            {err && <div className="cueinsp-err" role="alert">{err}</div>}
            <div className="cueinsp-row">
              <span className="cueinsp-lbl">Nguồn</span>
              <span className="cueinsp-dtext">
                {audio.media_id ? `media ${audio.media_id.slice(0, 8)}` : '—'}
              </span>
            </div>
          </div>
        )}
      </section>
    );
  }

  // ---- several blocks selected: recolour the group ------------------------
  //
  // A multi-selection has no single cue, so the cue rows would be a lie. Only the
  // colour is shared across blocks that may come from different cues.
  if (mode === 'multi' && multi && multi.ids.length > 0) {
    const ids = multi.ids;
    return (
      <section inert={songLocked} className="cueinsp" data-testid="inspector" data-mode="multi">
        <div className="cueinsp-head">
          <span className="cueinsp-vbar" />
          <h3>THUỘC TÍNH CUE <span className="mode-badge" data-testid="insp-mode">CỤM</span></h3>
          <span className="cueinsp-ctx" data-testid="insp-note">
            {ids.length} block đang chọn
          </span>
          <span className="spacer" />
          <button className="cueinsp-ghost" data-testid="insp-collapse"
                  onClick={() => setCollapsed((v) => !v)}>
            {collapsed ? '▾ mở' : '▴ thu gọn'}
          </button>
        </div>

        {!collapsed && (
          <div className="cueinsp-rows">
            <div className="cueinsp-row">
              <span className="cueinsp-lbl">Màu cụm</span>
              <span className="cueinsp-swatches" data-testid="multi-color-palette">
                {PALETTE_70.map((c) => (
                  <button key={c} type="button" title={c}
                          className={multi.color && normaliseHex(multi.color) === c ? 'on' : ''}
                          style={{ background: c }}
                          data-testid={`multi-color-${c}`}
                          onClick={() => onMultiColor?.(c)} />
                ))}
              </span>
              <input className="cueinsp-hex" data-testid="multi-color-hex"
                     value={multi.color ?? ''} placeholder="— nhiều màu —" spellCheck={false}
                     onChange={(e) => {
                       const n = normaliseHex(e.target.value);
                       if (n) onMultiColor?.(n);
                     }} />
              <button type="button" className="cueinsp-ghost" data-testid="multi-color-reset"
                      title="Bỏ màu riêng, quay về màu của cue"
                      onClick={() => onMultiColor?.(null)}>
                theo cue
              </button>
              <span className="cueinsp-note" data-testid="multi-color-note">
                chỉ {ids.length} block này
              </span>
            </div>
          </div>
        )}
      </section>
    );
  }

  // ---- nothing selected: one header row, by design ------------------------
  if (!cue) {
    return (
      <section inert={songLocked} className="cueinsp cueinsp-lite" data-testid="inspector">
        <div className="cueinsp-head">
          <span className="cueinsp-vbar" />
          <h3>THUỘC TÍNH CUE</h3>
        </div>
      </section>
    );
  }

  const compactH = collapsed ? 26 : undefined;

  return (
    <section inert={songLocked} className="cueinsp" data-testid="inspector" style={{ height: compactH }}>
      <div className="cueinsp-head">
        <span className="cueinsp-vbar" />
        <h3>THUỘC TÍNH CUE <span className="mode-badge" data-testid="insp-mode">{modeLabel}</span></h3>
        <span className="cueinsp-ctx" data-testid="insp-note">
          {instance
            ? `${cue.name} · ${track.toUpperCase()} · lần ${Math.max(1, count)}/${Math.max(1, count)}`
            : `${cue.name} · chưa chọn lần xuất hiện`}
        </span>
        {!cueEnabled && <span className="cueinsp-state">CUE TẮT</span>}
        <span className="spacer" />
        <button className="cueinsp-ghost" data-testid="insp-collapse"
                onClick={() => setCollapsed((v) => !v)}>
          {collapsed ? '▾ mở' : '▴ thu gọn'}
        </button>
      </div>

      {!collapsed && (
        <div className="cueinsp-rows">
          {/* Row 1 — identity and position */}
          <div className="cueinsp-row cueinsp-nowrap">
            <div className="cueinsp-field cueinsp-grow-name">
              <span className="cueinsp-lbl">Tên cue</span>
              <input data-testid="cue-name" value={name}
                     onChange={(e) => setName(e.target.value)}
                     onBlur={() => { if (name !== cue.name) setShared('name', name); }}
                     onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />
            </div>
            <div className="cueinsp-field cueinsp-grow-time">
              <span className="cueinsp-lbl">Kích hoạt</span>
              <SyncedInput className="cueinsp-tc" testid="cue-start"
                           value={hasInstance ? tc(startFrame, fps) : '--:--:--:--'}
                           disabled={!hasInstance}
                           title={hasInstance ? 'Sửa lần xuất hiện đang chọn' : 'Chọn một lần xuất hiện trên timeline'}
                           onCommit={(raw) => {
                             const v = parseTc(raw, fps);
                             if (v === null || !hasInstance) return;
                             void write(() => api.setInstanceField(instance!.id, 'start_frame', v));
                           }} />
            </div>
            <div className="cueinsp-field cueinsp-grow-time">
              <span className="cueinsp-lbl">Độ dài</span>
              <SyncedInput className="cueinsp-tc" testid="cue-duration"
                           value={tc(durFrame, fps)}
                           onCommit={(raw) => {
                             const v = parseTc(raw, fps);
                             if (v === null) return;
                             void write(() => hasInstance
                               ? api.setInstanceField(instance!.id, 'duration_frames', Math.max(1, v))
                               : api.setCueField(cue.id, 'duration_frames', Math.max(1, v)));
                           }} />
            </div>
          </div>

          {/* Row 2 — OSC address, arguments and behaviour */}
          <div className="cueinsp-row cueinsp-osc-row">
            <div className="cueinsp-field cueinsp-grow-osc">
              <span className="cueinsp-lbl">
                Địa chỉ OSC
                <i className="cueinsp-q" title="Nhập đường dẫn OSC. Các ô bên cạnh chỉnh kiểu và giá trị gửi đi.">?</i>
              </span>
              <input data-testid="cue-address" aria-label="Địa chỉ OSC" value={addr} title={addr || undefined} spellCheck={false}
                     placeholder="/composition/layers/1/clips/1/connect"
                     onChange={(e) => setAddr(e.target.value)}
                     onBlur={() => {
                       // Immediate commit on leaving the field; the debounce above
                       // already saved it in almost every case.
                       if (cue && addr !== cue.osc_address) {
                         setSaveState('saving');
                         void setShared('osc_address', addr).then((ok) => setSaveState(ok ? 'saved' : 'idle'));
                       }
                     }}
                     onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />
              <span className={`cueinsp-save ${saveState}`} data-testid="cue-address-save" role="status">
                <span aria-hidden="true" title={saveState === 'saving' ? 'Đang lưu' : saveState === 'saved' ? 'Đã lưu' : undefined}>
                  {saveState === 'saving' ? '…' : saveState === 'saved' ? '✓' : ''}
                </span>
                <span className="cueinsp-save-label">
                  {saveState === 'saving' ? 'Đang lưu' : saveState === 'saved' ? 'Đã lưu' : ''}
                </span>
              </span>
            </div>
            <div className={`cueinsp-osc-params${argsOpen ? ' open' : ''}`}>
              <button type="button" className={`cueinsp-ico ${argsOpen ? 'on' : ''}`}
                      data-testid="cue-args-toggle" aria-label="Tham số OSC"
                      aria-expanded={argsOpen} aria-controls="cue-osc-args"
                      title={`${args.length} tham số OSC · ${hasInstance ? 'Khối trên timeline' : 'Cue gốc'}`}
                      onClick={() => setArgsOpen((v) => !v)}>
                ⚙<sup>{args.length}</sup>
              </button>
              <div className="cueinsp-args-row" id="cue-osc-args" data-testid="cue-args" hidden={!argsOpen}>
                {args.map((a, i) => (
                  <span className="cueinsp-arg" key={i}>
                    <select value={a.type} data-testid={`arg-type-${i}`}
                            onChange={(e) => {
                              const t = e.target.value as OscArgValue['type'];
                              const v = t === 'int' ? 1 : t === 'float' ? 0.0 : t === 'string' ? '' : true;
                              void setArgs(args.map((x, k) => (k === i ? ({ type: t, value: v } as OscArgValue) : x)));
                            }}>
                      <option value="int">int</option>
                      <option value="float">float</option>
                      <option value="string">string</option>
                      <option value="bool">bool</option>
                    </select>
                    {a.type === 'bool' ? (
                      <input type="checkbox" data-testid={`arg-value-${i}`} checked={a.value}
                             onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: e.target.checked } as OscArgValue : x)))} />
                    ) : a.type === 'string' ? (
                      <input data-testid={`arg-value-${i}`} value={String(a.value)}
                             onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: e.target.value } as OscArgValue : x)))} />
                    ) : a.type === 'float' ? (
                      <OscFloatInput key={`${instance?.id ?? cue.id}:${i}`} value={a.value} testid={`arg-value-${i}`}
                                     onValueChange={(value) => void setArgs(args.map((x, k) => (k === i ? { type: 'float', value } : x)))} />
                    ) : (
                      <input type="number" step={1}
                             data-testid={`arg-value-${i}`} value={Number(a.value)}
                             onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: Number(e.target.value) } as OscArgValue : x)))} />
                    )}
                    <button onClick={() => void setArgs(args.filter((_, k) => k !== i))}
                            data-testid={`arg-del-${i}`} title="xoá">×</button>
                  </span>
                ))}
                <button className="cueinsp-qbtn" data-testid="arg-add"
                        onClick={() => void setArgs([...args, { type: 'int', value: 1 }])}>+ tham số</button>
              </div>
            </div>
            <div className="cueinsp-seg" data-testid="cue-mode">
              {(['trigger', 'hold', 'float'] as const).map((m) => (
                <button key={m} className={curMode === m ? 'on' : ''}
                        data-testid={`mode-${m}`}
                        title={m === 'trigger' ? 'Gửi một lần khi bắt đầu'
                          : m === 'hold' ? 'Piano: gửi khi vào, gửi 0 khi ra'
                          : 'Float: lặp payload suốt độ dài'}
                        onClick={() => void setOwn('mode', m)}>
                  {m === 'hold' ? 'Piano' : m === 'float' ? 'Float' : 'Trigger'}
                </button>
              ))}
            </div>
          </div>

          {/* Row 2b — what the address points at, derived (never stored) */}
          <div className="cueinsp-row cueinsp-derived" data-testid="cue-clip-position">
            <span className="cueinsp-lbl">Vị trí clip</span>
            {target.chips.length > 0 ? (
              <>
                <span className="cueinsp-chips">
                  {target.chips.map((c) => <i key={c}>{c}</i>)}
                </span>
              </>
            ) : (
              <span className="cueinsp-dtext muted">
                {addr.trim() ? 'chưa nhận dạng được địa chỉ' : '—'}
              </span>
            )}
          </div>

          {/* Row 2c — a recorded cue: what control it came from, how it learns, and
              where its clip length comes from. Only for performance cues, because
              an ordinary hand-made cue has none of this. */}
          {(cue.recorded_cue || /^\/composition\/layers\/\d+\/clips\/\d+\/connect$/.test(cue.osc_address)) && (
            <div className="cueinsp-row cueinsp-midi" data-testid="cue-midi-row">
              <div className="cueinsp-field cueinsp-grow-name">
                <span className="cueinsp-lbl">Phím MIDI</span>
                <span className="cueinsp-key" data-testid="cue-midi-key">{cue.midi_key ?? '—'}</span>
              </div>
              <button className="cueinsp-ghost" data-testid="cue-learn"
                      title="Giữ và nhả phím một lần để xác nhận mode của clip"
                      onClick={() => {
                        setErr('');
                        void api.midiLearnArm(cue.id, true).then(onChanged)
                          .catch((error) => setErr(String(error)));
                      }}>
                Học
              </button>
              <button className="cueinsp-ghost" data-testid="cue-unlearn"
                      title="Bỏ địa chỉ đã học; cue quay lại trạng thái chưa gán"
                      onClick={() => {
                        setAddr('');
                        void setShared('osc_address', '');
                      }}>
                Bỏ gán
              </button>
              <div className="cueinsp-field cueinsp-grow-name">
                <span className="cueinsp-lbl">
                  Độ dài video
                  <i className="cueinsp-q" title="Đọc từ file composition của Resolume, hoặc gõ tay. Chỉ là thông tin: nó không đổi độ dài khối.">?</i>
                </span>
                <span className="cueinsp-dtext">
                  <SyncedInput className="cueinsp-num" testid="cue-video-length"
                               title="Độ dài clip, tính bằng giây. Gõ tay khi chưa có file .avc."
                               value={cue.video_length_frames != null
                                 ? (cue.video_length_frames / fps).toFixed(3)
                                 : ''}
                               onCommit={(raw) => {
                                 const t = raw.trim();
                                 if (t === '') { void setShared('video_length_frames', null); return; }
                                 const secs = Number(t.replace(',', '.'));
                                 if (!Number.isFinite(secs) || secs < 0) return;
                                 void setShared('video_length_frames', Math.round(secs * fps));
                               }} />
                  s{cue.clip_name ? <em> · {cue.clip_name}</em> : null}
                </span>
              </div>
              <button className="mini-btn" data-testid="cue-take-length"
                      title="Lấy tên và độ dài clip từ Resolume"
                      onClick={() => {
                        void api.resolumeApplyClip(cue.id)
                          .then(onChanged)
                          .catch((e) => setErr(String(e)));
                      }}>Lấy từ Resolume</button>
              <span className="cueinsp-dtext muted" data-testid="cue-rec-note">
                bản ghi MIDI — không nằm trong undo
              </span>
            </div>
          )}

          {/* Row 2c2 — why the mode is what it is. A mode the app inferred is
              never presented as if the operator chose it, and a mode that came
              from behaviour can be overridden by picking one above. */}
          {(cue.recorded_cue || cue.mode_source === 'resolume' || cue.mode_source === 'resolume_live' || midiModeLearn?.cue_id === cue.id) && (
            <div className="cueinsp-row cueinsp-derived" data-testid="cue-mode-source">
              <span className="cueinsp-lbl">
                Chế độ này từ đâu
                <i className="cueinsp-q" title="Trigger/Piano được suy ra từ những gì Resolume báo trên /connected, không phải từ một gói connect 0 lẻ.">?</i>
              </span>
              <span className="cueinsp-dtext">
                {modeSourceText(cue)}
              </span>
              {midiModeLearn?.cue_id === cue.id && (
                <span className="cueinsp-dtext" role="status" data-testid="cue-midi-mode-learn">
                  {midiModeLearn.message}
                </span>
              )}
              {cue.bind_confidence && (
                <span className="cueinsp-dtext muted" data-testid="cue-bind-confidence">
                  · độ tin cậy gán: {cue.bind_confidence === 'state'
                    ? 'cao (clip báo đang chạy)' : 'thấp (chỉ thấy lệnh, chưa thấy trạng thái)'}
                </span>
              )}
            </div>
          )}

          {/* Row 2d — the envelope of a recorded fader. A curve is the whole point
              of recording a continuous control, so it is edited in place. */}
          {instance && instance.mode === 'float' && (
            <div className="cueinsp-row cueinsp-env" data-testid="cue-envelope-row">
              <EnvelopeEditor
                key={instance.id}
                title={target.full || cue.name}
                original={instance.original_envelope}
                onApply={(points, expected, edited) => write(() => points
                  ? api.setInstanceField(instance.id, 'simplify_envelope', {expected, points, edited})
                  : api.setInstanceField(instance.id, 'restore_envelope', true))}
                readOnly={instanceLocked}
                points={(instance.envelope ?? []) as EnvPointDto[]}
                durationFrames={instance.duration_frames}
                fps={fps}
                onChange={(pts) => {
                  void write(() => api.setInstanceField(instance.id, 'envelope', pts));
                }}
              />
            </div>
          )}

          {/* Row 3 — colour, SMPTE, hide */}
          <div className="cueinsp-row">
            <span className="cueinsp-lbl">Màu</span>
            <span className="cueinsp-swatches" data-testid="cue-color-palette">
              {PALETTE_70.map((c) => (
                <button key={c} type="button" title={c}
                        className={normaliseHex(hex) === c ? 'on' : ''}
                        style={{ background: c }}
                        data-testid={`cue-color-${c}`}
                        onClick={() => { setHex(c); void setShared('color', c); }} />
              ))}
            </span>
            <input type="color" className="cueinsp-picker" data-testid="cue-color"
                   value={normaliseHex(hex) ?? '#46f0b0'}
                   title="Màu tuỳ chỉnh"
                   onChange={(e) => { setHex(e.target.value); void setShared('color', e.target.value); }} />
            <input className="cueinsp-hex" value={hex} spellCheck={false} data-testid="cue-color-hex"
                   onChange={(e) => setHex(e.target.value)}
                   onBlur={() => {
                     const n = normaliseHex(hex);
                     if (n) { setHex(n); if (n !== normaliseHex(cue.color)) void setShared('color', n); }
                     else setHex(normaliseHex(cue.color) ?? '#46f0b0');
                   }}
                   onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />
            <div className="cueinsp-field">
              <span className="cueinsp-lbl">SMPTE</span>
              <SyncedInput className="cueinsp-tc cueinsp-smpte" testid="cue-smpte"
                           value={cue.smpte_frame == null ? '--:--:--:--' : formatSmpte(cue.smpte_frame, fps, dropFrame)}
                           title="Mốc phát riêng của cue trong bài đang chạy. Dùng HH:MM:SS:FF hoặc HH:MM:SS;FF cho drop-frame."
                           onCommit={(rawText) => {
                             const raw = rawText.trim();
                             if (raw === '' || raw === '--:--:--:--') {
                               void setShared('smpte_frame', null);
                               return;
                             }
                             const short = !raw.includes(';') && raw.split(':').length < 4;
                             const frame = short ? parseTc(raw, fps) : parseSmpte(raw, fps);
                             if (frame === null) {
                               setErr('Mốc SMPTE không hợp lệ với tốc độ khung hình hiện tại.');
                               return;
                             }
                             void setShared('smpte_frame', frame);
                           }} />
            </div>
            <div className="cueinsp-actions">
              <button className={`cueinsp-ico ${hidden ? 'on' : ''}`}
                      data-testid="cue-hidden"
                      disabled={!hasInstance}
                      title={hasInstance
                        ? (hidden ? 'Đang ẩn: mờ + sọc chéo, không gửi. Bấm để hiện lại.'
                                  : 'Ẩn lần xuất hiện này: mờ + sọc chéo, không gửi')
                        : 'Chọn một lần xuất hiện trên timeline để ẩn'}
                      onClick={() => void write(() => api.setInstanceField(instance!.id, 'hidden', !hidden))}>
                {hidden ? '◨' : '⊘'}
              </button>
            </div>
          </div>

          {/* Row 4 — receiving switches, outputs, warnings, send */}
          <div className="cueinsp-row">
            <span className="cueinsp-lbl">Nhận · Bài</span>
            <button className={`cueinsp-tag ${song?.oscInEnabled ? 'on' : 'off'}`} data-testid="song-osc-in"
                    title="Bài này có nhận OSC vào không (áp dụng cả bài)"
                    onClick={() => song && void write(() => api.setFolderSwitch(song.id, 'osc_in_enabled', !song.oscInEnabled))}>
              OSC: {song?.oscInEnabled ? 'BẬT' : 'TẮT'}
            </button>
            <button className={`cueinsp-tag ${song?.autoTrigger ? 'on' : 'off'}`} data-testid="song-auto-trigger"
                    title="Tin nhắn OSC khớp địa chỉ cue sẽ kích hoạt cue đó"
                    onClick={() => song && void write(() => api.setFolderSwitch(song.id, 'auto_trigger', !song.autoTrigger))}>
              AUTO: {song?.autoTrigger ? 'BẬT' : 'TẮT'}
            </button>
            {song && !(song.oscInEnabled && song.autoTrigger) && (
              <button className="cueinsp-qbtn" data-testid="song-switches-both"
                      onClick={() => void write(async () => {
                        await api.setFolderSwitch(song.id, 'osc_in_enabled', true);
                        await api.setFolderSwitch(song.id, 'auto_trigger', true);
                      })}>Bật cả hai</button>
            )}

            <div className="cueinsp-outwrap" ref={outWrap}>
              <span className="cueinsp-lbl">Gửi tới</span>
              <button className="cueinsp-outbtn" data-testid="cue-outs" onClick={() => setOutPop((v) => !v)}>
                {outLabel} <span className="cueinsp-chev">▾</span>
              </button>
              {outPop && (
                <div className="cueinsp-outpop" data-testid="cue-outs-pop">
                  {outputs.length === 0 && (
                    <div className="cueinsp-outempty">Chưa cấu hình OSC out</div>
                  )}
                  {outputs.map((o) => {
                    // Following "all outputs" means every connected machine is
                    // ticked; unticking one is what converts the cue to an explicit
                    // list, which is the only way to narrow it.
                    const checked = routed === null ? o.enabled : routed.includes(o.id);
                    return (
                      <label key={o.id} data-testid={`cue-out-${o.id}`}>
                        <input type="checkbox" checked={checked} onChange={() => toggleOutput(o.id)} />
                        <span>{o.name}</span>
                        <span className="cueinsp-addr">{o.host}:{o.port}{o.enabled ? '' : ' · TẮT'}</span>
                      </label>
                    );
                  })}
                  {routed !== null && routed.length === 0 && (
                    <div className="cueinsp-outempty">Chưa chọn out nào — cue sẽ không gửi tới máy.</div>
                  )}
                </div>
              )}
            </div>

            {warnings.length > 0 && (
              <div className="cueinsp-warnwrap">
                <button className="cueinsp-warnchip" data-testid="cue-warn"
                        onClick={() => setWarnPop((v) => !v)}>
                  ! {warnings.length} cảnh báo
                </button>
                {warnPop && (
                  <div className="cueinsp-warnpop" data-testid="cue-warn-pop">
                    {warnings.map((w, i) => (
                      <div className="cueinsp-w" key={i}><span className="ic">!</span><span>{w}</span></div>
                    ))}
                  </div>
                )}
              </div>
            )}

            <span className="spacer" />

            <label className="cueinsp-chk" title="Bật cue: tắt thì mọi lần xuất hiện đều không gửi">
              <input type="checkbox" checked={cueEnabled} data-testid="cue-enabled"
                     onChange={(e) => void setShared('cue_enabled', e.target.checked)} />
              Bật cue
            </label>
            <button className="cueinsp-primary" data-testid="cue-send-now"
                    title="Gửi OSC ngay, kể cả khi cue tắt hoặc bị ẩn"
                    onClick={() => void write(() => api.sendCueNow(cue.id, instance?.id ?? null))}>
              ▶ Phát ngay
            </button>
            <button className="cueinsp-trash" data-testid="cue-delete" disabled={!hasInstance}
                    title={hasInstance ? 'Xoá lần xuất hiện đang chọn (xoá cả cue: chuột phải trong danh sách cue)' : 'Chọn một lần xuất hiện để xoá'}
                    onClick={() => void write(() => api.removeInstance(instance!.id))}>
              <svg viewBox="0 0 16 16" aria-hidden="true">
                <path d="M2.5 4.5h11M6 4.5V2.5h4v2M4 4.5l.7 9h6.6l.7-9M6.5 7v4M9.5 7v4" />
              </svg>
            </button>
          </div>

          {!hasInstance && (
            <div className="cueinsp-hint" data-testid="insp-locked-hint">
              Chưa chọn lần xuất hiện: Kích hoạt, Ẩn clip và nút xoá tạm khoá. Bấm một cue trên timeline để mở.
            </div>
          )}
          {err && <div className="cueinsp-err" data-testid="cue-err">{err}</div>}
        </div>
      )}
    </section>
  );
}

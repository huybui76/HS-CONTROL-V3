import { useEffect, useState } from 'react';
import { api, type Cue, type CueInstance, type OscArgValue } from './api';
import { SONG_COLORS, frameLabel as tc, parseTimeText } from './uiFormat';

export const parseTc = parseTimeText;

/**
 * Cue / instance editor, rendered as a band under the timeline.
 *
 * The four modes exist because a cue is a *definition* and an instance is an
 * *appearance*, and the two carry different fields:
 *
 *   none      nothing selected
 *   cue (0/1) the whole definition is editable, and when the cue appears exactly
 *             once its single appearance's position/length ride along
 *   cue (2+)  only the colour is editable here; position/length/args belong to
 *             individual appearances, so the operator must pick one
 *   instance  shared fields (name/address/colour) write through to the cue and
 *             every appearance updates; private fields touch only this one
 */
export type InspectorMode = 'none' | 'cue' | 'instance';

interface Props {
  mode: InspectorMode;
  cue: Cue | null;
  instance: CueInstance | null;
  /** How many times `cue` appears in its own song. */
  count: number;
  onChanged: () => void;
}

export default function Inspector({ mode, cue, instance, count, onChanged }: Props) {
  const [err, setErr] = useState('');
  const [name, setName] = useState('');
  const [addr, setAddr] = useState('');
  const [height, setHeight] = useState(148);
  const [collapsed, setCollapsed] = useState(false);

  // Remember the band height for this session only: it is a workspace preference,
  // not part of the show document.
  useEffect(() => {
    const v = Number(localStorage.getItem('insp.height'));
    if (Number.isFinite(v) && v > 60) setHeight(v);
    setCollapsed(localStorage.getItem('insp.collapsed') === '1');
  }, []);
  useEffect(() => {
    localStorage.setItem('insp.height', String(height));
    localStorage.setItem('insp.collapsed', collapsed ? '1' : '0');
  }, [height, collapsed]);

  const fps = 30;

  useEffect(() => {
    if (cue) { setName(cue.name); setAddr(cue.osc_address); }
  }, [cue?.id, cue?.name, cue?.osc_address]);
  useEffect(() => { setErr(''); }, [cue?.id, instance?.id]);

  /** Colour-only mode: the cue appears many times, so the rest is per-instance. */
  const colourOnly = mode === 'cue' && count >= 2;
  const sharedDisabled = colourOnly;

  const write = async (fn: () => Promise<unknown>) => {
    if (!api.isTauri) return;
    try { await fn(); setErr(''); onChanged(); }
    catch (e) { setErr(String(e)); }
  };

  // Field routing: shared fields go to the cue when nothing more specific is
  // selected, and through the instance when one is (so the core knows the context).
  const setField = (field: string, value: unknown) => write(async () => {
    if (mode === 'instance' && instance) return api.setInstanceField(instance.id, field, value);
    if (cue) return api.setCueField(cue.id, field, value);
  });

  const modeLabel = mode === 'instance' ? 'INSTANCE'
    : mode === 'cue' && count >= 2 ? `CUE · ${count} LẦN`
    : mode === 'cue' && count === 1 ? 'CUE · 1 LẦN'
    : 'CUE';

  if (!cue) {
    return (
      <section className="insp" data-testid="inspector">
        <h3>THUỘC TÍNH</h3>
        <div className="k dim" data-testid="insp-empty">Chọn một cue hoặc một lần xuất hiện trên timeline</div>
      </section>
    );
  }

  const args: OscArgValue[] = (mode === 'instance' ? instance?.args : cue.args) ?? [];
  const setArgs = (next: OscArgValue[]) => write(async () => {
    if (mode === 'instance' && instance) return api.setInstanceField(instance.id, 'args', next);
    return api.setCueField(cue.id, 'args', next);
  });

  const enabled = mode === 'instance' ? (instance?.enabled ?? true) : cue.enabled;
  const curMode = mode === 'instance' ? (instance?.mode ?? cue.mode) : cue.mode;
  const startFrame = instance?.start_frame ?? 0;
  const durFrame = instance?.duration_frames ?? cue.duration_frames;
  const track = instance?.track ?? 'v1';

  const startDrag = (e: React.PointerEvent) => {
    e.preventDefault();
    const y0 = e.clientY;
    const h0 = height;
    const move = (ev: PointerEvent) => setHeight(Math.min(520, Math.max(96, h0 - (ev.clientY - y0))));
    const up = () => { window.removeEventListener('pointermove', move); window.removeEventListener('pointerup', up); };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  return (
    <section className="insp inspband" data-testid="inspector"
             style={{ height: collapsed ? 26 : height, overflowY: collapsed ? 'hidden' : 'auto' }}>
      <div className="insp-grab" onPointerDown={startDrag} data-testid="insp-grab"
           title="kéo để đổi chiều cao"
           style={{ position: 'absolute', top: 0, left: '50%', transform: 'translateX(-50%)',
                    width: 44, height: 5, borderRadius: 3, background: '#3a3942', cursor: 'row-resize' }} />

      <div className="insp-head">
        <h3>THUỘC TÍNH <span className="mode-badge" data-testid="insp-mode">{modeLabel}</span></h3>
        {colourOnly && (
          <span className="warn" data-testid="insp-note">
            Cue này có {count} lần trên timeline — chỉ sửa được màu ở đây; chọn một lần trên timeline để sửa phần còn lại
          </span>
        )}
        {mode === 'instance' && instance && (
          <span className="warn" data-testid="insp-note">
            Đang sửa lần xuất hiện @ {tc(startFrame, fps)} · {track.toUpperCase()}
          </span>
        )}
        <span className="spacer" />
        <button onClick={() => setCollapsed((v) => !v)} data-testid="insp-collapse">
          {collapsed ? '▾ mở' : '▴ thu gọn'}
        </button>
      </div>

      {!collapsed && (
        <div className="insp-body">
          <div className="insp-row">
            <label>TÊN
              <input data-testid="cue-name" value={name} disabled={sharedDisabled}
                     onChange={(e) => setName(e.target.value)}
                     onBlur={() => setField('name', name)}
                     onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />
            </label>
            <label>KÍCH HOẠT
              <input data-testid="cue-start" key={`start-${instance?.id ?? cue.id}-${startFrame}`}
                     defaultValue={tc(startFrame, fps)}
                     disabled={colourOnly || mode === 'cue' && count === 0}
                     onBlur={(e) => {
                       const v = parseTc(e.target.value, fps);
                       if (v === null) return;
                       void write(() => mode === 'instance' && instance
                         ? api.setInstanceField(instance.id, 'start_frame', v)
                         : Promise.resolve());
                     }} />
            </label>
            <label>ĐỘ DÀI
              <input data-testid="cue-duration" key={`dur-${instance?.id ?? cue.id}-${durFrame}`}
                     defaultValue={tc(durFrame, fps)}
                     disabled={colourOnly}
                     onBlur={(e) => {
                       const v = parseTc(e.target.value, fps);
                       if (v === null) return;
                       void write(() => mode === 'instance' && instance
                         ? api.setInstanceField(instance.id, 'duration_frames', Math.max(1, v))
                         : api.setCueField(cue.id, 'duration_frames', Math.max(1, v)));
                     }} />
            </label>
            <button className="go" data-testid="cue-send-now"
                    onClick={() => {
                      if (instance) void write(() => api.setInstanceField(instance.id, 'enabled', true));
                    }}
                    title="gửi ngay qua router, tuân theo SAFE/LIVE">▶ Phát ngay</button>
          </div>

          <div className="insp-row">
            <label style={{ flex: 2 }}>OSC
              <input data-testid="cue-address" value={addr} disabled={sharedDisabled} spellCheck={false}
                     onChange={(e) => setAddr(e.target.value)}
                     onBlur={() => setField('osc_address', addr)}
                     onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />
            </label>
            <label>TRACK
              <input data-testid="cue-track" value={track.toUpperCase()} disabled={colourOnly || mode !== 'instance'}
                     onBlur={(e) => {
                       const t = e.target.value.trim().toLowerCase();
                       if (mode === 'instance' && instance && t) void write(() => api.setInstanceField(instance.id, 'track', t));
                     }} />
            </label>
            <div className="seg" data-testid="cue-mode">
              {(['trigger', 'hold', 'float'] as const).map((m) => (
                <button key={m} className={curMode === m ? 'on' : ''}
                        disabled={colourOnly}
                        data-testid={`mode-${m}`}
                        onClick={() => void write(() => mode === 'instance' && instance
                          ? api.setInstanceField(instance.id, 'mode', m)
                          : api.setCueField(cue.id, 'mode', m))}>
                  {m === 'hold' ? 'Piano' : m === 'float' ? 'Float' : 'Trigger'}
                </button>
              ))}
            </div>
            <label className="chk">
              <input type="checkbox" checked={enabled} disabled={colourOnly} data-testid="cue-enabled"
                     onChange={(e) => void write(() => mode === 'instance' && instance
                       ? api.setInstanceField(instance.id, 'enabled', e.target.checked)
                       : api.setCueField(cue.id, 'enabled', e.target.checked))} />
              gửi
            </label>
          </div>

          <div className="insp-row">
            <label className="chk" style={{ gap: 6 }}>MÀU
              <span className="swatches">
                {SONG_COLORS.map((c) => (
                  <i key={c} style={{ background: c }} className={cue.color === c ? 'on' : ''}
                     data-testid={`cue-color-${c}`}
                     onClick={() => void setField('color', c)} />
                ))}
              </span>
            </label>
            <input type="color" data-testid="cue-color" value={cue.color || '#4aa3e0'}
                   onChange={(e) => void setField('color', e.target.value)} />
          </div>

          <div className="insp-row">
            <label style={{ flex: 1 }}>THAM SỐ</label>
            <ul className="args" data-testid="cue-args">
              {args.map((a, i) => (
                <li key={i}>
                  <select value={a.type} data-testid={`arg-type-${i}`} disabled={colourOnly}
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
                    <input type="checkbox" data-testid={`arg-value-${i}`} checked={a.value} disabled={colourOnly}
                           onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: e.target.checked } as OscArgValue : x)))} />
                  ) : a.type === 'string' ? (
                    <input data-testid={`arg-value-${i}`} value={String(a.value)} disabled={colourOnly}
                           onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: e.target.value } as OscArgValue : x)))} />
                  ) : (
                    <input type="number" step={a.type === 'float' ? 0.01 : 1}
                           data-testid={`arg-value-${i}`} value={Number(a.value)} disabled={colourOnly}
                           onChange={(e) => void setArgs(args.map((x, k) => (k === i ? { ...x, value: Number(e.target.value) } as OscArgValue : x)))} />
                  )}
                  <button onClick={() => void setArgs(args.filter((_, k) => k !== i))}
                          data-testid={`arg-del-${i}`} disabled={colourOnly} title="xoá">×</button>
                </li>
              ))}
            </ul>
            <button data-testid="arg-add" disabled={colourOnly}
                    onClick={() => void setArgs([...args, { type: 'int', value: 1 }])}>+ tham số</button>
          </div>
        </div>
      )}

      {cue.osc_address === '' && (
        <div className="msg warn" data-testid="cue-inert">
          Chưa có địa chỉ OSC — cue này sẽ không gửi gì
        </div>
      )}
      {err && <div className="msg err" data-testid="cue-err">{err}</div>}
    </section>
  );
}

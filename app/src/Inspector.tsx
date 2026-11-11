import { useEffect, useState } from 'react';
import { api, type Cue, type OscArgValue } from './api';

// Cue editor. Every field writes through to the core immediately; the core is the
// source of truth and validates (OSC address must start with '/', colour must be
// hex, duration >= 1 frame).
export default function Inspector({ cue, onChanged }: { cue: Cue | null; onChanged: () => void }) {
  const [err, setErr] = useState('');
  const [name, setName] = useState('');
  const [addr, setAddr] = useState('');
  const [start, setStart] = useState(0);
  const [dur, setDur] = useState(90);

  useEffect(() => {
    if (!cue) return;
    setName(cue.name);
    setAddr(cue.osc_address);
    setStart(cue.trigger_frame);
    setDur(cue.duration_frames);
  }, [cue?.id, cue?.name, cue?.osc_address, cue?.trigger_frame, cue?.duration_frames]);

  // clear a stale error only when the selection changes
  useEffect(() => { setErr(''); }, [cue?.id]);

  if (!cue) {
    return (
      <section className="insp" data-testid="inspector">
        <h3>CUE</h3>
        <div className="k dim" data-testid="insp-empty">no cue selected</div>
      </section>
    );
  }

  const set = async (field: string, value: unknown) => {
    if (!api.isTauri) return;
    try { await api.setCueField(cue.id, field, value); setErr(''); onChanged(); }
    catch (e) { setErr(String(e)); }
  };

  const setArgs = (args: OscArgValue[]) => set('args', args);

  const args: OscArgValue[] = cue.args ?? [];
  const addArg = () => setArgs([...args, { type: 'int', value: 1 }]);
  const removeArg = (i: number) => setArgs(args.filter((_, k) => k !== i));
  const updateArg = (i: number, patch: Partial<OscArgValue>) => {
    const next = args.map((a, k) => (k === i ? ({ ...a, ...patch } as OscArgValue) : a));
    setArgs(next);
  };
  const changeArgType = (i: number, t: OscArgValue['type']) => {
    const v = t === 'int' ? 1 : t === 'float' ? 0.0 : t === 'string' ? '' : true;
    const next = args.map((a, k) => (k === i ? ({ type: t, value: v } as OscArgValue) : a));
    setArgs(next);
  };

  return (
    <section className="insp" data-testid="inspector">
      <h3>CUE <span className="dim">{cue.id}</span></h3>

      <label>NAME</label>
      <input data-testid="cue-name" value={name}
             onChange={(e) => setName(e.target.value)}
             onBlur={() => set('name', name)}
             onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />

      <label>MODE</label>
      <div className="seg" data-testid="cue-mode">
        {(['trigger', 'hold', 'float'] as const).map((m) => (
          <button key={m} className={cue.mode === m ? 'on' : ''}
                  data-testid={`mode-${m}`}
                  onClick={() => set('mode', m)}>
            {m === 'hold' ? 'Piano' : m === 'float' ? 'Float' : 'Trigger'}
          </button>
        ))}
      </div>

      <label>OSC ADDRESS</label>
      <input data-testid="cue-address" value={addr} spellCheck={false}
             onChange={(e) => setAddr(e.target.value)}
             onBlur={() => set('osc_address', addr)}
             onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }} />

      <label>ARGS</label>
      <ul className="args" data-testid="cue-args">
        {args.map((a, i) => (
          <li key={i}>
            <select value={a.type} data-testid={`arg-type-${i}`}
                    onChange={(e) => changeArgType(i, e.target.value as OscArgValue['type'])}>
              <option value="int">int</option>
              <option value="float">float</option>
              <option value="string">string</option>
              <option value="bool">bool</option>
            </select>
            {a.type === 'bool' ? (
              <input type="checkbox" data-testid={`arg-value-${i}`} checked={a.value}
                     onChange={(e) => updateArg(i, { value: e.target.checked } as Partial<OscArgValue>)} />
            ) : a.type === 'string' ? (
              <input data-testid={`arg-value-${i}`} value={String(a.value)}
                     onChange={(e) => updateArg(i, { value: e.target.value } as Partial<OscArgValue>)} />
            ) : (
              <input type="number" step={a.type === 'float' ? 0.01 : 1}
                     data-testid={`arg-value-${i}`} value={Number(a.value)}
                     onChange={(e) => updateArg(i, { value: Number(e.target.value) } as Partial<OscArgValue>)} />
            )}
            <button onClick={() => removeArg(i)} data-testid={`arg-del-${i}`} title="remove">×</button>
          </li>
        ))}
        {args.length === 0 && <li className="dim">no arguments (send on trigger only)</li>}
      </ul>
      <button onClick={addArg} data-testid="arg-add">+ argument</button>

      <label>TRIGGER</label>
      <div className="row2">
        <input type="number" min={0} value={start} data-testid="cue-start"
               onChange={(e) => setStart(Number(e.target.value))}
               onBlur={() => set('trigger_frame', Math.max(0, start))} />
        <span className="dim">frames</span>
        <input type="number" min={1} value={dur} data-testid="cue-duration"
               onChange={(e) => setDur(Number(e.target.value))}
               onBlur={() => set('duration_frames', Math.max(1, dur))} />
        <span className="dim">len</span>
      </div>

      <label>COLOUR</label>
      <input value={cue.color} data-testid="cue-color"
             onChange={(e) => set('color', e.target.value)} />

      <label className="chk">
        <input type="checkbox" checked={cue.enabled} data-testid="cue-enabled"
               onChange={(e) => set('enabled', e.target.checked)} />
        enabled (sends when triggered)
      </label>

      {!cue.osc_address && (
        <div className="msg warn" data-testid="cue-inert">
          no OSC address — this cue will not send anything
        </div>
      )}
      {err && <div className="msg err" data-testid="cue-err">{err}</div>}
    </section>
  );
}

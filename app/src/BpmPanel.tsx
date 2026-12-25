import { useState, useEffect, useMemo, useRef } from 'react';
import { api, type Snapshot } from './api';
import Modal from './Modal';
import { defaults, styles, generate, layerOf, type Beat, type Rule, type Bin } from './bpm';
import { useTempoInput } from './useTempoInput';
import './bpm.css';

const empty = { bpm: 0, phase: 0, confidence: 0 };
const key = 'hs.bpm.myStyle.v1';
function wave(bins: Bin[]) {
  const step = Math.max(1, Math.ceil(bins.length / 650));
  const samples = [];
  for (let i = 0; i < bins.length; i += step)
    samples.push(Math.max(...bins.slice(i, i + step).map((v) => v[0])));
  const peak = Math.max(0.01, ...samples);
  return samples
    .map((s, i) => 'M' + (i * 800) / samples.length + ' ' + (75 - (70 * s) / peak) + 'v' + (140 * s) / peak)
    .join('');
}
export default function BpmPanel({
  snap,
  fps,
  close,
  refresh,
}: {
  snap: Snapshot;
  fps: number;
  close: () => void;
  refresh: () => Promise<void>;
}) {
  const song = snap.active_folder;
  const clips = snap.clips.filter((c) => c.folder_id === song && c.media_id);
  const [id, setId] = useState(clips[0]?.id ?? '');
  const clip = clips.find((c) => c.id === id);
  const live = snap.transport_mode === 'live';
  const safe = !live && snap.state !== 'playing' && !snap.chase_enabled;
  const locked = snap.folders.find((f) => f.id === song)?.edit_locked;
  const [fx, setFx] = useState(false),
    [source, setSource] = useState('NHẠC'),
    [device, setDevice] = useState('');
  const { devices, meter } = useTempoInput(source, device);
  const [bins, setBins] = useState<Bin[]>([]),
    [reading, setReading] = useState(empty);
  const [busy, setBusy] = useState(false),
    [revision, setRevision] = useState(''),
    [msg, setMsg] = useState('');
  const [offset, setOffset] = useState(0),
    [factor, setFactor] = useState(1),
    [anchor, setAnchor] = useState<number | null>(null);
  const [output, setOutput] = useState(''),
    [sync, setSync] = useState(false);
  const [rules, setRules] = useState(defaults),
    [style, setStyle] = useState(styles[0]);
  const [density, dense] = useState(100),
    [intensity, level] = useState(100),
    [variation, vary] = useState(20);
  const [allowed, allow] = useState(''),
    [preview, show] = useState(false);
  const [grid, setGrid] = useState<{ beats: Beat[]; key: string }>({ beats: [], key: '' });
  const worker = useRef<Worker | null>(null),
    generation = useRef(0),
    taps = useRef<number[]>([]);
  const file = source === 'NHẠC';
  const input = file || source === 'TAP' ? reading : meter;
  const bpm = input.bpm * factor;
  const phase = (anchor ?? input.phase) + offset / 1000;
  const layers = allowed
    .split(/[, ]+/)
    .map(Number)
    .filter((n) => Number.isInteger(n) && n > 0);
  const target = snap.osc_outputs?.find((o) => o.id === output && o.enabled);
  const existing = useMemo(
    () =>
      snap.instances.filter(
        (i) =>
          i.folder_id === song &&
          i.cue_id.startsWith('hsfx-' + id.length + '-' + id + '-') &&
          i.id.startsWith('hsbeat-'),
      ).length,
    [snap.instances, song, id],
  );
  const [confirm, setConfirm] = useState<null | 'remove' | 'apply'>(null);
  const [now, setNow] = useState(performance.now() / 1000);
  useEffect(() => {
    const timer = setInterval(() => setNow(performance.now() / 1000), 50);
    return () => clearInterval(timer);
  }, []);
  const seconds =
    file && clip && bins.length ? ((snap.playhead ?? snap.frame) - clip.start_frame) / fps : now;
  const beat = Math.floor(((seconds - phase) * bpm) / 60);
  const windowSize = file ? Math.min(800, bins.length) : meter.bins.length;
  const windowStart = file
    ? Math.min(Math.max(0, Math.floor(seconds * 10) * 10 - 200), bins.length - windowSize)
    : Math.round(now * 100) - windowSize;
  const graph = useMemo(
    () => wave(file ? bins.slice(windowStart, windowStart + windowSize) : meter.bins),
    [file, bins, meter.bins, windowStart, windowSize],
  );
  const marks: number[] = [];
  if (bpm && windowSize) {
    const interval = 6000 / bpm;
    for (
      let at = phase * 100 + Math.ceil((windowStart - phase * 100) / interval) * interval;
      at < windowStart + windowSize;
      at += interval
    )
      marks.push(((at - windowStart) * 800) / windowSize);
  }
  const gridKey = JSON.stringify([revision, bpm, phase]);
  const occupied = useMemo(() => {
    if (!clip) return [];
    const cues = new Map(snap.cues.map((c) => [c.id, c]));
    return snap.instances.flatMap((i) => {
      if (
        i.folder_id !== song ||
        !i.enabled ||
        i.hidden ||
        (i.id.startsWith('hsbeat-') && i.cue_id.startsWith('hsfx-' + id.length + '-' + id + '-'))
      )
        return [];
      const c = cues.get(i.cue_id);
      if (!c || c.cue_enabled === false || (output && c.osc_out_ids && !c.osc_out_ids.includes(output)))
        return [];
      const start = i.start_frame - clip.start_frame;
      return [{ layer: layerOf(c.osc_address), start, end: start + Math.max(1, i.duration_frames) }];
    });
  }, [clip, song, id, output, snap.cues, snap.instances]);
  const events = useMemo(
    () =>
      grid.key === gridKey && clip && file && safe
        ? generate(
            grid.beats,
            rules,
            fps,
            clip.duration_frames,
            style,
            density,
            intensity,
            variation,
            occupied,
          )
        : [],
    [grid, gridKey, clip, file, safe, rules, fps, style, density, intensity, variation, occupied],
  );
  function cancel() {
    generation.current++;
    worker.current?.terminate();
    worker.current = null;
    if (api.isTauri) void api.cancelBpm().catch(() => {});
  }
  function clear() {
    cancel();
    setBusy(false);
    setBins([]);
    setReading(empty);
    setRevision('');
    setGrid({ beats: [], key: '' });
    setAnchor(null);
    setFactor(1);
    show(false);
    setMsg('');
    setSync(false);
    taps.current = [];
  }
  useEffect(() => () => cancel(), []);
  useEffect(() => {
    if (live) {
      setConfirm(null);
      cancel();
      setBusy(false);
      show(false);
    } else setSync(false);
  }, [live]);
  useEffect(() => {
    if (!safe && busy) {
      cancel();
      setBusy(false);
      setMsg('Đã dừng phân tích');
    }
  }, [safe, busy]);
  useEffect(() => {
    if (!file || !safe || !revision || !bpm) return;
    if (!worker.current && bins.length) {
      const w = new Worker(new URL('./bpm.worker.ts', import.meta.url), { type: 'module' });
      worker.current = w;
      w.onmessage = ({ data }) => {
        if (data.beats && worker.current === w) setGrid(data);
      };
      w.postMessage({ restore: bins });
    }
    worker.current?.postMessage({ key: gridKey, bpm, phase });
  }, [gridKey, file, safe]);
  useEffect(() => {
    show(false);
    setConfirm(null);
  }, [gridKey, rules, style, density, intensity, variation, allowed, output]);
  const error = (e: unknown) => setMsg(String(e));
  async function analyze() {
    if (!safe || !clip) return;
    clear();
    setBusy(true);
    const ticket = generation.current;
    try {
      const [rev, data] = await api.analyzeBpm(song, id);
      if (ticket !== generation.current) return;
      const w = new Worker(new URL('./bpm.worker.ts', import.meta.url), { type: 'module' });
      worker.current = w;
      w.onmessage = ({ data: result }) => {
        if (ticket !== generation.current) return;
        if (result.reading) {
          setReading(result.reading);
          setBins(data);
          setRevision(rev);
          setBusy(false);
          if (!result.reading.bpm) setMsg('Chưa bắt được nhịp. Dùng TAP để đặt tempo cho clip.');
        } else setGrid(result);
      };
      w.onerror = () => {
        setMsg('Không xử lý được nhịp');
        setBusy(false);
      };
      w.postMessage({ bins: data });
    } catch (e) {
      if (ticket === generation.current) {
        error(e);
        setBusy(false);
      }
    }
  }
  function tap() {
    const t = performance.now() / 1000;
    if ((!file || !bins.length) && source !== 'TAP') {
      clear();
      setSource('TAP');
    }
    const a = taps.current;
    if (t - a[a.length - 1] > 2) a.length = 0;
    if (t - a[a.length - 1] < 0.15) return;
    a.push(t);
    if (a.length > 8) a.shift();
    setFactor(1);
    setAnchor(file && bins.length ? Math.max(0, seconds) : t);
    if (a.length > 1) setReading({ bpm: (60 * (a.length - 1)) / (t - a[0]), confidence: 0, phase: 0 });
  }
  const canSync =
    live && !!target && bpm >= 30 && bpm <= 400 && (input.confidence >= 35 || taps.current.length >= 2);
  const rounded = Math.round(bpm * 10) / 10;
  useEffect(() => {
    if (!sync) return;
    if (!canSync) {
      setSync(false);
      return;
    }
    const timer = setTimeout(() => void api.bpmControl('tempo', output, rounded).catch(error), 350);
    return () => clearTimeout(timer);
  }, [sync, canSync, rounded, output]);
  function change(i: number, patch: Partial<Rule>) {
    setRules((list) => list.map((r, j) => (i === j ? { ...r, ...patch } : r)));
  }
  async function learn(i: number) {
    const address = (await api.oscLog()).recent.find((x) =>
      x.address.startsWith('/composition/layers/'),
    )?.address;
    if (address) change(i, { address, on: false });
    else setMsg('Chưa nhận OSC layer');
  }
  async function apply(remove: boolean) {
    if (!clip || !safe || locked || busy) return;
    const count = remove ? 0 : events.length;
    if (!remove && (!preview || !count || !target || !revision)) return;
    setConfirm(null);
    setBusy(true);
    try {
      const rev = remove ? (await api.projectStatus()).revision : revision;
      await api.applyBpm(song, id, output, layers, remove ? [] : events, rev);
      await refresh();
      clear();
      setMsg(remove ? 'Đã gỡ FX' : 'Đã tạo ' + count + ' cue FX · Auto Effect vẫn tắt');
    } catch (e) {
      error(e);
    } finally {
      setBusy(false);
    }
  }
  function preset(name: string) {
    setStyle(name);
    if (name === 'My Style') {
      try {
        const saved = JSON.parse(localStorage.getItem(key) ?? 'null');
        if (saved) {
          setRules(saved.rules.map((r: Rule) => ({ ...r, on: false })));
          dense(saved.density);
          level(saved.intensity);
          vary(saved.variation);
        }
      } catch {
        setMsg('Không đọc được preset');
      }
    }
  }
  useEffect(() => {
    preset('My Style');
  }, []);
  const outputs = (
    <select
      aria-label="Đầu ra Resolume"
      value={output}
      onChange={(e) => {
        setSync(false);
        setOutput(e.target.value);
      }}
    >
      <option value="">Chọn OSC out</option>
      {snap.osc_outputs
        ?.filter((o) => o.enabled)
        .map((o) => (
          <option key={o.id} value={o.id}>
            {o.name} · {o.host}
          </option>
        ))}
    </select>
  );
  return (
    <Modal className="bpmBox" aria-label="BPM & Auto Effect" onDismiss={close}>
      <header>
        <strong>♫　 BPM &amp; AUTO EFFECT</strong>
        <span className="spacer" />
        <b className="orange">{live ? 'LIVE' : 'SAFE'}</b>
        <button aria-label="Đóng" onClick={close}>
          ×
        </button>
      </header>
      <nav>
        {['BPM', 'AUTO EFFECT'].map((v, i) => (
          <button
            key={v}
            aria-pressed={fx === !!i}
            onClick={() => {
              setFx(!!i);
              setConfirm(null);
            }}
          >
            {v}
          </button>
        ))}
      </nav>
      <main>
        {!fx && (
          <div className="line">
            <b>NGUỒN</b>
            {['AUX', 'MIC', 'NHẠC', 'TAP'].map((v) => (
              <button
                key={v}
                aria-pressed={source === v}
                onClick={() => {
                  clear();
                  setSource(v);
                  setDevice('');
                }}
              >
                {v}
              </button>
            ))}
            {!file && source !== 'TAP' && (
              <>
                <select aria-label="Thiết bị" value={device} onChange={(e) => setDevice(e.target.value)}>
                  <option value="">Ngõ vào mặc định</option>
                  {devices.map((d) => (
                    <option key={d.deviceId} value={d.deviceId}>
                      {d.label}
                    </option>
                  ))}
                </select>
                <meter value={meter.bins.at(-1)?.[0] ?? 0} />
              </>
            )}
          </div>
        )}
        {file && (
          <div className="line">
            <select
              aria-label="Clip nhạc"
              value={id}
              onChange={(e) => {
                clear();
                setId(e.target.value);
              }}
            >
              {!clips.length && <option value="">Thả nhạc vào timeline trước</option>}
              {clips.map((c) => (
                <option key={c.id} value={c.id}>
                  {c.name} · {(c.start_frame / fps).toFixed(2)}s
                </option>
              ))}
            </select>
            <button
              disabled={!clip || !safe || !api.isTauri}
              onClick={() => (busy ? clear() : void analyze())}
            >
              {busy ? 'Hủy phân tích' : 'Phân tích offline'}
            </button>
            {!safe && <small>Phân tích khi dừng ở SAFE</small>}
          </div>
        )}
        <div className={'metrics ' + (fx ? 'compact' : '')}>
          <div>
            <small>BPM</small>
            <strong className="orange">{bpm ? bpm.toFixed(1) : '—'}</strong>
          </div>
          <div>
            <small>PHÁCH</small>
            <div className="beats">
              {[1, 2, 3, 4].map((i) => (
                <b key={i} className={bpm && beat >= 0 && beat % 4 === i - 1 ? 'lit' : ''}>
                  {i}
                </b>
              ))}
            </div>
          </div>
          <div>
            <small>ĐỘ TIN CẬY</small>
            <strong>{taps.current.length > 1 ? 'TAP' : input.confidence + '%'}</strong>
          </div>
          {fx && (
            <button
              aria-pressed={!!snap.auto_fx}
              disabled={!live || !target || !layers.length || !!snap.auto_fx}
              onClick={() => void api.bpmControl('arm', output, 0, song, layers).catch(error)}
            >
              AUTO EFFECT · {snap.auto_fx ? 'ON' : 'OFF'}
            </button>
          )}
        </div>
        {!fx ? (
          <>
            <svg viewBox="0 0 800 150" preserveAspectRatio="none" aria-label="Mức âm thanh">
              <path d={graph} stroke="#53f9c1" strokeWidth="1.6" />
              {marks.map((x) => (
                <line key={x} x1={x} x2={x} y2="150" stroke="#fff5" strokeDasharray="4 5" />
              ))}
              {windowSize > 0 && (
                <line
                  x1={((seconds * 100 - windowStart) * 800) / windowSize}
                  x2={((seconds * 100 - windowStart) * 800) / windowSize}
                  y2="150"
                  stroke="#ff9b23"
                  strokeWidth="2"
                />
              )}
            </svg>
            <div className="line bpmActions">
              <button disabled={bpm < 60} onClick={() => setFactor((f) => f / 2)}>
                ÷ 2
              </button>
              <button className="tap" onClick={tap}>
                TAP
              </button>
              <button
                disabled={!bpm}
                onClick={() => {
                  setAnchor(Math.max(0, seconds));
                  if (sync && canSync) void api.bpmControl('resync', output, rounded).catch(error);
                }}
              >
                RESYNC
              </button>
              <button disabled={!bpm || bpm > 200} onClick={() => setFactor((f) => f * 2)}>
                × 2
              </button>
              Bù trễ <button onClick={() => setOffset(Math.max(-1000, offset - 10))}>−</button>
              {offset} ms<button onClick={() => setOffset(Math.min(1000, offset + 10))}>+</button>
            </div>
            <div className="line">
              {outputs}
              <button disabled={!canSync} aria-pressed={sync} onClick={() => setSync(!sync)}>
                Đồng bộ Resolume · {sync ? 'ON' : 'OFF'}
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="line">
              <select aria-label="Preset" value={style} onChange={(e) => preset(e.target.value)}>
                {styles.map((s) => (
                  <option key={s}>{s}</option>
                ))}
              </select>
              <button
                onClick={() => {
                  localStorage.setItem(key, JSON.stringify({ rules, density, intensity, variation }));
                  setMsg('Đã lưu My Style');
                }}
              >
                Lưu My Style
              </button>
              {outputs}
              <label>
                Layer FX{' '}
                <input value={allowed} onChange={(e) => allow(e.target.value)} placeholder="VD 2, 14" />
              </label>
            </div>
            <small>
              Chỉ nhập layer FX đã kiểm tra không chứa CAM. Các layer khác bị chặn. Học lấy OSC layer gần
              nhất.
            </small>
            <div className="line">
              {(
                [
                  ['Mật độ', density, dense],
                  ['Cường độ', intensity, level],
                  ['Đa dạng', variation, vary],
                ] as const
              ).map(([n, v, set]) => (
                <label key={n}>
                  {n}{' '}
                  <input
                    type="range"
                    min={n === 'Đa dạng' ? 0 : 10}
                    max={n === 'Đa dạng' ? 100 : 150}
                    value={v}
                    onChange={(e) => set(+e.target.value)}
                  />
                  {v}%
                </label>
              ))}
            </div>
            <div className="rules">
              <div className="rule">
                <b>HIỆU ỨNG</b>
                <b>ĐỊA CHỈ OSC</b>
                <b>KIỂU</b>
                <b>KÍCH HOẠT</b>
                <b>MỨC</b>
              </div>
              {rules.map((r, i) => (
                <div className="rule" key={i}>
                  <label>
                    <input
                      type="checkbox"
                      checked={r.on}
                      onChange={(e) => change(i, { on: e.target.checked })}
                    />
                    {r.name}
                  </label>
                  <div>
                    <input
                      aria-label={'OSC ' + r.name}
                      placeholder="/composition/layers/…"
                      title={r.address}
                      value={r.address}
                      onChange={(e) => change(i, { address: e.target.value })}
                    />
                    <button disabled={!api.isTauri} onClick={() => void learn(i).catch(error)}>
                      Học
                    </button>
                  </div>
                  <select
                    value={r.mode}
                    disabled={i >= 7}
                    onChange={(e) => change(i, { mode: e.target.value as Rule['mode'] })}
                  >
                    <option value="trigger">Trigger</option>
                    <option value="hold">Hold / Piano</option>
                    <option value="float">Float</option>
                  </select>
                  <select value={r.when} onChange={(e) => change(i, { when: e.target.value })}>
                    {[
                      '1',
                      '2',
                      '4',
                      '8',
                      '16',
                      '32',
                      'Kick',
                      'Bass',
                      'Intro',
                      'Drop',
                      'Break',
                      'Build Up',
                      'Transition',
                      'Verse',
                    ].map((v) => (
                      <option value={v} key={v}>
                        {v}
                        {Number(v) ? ' Beat' : ''}
                      </option>
                    ))}
                  </select>
                  {r.mode === 'float' ? (
                    <label>
                      <input
                        type="range"
                        value={r.level}
                        onChange={(e) => change(i, { level: +e.target.value })}
                      />
                      {r.level}%
                    </label>
                  ) : (
                    <small>Bật / tắt</small>
                  )}
                </div>
              ))}
            </div>
            {!file && <p>Chọn NHẠC ở tab BPM để dựng cue offline.</p>}
            {preview && (
              <section>
                {events.length} cue {events.length > 200 ? '(200 đầu)' : ''} · {existing} FX cũ · {clip?.name}
                <div>
                  {events.slice(0, 200).map((e, i) => (
                    <span key={i}>
                      {((e.frame + (clip?.start_frame ?? 0)) / fps).toFixed(2)}s · {e.section} · {e.name}
                    </span>
                  ))}
                </div>
              </section>
            )}
            <div className="line">
              <button disabled={!events.length} onClick={() => show(!preview)}>
                ▷ Xem thử ({events.length})
              </button>
              <button
                disabled={
                  events.length > 5000 || !preview || !safe || !target || !layers.length || locked || busy
                }
                onClick={() => setConfirm('apply')}
              >
                Áp dụng
              </button>
              <button disabled={!safe || !existing || locked || busy} onClick={() => setConfirm('remove')}>
                Gỡ FX ({existing})
              </button>
              <span className="spacer" />
              <button
                className="stop"
                onClick={() => {
                  show(false);
                  setConfirm(null);
                  void api.bpmControl('stop').catch(error);
                }}
              >
                ■ DỪNG FX
              </button>
            </div>
          </>
        )}
        {confirm && (
          <div className="line" role="alert">
            <strong>
              {confirm === 'remove'
                ? 'Gỡ ' + existing + ' cue FX'
                : 'Tạo ' + events.length + ' cue FX, thay ' + existing + ' cue FX'}{' '}
              của {clip?.name}? Giữ cue thủ công.
            </strong>
            <button onClick={() => setConfirm(null)}>Hủy</button>
            <button className="tap" onClick={() => void apply(confirm === 'remove')}>
              Xác nhận
            </button>
          </div>
        )}
        <footer>
          {live ? 'LIVE' : 'SAFE · Không gửi OSC'}　{locked ? 'Bài đã khóa　' : ''}
          {events.length > 5000 ? 'Quá 5000 cue, hãy giảm mật độ' : meter.error || msg}
        </footer>
      </main>
    </Modal>
  );
}

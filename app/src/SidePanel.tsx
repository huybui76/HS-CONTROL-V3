import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  api,
  type AudioDiag, type MidiStatus, type OscOutputInfo,
} from './api';
import OscPanel from './OscPanel';
import { MIDI_EXCLUDED_KEY, portsToArm, readExcluded, toggleExcluded } from './midiPorts';
import type { SideTab } from './sideTabs';

export type { SideTab } from './sideTabs';

/**
 * The right sidebar: two tabs and a way to hide the whole thing.
 *
 * OSC answers "where do packets go, and where do we listen"; MIDI answers
 * "which controllers are plugged in". Both are setup, not monitoring — the
 * live feed lives in the separate monitor window, opened from the Công cụ menu.
 *
 * The SET button hides the entire sidebar rather than collapsing its content:
 * the reason to hide it is to give the timeline the width back, and a 34px
 * strip of tabs would not do that.
 */

interface Props {
  /** Current tab, so re-opening the sidebar returns where the operator was. */
  tab: SideTab;
  onTab: (t: SideTab) => void;
  hidden: boolean;
  onHide: (hidden: boolean) => void;
  outputs: OscOutputInfo[];
  /** Live audio level and health, shown in the output-device card. */
  audio?: { level: number; diag: AudioDiag | null; changing: boolean; error: string | null };
  /** Output device the operator picked; empty string means the system default. */
  audioDevice: string;
  onAudioDevice: (name: string) => void;
  onAudioStart: () => void;
  onAudioStop: () => void;
  onChange: () => void;
  onStatus: (s: string) => void;
}

const TAB_LABEL: Record<SideTab, string> = { osc: 'OSC', midi: 'MIDI' };

/**
 * Tab marks are drawn rather than typed: the geometric glyphs that read as a
 * screen and a note are not in every system font, and a missing one falls back
 * to an empty box, which is worse than no icon at all.
 */
function TabIcon({ tab }: { tab: SideTab }) {
  if (tab === 'osc') {
    return (
      <svg className="ic" viewBox="0 0 12 12" aria-hidden="true">
        <rect x="1.5" y="2" width="9" height="6" rx="1" />
        <path d="M4 10.5h4" />
      </svg>
    );
  }
  return (
    <svg className="ic" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M4.5 9V3l5-1v6" />
      <circle cx="3.3" cy="9.2" r="1.3" />
      <circle cx="8.3" cy="8.2" r="1.3" />
    </svg>
  );
}

export default function SidePanel({
  tab, onTab, hidden, onHide, outputs, audio, audioDevice,
  onAudioDevice, onAudioStart, onAudioStop, onChange, onStatus,
}: Props) {
  const [midi, setMidi] = useState<MidiStatus | null>(null);
  const [ports, setPorts] = useState<string[]>([]);
  const [excluded, setExcluded] = useState<string[]>(
    () => readExcluded(typeof localStorage === 'undefined' ? null : localStorage.getItem(MIDI_EXCLUDED_KEY)));
  const [err, setErr] = useState('');
  const [pingBusy, setPingBusy] = useState<string | null>(null);
  /** Last set actually sent to the core, so the auto-arm effect cannot loop. */
  const applied = useRef<string | null>(null);

  const refreshMidi = useCallback(async () => {
    if (!api.isTauri) return;
    try { setMidi(await api.midiStatus()); } catch { /* core not ready */ }
  }, []);

  const refreshPorts = useCallback(async () => {
    if (!api.isTauri) return;
    try { setPorts(await api.midiPorts()); } catch { /* no MIDI backend */ }
  }, []);

  useEffect(() => {
    void refreshMidi();
    void refreshPorts();
    const id = window.setInterval(() => { void refreshMidi(); }, 2000);
    return () => window.clearInterval(id);
  }, [refreshMidi, refreshPorts]);

  /**
   * Every available port is armed unless the operator excluded it.
   *
   * Arming happens here rather than in a button handler so a controller plugged
   * in after launch is picked up by the next scan without extra ceremony. The
   * choice is deliberately not written to the document (`remember: false`):
   * auto-arming must not make a freshly opened show look edited.
   */
  useEffect(() => {
    if (!api.isTauri || ports.length === 0) return;
    const desired = portsToArm(ports, excluded);
    const key = desired.join('\u0000');
    if (key === applied.current) return;
    applied.current = key;
    const run = desired.length === 0 ? api.midiDisarm() : api.midiArm(desired, false);
    void run.then(refreshMidi).catch((e) => setErr(String(e)));
  }, [ports, excluded, refreshMidi]);

  const guard = async (fn: () => Promise<unknown>, label: string) => {
    try { await fn(); setErr(''); onStatus(label); onChange(); }
    catch (e) { setErr(String(e)); }
  };

  const togglePort = (name: string) => {
    const next = toggleExcluded(excluded, name);
    setExcluded(next);
    try { localStorage.setItem(MIDI_EXCLUDED_KEY, JSON.stringify(next)); } catch { /* quota */ }
  };

  const armedNow = useMemo(
    () => new Set(midi?.armed ?? []),
    [midi?.armed]);

  const tabBadge = (t: SideTab) => {
    if (t === 'osc') return String(outputs.length);
    if (t === 'midi') return midi?.recording ? 'REC' : '';
    return '';
  };

  if (hidden) {
    return (
      <div className="side-mini" data-testid="side-mini">
        <span className="sm-grip" />
        <button className="sm-btn" title="Mở thanh bên" onClick={() => onHide(false)}>▤</button>
        <button className="sm-btn" title="OSC" onClick={() => { onTab('osc'); onHide(false); }}>OSC</button>
        <button className="sm-btn" title="MIDI" onClick={() => { onTab('midi'); onHide(false); }}>MIDI</button>
        {midi?.recording && <span className="sm-rec" title="đang ghi MIDI" />}
        <span className="sm-vert">THANH BÊN</span>
      </div>
    );
  }

  return (
    <aside className="side-r side-tabs" data-testid="side-panel">
      <div className="sidetabs" role="tablist">
        {(['osc', 'midi'] as SideTab[]).map((t) => (
          <button key={t} role="tab" aria-selected={tab === t}
                  className={`sidetab ${tab === t ? 'on' : ''}`}
                  data-testid={`tab-${t}`}
                  onClick={() => onTab(t)}>
            <TabIcon tab={t} />
            {TAB_LABEL[t]}
            {tabBadge(t) && <span className="n">{tabBadge(t)}</span>}
            {t === 'midi' && midi?.recording && <span className="live" />}
          </button>
        ))}
        <span className="spacer" />
        <button className="setbtn" data-testid="side-set"
                title="Ẩn thanh bên (mở lại bằng nút trên thanh công cụ)"
                onClick={() => onHide(true)}>
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2 4h12M2 8h12M2 12h12" /></svg>
          SET
        </button>
      </div>

      <div className="sidebody">
        {err && <div className="side-err" data-testid="side-err">{err}</div>}

        {tab === 'osc' && (
          <>
            <OscPanel />

            <section className="sidecard" data-testid="osc-tx">
              <header>
                <h4>GỬI TỚI · TX</h4>
                <span className="spacer" />
                <button className="mini-btn pri" data-testid="osc-add" onClick={() => void guard(async () => {
                  await api.addOscOutput(`OSC Out ${outputs.length + 1}`, '127.0.0.1', 7001);
                }, 'thêm OSC out')}>+ Thêm</button>
              </header>

              {outputs.map((o) => <OutputCard key={o.id} out={o}
                pingBusy={pingBusy === o.id}
                onField={(field, value) =>
                  void guard(() => api.setOscOutputField(o.id, field, value), 'cập nhật OSC out')}
                onPing={async () => {
                  setPingBusy(o.id);
                  try { await api.pingOscOutput(o.id); await new Promise((r) => setTimeout(r, 260)); }
                  catch (e) { setErr(String(e)); }
                  setPingBusy(null);
                  onChange();
                }}
                onRemove={() => void guard(() => api.removeOscOutput(o.id), 'xoá OSC out')}
              />)}

              {outputs.length === 0 && (
                <div className="hint">Chưa có địa chỉ nào. Bấm “+ Thêm” để thêm máy nhận.</div>
              )}
            </section>

            <AudioCard
              audio={audio} device={audioDevice}
              onDevice={onAudioDevice}
              onStart={onAudioStart} onStop={onAudioStop}
            />

            <LearnCard windowMs={midi?.learn_window_ms} />
          </>
        )}

        {tab === 'midi' && (
          <section className="sidecard" data-testid="midi-ports">
            <header>
              <h4>CỔNG VÀO</h4>
              <span className="nt2">{armedNow.size} / {ports.length}</span>
              <span className="spacer" />
              <button className="mini-btn" title="Quét lại cổng" data-testid="midi-refresh"
                      onClick={() => { applied.current = null; void refreshPorts(); }}>↻</button>
            </header>

            {ports.length === 0 && (
              <div className="hint">Không tìm thấy cổng MIDI nào. Cắm bàn phím rồi bấm ↻.</div>
            )}

            {ports.map((p) => {
              const on = !excluded.includes(p);
              return (
                <button key={p} className={`port ${on ? 'on' : ''}`}
                        data-testid={`midi-port-${p}`}
                        title={on ? 'Đang kết nối — bấm để bỏ' : 'Đang bỏ — bấm để kết nối'}
                        onClick={() => togglePort(p)}>
                  <span className={`chk ${on ? 'on' : ''}`}>{on ? '✓' : ''}</span>
                  <span className="nm">{p}</span>
                </button>
              );
            })}

            {ports.length > 0 && (
              <div className="hint">Bấm vào cổng để bỏ kết nối. Mặc định kết nối tất cả.</div>
            )}
            {midi?.error && <div className="hint bad">{midi.error}</div>}
          </section>
        )}
      </div>
    </aside>
  );
}

/**
 * An input that keeps its own draft while typing and writes once, on blur or Enter.
 *
 * Binding a text field straight to the polled document looks simpler and is wrong:
 * every keystroke becomes a command, the command bumps the revision, the poll
 * refetches, and the response overwrites the field before the next character.
 */
function DebouncedInput({
  value, onCommit, testid, className, placeholder, inputMode,
}: {
  value: string;
  onCommit: (v: string) => void;
  testid?: string;
  className?: string;
  placeholder?: string;
  inputMode?: 'numeric' | 'text';
}) {
  const [draft, setDraft] = useState(value);
  const focused = useRef(false);

  useEffect(() => {
    // Adopt an external change only when the operator is not typing here.
    if (!focused.current) setDraft(value);
  }, [value]);

  const commit = () => {
    const v = draft.trim();
    if (v !== value) onCommit(v);
  };

  return (
    <input
      className={className}
      data-testid={testid}
      value={draft}
      placeholder={placeholder}
      inputMode={inputMode}
      onFocus={() => { focused.current = true; }}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={() => { focused.current = false; commit(); }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') (e.target as HTMLInputElement).blur();
        if (e.key === 'Escape') { setDraft(value); (e.target as HTMLInputElement).blur(); }
      }}
    />
  );
}

// ------------------------------------------------------------- OSC out card

/** One destination. Four distinct facts, never collapsed into one:
 *    off            the operator disconnected it
 *    2 CHIỀU        it answered a probe
 *    CHỈ GỬI         probed, silent, but packets have gone out
 *    CHƯA KIỂM TRA   nothing has been sent or probed yet
 *  The pill carries the state; the tooltip carries the sentence that used to
 *  sit under it as a paragraph. */
function OutputCard({
  out, pingBusy, onField, onPing, onRemove,
}: {
  out: OscOutputInfo;
  pingBusy: boolean;
  onField: (field: 'name' | 'host' | 'port' | 'enabled', value: unknown) => void;
  onPing: () => void;
  onRemove: () => void;
}) {
  const twoWay = !!out.answered;
  const sent = out.sent ?? 0;
  const state = !out.enabled ? 'off' : twoWay ? 'ok' : (out.probed || sent > 0) ? 'half' : 'off';
  const label = !out.enabled ? 'TẮT'
    : twoWay ? '2 CHIỀU'
    : (out.probed || sent > 0) ? 'CHỈ GỬI'
    : 'CHƯA KIỂM TRA';
  const why = !out.enabled ? 'Chưa kết nối — cue sẽ không gửi tới máy này.'
    : twoWay ? `Có phản hồi${out.ping_ms != null ? ` · ${out.ping_ms.toFixed(0)}ms` : ''} — liên kết hai chiều.`
    : (out.probed || sent > 0) ? 'Chỉ gửi được — máy đích không trả lời kiểm tra.'
    : 'Chưa kiểm tra lần nào.';

  return (
    <div className={`oscout ${out.enabled ? 'on' : ''}`} data-testid={`osc-out-${out.id}`}>
      <div className="oscout-head">
        <button className={`chk ${out.enabled ? 'on' : ''}`}
                data-testid={`osc-out-toggle-${out.id}`}
                title={out.enabled ? 'Đang bật — bấm để tắt' : 'Đang tắt — bấm để bật'}
                onClick={() => onField('enabled', !out.enabled)}>
          {out.enabled ? '✓' : ''}
        </button>
        <DebouncedInput className="oscout-name" value={out.name}
                        testid={`osc-out-name-${out.id}`}
                        onCommit={(v) => onField('name', v)} />
        <span className={`st ${state}`} title={why}><i />{label}</span>
        <button className="mini-btn danger" title="Xoá địa chỉ"
                data-testid={`osc-out-del-${out.id}`}
                onClick={onRemove}>🗑</button>
      </div>

      <div className="frow">
        <label className="fcol host">
          <span>HOST / IP</span>
          <DebouncedInput value={out.host} placeholder="127.0.0.1"
                          testid={`osc-out-host-${out.id}`}
                          onCommit={(v) => onField('host', v)} />
        </label>
        <label className="fcol port">
          <span>PORT</span>
          <DebouncedInput value={String(out.port)} inputMode="numeric"
                          testid={`osc-out-port-${out.id}`}
                          onCommit={(v) => {
                            const n = Number(v.replace(/\D/g, ''));
                            if (n > 0 && n <= 65535) onField('port', n);
                          }} />
        </label>
      </div>

      <div className="counters">
        <span>gửi <b>{out.sent ?? 0}</b></span>
        <span>nhận <b>{out.received ?? 0}</b></span>
        {out.ping_ms != null && <span>ping <b>{out.ping_ms.toFixed(0)}ms</b></span>}
        <span className="spacer" />
        <button className="mini-btn" data-testid={`osc-out-ping-${out.id}`}
                disabled={pingBusy}
                title="Hỏi máy đích xem có đó không"
                onClick={onPing}>{pingBusy ? '…' : 'Kiểm tra'}</button>
      </div>
    </div>
  );
}

// ----------------------------------------------------------- audio out card

function AudioCard({
  audio, device, onDevice, onStart, onStop,
}: {
  audio?: Props['audio'];
  device: string;
  onDevice: (name: string) => void;
  onStart: () => void;
  onStop: () => void;
}) {
  const [devices, setDevices] = useState<string[]>([]);
  const [scanning, setScanning] = useState(false);

  const scan = useCallback(async () => {
    if (!api.isTauri) return;
    setScanning(true);
    try { setDevices(await api.audioDevices()); } catch { /* empty list is a fact */ }
    setScanning(false);
  }, []);

  useEffect(() => { void scan(); }, [scan]);

  const live = audio?.diag?.device ?? '';
  const healthError = audio?.error;
  const running = !!live && !healthError;
  // A device the operator picked but that is not currently open still has to be
  // visible in the list, or the select would silently jump back to "default".
  const options = useMemo(() => {
    const all = [...devices];
    for (const n of [device, live]) if (n && !all.includes(n)) all.push(n);
    return all;
  }, [devices, device, live]);

  return (
    <section className="sidecard" data-testid="audio-pane">
      <header>
        <h4>NGÕ RA AUDIO</h4>
        <span className="spacer" />
        <span className={`st ${running ? 'ok' : 'off'}`}><i />{healthError ? 'LỖI' : running ? 'BẬT' : 'TẮT'}</span>
        <button className="mini-btn" title="Quét lại thiết bị" disabled={scanning}
                onClick={() => void scan()}>{scanning ? '…' : '↻'}</button>
      </header>

      <select className="f" data-testid="audio-device"
              title="Chọn ngõ ra. Thiết bị Bluetooth được đặt làm ngõ ra hệ thống để mở được."
              value={device} disabled={audio?.changing} onChange={(e) => onDevice(e.target.value)}>
        <option value="">Mặc định hệ thống</option>
        {options.map((d) => <option key={d} value={d}>{d}</option>)}
      </select>

      <div className="meter">
        <div className="fill" style={{ width: `${Math.min(100, (audio?.level ?? 0) * 100)}%` }} />
      </div>

      <div className="row">
        <span className="counters" data-testid="audio-diag"
              title={healthError || (audio?.diag
                ? `${audio.diag.device || 'no device'} · blocks ${audio.diag.blocks}`
                  + ` · active ${audio.diag.active ?? 0}`
                  + (audio.diag.pipeline === 'buffered'
                    ? ` · thiếu ${audio.diag.buffer_missing_frames ?? 0} frame`
                    : ` · giữ lock ${(audio.diag.sync_ms ?? 0).toFixed(2)}ms`)
                : 'audio not started')}>
          {healthError ? 'Mất ngõ ra audio' : running
            ? (audio?.diag?.pipeline === 'buffered'
                ? `${live} · thiếu PCM ${audio.diag.buffer_underruns ?? 0}`
                : `${live} · mất lock ${audio?.diag?.lock_misses ?? 0}`)
            : 'chưa mở thiết bị'}
        </span>
        <span className="spacer" />
        <button className="mini-btn" data-testid="audio-start" disabled={audio?.changing} onClick={onStart}>Bật</button>
        <button className="mini-btn" data-testid="audio-stop" disabled={audio?.changing} onClick={onStop}>Tắt</button>
      </div>
    </section>
  );
}

// ----------------------------------------------------------- learn card

/** One line, because it is one number. Moved here from the MIDI tab: learning
 *  an address is part of setting up OSC input, not of choosing a controller. */
function LearnCard({ windowMs }: { windowMs?: number }) {
  const current = windowMs ?? 200;
  return (
    <section className="sidecard" data-testid="midi-learn-settings">
      <header><h4>HỌC ĐỊA CHỈ OSC</h4></header>
      <div className="frow" style={{ alignItems: 'center' }}>
        <span className="counters" style={{ flex: 1 }}
              title="Sau khi bấm phím, app chờ Resolume báo địa chỉ trong khoảng này rồi gán vào cue">
          CỬA SỔ HỌC
        </span>
        <DebouncedInput
          className="learn-ms"
          inputMode="numeric"
          value={String(current)}
          testid="learn-window-ms"
          onCommit={(v) => {
            const n = Number(v.replace(/\D/g, ''));
            if (!Number.isFinite(n)) return;
            void api.setLearnWindowMs(Math.min(600, Math.max(80, n)))
              .catch(() => { /* the core clamps too */ });
          }}
        />
        <span className="unit-x">ms</span>
      </div>
    </section>
  );
}

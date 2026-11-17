import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  api,
  type AudioDiag, type MonitorLine, type MidiStatus, type OscOutputInfo,
} from './api';
import OscPanel from './OscPanel';

/**
 * The right sidebar: three tabs and a way to hide the whole thing.
 *
 * The sidebar answers three questions that used to be spread over five stacked
 * panes: where do packets go (OSC), what is being played into the show (MIDI), and
 * what is actually happening right now (MONITOR). They are tabs rather than one
 * column because each is read at a different moment and the operator should not
 * scroll past two idle panels to reach the one that matters.
 *
 * The SET button hides the entire sidebar instead of collapsing its content: the
 * reason to hide it is to give the timeline the width back, and a 34px strip of
 * tabs would not do that.
 */

export type SideTab = 'osc' | 'midi' | 'monitor';

interface Props {
  /** Current tab, so re-opening the sidebar returns where the operator was. */
  tab: SideTab;
  onTab: (t: SideTab) => void;
  hidden: boolean;
  onHide: (hidden: boolean) => void;
  outputs: OscOutputInfo[];
  /** Live audio health, shown under the monitor feed. */
  audio?: { level: number; diag: AudioDiag | null };
  /** Counters and host identity, shown under the monitor feed. */
  system?: { sent: number; held: number; epoch: number; uptime_s: number } | null;
  machine: string;
  onAudioStart: () => void;
  onAudioStop: () => void;
  onChange: () => void;
  onStatus: (s: string) => void;
}

const TAB_LABEL: Record<SideTab, string> = { osc: 'OSC', midi: 'MIDI', monitor: 'MONITOR' };

/**
 * Tab marks are drawn rather than typed: the geometric glyphs that read as a
 * screen, a note and a list are not in every system font, and a missing one falls
 * back to an empty box, which is worse than no icon at all.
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
  if (tab === 'midi') {
    return (
      <svg className="ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M4.5 9V3l5-1v6" />
        <circle cx="3.3" cy="9.2" r="1.3" />
        <circle cx="8.3" cy="8.2" r="1.3" />
      </svg>
    );
  }
  return (
    <svg className="ic" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M2 3h8M2 6h8M2 9h5" />
    </svg>
  );
}

export default function SidePanel({
  tab, onTab, hidden, onHide, outputs, audio, system, machine,
  onAudioStart, onAudioStop, onChange, onStatus,
}: Props) {
  const [midi, setMidi] = useState<MidiStatus | null>(null);
  const [ports, setPorts] = useState<string[]>([]);
  const [lines, setLines] = useState<MonitorLine[]>([]);
  const [totals, setTotals] = useState({ midi: 0, osc: 0 });
  const [showMidi, setShowMidi] = useState(true);
  const [showOsc, setShowOsc] = useState(true);
  const [paused, setPaused] = useState(false);
  const [err, setErr] = useState('');
  const [pingBusy, setPingBusy] = useState<string | null>(null);
  const pollRef = useRef<number | null>(null);

  const refreshMidi = useCallback(async () => {
    if (!api.isTauri) return;
    try { setMidi(await api.midiStatus()); } catch { /* core not ready */ }
  }, []);

  const refreshPorts = useCallback(async () => {
    if (!api.isTauri) return;
    try { setPorts(await api.midiPorts()); } catch { /* no MIDI backend */ }
  }, []);

  useEffect(() => { void refreshMidi(); void refreshPorts(); }, [refreshMidi, refreshPorts]);

  // The monitor polls instead of subscribing: it is a diagnostic view, and a
  // push channel would be a second source of truth for "what happened".
  useEffect(() => {
    if (hidden || tab !== 'monitor' || paused) return;
    let alive = true;
    const tick = async () => {
      if (!api.isTauri) return;
      try {
        const r = await api.monitorLog(showMidi, showOsc, 200);
        if (!alive) return;
        setLines(r.lines);
        setTotals({ midi: r.midi_total, osc: r.osc_total });
      } catch { /* ignore */ }
    };
    void tick();
    pollRef.current = window.setInterval(tick, 400);
    return () => { alive = false; if (pollRef.current) window.clearInterval(pollRef.current); };
  }, [hidden, tab, paused, showMidi, showOsc]);

  const guard = async (fn: () => Promise<unknown>, label: string) => {
    try { await fn(); setErr(''); onStatus(label); onChange(); }
    catch (e) { setErr(String(e)); }
  };

  const togglePort = (name: string) => {
    const armed = midi?.armed ?? [];
    const next = armed.includes(name) ? armed.filter((p) => p !== name) : [...armed, name];
    if (next.length === 0) {
      void guard(async () => api.midiDisarm().then(() => undefined), 'MIDI đã tắt');
    } else {
      void guard(async () => api.midiArm(next).then(() => undefined), `MIDI: ${next.length} cổng`);
    }
    void refreshMidi();
  };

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
        <button className="sm-btn" title="Monitor" onClick={() => { onTab('monitor'); onHide(false); }}>LOG</button>
        {midi?.recording && <span className="sm-rec" title="đang ghi MIDI" />}
        <span className="sm-vert">THANH BÊN</span>
      </div>
    );
  }

  return (
    <aside className="side-r side-tabs" data-testid="side-panel">
      <div className="sidetabs" role="tablist">
        {(['osc', 'midi', 'monitor'] as SideTab[]).map((t) => (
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
          <OscTab
            outputs={outputs}
            pingBusy={pingBusy}
            onPing={async (id) => {
              setPingBusy(id);
              try { await api.pingOscOutput(id); await new Promise((r) => setTimeout(r, 260)); }
              catch (e) { setErr(String(e)); }
              setPingBusy(null);
              onChange();
            }}
            onAdd={() => void guard(async () => {
              await api.addOscOutput(`OSC Out ${outputs.length + 1}`, '127.0.0.1', 7001);
            }, 'thêm OSC out')}
            onField={(id, field, value) =>
              void guard(() => api.setOscOutputField(id, field, value), 'cập nhật OSC out')}
            onRemove={(id) => void guard(() => api.removeOscOutput(id), 'xoá OSC out')}
          />
        )}

        {tab === 'midi' && (
          <MidiTab
            midi={midi}
            ports={ports}
            onTogglePort={togglePort}
            onRefreshPorts={() => void refreshPorts()}
            onRecord={(on) => { void guard(() => api.setMidiRecord(on), on ? 'bắt đầu ghi' : 'dừng ghi'); void refreshMidi(); }}
          />
        )}

        {tab === 'monitor' && (
          <MonitorTab
            audio={audio}
            system={system}
            machine={machine}
            onAudioStart={onAudioStart}
            onAudioStop={onAudioStop}
            lines={lines}
            totals={totals}
            showMidi={showMidi}
            showOsc={showOsc}
            paused={paused}
            onShowMidi={setShowMidi}
            onShowOsc={setShowOsc}
            onPaused={setPaused}
            onClear={() => void guard(() => api.clearMonitor(), 'xoá monitor')}
          />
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
 * refetches, and the response overwrites the field before the next character. A
 * host or port could therefore never be retyped — the only reachable values were
 * the ones that happened to survive a round-trip.
 *
 * The draft is reset when the stored value changes from elsewhere (another window,
 * an undo), so the field still reflects the document.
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

// ---------------------------------------------------------------- OSC tab

function OscTab({
  outputs, pingBusy, onPing, onAdd, onField, onRemove,
}: {
  outputs: OscOutputInfo[];
  pingBusy: string | null;
  onPing: (id: string) => void;
  onAdd: () => void;
  onField: (id: string, field: 'name' | 'host' | 'port' | 'enabled', value: unknown) => void;
  onRemove: (id: string) => void;
}) {
  return (
    <>
      {/* The receive side is the existing OSC panel: it already owns the port
          probe, the binding table and the inbound log, and duplicating any of that
          here would give the operator two places to start a listener. */}
      <section className="sidecard oscrx" data-testid="osc-rx">
        <OscPanel />
      </section>

      <section className="sidecard" data-testid="osc-tx">
        <header>
          <h4>GỬI TỚI · TX</h4>
          <span className="spacer" />
          <button className="mini-btn pri" data-testid="osc-add" onClick={onAdd}>+ Thêm</button>
        </header>

        {outputs.map((o) => {
          // Four distinct facts, never collapsed into one:
          //   off          the operator disconnected it
          //   2 CHIỀU      it answered a probe
          //   CHỈ GỬI      probed, silent, but packets have gone out
          //   CHƯA KIỂM TRA  nothing has been sent or probed yet
          const twoWay = !!o.answered;
          const sent = o.sent ?? 0;
          const state = !o.enabled ? 'off' : twoWay ? 'ok' : (o.probed || sent > 0) ? 'half' : 'off';
          const label = !o.enabled ? 'TẮT'
            : twoWay ? '2 CHIỀU'
            : (o.probed || sent > 0) ? 'CHỈ GỬI'
            : 'CHƯA KIỂM TRA';
          return (
            <div key={o.id} className={`oscout ${o.enabled ? 'on' : ''}`} data-testid={`osc-out-${o.id}`}>
              <div className="oscout-head">
                <button className={`chk ${o.enabled ? 'on' : ''}`}
                        data-testid={`osc-out-toggle-${o.id}`}
                        title={o.enabled ? 'Đang bật — bấm để tắt' : 'Đang tắt — bấm để bật'}
                        onClick={() => onField(o.id, 'enabled', !o.enabled)}>
                  {o.enabled ? '✓' : ''}
                </button>
                <DebouncedInput className="oscout-name" value={o.name}
                                testid={`osc-out-name-${o.id}`}
                                onCommit={(v) => onField(o.id, 'name', v)} />
                <span className={`st ${state}`}><i />{label}</span>
                <button className="mini-btn danger" title="Xoá địa chỉ"
                        data-testid={`osc-out-del-${o.id}`}
                        onClick={() => onRemove(o.id)}>🗑</button>
              </div>
              <div className="frow">
                <label className="fcol host">
                  <span>HOST / IP</span>
                  <DebouncedInput value={o.host} placeholder="127.0.0.1"
                                  testid={`osc-out-host-${o.id}`}
                                  onCommit={(v) => onField(o.id, 'host', v)} />
                </label>
                <label className="fcol port">
                  <span>PORT</span>
                  <DebouncedInput value={String(o.port)} inputMode="numeric"
                                  testid={`osc-out-port-${o.id}`}
                                  onCommit={(v) => {
                                    const n = Number(v.replace(/\D/g, ''));
                                    if (n > 0 && n <= 65535) onField(o.id, 'port', n);
                                  }} />
                </label>
              </div>
              <div className="counters">
                <span>gửi <b>{o.sent ?? 0}</b></span>
                <span>nhận <b>{o.received ?? 0}</b></span>
                {o.ping_ms != null && <span>ping <b>{o.ping_ms.toFixed(0)}ms</b></span>}
              </div>
              <div className="rowbtns">
                {/* Two separate acts, deliberately not merged:
                    Kết nối arms the destination in the router so cue traffic can
                    flow; Kiểm tra asks the far end whether it is actually there.
                    A media server usually answers neither, so the two states are
                    independent and both are shown. */}
                <button className="mini-btn pri" data-testid={`osc-out-connect-${o.id}`}
                        onClick={() => onField(o.id, 'enabled', !o.enabled)}>
                  {o.enabled ? 'Ngắt kết nối' : 'Kết nối'}
                </button>
                <button className="mini-btn" data-testid={`osc-out-ping-${o.id}`}
                        disabled={pingBusy === o.id}
                        onClick={() => onPing(o.id)}>
                  {pingBusy === o.id ? 'đang kiểm tra…' : 'Kiểm tra'}
                </button>
              </div>
              {o.answered && (
                <div className="hint ok" data-testid={`osc-out-ok-${o.id}`}>
                  Có phản hồi{o.ping_ms != null ? ` · ${o.ping_ms.toFixed(0)}ms` : ''} — liên kết hai chiều.
                </div>
              )}
              {o.enabled && !o.answered && (o.sent ?? 0) > 0 && (
                <div className="hint warn">Chỉ gửi được — máy đích không trả lời kiểm tra.</div>
              )}
              {!o.enabled && (
                <div className="hint warn">Chưa kết nối — cue sẽ không gửi tới máy này.</div>
              )}
            </div>
          );
        })}

        {outputs.length === 0 && (
          <div className="hint">Chưa có địa chỉ nào. Bấm “+ Thêm” để thêm máy nhận.</div>
        )}
      </section>
    </>
  );
}

// --------------------------------------------------------------- MIDI tab

function MidiTab({
  midi, ports, onTogglePort, onRefreshPorts, onRecord,
}: {
  midi: MidiStatus | null;
  ports: string[];
  onTogglePort: (name: string) => void;
  onRefreshPorts: () => void;
  onRecord: (on: boolean) => void;
}) {
  const armed = midi?.armed ?? [];
  const recording = midi?.recording ?? false;

  return (
    <>
      <section className="sidecard hero" data-testid="midi-rec">
        <header>
          <h4>GHI VÀO LÀN R</h4>
          <span className="spacer" />
          <span className={`st ${recording ? 'bad' : 'off'}`}>
            <i />{recording ? 'ĐANG GHI' : 'CHỜ'}
          </span>
        </header>
        <div className="rowbtns">
          <button className={`mini-btn ${recording ? '' : 'pri'}`} style={{ flex: 1, height: 24 }}
                  data-testid="midi-rec-start" disabled={recording}
                  onClick={() => onRecord(true)}>● Ghi</button>
          <button className="mini-btn ${''}" style={{ flex: 1, height: 24 }}
                  data-testid="midi-rec-stop" disabled={!recording}
                  onClick={() => onRecord(false)}>■ Dừng</button>
        </div>
        <div className="hint">
          Mỗi phím / fader / núm khác nhau tự tạo một làn R riêng. Cùng một phím bấm
          nhiều lần thì ghi vào cùng làn.
        </div>
        {midi?.open_controls ? (
          <div className="counters"><span>đang giữ <b>{midi.open_controls}</b></span></div>
        ) : null}
      </section>

      <section className="sidecard" data-testid="midi-ports">
        <header>
          <h4>CỔNG VÀO</h4>
          <span className="spacer" />
          <button className="mini-btn" title="quét lại cổng" onClick={onRefreshPorts}>↻</button>
        </header>
        {ports.length === 0 && (
          <div className="hint">Không tìm thấy cổng MIDI nào. Cắm bàn phím rồi bấm ↻.</div>
        )}
        {ports.map((p) => {
          const on = armed.includes(p);
          return (
            <button key={p} className={`port ${on ? 'on' : ''}`}
                    data-testid={`midi-port-${p}`}
                    onClick={() => onTogglePort(p)}>
              <span className={`chk ${on ? 'on' : ''}`}>{on ? '✓' : ''}</span>
              <span className="nm">{p}</span>
              <span className="ch">{on ? 'armed' : ''}</span>
            </button>
          );
        })}
        {midi?.error && <div className="hint bad">{midi.error}</div>}
      </section>

      <section className="sidecard" data-testid="midi-learn-settings">
        <header><h4>HỌC ĐỊA CHỈ OSC</h4></header>
        <div className="hint">
          Sau khi bấm phím, app chờ Resolume báo địa chỉ trong khoảng này rồi gán vào
          cue. Ngắn để phím kế tiếp không “ăn” mất địa chỉ của phím trước.
        </div>
        <label className="frow" style={{ alignItems: 'center' }}>
          <span style={{ font: '700 8px ui-monospace', color: '#8b8a94' }}>CỬA SỔ HỌC</span>
          <input
            data-testid="learn-window-ms"
            type="number" min={80} max={600} step={10}
            defaultValue={200}
            style={{ width: 68, height: 22 }}
            onBlur={(e) => {
              const v = Number(e.target.value);
              if (!Number.isFinite(v)) return;
              void api.setLearnWindowMs(Math.min(600, Math.max(80, v)))
                .then(() => { e.target.value = String(Math.min(600, Math.max(80, v))); })
                .catch(() => { /* the core clamps too */ });
            }}
            onKeyDown={(e) => { if (e.key === 'Enter') (e.target as HTMLInputElement).blur(); }}
          />
          <span style={{ font: '700 8px ui-monospace', color: '#6b7280' }}>ms</span>
        </label>
      </section>
    </>
  );
}

// ------------------------------------------------------------ MONITOR tab

function MonitorTab({
  lines, totals, showMidi, showOsc, paused, onShowMidi, onShowOsc, onPaused, onClear,
  audio, system, machine, onAudioStart, onAudioStop,
}: {
  audio?: { level: number; diag: AudioDiag | null };
  system?: { sent: number; held: number; epoch: number; uptime_s: number } | null;
  machine: string;
  onAudioStart: () => void;
  onAudioStop: () => void;
  lines: MonitorLine[];
  totals: { midi: number; osc: number };
  showMidi: boolean;
  showOsc: boolean;
  paused: boolean;
  onShowMidi: (v: boolean) => void;
  onShowOsc: (v: boolean) => void;
  onPaused: (v: boolean) => void;
  onClear: () => void;
}) {
  return (
    <>
      <section className="sidecard hero">
        <header>
          <h4>HIỂN THỊ</h4>
          <span className="spacer" />
          <span className={`st ${paused ? 'off' : 'ok'}`}><i />{paused ? 'TẠM DỪNG' : 'ĐANG CHẠY'}</span>
        </header>
        <div className="monctl">
          <label className="switchrow">
            <span className={`chk ${showMidi ? 'on' : ''}`} onClick={() => onShowMidi(!showMidi)}>
              {showMidi ? '✓' : ''}
            </span>MIDI
          </label>
          <label className="switchrow">
            <span className={`chk ${showOsc ? 'on' : ''}`} onClick={() => onShowOsc(!showOsc)}>
              {showOsc ? '✓' : ''}
            </span>OSC
          </label>
          <span className="spacer" />
          <button className="mini-btn" data-testid="monitor-pause" onClick={() => onPaused(!paused)}>
            {paused ? '▶ Tiếp' : '⏸ Tạm dừng'}
          </button>
          <button className="mini-btn danger" data-testid="monitor-clear" onClick={onClear}>Xoá</button>
        </div>
        <div className="counters">
          <span>midi <b>{totals.midi}</b></span>
          <span>osc <b>{totals.osc}</b></span>
        </div>
      </section>

      <section className="sidecard grow">
        <header><h4>DÒNG SỰ KIỆN</h4><span className="spacer" />
          <span className="hint">mới nhất ở trên</span></header>
        <div className="monlist" data-testid="monitor-list">
          {lines.map((l, i) => (
            <div key={`${l.src}-${l.t}-${i}`} className={`mline ${l.src === 'midi' ? 'm' : 'o'}`}>
              <span className="t">{l.t.toFixed(2)}</span>
              <span className="src">{l.src === 'midi' ? 'MIDI' : (l.dir === 'out' ? 'OSC→' : 'OSC←')}</span>
              <span className="v">{l.text}</span>
            </div>
          ))}
          {lines.length === 0 && <div className="mempty">chưa có sự kiện nào</div>}
        </div>
      </section>

      {/* Audio health and host identity used to be three separate panes. They are
          status, not controls, so they sit under the feed that explains what the
          show is doing. */}
      <section className="sidecard" data-testid="audio-pane">
        <header><h4>AUDIO</h4><span className="spacer" /></header>
        <div className="meter"><div className="fill" style={{ width: `${Math.min(100, (audio?.level ?? 0) * 100)}%` }} /></div>
        <div className="hint" data-testid="audio-diag">
          {audio?.diag
            ? `${audio.diag.device || 'no device'} · blocks ${audio.diag.blocks}`
              + ` · active ${audio.diag.active ?? 0}`
              + ` · mất lock ${audio.diag.lock_misses ?? 0}`
              + ` · giữ lock ${(audio.diag.sync_ms ?? 0).toFixed(2)}ms`
            : 'audio not started'}
        </div>
        <div className="rowbtns">
          <button className="mini-btn" data-testid="audio-start" onClick={onAudioStart}>Bật</button>
          <button className="mini-btn" data-testid="audio-stop" onClick={onAudioStop}>Tắt</button>
        </div>
      </section>

      <section className="sidecard" data-testid="system-pane">
        <header><h4>HỆ THỐNG</h4><span className="spacer" /></header>
        <div className="kv"><span>đã gửi</span><b data-testid="diag-sent">{system ? system.sent : '—'}</b></div>
        <div className="kv"><span>đang giữ</span><b>{system ? system.held : '—'}</b></div>
        <div className="kv"><span>epoch</span><b>{system ? system.epoch : '—'}</b></div>
        <div className="kv"><span>hoạt động</span><b>{system ? Math.round(system.uptime_s) + 's' : '—'}</b></div>
        <div className="kv"><span>máy</span><b>{machine}</b></div>
      </section>
    </>
  );
}

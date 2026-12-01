import { useEffect, useRef, useState, type ReactNode } from 'react';
import { api, type AudioFollowInputs, type AudioFollowSource, type AudioFollowStatus, type Snapshot } from './api';

type Meters = Record<AudioFollowSource, AudioFollowStatus | null>;
const sources = ['aux', 'mic'] as const;
const labels = { aux: 'AUX', mic: 'Mic' };
const RANGE_SETTING = 'hs.audioFollow.rangeSeconds';
const RANGE_OPTIONS = Array.from({ length: 21 }, (_, seconds) => seconds);

function savedRange(): number {
  try {
    const value = localStorage.getItem(RANGE_SETTING);
    const seconds = Number(value);
    return value !== null && RANGE_OPTIONS.includes(seconds) ? seconds : 10;
  } catch { return 10; }
}

function positionText(seconds: number): string {
  const ms = Math.max(0, Math.round(seconds * 1000));
  return `${Math.floor(ms / 60_000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, '0')}.${String(ms % 1000).padStart(3, '0')}`;
}

function phaseText(meter: AudioFollowStatus, range: number, locked: boolean): [string, string] {
  const bounds = range === 0 ? 'tại playhead' : `trong ±${range} giây`;
  switch (meter.phase) {
    case 'preparing': return ['Đọc nhạc…', 'Đang đọc nhạc tham chiếu'];
    case 'waiting': return ['Chờ Play', 'Chờ phát bài này'];
    case 'listening': return ['Đang dò', `Đang dò ${bounds}`];
    case 'no_signal': return ['Tín hiệu yếu', 'Tín hiệu yếu'];
    case 'uncertain': return ['Chưa khớp', `Chưa khớp ${bounds}`];
    case 'error': return ['Lỗi', meter.message];
    case 'locked':
      if (!locked) return ['Đang dò', `Đang dò ${bounds}`];
      return meter.last_match?.synchronized ? ['Đồng bộ', 'Đã đồng bộ dưới một frame'] : ['', 'Khớp'];
  }
}

function offsetText(offset: number): string {
  return `${offset < 0 ? '−' : '+'}${(Math.abs(offset) / 1000).toFixed(3)} s`;
}

export default function AudioFollowControls({ snap, children }: {
  snap: Snapshot;
  children: (audioControls: ReactNode, correction: ReactNode) => ReactNode;
}) {
  const [sourcesInfo, setSourcesInfo] = useState<AudioFollowInputs | null>(null);
  const [meters, setMeters] = useState<Meters>({ aux: null, mic: null });
  const [pending, setPending] = useState({ aux: false, mic: false });
  const [settings, setSettings] = useState(false);
  const [rangeSeconds, setRangeSeconds] = useState(savedRange);
  const [rangePending, setRangePending] = useState(false);
  const [error, setError] = useState('');
  const [auto, setAuto] = useState(false);
  const [autoPending, setAutoPending] = useState(false);
  const [applying, setApplying] = useState(false);
  const [appliedEpoch, setAppliedEpoch] = useState<number | null>(null);
  const [auxName, setAuxName] = useState('');
  const [auxChannel, setAuxChannel] = useState(1);
  const [reference, setReference] = useState<{ song: string; clipId?: string; file?: string } | null>(null);
  const requestVersion = useRef(0);
  const song = snap.active_folder;
  const audioClips = snap.clips.filter((clip) => (clip.folder_id ?? song) === song && clip.media_id)
    .sort((a, b) => a.start_frame - b.start_frame || b.duration_frames - a.duration_frames);
  const selected = reference?.song === song ? reference : null;
  const file = selected?.file ?? null;
  const clipId = audioClips.find((clip) => clip.id === selected?.clipId)?.id ?? audioClips[0]?.id ?? null;
  const aux = sourcesInfo?.aux.find((input) => input.name === auxName) ??
    (sourcesInfo?.aux.length === 1 ? sourcesInfo.aux[0] : undefined);
  const observing = !!(meters.aux || meters.mic);
  const changing = pending.aux || pending.mic;
  const mayApply = snap.state === 'playing' && snap.playing_song === song && appliedEpoch !== snap.epoch;
  const currentSource = mayApply ? sources.find((source) => {
    const meter = meters[source];
    return meter && meter.phase !== 'error' && meter.phase !== 'waiting'
      && meter.last_match?.epoch === snap.epoch && meter.last_match.range_seconds === rangeSeconds;
  }) : undefined;
  const shownSource = currentSource ?? sources.find((source) => meters[source]?.last_match);
  const shownReading = shownSource ? meters[shownSource]?.last_match : null;
  const alreadySynced = !!currentSource && !!shownReading?.synchronized;

  useEffect(() => {
    if (!api.isTauri || !observing || changing) return;
    let mounted = true;
    const update = async () => {
      const version = requestVersion.current;
      try {
        const [aux, mic] = await api.audioFollowStatus();
        if (mounted && requestVersion.current === version) setMeters({ aux, mic });
      } catch (failure) {
        if (mounted && requestVersion.current === version) setError(String(failure));
      }
    };
    const timer = window.setInterval(() => void update(), 220);
    return () => { mounted = false; window.clearInterval(timer); };
  }, [observing, changing]);

  const loadInputs = async () => {
    const devices = await api.audioFollowInputs();
    setSourcesInfo(devices);
    return devices;
  };

  const toggle = async (source: AudioFollowSource) => {
    if (!api.isTauri) { setError('Mở bản HS Control macOS để đo ngõ vào thật.'); return; }
    requestVersion.current += 1;
    setPending((value) => ({ ...value, [source]: true }));
    setError('');
    try {
      if (meters[source]) {
        await api.audioFollowStop(source);
        setMeters((value) => ({ ...value, [source]: null }));
        return;
      }
      if (!clipId && !file) {
        setSettings(true);
        throw new Error('Chọn file nhạc tham chiếu cho bài này.');
      }
      const inputs = sourcesInfo ?? await loadInputs();
      const device = source === 'mic' ? inputs.microphone : inputs.aux.find((input) => input.name === auxName)?.name
        ?? (inputs.aux.length === 1 ? inputs.aux[0].name : null);
      if (!device) {
        setSettings(true);
        throw new Error(source === 'aux' ? 'Chọn ngõ vào của audio interface nhận AUX.' : 'Không tìm thấy micro tích hợp.');
      }
      const channel = source === 'mic' ? 1 : Math.min(auxChannel, inputs.aux.find((input) => input.name === device)?.channels ?? 1);
      const result = await api.audioFollowStart({ source, song, device, channel, clipId, file, rangeSeconds });
      setMeters((value) => ({ ...value, [source]: result }));
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      requestVersion.current += 1;
      setPending((value) => ({ ...value, [source]: false }));
    }
  };

  const chooseFile = async () => {
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const path = await open({ multiple: false, filters: [{ name: 'Nhạc', extensions: ['wav', 'mp3', 'flac', 'm4a', 'aac', 'aif', 'aiff', 'ogg'] }] });
      if (typeof path === 'string') {
        setReference({ song, file: path });
        setError('');
      }
    } catch (failure) { setError(String(failure)); }
  };

  const toggleAuto = async () => {
    setAutoPending(true);
    setError('');
    try {
      await api.audioFollowSetAuto(!auto);
      setAuto(!auto);
    } catch (failure) { setError(String(failure)); }
    finally { setAutoPending(false); }
  };

  const changeRange = async (seconds: number) => {
    setRangePending(true);
    setError('');
    try {
      if (api.isTauri) await api.audioFollowSetRange(seconds);
      setRangeSeconds(seconds);
      try { localStorage.setItem(RANGE_SETTING, String(seconds)); } catch { /* storage unavailable */ }
    } catch (failure) { setError(String(failure)); }
    finally { setRangePending(false); }
  };

  const apply = async () => {
    if (!currentSource || !shownReading) return;
    setApplying(true);
    setError('');
    try {
      if (await api.audioFollowApply(currentSource, shownReading)) setAppliedEpoch(shownReading.epoch);
      else setError('Đã đồng bộ trong phạm vi dưới một frame.');
    } catch (failure) { setError(String(failure)); }
    finally { setApplying(false); }
  };

  const correction = <button type="button" className="audio-follow-apply" data-testid="audio-follow-apply"
    disabled={!currentSource || !shownReading || applying || rangePending || rangeSeconds === 0 || alreadySynced}
    title={alreadySynced ? 'Đã đồng bộ dưới một frame'
      : currentSource ? 'Dịch playhead ngay theo số đo' : 'Chờ số đo của bài đang phát'}
    onKeyDown={(event) => { if (event.code === 'Space') event.stopPropagation(); }}
    onClick={() => void apply()}>
    {shownSource && shownReading ? `${labels[shownSource]} ${offsetText(shownReading.offset_ms)}` : 'Độ lệch · —'}
  </button>;

  const controls = <>
    <div className="mr-audio-buttons">
      <button type="button" className={`mr-btn${auto ? ' on' : ''}`} data-testid="audio-follow-auto"
        aria-pressed={auto} disabled={!api.isTauri || autoPending}
        title="Tự dịch playhead theo số đo mới, ưu tiên AUX"
        onKeyDown={(event) => { if (event.code === 'Space') event.stopPropagation(); }}
        onClick={() => void toggleAuto()}>Auto Bám</button>
      {sources.map((source) => (
        <button key={source} type="button" className={`mr-btn${meters[source] ? ' on' : ''}`}
          disabled={pending[source] || rangePending} data-testid={`audio-follow-${source}`} aria-pressed={!!meters[source]}
          title={`Đo vị trí nhạc qua ${labels[source]} ${rangeSeconds === 0 ? 'tại playhead' : `trong phạm vi ±${rangeSeconds} giây quanh playhead`}`}
          onClick={() => void toggle(source)}>BÁM {source === 'mic' ? 'MIC' : 'AUX'}</button>
      ))}
      <button type="button" className="mr-btn" aria-expanded={settings} aria-controls="audio-follow-settings"
        aria-label="Cài đặt bám nhạc" data-testid="audio-follow-settings-toggle" title="Cài ngõ vào, nhạc tham chiếu và phạm vi dò"
        onClick={() => {
          setSettings(!settings);
          if (!settings && !sourcesInfo && api.isTauri) void loadInputs().catch((failure) => setError(String(failure)));
        }}>⚙</button>
    </div>
    {sources.map((source) => {
      const meter = meters[source];
      if (!meter) return null;
      const reading = meter.last_match;
      const locked = meter.phase === 'locked' && reading?.range_seconds === rangeSeconds && reading.epoch === snap.epoch;
      const phaseClass = meter.phase === 'locked' && !locked ? 'listening' : meter.phase;
      const [brief, detail] = phaseText(meter, rangeSeconds, locked);
      const offset = reading ? offsetText(reading.offset_ms) : '';
      const caption = reading && !locked && meter.phase !== 'error' ? 'Gần nhất' : brief;
      const title = reading
        ? `${labels[source]} · ${detail} · ${locked ? 'Vị trí' : 'Vị trí gần nhất'} ${positionText(reading.position_seconds)} · ${offset}`
        : `${labels[source]} · ${detail}`;
      return <output key={source} className={`mr-audio-meter ${phaseClass}`}
        data-testid={`audio-follow-status-${source}`} aria-label={title} aria-live="off" title={title}>
        {labels[source]}{' '}
        {reading && <span className="mr-audio-reading" data-testid={`audio-follow-last-${source}`}>{offset}</span>}
        {reading && caption && ' · '}{caption}
      </output>;
    })}
    {settings && <div className="mr-audio-settings" id="audio-follow-settings">
      <label title="0 giây chỉ kiểm tra độ khớp tại playhead">Phạm vi dò
        <select value={rangeSeconds} data-testid="audio-follow-range" disabled={changing || rangePending}
          onChange={(event) => void changeRange(Number(event.target.value))}>
          {RANGE_OPTIONS.map((seconds) => <option key={seconds} value={seconds}>
            {seconds === 0 ? '0 giây' : `±${seconds} giây`}
          </option>)}
        </select>
      </label>
      <label>AUX <select data-testid="audio-follow-aux-device" value={aux?.name ?? ''} disabled={!!meters.aux || pending.aux}
        onChange={(event) => { setAuxName(event.target.value); setAuxChannel(1); }}>
        <option value="">Chọn interface</option>
        {(sourcesInfo?.aux ?? []).map((input) => <option key={input.name} value={input.name}>{input.name}</option>)}
      </select></label>
      {aux && <label>Kênh <select data-testid="audio-follow-aux-channel" value={Math.min(auxChannel, aux.channels)}
        disabled={!!meters.aux || pending.aux} onChange={(event) => setAuxChannel(Number(event.target.value))}>
        {Array.from({ length: aux.channels }, (_, i) => <option key={i} value={i + 1}>{i + 1}</option>)}
      </select></label>}
      <span>Mic · {sourcesInfo?.microphone ?? 'Micro tích hợp'}</span>
      <button type="button" className="mr-btn" disabled={!api.isTauri || observing || changing}
        onClick={() => void loadInputs().catch((failure) => setError(String(failure)))}>Làm mới ngõ vào</button>
      <label>Nhạc tham chiếu <select value={file ? 'file' : (clipId ?? '')} disabled={observing || changing}
        onChange={(event) => setReference({ song, clipId: event.target.value })}>
        {!audioClips.length && <option value="">Chưa có audio trên timeline</option>}
        {audioClips.map((clip) => <option key={clip.id} value={clip.id}>{clip.name} · {clip.track.toUpperCase()}</option>)}
        {file && <option value="file">{file.split(/[\\/]/).pop()} · mốc 0:00</option>}
      </select></label>
      <button type="button" className="mr-btn" disabled={!api.isTauri || observing || changing}
        onClick={() => void chooseFile()}>Chọn file</button>
    </div>}
    {error && <span className="mr-audio-error" role="alert">{error}</span>}
  </>;
  return children(controls, correction);
}

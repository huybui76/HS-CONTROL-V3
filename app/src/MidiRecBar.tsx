// The MIDI REC bar: record a take, learn an address, load Resolume's clip table.
//
// It sits above the timeline rather than in the sidebar because every one of these
// controls is used *while looking at the timeline*: the operator presses a key,
// watches the block land on its own row, and only then decides whether the address
// is bound. Putting the record button in a tab meant the row it created was hidden.
//
// Every button is derived from the document and the live status; the only local
// state is a transient "armed" highlight, so a second window or a reload cannot
// disagree about what is recording.
import { useEffect, useState } from 'react';
import { api, type ResolumeMapDto, type Snapshot } from './api';

interface Props {
  snap: Snapshot;
  /** Armed MIDI port names, from the engine's live status. */
  armedPorts: string[];
  recording: boolean;
  /** The cue currently learning, if any. */
  learning: string | null;
  /** The cue selected in the list, for `MAP` / `Bấm = bản OSC`. */
  selectedCueId: string | null;
  onRecord: (on: boolean) => void;
  onLearn: (cueId: string | null) => void;
  onScanResolume: () => void;
  onDedupe: () => void;
  onAddRecordLane: () => void;
  onStatus: (s: string) => void;
}

export default function MidiRecBar({
  snap, armedPorts, recording, learning, selectedCueId,
  onRecord, onLearn, onScanResolume, onDedupe, onAddRecordLane, onStatus,
}: Props) {
  const [map, setMap] = useState<ResolumeMapDto | null>(null);
  const [busy, setBusy] = useState(false);

  // Read the clip table once so the button can say how many clips Resolume has.
  // A failure is not an error state: most machines have never run Resolume.
  useEffect(() => {
    let alive = true;
    if (!api.isTauri) return;
    void api.resolumeMap().then((m) => { if (alive) setMap(m); }).catch(() => { /* silent */ });
    return () => { alive = false; };
  }, []);

  const recordedCues = snap.cues.filter((c) => c.recorded_cue).length;
  const mappedCues = snap.cues.filter((c) => c.recorded_cue && (c.osc_address ?? '').trim()).length;
  const clipCount = map?.clips.length ?? 0;

  return (
    <div className="midirecbar" data-testid="midi-rec-bar">
      <span className="mr-label">MIDI REC</span>

      <button
        className={`mr-btn ${recording ? 'rec on' : 'rec'}`}
        data-testid="rec-toggle"
        title={recording
          ? 'dừng ghi'
          : 'ghi phím MIDI và click clip/OSC từ Resolume vào làn R (không cần cổng MIDI)'}
        onClick={() => onRecord(!recording)}
      >{recording ? '■ DỪNG' : '● REC BẬT'}</button>

      <span className="mr-chip" title="độ dài mặc định của một lần bấm: 1 giây, không phụ thuộc clip">
        PAD: Tự động
      </span>

      <span className="mr-chip" data-testid="midi-armed-count"
            title="cổng MIDI đang nghe">
        MIDI ({armedPorts.length})
      </span>

      <button
        className="mr-btn"
        data-testid="resolume-scan"
        title={map?.error
          ? `không đọc được: ${map.error}`
          : map?.file
            ? `${map.file} · ${clipCount} clip`
            : 'đọc file composition của Resolume'}
        onClick={() => { setBusy(true); onScanResolume(); void api.resolumeMap().then(setMap).finally(() => setBusy(false)); }}
      >{busy ? '…' : `Resolume${clipCount ? ` (${clipCount})` : ''}`}</button>

      <button
        className={`mr-btn ${learning && learning === selectedCueId ? 'on' : ''}`}
        data-testid="learn-map"
        disabled={!selectedCueId}
        title={selectedCueId
          ? 'học địa chỉ OSC cho cue đang chọn: bấm phím rồi bấm clip trong Resolume'
          : 'chọn một cue trước'}
        onClick={() => onLearn(learning === selectedCueId ? null : selectedCueId)}
      >{learning && learning === selectedCueId ? '● ĐANG HỌC' : 'MAP'}</button>

      <button
        className="mr-btn"
        data-testid="learn-osc-only"
        disabled={!selectedCueId}
        title="Bấm = bản OSC: không cần bấm phím, chỉ bấm clip trong Resolume"
        onClick={() => {
          if (!selectedCueId) return;
          void api.midiLearnArm(selectedCueId, true, true)
            .then(() => onStatus('đang chờ OSC — bấm clip trong Resolume'))
            .catch((e) => onStatus(`không học được: ${e}`));
        }}
      >Bấm = bản OSC</button>

      <button
        className="mr-btn"
        data-testid="dedupe-cues"
        title="gộp block trùng của cùng một cue trong vài frame (một lần bấm bị báo 2 lần); không đụng cue khác"
        onClick={() => {
          void api.dedupeCues()
            .then((n) => onStatus(n > 0 ? `đã gộp ${n} block trùng` : 'không có gì trùng'))
            .catch((e) => onStatus(`không dọn được: ${e}`));
        }}
      >Dọn trùng</button>

      <button className="mr-btn plus" data-testid="add-record-lane"
              title="thêm làn record" onClick={onAddRecordLane}>+R</button>

      <span className="mr-spacer" />
      <span className="mr-read" data-testid="midi-rec-readout">
        {recordedCues > 0
          ? `${recordedCues} phím · ${mappedCues} có OSC`
          : 'chưa ghi phím nào'}
      </span>
    </div>
  );
}

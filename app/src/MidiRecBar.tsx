// The MIDI REC bar: record a take, learn an address, load Resolume's clip table.
//
// It sits above the timeline rather than in the sidebar because every one of these
// controls is used *while looking at the timeline*: the operator presses a key,
// watches the block land on its own row, and only then decides whether the address
// is bound. Putting the record button in a tab meant the row it created was hidden.
//
// Recording comes from live status. Follow belongs to the timeline viewport.
import { useEffect, useState, type ReactNode } from 'react';
import { api, type ResolumeMapDto, type Snapshot } from './api';

interface Props {
  snap: Snapshot;
  /** Armed MIDI port names, from the engine's live status. */
  armedPorts: string[];
  recording: boolean;
  follow: boolean;
  audioFollow: ReactNode;
  /** The cue currently learning, if any. */
  learning: string | null;
  /** The cue selected in the list, for `MAP` / `Bấm = bản OSC`. */
  selectedCueId: string | null;
  onRecord: (on: boolean) => void;
  onFollow: () => void;
  onLearn: (cueId: string | null) => void;
  onScanResolume: () => void;
  onStatus: (s: string) => void;
}

export default function MidiRecBar({
  snap, armedPorts, recording, follow, audioFollow, learning, selectedCueId,
  onRecord, onFollow, onLearn, onScanResolume, onStatus,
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
          : 'Ghi phím MIDI, bấm clip, bấm nút effect và kéo Opacity trong Resolume vào làn R'}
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
          ? 'xác nhận mode của clip: giữ và nhả phím MIDI một lần'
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
        type="button"
        className={`mr-btn${follow ? ' on' : ''}`}
        data-testid="timeline-follow"
        aria-pressed={follow}
        title="Tự cuộn timeline theo playhead khi phát bài đang xem"
        onClick={onFollow}
      >FOLLOW</button>

      {audioFollow}

      <span className="mr-spacer" />
      <span className="mr-read" data-testid="midi-rec-readout">
        {recordedCues > 0
          ? `${recordedCues} phím · ${mappedCues} có OSC`
          : 'chưa ghi phím nào'}
      </span>
    </div>
  );
}

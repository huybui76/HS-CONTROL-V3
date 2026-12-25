// Typed bridge to the Rust core. Every call degrades gracefully when running in
// a plain browser (no Tauri), so the UI can be developed and tested headlessly.

export type CueMode = 'trigger' | 'hold' | 'float';

/** A cue *definition*: shared name/address/colour plus the defaults a new
 *  appearance is born with. It carries no timeline position of its own. */
export interface Cue {
  id: string; name: string; mode: CueMode;
  osc_address: string; args: OscArgValue[];
  /** Default enabled state handed to a *new* appearance. */
  enabled: boolean; duration_frames: number; color: string;
  folder_id?: string | null;
  /** Cue-level output gate ("Bật cue"): false silences every appearance. */
  cue_enabled?: boolean;
  /** SMPTE anchor in frames, when the cue fires off the external clock too. */
  smpte_frame?: number | null;
  /** Outputs this cue routes to, by id. `null` = every enabled output. */
  osc_out_ids?: string[] | null;
  /** The MIDI control this cue was recorded from, when it is a recorded cue. */
  midi_key?: string | null;
  /** The record row (`r{N}`) this cue owns. */
  midi_track?: string | null;
  /** Clip length from Resolume's composition file, in frames. Metadata only. */
  video_length_frames?: number | null;
  clip_name?: string | null;
  /** Where `video_length_frames` came from. */
  length_source?: 'default' | 'resolume' | 'manual';
  /** True when the cue is in Piano mode. */
  piano?: boolean;
  /** Where the mode came from: an operator choice, Resolume's clip state, a
   *  fallback because nothing was observed, or nothing at all yet. */
  mode_source?: 'default' | 'state' | 'manual' | 'inherit' | 'resolume' | 'resolume_live' | 'midi_learn';
  /** Identical classifications accumulated so far, when a mode change is pending. */
  mode_observations?: number | null;
  /** Which class that run is, when a mode change is pending. */
  observed_class?: 'trigger' | 'hold' | null;
  /** How well the learned address was backed by clip state. */
  bind_confidence?: 'state' | 'low' | null;
  /** True when this is performance data: not covered by undo. */
  recorded_cue?: boolean;
}

/** One appearance of a cue on a song's timeline. */
export interface CueInstance {
  id: string; folder_id: string; cue_id: string;
  start_frame: number; duration_frames: number; track: string;
  args: OscArgValue[]; mode: CueMode; enabled: boolean;
  protocol: 'osc' | 'midi';
  /** "Ẩn clip": greyed and hatched on the timeline, never emits. */
  hidden?: boolean;
  /** Per-block colour override; absent means "follow the cue". */
  color?: string | null;
  /** Float envelope breakpoints, `value_milli` in 0..1000. */
  envelope?: EnvPointDto[];
  original_envelope?: EnvPointDto[];
  /** True for a block a MIDI gesture created. Not covered by undo. */
  recorded?: boolean;
}

/** One breakpoint of a float envelope: frames from the block start, 0..1000. */
export interface EnvPointDto { at: number; value_milli: number }

/** One clip in Resolume's composition file. */
export interface ResolumeClipDto {
  layer: number; column: number; name: string; duration_secs: number;
}

/** Resolume's composition map, plus why it is empty when it is. */
export interface ResolumeMapDto {
  file: string | null; clips: ResolumeClipDto[]; error: string | null;
}

/** One appearance of an audio file on a song's timeline. */
export interface AudioClipDto {
  gain_db?: number;
  id: string; folder_id?: string | null; media_id?: string | null;
  track: string; start_frame: number; duration_frames: number;
  source_in_secs: number; source_out_secs?: number | null; name: string;
  /** Full length of the source file, so a peak index can be mapped to seconds. */
  media_duration_secs?: number;
}

/** One timeline lane. Created at runtime by +V / +A / +R. */
export interface LaneInfo {
  id: string;
  name: string;
  kind: 'video' | 'audio' | 'record';
  locked: boolean;
}

export interface MediaItem {
  id: string; name: string; duration_secs: number; sample_rate: number;
  /** True when the file behind this library entry cannot be found on disk. */
  missing?: boolean;
}

export interface AudioDiag {
  peak: number; blocks: number; stale: number;
  /** Blocks the audio callback replaced with silence because the mixer was locked. */
  lock_misses?: number;
  /** Longest wait the callback ever had for the mixer lock, in ms. */
  lock_wait_ms?: number;
  /** How long the last edit held the mixer lock, in ms. */
  sync_ms?: number;
  voices: number; resyncs: number; device: string;
  pipeline?: 'buffered' | 'legacy';
  buffer_underruns?: number;
  buffer_missing_frames?: number;
  health_error?: string | null;
  /** Timeline voices whose window covers the show position right now. */
  active?: number;
  preview_voices?: number;
  preview_media_id?: string | null;
}

export interface OscStatus {
  state: 'off' | 'stopped' | 'starting' | 'listening' | 'failed';
  bind?: string | null;
  received?: number;
  dropped?: number;
  decode_errors?: number;
  /** Resolume position telemetry dropped on arrival (never logged or routed). */
  filtered?: number;
  last_error?: string | null;
}

export interface OscInEvent { t: number; address: string; args: string[]; }

export interface OscBinding { address: string; action: string; trigger: string; enabled: boolean; }
export interface RemoteAction { t: number; action: string; }

export type OscArgValue =
  | { type: 'int'; value: number }
  | { type: 'float'; value: number }
  | { type: 'string'; value: string }
  | { type: 'bool'; value: boolean };

export interface RateOption {
  num: number; den: number; label: string; drop_frame_capable: boolean;
}

export interface TransportSnap {
  frame: number; state: 'stopped' | 'playing' | 'paused';
  epoch: number; timecode: string; rate: string;
  forwarded: number; dropped_safe: number; held: number;
  transport_mode: 'safe' | 'live'; revision: number;
  playing_song?: string | null;
  end_music?: boolean;
  auto_next?: boolean;
  advance_count?: number;
  chase_enabled?: boolean;
}

export interface LtcDevice { name: string; channels: number; sample_rate: number; }

export type AudioFollowSource = 'aux' | 'mic';
export interface AudioFollowReading {
  position_seconds: number; offset_ms: number; epoch: number;
  range_seconds: number; synchronized: boolean;
}
export type AudioFollowStatus = { last_match: AudioFollowReading | null } & (
  | { phase: 'preparing' | 'waiting' | 'listening' | 'no_signal' | 'uncertain' | 'locked' }
  | { phase: 'error'; message: string }
);
export interface AudioFollowInputs {
  microphone: string | null;
  aux: { name: string; channels: number }[];
}
export interface AudioFollowRequest {
  source: AudioFollowSource; song: string; device: string; channel: number;
  clipId: string | null; file: string | null; rangeSeconds: number;
}

export interface LtcStatus {
  running: boolean; chase: boolean; device?: string; sample_rate?: number;
  channels?: number; timecode?: string | null; frames: number; rejected: number;
  live: boolean; peak: number; waveform?: number[]; chase_state: string;
}

export interface SaveAsProgress {
  request_id: string;
  files_done: number;
  files_total: number;
  bytes_done: number;
  bytes_total: number;
}

export interface SmpteAnchor {
  cue_id: string;
  song: string;
  lanes: string[];
  name: string;
  frame: number;
  smpte: string;
  mode: string;
  address: string;
  outputs: string[];
  active: boolean;
}

export interface ProjectStatus {
  package: string | null;
  dirty: boolean;
  revision: string;
  name: string;
  cue_count: number;
  media_count: number;
  rate: string;
  drop_frame: boolean;
}

export interface Snapshot {
  auto_fx?: boolean;
  frame: number; state: 'stopped' | 'playing' | 'paused';
  epoch: number; timecode: string; rate: string;
  forwarded: number; dropped_safe: number; held: number;
  transport_mode: 'safe' | 'live';
  end_music?: boolean;
  auto_next?: boolean;
  advance_count?: number;
  chase_enabled?: boolean;
  cues: Cue[]; instances: CueInstance[]; clips: AudioClipDto[];
  media_revision?: number;
  active_folder: string; playing_song?: string | null; playhead?: number;
  folders: FolderInfo[];
  /** Machines a cue may be routed to. */
  osc_outputs?: OscOutputInfo[];
  midi_lanes?: MidiLaneInfo[];
  midi_captures?: MidiCaptureInfo[];
  midi_armed?: string[];
  midi_recording?: boolean;
}

export interface FolderInfo {
  edit_locked?: boolean;
  id: string; name: string; cue_count: number;
  color?: string; offset_frames?: number; children?: string[];
  tracks?: LaneInfo[];
  /** Song-level "OSC: TẮT/BẬT": may inbound messages drive this song at all. */
  osc_in_enabled?: boolean;
  /** Song-level "AUTO TRIGGER": an inbound address matching a cue fires it. */
  auto_trigger?: boolean;
}

/** One configured OSC destination, with its live traffic counters. */
export interface OscOutputInfo {
  id: string; name: string; host: string; port: number; enabled: boolean;
  /** Packets sent since the app started. */
  sent?: number;
  /** Datagrams received back from it — proof the link works both ways. */
  received?: number;
  /** Round-trip of the last answered ping, milliseconds. */
  ping_ms?: number | null;
  /** True once it answered since the last ping was issued. */
  answered?: boolean;
  /** True once "Kiểm tra" was pressed, answered or not. */
  probed?: boolean;
}

/** A record lane: one per distinct MIDI control. */
export interface MidiLaneInfo {
  id: string;
  folder_id: string;
  /** The `r{N}` row this lane draws on. */
  track: string;
  /** Header text, e.g. `C4 · Launchkey`. */
  label: string;
  kind: 'note' | 'cc' | 'pitch_bend' | 'program_change';
  channel: number;
  number: number;
}

/** One recorded gesture on a record lane. */
export interface MidiCaptureInfo {
  id: string;
  lane_id: string;
  folder_id: string;
  start_frame: number;
  duration_frames: number;
  value_start: number;
  value_end: number;
  channel: number;
  kind: 'note' | 'cc' | 'pitch_bend' | 'program_change';
}

export interface MidiModeLearnStatus {
  cue_id: string;
  message: string;
}

export interface MidiStatus {
  active: boolean;
  recording: boolean;
  ports: string[];
  armed: string[];
  received: number;
  ignored: number;
  error?: string | null;
  open_controls: number;
  /** True once Resolume has published any clip state at all. */
  clip_states_seen?: boolean;
  /** Why the last learn attempt refused to bind, when it did. */
  bind_reject?: string | null;
  mode_learn?: MidiModeLearnStatus | null;
  /** Learn window stored in the document, in milliseconds. */
  learn_window_ms?: number;
}

/** One line in the monitor, whichever protocol produced it. */
export interface MonitorLine {
  src: 'midi' | 'osc';
  t: number;
  text: string;
  dir?: 'in' | 'out';
}

// ---- Convert nhạc ---------------------------------------------------------

export type ConvertFormat = 'wav' | 'aiff' | 'flac' | 'mp3' | 'm4a' | 'opus';
export type ConvertConflict = 'rename' | 'overwrite' | 'skip';
export type ConvertStatus =
  | 'waiting' | 'running' | 'done' | 'error' | 'skipped' | 'cancelled';

export interface ConvertFile {
  id: string;
  path: string;
  relative_path: string;
  format: string;
  duration_sec: number;
  sample_rate: number;
  channels: number;
  bit_depth: number | null;
  size_bytes: number;
  error: string | null;
}

export interface FfmpegStatus {
  ok: boolean;
  version: string;
  source: 'sidecar' | 'system' | 'none' | string;
  /** Containers the installed FFmpeg can actually write. */
  formats: string[];
  ffmpeg: string;
  ffprobe: string;
}

export interface ConvertOptions {
  format: ConvertFormat;
  quality: string;
  out_dir: string;
  keep_structure: boolean;
  keep_metadata: boolean;
  keep_cover: boolean;
  on_conflict: ConvertConflict;
  reveal_when_done: boolean;
}

export interface ConvertProgress {
  run_id: number;
  file_id: string;
  status: ConvertStatus;
  percent: number;
  overall_done: number;
  overall_total: number;
  message?: string | null;
}

export interface ConvertFinished {
  run_id: number;
  done: number;
  error: number;
  skipped: number;
  cancelled: number;
  out_dir: string;
}

export interface ConvertSnapshot {
  run_id: number;
  running: boolean;
  paused: boolean;
  jobs: ConvertFile[];
  progress: Record<string, ConvertProgress>;
  done: number;
  total: number;
  finished: ConvertFinished | null;
}

export interface DocumentSize {
  width: number;
  height: number;
}

export interface DocumentInfo {
  id: number;
  pages: DocumentSize[];
  page_error: string | null;
}

export interface DocumentImageSettings {
  mode: 'pages' | 'images' | 'media';
  sizing: { kind: 'long_edge'; pixels: number }
    | { kind: 'dpi'; dpi: number }
    | { kind: 'canvas'; width: number; height: number };
  format: 'png' | 'jpg';
}

export interface DocumentMediaItem {
  name: string;
  bytes: number;
  kind: 'video' | 'audio';
}

export interface DocumentImageProgress {
  id: number;
  completed: number;
  total: number;
}

const isTauri = typeof (globalThis as any).__TAURI_INTERNALS__ !== 'undefined';

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) throw new Error('not-running-in-tauri');
  const mod = await import('@tauri-apps/api/core');
  return (mod.invoke as <U>(c: string, a?: Record<string, unknown>) => Promise<U>)(cmd, args);
}

/** Local mock used when opened in a browser, so the UI is testable without Tauri. */
export function makeMock(): Snapshot {
  const cues: Cue[] = [];
  for (let i = 0; i < 40; i++) {
    cues.push({
      id: `c${i}`, name: `Cue ${i + 1}`,
      mode: i % 7 === 0 ? 'hold' : i % 11 === 0 ? 'float' : 'trigger',
      osc_address: `/composition/layers/${1 + (i % 3)}/clips/${1 + (i % 8)}/connect`,
      args: [{ type: 'int', value: 1 }],
      enabled: i % 13 !== 0,
      duration_frames: 90, color: '#46f0b0',
      mode_source: i % 7 === 0 ? 'state' : i % 5 === 0 ? 'manual' : 'default',
      bind_confidence: i % 7 === 0 ? 'state' : null,
    });
  }
  const clips: AudioClipDto[] = [];
  const instances: CueInstance[] = cues.map((c, i) => ({
    id: `i-${c.id}`, folder_id: 'main', cue_id: c.id,
    start_frame: i * 45, duration_frames: c.duration_frames, track: 'v1',
    args: c.args, mode: c.mode, enabled: c.enabled, protocol: 'osc',
  }));
  return {
    frame: 0, state: 'stopped', epoch: 0, timecode: '00:00:00:00', rate: '30',
    forwarded: 0, dropped_safe: 0, held: 0, transport_mode: 'safe',
    cues, instances, clips, active_folder: 'main',
    folders: [{ id: 'main', name: 'Bài 1', cue_count: cues.length,
                  color: '#ff963a', offset_frames: 0,
                  children: cues.map((c) => c.id) }],
  };
}

export const api = {
  isTauri,
  bpmControl: (action:string,output='',bpm=0,song='',layers:number[]=[]) =>
    action === 'stop' ? call<boolean>('stop_fx') : call<boolean>('bpm_control',{action,output,bpm,song,layers}),
  analyzeBpm: (song:string,clip:string)=>call<[string,[number,number][]]>('analyze_bpm',{song,clip}),
  cancelBpm: ()=>call<void>('cancel_bpm'),
  applyBpm: (song:string,clip:string,output:string,layers:number[],events:unknown[],revision:string)=>
    call<void>('apply_bpm',{song,clip,output,layers,events,revision}),
  documentOpen: (path: string) => call<DocumentInfo>('document_open', { path }),
  documentImagesInfo: (id: number) => call<DocumentSize[]>('document_images_info', { id }),
  documentMediaInfo: (id: number) => call<DocumentMediaItem[]>('document_media_info', { id }),
  documentPreview: (id: number, index: number, settings: DocumentImageSettings) =>
    call<{ size: DocumentSize; url: string }>('document_preview', { id, index, settings }),
  documentExport: (ids: number[], settings: DocumentImageSettings, directory: string) =>
    call<{ count: number; directory: string | null; errors: string[]; cancelled: boolean }>('document_export', { ids, settings, directory }),
  documentCancelExport: () => call<void>('document_cancel_export'),
  documentClose: (ids: number[]) => call<void>('document_close', { ids }),
  documentReveal: (directory: string) => call<void>('document_reveal', { directory }),
  snapshot: () => call<Snapshot>('full_snapshot'),
  transport: () => call<TransportSnap>('transport'),
  cues: () => call<{
    revision: number; media_revision: number; cues: Cue[]; instances: CueInstance[]; clips: AudioClipDto[];
    folders?: FolderInfo[]; active_folder?: string;
    playing_song?: string | null; playhead?: number;
    osc_outputs?: OscOutputInfo[];
    midi_lanes?: MidiLaneInfo[];
    midi_captures?: MidiCaptureInfo[];
    midi_armed?: string[];
    midi_recording?: boolean;
  }>('cues'),
  play: () => call<void>('transport_play'),
  pause: () => call<void>('transport_pause'),
  stop: () => call<void>('transport_stop'),
  setAutoNext: (enabled: boolean) => call<void>('set_auto_next', { enabled }),
  setEndMusic: (enabled: boolean) => call<void>('set_end_music', { enabled }),
  seek: (frame: number) => call<void>('transport_seek', { frame }),
  nudge: (seconds: number) => call<void>('transport_nudge', { seconds }),
  setMode: (mode: 'safe' | 'live') => call<void>('set_output_mode', { mode }),
  addFolder: () => call<string>('add_folder'),
  addCue: (folderId?: string) => call<string>('add_cue', { folderId: folderId ?? null }),
  addCueAt: (frame: number, track: string) =>
    call<{ cue_id: string; instance_id: string }>('add_cue_at', { frame, track }),
  addInstance: (cueId: string, frame: number, track: string) =>
    call<string>('add_instance', { cueId, frame, track }),
  removeInstance: (id: string) => call<void>('remove_instance', { id }),
  moveInstance: (id: string, frame: number, track?: string) =>
    call<void>('move_instance', { id, frame, track: track ?? null }),
  setInstanceField: (id: string, field: string, value: unknown) =>
    call<void>('set_instance_field', { id, field, value }),
  selectFolder: (id: string) => call<void>('select_folder', { id }),
  removeFolder: (id: string) => call<void>('remove_folder', { id }),
  setFolderColor: (id: string, color: string) =>
    call<void>('set_folder_color', { id, color }),
  setFolderOffset: (id: string, timecode: string) => call<void>('set_folder_offset', { id, timecode }),
  renameFolder: (id: string, name: string) =>
    call<void>('rename_folder', { id, name }),
  addLane: (kind: 'video' | 'audio' | 'record') => call<string>('add_lane', { kind }),
  emptyLanes: (song: string) => call<[string,string][]>('empty_lanes', { song }),
  cleanEmptyLanes: (song: string, confirmed: [string,string][]) =>
    call<void>('clean_empty_lanes', { song, confirmed }),
  removeLane: (id: string) => call<void>('remove_lane', { id }),
  setLaneLocked: (id: string, locked: boolean) =>
    call<void>('set_lane_locked', { id, locked }),
  moveAudio: (id: string, frame: number, lane?: string) =>
    call<void>('move_audio', { id, frame, lane: lane ?? null }),
  copyCueToFolder: (cueId: string, target: string) =>
    call<string>('copy_cue_to_folder', { cueId, target }),
  cueLists: () => call<{ name: string; count: number; created_at: string }[]>('cue_lists'),
  saveCueList: (folderId: string, name: string) =>
    call<number>('save_cue_list', { folderId, name }),
  loadCueList: (name: string, folderId?: string) =>
    call<string[]>('load_cue_list', { name, folderId: folderId ?? null }),
  deleteCueList: (name: string) => call<void>('delete_cue_list', { name }),
  removeCue: (id: string) => call<void>('remove_cue', { id }),
  moveCueTo: (id: string, index: number) => call<void>('move_cue_to', { id, index }),
  /** Move several block appearances at once; lanes keep their relative spacing. */
  nudgeInstances: (ids: string[], dFrames: number, dLanes: number) =>
    call<number>('nudge_instances', { ids, dFrames, dLanes }),
  /** Recolour several blocks; null clears the override back to the cue's colour. */
  setInstancesColor: (ids: string[], color: string | null) =>
    call<number>('set_instances_color', { ids, color }),
  moveFolderTo: (id: string, index: number) => call<void>('move_folder_to', { id, index }),
  clipsCopy: (ids: string[]) => call<number>('clips_copy', { ids }),
  clipsPaste: (frame: number, track?: string, song?: string) =>
    call<string[]>('clips_paste', { frame, track, song }),
  clipsCut: (ids: string[]) => call<number>('clips_cut', { ids }),
  /** Set a clip start, gain or source trim. */
  setAudioField: (id: string, field: string, value: number) =>
    call<void>('set_audio_field', { id, field, value }),
  /**
   * Trim one edge. During a drag pass `commit: false` for intermediate frames and
   * a final `commit: true` on release, so the whole drag is one undo step.
   */
  trimAny: (id: string, edge: 'left' | 'right', frame: number, commit = true) =>
    call<void>('trim_any', { id, edge, frame, commit }),
  splitBlock: (id: string, frame: number) => call<string>('split_block', { id, frame }),
  cutAfter: (id: string, frame: number) => call<void>('cut_after', { id, frame }),
  clipsDuplicate: (ids: string[]) => call<string[]>('clips_duplicate', { ids }),
  clipsDelete: (ids: string[], audioOnly = false) => call<void>('clips_delete', audioOnly ? { ids, audioOnly } : { ids }),
  clipboardSize: () => call<number>('clipboard_size'),
  /** Send a cue immediately. Queued to the tick thread, which owns the sink. */
  sendCueNow: (cueId: string, instanceId?: string | null) =>
    call<void>('send_cue_now', { cueId, instanceId: instanceId ?? null }),
  // ---- OSC destinations ---------------------------------------------------
  addOscOutput: (name: string, host: string, port: number) =>
    call<string>('add_osc_output', { name, host, port }),
  setOscOutputField: (id: string, field: 'name' | 'host' | 'port' | 'enabled', value: unknown) =>
    call<void>('set_osc_output_field', { id, field, value }),
  removeOscOutput: (id: string) => call<void>('remove_osc_output', { id }),
  /** Send `/ping` and wait up to 300 ms for an answer. Silence is a result. */
  pingOscOutput: (id: string) => call<void>('ping_osc_output', { id }),

  // ---- MIDI input and capture --------------------------------------------
  midiPorts: () => call<string[]>('midi_ports'),
  midiDisarm: () => call<void>('midi_disarm'),
  setMidiRecord: (on: boolean) => call<void>('midi_record', { on }),
  midiStatus: () => call<MidiStatus>('midi_status'),
  /** Arm (or clear) OSC learning for one cue. Only one may be armed. */
  midiLearnArm: (cueId: string, on: boolean, oscOnly = false) =>
    call<void>('midi_learn_arm', { cueId, on, oscOnly }),
  midiLearnStatus: () => call<string | null>('midi_learn_status'),
  /** Learn window in milliseconds; clamped to 80–600 by the backend. */
  setLearnWindowMs: (ms: number) => call<void>('set_learn_window_ms', { ms }),

  // ---- Resolume composition file ------------------------------------------
  /** Clip names and durations read from Resolume's `.avc`. */
  resolumeMap: () => call<ResolumeMapDto>('resolume_map'),
  /** "Lấy từ Resolume": fill a cue's clip name and length from the file. */
  resolumeApplyClip: (cueId: string) =>
    call<void>('resolume_apply_clip', { cueId }),
  /** Merge true duplicate cues. Never touches a recorded cue. */

  // ---- monitor -----------------------------------------------------------
  monitorLog: (midi: boolean, osc: boolean, limit = 200) => call<{ lines: MonitorLine[]; midi_total: number; osc_total: number }>('monitor_log', { midi, osc, limit }),
  clearMonitor: () => call<void>('clear_monitor'),

  /** Toggle a song-level switch: `osc_in_enabled` or `auto_trigger`. */
  setFolderSwitch: (id: string, field: 'osc_in_enabled' | 'auto_trigger' | 'edit_locked', value: boolean) =>
    call<void>('set_folder_switch', { id, field, value }),
  setCueField: (id: string, field: string, value: unknown) =>
    call<void>('set_cue_field', { id, field, value }),
  library: () => call<MediaItem[]>('library'),
  importMedia: (path: string) => call<MediaItem>('import_media', { path }),
  relinkMedia: (mediaId: string, path: string) =>
    call<MediaItem>('relink_media', { mediaId, path }),
  removeMedia: (mediaId: string, mediaRevision: number, clipIds: string[]) =>
    call<void>('remove_media', { mediaId, mediaRevision, clipIds }),
  waveform: (mediaId: string, px: number) =>
    call<[number, number][] | null>('waveform', { mediaId, px }),
  placeAudio: (mediaId: string, track: string, startFrame: number) =>
    call<string>('place_audio', { mediaId, track, startFrame }),
  /** Start audio on `device` (by name); omit to keep the current choice. */
  audioStart: (device?: string | null) => call<boolean>('audio_start', { device: device ?? null }),
  /** Output devices the host reports, by name. */
  audioDevices: () => call<string[]>('audio_devices'),
  /** Pick the output device; applies immediately when audio is running. */
  audioSetDevice: (device: string | null) => call<void>('audio_set_device', { device }),
  /** Arm MIDI ports. `remember: false` keeps the document clean for auto-arm. */
  midiArm: (ports: string[], remember = true) => call<void>('midi_arm', { ports, remember }),
  previewPlay: (mediaId: string, speed?: number) =>
    call<void>('preview_play', { mediaId, speed: speed ?? 1 }),
  previewStop: () => call<void>('preview_stop'),
  previewSpeed: (speed: number) => call<boolean>('preview_speed', { speed }),
  oscStart: (host: string, port: number) => call<void>('osc_listen_start', { host, port }),
  oscStop: () => call<void>('osc_listen_stop'),
  oscStatus: () => call<OscStatus>('osc_listen_status'),
  oscLog: () => call<{ count: number; recent: OscInEvent[] }>('osc_in_log'),
  oscBindings: () => call<OscBinding[]>('osc_bindings'),
  oscBind: (address: string, action: string) => call<void>('osc_bind', { address, action }),
  oscUnbind: (address: string) => call<void>('osc_unbind', { address }),
  oscBindDefaults: () => call<void>('osc_bind_defaults'),
  remoteActions: () => call<RemoteAction[]>('remote_actions'),
  audioAddClip: (clipId: string) => call<void>('audio_add_clip', { clipId }),
  audioStop: () => call<void>('audio_stop'),
  audioLevel: () => call<AudioDiag>('audio_level'),
  projectStatus: () => call<ProjectStatus>('project_status'),
  newProject: (name: string, revision: string) => call<void>('new_project', { name, revision }),
  recoveryAvailable: () => call<boolean>('recovery_available'),
  recoverFromAutosave: () => call<void>('recover_from_autosave'),
  quitNow: () => call<void>('quit_now'),
  /** Music bus trim in dB; the mixer clamps to [−60, +6] and returns what it applied. */
  setMasterDb: (db: number) => call<number>('set_master_db', { db }),
  getMasterDb: () => call<number>('get_master_db'),
  ltcDevices: () => call<LtcDevice[]>('ltc_devices'),
  audioFollowInputs: () => call<AudioFollowInputs>('audio_follow_inputs'),
  audioFollowStart: (request: AudioFollowRequest) => call<AudioFollowStatus>('audio_follow_start', { request }),
  audioFollowStop: (source: AudioFollowSource) => call<void>('audio_follow_stop', { source }),
  audioFollowStatus: () => call<[AudioFollowStatus | null, AudioFollowStatus | null]>('audio_follow_status'),
  audioFollowApply: (source: AudioFollowSource, reading: AudioFollowReading) =>
    call<boolean>('audio_follow_apply', { source, epoch: reading.epoch, offsetMs: reading.offset_ms }),
  audioFollowSetAuto: (enabled: boolean) => call<void>('audio_follow_set_auto', { enabled }),
  audioFollowSetRange: (seconds: number) => call<void>('audio_follow_set_range', { seconds }),
  ltcStart: (device: string, chase?: boolean) =>
    call<{ device: string; sample_rate: number; channels: number }>('ltc_start', { device, chase }),
  ltcStop: () => call<void>('ltc_stop'),
  ltcSetChase: (enabled: boolean) => call<void>('ltc_set_chase', { enabled }),
  ltcSetDevice: (device: string) => call<void>('ltc_set_device', { device }),
  ltcConfig: () => call<{ device: string; chase: boolean; jump_threshold: number;
                          lock_threshold: number; max_slew: number }>('ltc_config'),
  ltcStatus: () => call<LtcStatus>('ltc_status'),
  diagnostics: () => call<Record<string, unknown>>('diagnostics'),
  canUndo: () => call<{ undo: boolean; redo: boolean; depth: number }>('can_undo'),
  undo: () => call<boolean>('undo'),
  mainSetPinned: (pinned: boolean) => call<void>('main_set_pinned', { pinned }),
  miniToggle: (show?: boolean) => call<boolean>('mini_toggle', { show }),
  miniSetPinned: (pinned: boolean) => call<void>('mini_set_pinned', { pinned }),
  /** Open (or hide) the separate OSC/MIDI monitor window. */
  monitorToggle: (show?: boolean) => call<boolean>('monitor_toggle', { show }),
  monitorSetPinned: (pinned: boolean) => call<void>('monitor_set_pinned', { pinned }),
  redo: () => call<boolean>('redo'),
  setRate: (num: number, den: number, dropFrame: boolean) =>
    call<void>('set_rate', { num, den, dropFrame }),
  availableRates: () => call<RateOption[]>('available_rates'),
  // test-only: open the pointer probe window
  // test-only: open by path, bypassing the native panel
  save: (path: string, requestId?: string) => call<void>('save_project', { path, requestId }),
  cancelSaveAs: (requestId: string) => call<void>('cancel_save_as', { requestId }),
  /** Move the open project file to the Trash. Returns the file name. */
  deleteProjectFile: (revision: string) => call<string>('delete_project_file', { revision }),
  /** Save (if dirty) and quit the app. */
  saveAndQuit: (path?: string) => call<void>('save_and_quit', { path }),
  // Convert nhạc. Every call is independent of the show: no project, mixer or
  // timeline state is touched.
  ffmpegStatus: () => call<FfmpegStatus>('ffmpeg_status'),
  /** `recursive: false` adds only the top-level files of a folder. */
  convertProbe: (paths: string[], recursive = true) =>
    call<ConvertFile[]>('convert_probe', { paths, recursive }),
  convertSnapshot: () => call<ConvertSnapshot | null>('convert_snapshot'),
  convertFiles: () => call<ConvertFile[]>('convert_files'),
  convertClear: (ids: string[]) => call<void>('convert_clear', { ids }),
  convertStart: (options: ConvertOptions, fileIds: string[]) =>
    call<number>('convert_start', { options, fileIds }),
  convertPause: () => call<void>('convert_pause'),
  convertResume: () => call<void>('convert_resume'),
  convertCancel: () => call<void>('convert_cancel'),
  load: (path: string, revision: string) => call<SmpteAnchor[]>('load_project', { path, revision }),
};

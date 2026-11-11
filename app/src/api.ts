// Typed bridge to the Rust core. Every call degrades gracefully when running in
// a plain browser (no Tauri), so the UI can be developed and tested headlessly.

export type CueMode = 'trigger' | 'hold' | 'float';

export interface Cue {
  id: string; name: string; mode: CueMode;
  osc_address: string; args: OscArgValue[];
  enabled: boolean; duration_frames: number; trigger_frame: number; color: string;
  /** True once placed on the timeline; false for a cue that lives only in a bài. */
  placed?: boolean;
  folder_id?: string | null;
}

export interface MediaItem {
  id: string; name: string; duration_secs: number; sample_rate: number;
}

export interface AudioDiag {
  peak: number; blocks: number; stale: number;
  voices: number; resyncs: number; device: string;
}

export interface OscStatus {
  state: 'off' | 'stopped' | 'starting' | 'listening' | 'failed';
  bind?: string | null;
  received?: number;
  dropped?: number;
  decode_errors?: number;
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
}

export interface LtcDevice { name: string; channels: number; sample_rate: number; }

export interface LtcStatus {
  running: boolean; chase: boolean; device?: string; sample_rate?: number;
  channels?: number; timecode?: string | null; frames: number; rejected: number;
  live: boolean; peak: number; chase_state: string;
}

export interface ProjectStatus {
  package: string | null;
  dirty: boolean;
  name: string;
  cue_count: number;
  media_count: number;
  rate: string;
  drop_frame: boolean;
}

export interface Snapshot {
  frame: number; state: 'stopped' | 'playing' | 'paused';
  epoch: number; timecode: string; rate: string;
  forwarded: number; dropped_safe: number; held: number;
  transport_mode: 'safe' | 'live';
  cues: Cue[]; active_folder: string; folders: {
    id: string; name: string; cue_count: number;
    color?: string; offset_frames?: number; children?: string[];
  }[];
}

const isTauri = typeof (window as any).__TAURI_INTERNALS__ !== 'undefined';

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
      duration_frames: 90, trigger_frame: i * 45, color: '#46f0b0',
    });
  }
  return {
    frame: 0, state: 'stopped', epoch: 0, timecode: '00:00:00:00', rate: '30',
    forwarded: 0, dropped_safe: 0, held: 0, transport_mode: 'safe',
    cues, active_folder: 'main',
    folders: [{ id: 'main', name: 'Bài 1', cue_count: cues.length,
                  color: '#ff963a', offset_frames: 0,
                  children: cues.map((c) => c.id) }],
  };
}

export const api = {
  isTauri,
  snapshot: () => call<Snapshot>('full_snapshot'),
  transport: () => call<TransportSnap>('transport'),
  cues: () => call<{
    revision: number; cues: Cue[];
    folders?: Snapshot['folders']; active_folder?: string;
  }>('cues'),
  play: () => call<void>('transport_play'),
  pause: () => call<void>('transport_pause'),
  stop: () => call<void>('transport_stop'),
  seek: (frame: number) => call<void>('transport_seek', { frame }),
  nudge: (seconds: number) => call<void>('transport_nudge', { seconds }),
  setMode: (mode: 'safe' | 'live') => call<void>('set_output_mode', { mode }),
  addFolder: () => call<string>('add_folder'),
  addCue: (frame: number, folderId?: string) =>
    call<string>('add_cue', { frame, folderId: folderId ?? null }),
  removeCue: (id: string) => call<void>('remove_cue', { id }),
  trimClip: (id: string, edge: 'left' | 'right', frame: number) =>
    call<void>('trim_clip', { id, edge, frame }),
  clipsCopy: (ids: string[]) => call<number>('clips_copy', { ids }),
  clipsPaste: (frame: number) => call<string[]>('clips_paste', { frame }),
  clipsCut: (ids: string[]) => call<number>('clips_cut', { ids }),
  clipsDuplicate: (ids: string[]) => call<string[]>('clips_duplicate', { ids }),
  clipsDelete: (ids: string[]) => call<void>('clips_delete', { ids }),
  clipboardSize: () => call<number>('clipboard_size'),
  debugClipboard: () => call<{ count: number; anchor: number; ids: string[] }>('debug_clipboard'),
  moveCueToFrame: (id: string, frame: number) => call<void>('move_cue_to_frame', { id, frame }),
  setCueField: (id: string, field: string, value: unknown) =>
    call<void>('set_cue_field', { id, field, value }),
  library: () => call<MediaItem[]>('library'),
  importMedia: (path: string) => call<MediaItem>('import_media', { path }),
  waveform: (mediaId: string, px: number) => call<[number, number][]>('waveform', { mediaId, px }),
  placeAudio: (mediaId: string, track: string, startFrame: number) =>
    call<string>('place_audio', { mediaId, track, startFrame }),
  audioStart: () => call<boolean>('audio_start'),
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
  newProject: (name: string) => call<void>('new_project', { name }),
  autosaveNow: () => call<string | null>('autosave_now'),
  recoveryAvailable: () => call<boolean>('recovery_available'),
  recoverFromAutosave: () => call<void>('recover_from_autosave'),
  quitNow: () => call<void>('quit_now'),
  ltcDevices: () => call<LtcDevice[]>('ltc_devices'),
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
  miniToggle: (show?: boolean) => call<boolean>('mini_toggle', { show }),
  miniSetPinned: (pinned: boolean) => call<void>('mini_set_pinned', { pinned }),
  redo: () => call<boolean>('redo'),
  setRate: (num: number, den: number, dropFrame: boolean) =>
    call<void>('set_rate', { num, den, dropFrame }),
  availableRates: () => call<RateOption[]>('available_rates'),
  // test-only: open the pointer probe window
  debugPointerProbe: () => call<void>('debug_pointer_probe'),
  // test-only: open by path, bypassing the native panel
  debugSaveProject: (path: string) =>
    call<{ clips: number; cues: number }>('debug_save_project', { path }),
  debugOpenProject: (path: string) =>
    call<{ clips: number; cues: number; media: number }>('debug_open_project', { path }),
  save: (path: string) => call<void>('save_project', { path }),
  load: (path: string) => call<void>('load_project', { path }),
};

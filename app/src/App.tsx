import { ipcListeners } from './ipcListeners';
import Modal, { modalIsOpen } from './Modal';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api, makeMock, type AudioDiag, type Cue, type CueInstance, type LtcStatus, type MidiModeLearnStatus, type Snapshot } from './api';
import { formatTimecode, applyNudge, PLAYHEAD_STEPS } from './timecode';
import { viewedFrame } from './uiFormat';
import { shouldSuppressSelection } from './dragPayload';
import Timeline from './Timeline';
import SidePanel, { type SideTab } from './SidePanel';
import LtcPanel from './LtcPanel';
import LeftColumn, { type LeftView } from './LeftColumn';
import Inspector from './Inspector';
import ConvertPanel from './ConvertPanel';
import DocumentImagesPanel from './DocumentImagesPanel';
import CueListDrawer from './CueListDrawer';
import BpmPanel from './BpmPanel';
import MenuBar, { type ToolPanel } from './MenuBar';
import MidiRecBar from './MidiRecBar';
import AudioFollowControls from './AudioFollowControls';
import { useSidebarWidths, SIDEBAR_DEFAULT } from './useSidebarWidths';
import { readSideTab } from './sideTabs';
import { oscPrefs } from './oscPrefs';

// Fallback only: the authoritative rate comes from the core snapshot.
const DEFAULT_FPS = 30;

export default function App() {
  const [snap, setSnap] = useState<Snapshot>(() => makeMock());
  /** Selected cue *definitions* and instances share one set: an id is unique. */
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [status, setStatus] = useState<string>(api.isTauri ? 'core connected' : 'browser mock (no core)');
  const [level, setLevel] = useState(0);
  const [audioDiag, setAudioDiag] = useState<AudioDiag | null>(null);
  /**
   * Output device the operator picked, remembered per machine.
   *
   * It is a workspace preference, not document data: the show travels between
   * laptops, the soundcard does not. An empty string means "system default".
   */
  const [audioDevice, setAudioDeviceState] = useState(() => {
    try { return localStorage.getItem('audio.device') ?? ''; } catch { return ''; }
  });
  const [audioDeviceBusy, setAudioDeviceBusy] = useState(false);
  const [audioDeviceError, setAudioDeviceError] = useState<string | null>(null);
  const outputChanging = useRef(false);
  const outputRevision = useRef(0);
  const initialAudioDevice = useRef(audioDevice);
  const setAudioDevice = useCallback(async (name: string) => {
    if (outputChanging.current) return;
    outputChanging.current = true;
    outputRevision.current += 1;
    setAudioDeviceState(name);
    setAudioDeviceBusy(true);
    setAudioDeviceError(null);
    try { localStorage.setItem('audio.device', name); } catch { /* private mode */ }
    try {
      if (api.isTauri) await api.audioSetDevice(name || null);
    } catch (error) {
      setAudioDeviceError(String(error));
    } finally {
      setAudioDiag(null);
      outputChanging.current = false;
      setAudioDeviceBusy(false);
    }
  }, []);
  useEffect(() => {
    if (initialAudioDevice.current) void setAudioDevice(initialAudioDevice.current);
  }, [setAudioDevice]);
  const audioOutput = {
    device: audioDevice, busy: audioDeviceBusy, revision: outputRevision.current,
    error: audioDeviceBusy ? null : audioDeviceError ?? audioDiag?.health_error ?? null,
    previewId: audioDeviceBusy ? null : audioDiag?.preview_media_id ?? null,
    onDevice: setAudioDevice,
    onReady: (revision: number) => {
      if (revision === outputRevision.current) setAudioDeviceError(null);
    },
  };
  /** The OSC listener is part of the app running, not a mode to enter. */
  useEffect(() => {
    if (!api.isTauri || oscPrefs.autoOff()) return;
    void api.oscStart('0.0.0.0', oscPrefs.port())
      // The card shows state, but a refused bind has no listener to report it,
      // so the reason goes to the status line.
      .catch((e) => setStatus(`OSC: ${e}`));
  }, []);
  const [clipboardCount, setClipboardCount] = useState(0);
  const [leftView, setLeftView] = useState<LeftView>('bai');
  const [cueListsOpen, setCueListsOpen] = useState(false);
  const [toolPanel, setToolPanel] = useState<ToolPanel>(null);
  const [ltc, setLtc] = useState<LtcStatus | null>(null);
  const [ltcBusy, setLtcBusy] = useState(false);
  const ltcBusyRef = useRef(false);
  const ltcRequest = useRef(0);
  const [ltcError, setLtcError] = useState('');
  const followingLtc = !!(ltc?.running && ltc?.chase);

  useEffect(() => {
    if (!api.isTauri) return;
    let alive = true;
    let reading = false;
    const poll = async () => {
      if (reading || ltcBusyRef.current) return;
      reading = true;
      const request = ltcRequest.current;
      try {
        const status = await api.ltcStatus();
        if (alive && request === ltcRequest.current) setLtc(status);
      } catch { /* core may be restarting */ }
      finally { reading = false; }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 220);
    return () => { alive = false; window.clearInterval(timer); };
  }, []);

  const toggleLtc = async (device?: string) => {
    if (!api.isTauri || ltcBusyRef.current) return;
    ltcBusyRef.current = true;
    ltcRequest.current += 1;
    setLtcBusy(true);
    setLtcError('');
    try {
      if (followingLtc) {
        await api.ltcStop();
        setStatus('LTC tắt');
      } else {
        let input = device || (await api.ltcConfig()).device;
        if (!input) {
          const devices = await api.ltcDevices();
          if (devices.length !== 1) { setToolPanel('ltc'); return; }
          input = devices[0].name;
        }
        if (device) await api.ltcSetDevice(device);
        await api.ltcStart(input, true);
        setStatus('Đã bật chạy theo LTC');
        if (device) setToolPanel((panel) => panel === 'ltc' ? null : panel);
      }
      setLtc(await api.ltcStatus());
    } catch (failure) {
      const message = String(failure);
      setLtcError(message);
      setStatus(`LTC: ${message}`);
      if (!followingLtc) setToolPanel('ltc');
    } finally {
      ltcBusyRef.current = false;
      setLtcBusy(false);
    }
  };
  const documentQuitGuard = useRef<(() => Promise<boolean>) | null>(null);
  // Timeline view settings live here so the toolbar and the canvas agree on them.
  const [pxPerFrame, setPxPerFrame] = useState(4);
  const [followTimeline, setFollowTimeline] = useState(false);
  // Lane height persists: it is the operator's viewing preference, not document
  // data, and a reset to 25px on every launch made the timeline look broken.
  const [rowHeight, setRowHeight] = useState(() => {
    const v = Number(localStorage.getItem('hs.rowHeight'));
    return Number.isFinite(v) && v >= 20 && v <= 120 ? v : 45;
  });
  useEffect(() => { localStorage.setItem('hs.rowHeight', String(rowHeight)); }, [rowHeight]);
  /** Music bus trim as a percentage of unity; the core stores dB. */
  const [masterPct, setMasterPct] = useState(100);
  const masterRaf = useRef<number | null>(null);
  /** Armed timeline tool, shared by the toolbar and the timeline itself. */
  const [tool, setTool] = useState<'select' | 'cut' | 'split'>('select');
  const { widths: sidebar, beginResize, reset: resetSidebar } = useSidebarWidths();
  /**
   * Which right-side tab is showing, and whether the sidebar is hidden.
   *
   * Persisted because both are workspace preferences: an operator who hid the
   * sidebar to work on the timeline should not find it back after a reload, and
   * one who lives in the MIDI tab should not be returned to OSC every time.
   */
  const [sideTab, setSideTab] = useState<SideTab>(
    () => readSideTab(localStorage.getItem('side.tab')));
  const [sideHidden, setSideHidden] = useState(() => localStorage.getItem('side.hidden') === '1');
  useEffect(() => { localStorage.setItem('side.tab', sideTab); }, [sideTab]);
  useEffect(() => { localStorage.setItem('side.hidden', sideHidden ? '1' : '0'); }, [sideHidden]);
  /** Live MIDI input status, polled while the bar is visible. */
  const [midiLive, setMidiLive] = useState<{
    ports: string[];
    recording: boolean;
    modeLearn: MidiModeLearnStatus | null;
  }>({ ports: [], recording: false, modeLearn: null });
  const fps = useMemo(() => {
    const n = Number(snap.rate);
    return Number.isFinite(n) && n > 0 ? n : DEFAULT_FPS;
  }, [snap.rate]);
  useEffect(() => {
    if (!api.isTauri) return;
    let alive = true;
    const tick = () => {
      void api.midiStatus()
        .then((st) => {
          if (!alive) return;
          setMidiLive({
            ports: st?.ports ?? [],
            recording: !!st?.recording,
            modeLearn: st?.mode_learn ?? null,
          });
        })
        .catch(() => { /* the core may be restarting */ });
    };
    tick();
    const id = window.setInterval(tick, 1000);
    return () => { alive = false; window.clearInterval(id); };
  }, []);
  const snapRef = useRef(snap);
  const cueRev = useRef(-1);
  const fpsRef = useRef(fps);
  const mediaRevision = snap.media_revision ?? 0;
  const [peakCache, setPeakCache] = useState<{
    revision: number; values: Record<string, [number, number][]>;
  }>({ revision: 0, values: {} });
  const peakRequests = useRef({ revision: 0, pending: new Set<string>() });
  const peaks = peakCache.revision === mediaRevision ? peakCache.values : undefined;
  snapRef.current = snap;

  /**
   * The frame the timeline displays.
   *
   * `snap.frame` is the show clock. When the operator views a song that is not
   * playing, that clock belongs to the other song, so using it would make the
   * viewed playhead drift while the show runs and make a seek look like it moved
   * the show. The viewed song therefore shows its own remembered position.
   */
  const viewFrame = viewedFrame(snap.frame, snap.active_folder, snap.playing_song, snap.playhead);

  fpsRef.current = fps;

  const instances = snap.instances ?? [];
  const clips = snap.clips ?? [];
  const playingSong = snap.playing_song ?? null;
  const activeSong = snap.active_folder;
  const songLocked = !!snap.folders.find(f => f.id === activeSong)?.edit_locked;
  useEffect(() => { setSelected(new Set()); }, [snap.advance_count]);

  // Poll the core. Deliberately NOT the clock: the core owns time, this only reads it.
  useEffect(() => {
    let alive = true;
    const pull = async () => {
      if (!api.isTauri) {
        setSnap((s) => s.state === 'playing'
          ? { ...s, frame: s.frame + 1, timecode: formatTimecode(s.frame + 1, fps) }
          : s);
        return;
      }
      try {
        const t = await api.transport();
        if (!alive) return;
        setSnap((prev) => ({ ...prev, ...t }));
        if (t.revision !== cueRev.current) {
          const c = await api.cues();
          if (!alive || c.revision < cueRev.current) return;
          cueRev.current = c.revision;
          setSnap((prev) => ({
            ...prev, cues: c.cues, instances: c.instances, clips: c.clips,
            media_revision: c.media_revision,
            folders: c.folders ?? prev.folders,
            active_folder: c.active_folder ?? prev.active_folder,
            playing_song: c.playing_song ?? prev.playing_song,
            playhead: c.playhead ?? prev.playhead,
          }));
        }
      } catch (e) { if (alive) setStatus(String(e)); }
    };
    if (api.isTauri) {
      api.snapshot().then((s) => {
        if (!alive) return;
        setSnap((prev) => ({
          ...prev,
          active_folder: s.active_folder,
          folders: s.folders,
          instances: s.instances,
          clips: s.clips,
          playing_song: s.playing_song,
          cues: prev.cues.length ? prev.cues : s.cues,
          osc_outputs: s.osc_outputs ?? prev.osc_outputs,
          midi_lanes: s.midi_lanes ?? prev.midi_lanes,
          midi_captures: s.midi_captures ?? prev.midi_captures,
        }));
      }).catch((e) => setStatus(`startup snapshot failed: ${e}`));
    }
    // Read the bus trim once: the mixer owns it, and reopening the window must not
    // show a stale 0 dB while the music plays at last night's level.
    api.getMasterDb()
      .then((db) => { if (alive) setMasterPct(db <= -60 ? 0 : Math.round(100 * 10 ** (db / 20))); })
      .catch(() => {});

    const id = setInterval(pull, 33);
    pull();
    return () => { alive = false; clearInterval(id); };
  }, []);

  const refreshCues = useCallback(async () => {
    if (!api.isTauri) return;
    try {
      const c = await api.cues();
      if (c.revision < cueRev.current) return;
      cueRev.current = c.revision;
      setSnap((prev) => ({
        ...prev, cues: c.cues, instances: c.instances, clips: c.clips,
        media_revision: c.media_revision,
        folders: c.folders ?? prev.folders,
        active_folder: c.active_folder ?? prev.active_folder,
        playing_song: c.playing_song ?? prev.playing_song,
        playhead: c.playhead ?? prev.playhead,
        osc_outputs: c.osc_outputs ?? prev.osc_outputs,
      }));
    } catch { /* transport poll will retry */ }
  }, []);

  const act = useCallback(async (fn: () => Promise<unknown>, label: string) => {
    try { await fn(); setStatus(label); await refreshCues(); }
    catch (e) { setStatus(`${label} failed: ${e}`); }
  }, [refreshCues]);

  // The timeline only ever shows the song being edited, never the one playing.
  const songInstances = useMemo(
    () => instances.filter((i) => i.folder_id === activeSong),
    [instances, activeSong]);
  /** Lanes of the song being edited, in display order. */
  const activeLanes = useMemo(() => {
    const f = snap.folders.find((x) => x.id === activeSong);
    return f?.edit_locked ? (f.tracks ?? []).map(l => ({...l, locked:true})) : f?.tracks ?? [];
  }, [snap.folders, activeSong]);

  const songClips = useMemo(
    () => clips.filter((c) => (c.folder_id ?? activeSong) === activeSong),
    [clips, activeSong]);
  const songCues = useMemo(() => {
    const f = snap.folders.find((x) => x.id === activeSong);
    const ids = new Set(f?.children ?? []);
    return snap.cues.filter((c) => ids.has(c.id) || c.folder_id === activeSong);
  }, [snap.cues, snap.folders, activeSong]);

  /**
   * Music bus trim, in percent of unity.
   *
   * The operator reads a percentage but the mixer works in dB, so the conversion is
   * here and the core stores dB. Written straight to the mixer: the value has to
   * take effect while the show runs, and it is not part of the document, so it must
   * not create an undo step.
   */
  /** Slider value painted immediately; the command is coalesced to one a frame. */
  const masterSend = useRef<number | null>(null);
  const setMasterPctPct = (pct: number) => {
    const clamped = Math.max(0, Math.min(110, Math.round(pct)));
    setMasterPct(clamped);
    if (!api.isTauri) return;
    masterSend.current = clamped;
    if (masterSend.current !== null && masterRaf.current !== null) return;
    // One command per animation frame. The mixer cell is atomic now, but flooding
    // it with a command per pointermove still starved the IPC thread.
    masterRaf.current = window.requestAnimationFrame(() => {
      masterRaf.current = null;
      const v = masterSend.current;
      masterSend.current = null;
      if (v === null) return;
      const db = v === 0 ? -60 : 20 * Math.log10(v / 100);
      void api.setMasterDb(db).catch(() => { /* the mixer clamps */ });
    });
  };

  const play = () => act(async () => {
    if (followingLtc || ltcBusyRef.current) return;
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'playing' })); return; }
    try { await api.audioStart(audioDevice || null); } catch (e) { setStatus(`audio unavailable: ${e}`); }
    await api.play();
  }, 'play');

  const pause = () => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'paused' })); return; }
    await api.pause();
  }, 'pause');

  const stop = () => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, state: 'stopped', frame: 0, playhead: 0, timecode: '00:00:00:00' })); return; }
    await api.stop();
  }, 'stop');

  const seek = (frame: number) => act(async () => {
    if (!api.isTauri) {
      setSnap((s) => s.playing_song && s.playing_song !== s.active_folder
        ? { ...s, playhead: frame }
        : { ...s, frame, playhead: frame, timecode: formatTimecode(frame, fps) });
      return;
    }
    await api.seek(frame);
  }, 'seek');

  const nudge = async (secs: number) => {
    if (!api.isTauri) {
      setSnap((s) => {
        const frame = applyNudge(viewedFrame(s.frame, s.active_folder, s.playing_song, s.playhead), secs, fpsRef.current);
        return s.playing_song && s.playing_song !== s.active_folder
          ? { ...s, playhead: frame }
          : { ...s, frame, playhead: frame, timecode: formatTimecode(frame, fpsRef.current) };
      });
      return;
    }
    // Moving the clock is not a document edit. The transport poll reads the new position.
    try { await api.nudge(secs); }
    catch (e) { setStatus(`nudge failed: ${e}`); }
  };

  const setMode = () => act(async () => {
    const next = snap.transport_mode === 'safe' ? 'live' : 'safe';
    if (!api.isTauri) { setSnap((s) => ({ ...s, transport_mode: next, auto_next: next === 'live' && s.auto_next })); return; }
    await api.setMode(next);
  }, `mode ${snap.transport_mode === 'safe' ? 'live' : 'safe'}`);

  /** Place an audio file on the timeline of the song being edited. */
  /**
   * Put a Music-library file on the audio lane.
   *
   * The caller passes a drop position or the viewed song's playhead for "+A1". `track` is the A lane under the drop; defaulting to a1 must not make
   * every added audio lane ignore the pointer. The file itself is never copied —
   * only a new appearance is created, so the same media can appear any number of
   * times across songs.
   */
  const placeAudio = useCallback(async (mediaId: string, atFrame: number, track = 'a1') => {
    try {
      if (!api.isTauri) { setStatus('placed audio (mock)'); return; }
      const frame = Math.max(0, Math.round(atFrame));
      const clipId = await api.placeAudio(mediaId, track, frame);
      try { await api.audioAddClip(clipId); } catch { /* audio not started yet */ }
      setStatus(`đặt nhạc tại ${formatTimecode(frame, fpsRef.current)} trên ${track}`);
      await refreshCues();
    } catch (e) { setStatus(`place failed: ${e}`); }
  }, [refreshCues]);

  useEffect(() => {
    if (!api.isTauri) return;
    if (peakRequests.current.revision !== mediaRevision) {
      peakRequests.current = { revision: mediaRevision, pending: new Set() };
    }
    const requests = peakRequests.current;
    for (const clip of songClips) {
      const id = clip.media_id;
      if (!id || peaks?.[id] !== undefined || requests.pending.has(id)) continue;
      requests.pending.add(id);
      api.waveform(id, 4096).then((data) => {
        // [] is a completed empty waveform. null is an invalidated request.
        if (data === null || peakRequests.current !== requests) return;
        setPeakCache((prior) => ({
          revision: mediaRevision,
          values: { ...(prior.revision === mediaRevision ? prior.values : {}), [id]: data },
        }));
      }).catch(() => { /* retry when the media or visible clips change */ })
        .finally(() => requests.pending.delete(id));
    }
  }, [songClips, mediaRevision, peaks]);

  useEffect(() => {
    let alive = true;
    let reading = false;
    const id = setInterval(async () => {
      if (!api.isTauri) { setLevel((l) => Math.max(0, l * 0.8)); return; }
      if (reading || outputChanging.current) return;
      reading = true;
      const revision = outputRevision.current;
      try {
        const d = await api.audioLevel();
        if (!alive || revision !== outputRevision.current) return;
        setLevel(d.peak);
        setAudioDiag(d);
      } catch { /* no device yet */ } finally { reading = false; }
    }, 100);
    return () => { alive = false; clearInterval(id); };
  }, []);

  // --- editing operations ---------------------------------------------------
  const doCopy = async (ids = [...selected]) => {
    if (!api.isTauri || ids.length === 0) return;
    try {
      const n = await api.clipsCopy(ids);
      setClipboardCount(await api.clipboardSize());
      setStatus(`Đã sao chép ${n}`);
    } catch (e) { setStatus(`Sao chép thất bại · ${e}`); }
  };
  const doCut = async (ids = [...selected]) => {
    if (!api.isTauri || ids.length === 0) return;
    try {
      const n = await api.clipsCut(ids);
      setClipboardCount(await api.clipboardSize());
      setStatus(`Đã cắt ${n}`);
      setSelected(new Set());
      await refreshCues();
    } catch (e) { setStatus(`Cắt thất bại · ${e}`); }
  };
  const doPaste = async (target?: { frame: number; track: string; song: string }) => {
    if (!api.isTauri) return;
    try {
      const snap = snapRef.current;
      const at = target?.frame ?? viewedFrame(snap.frame, snap.active_folder, snap.playing_song, snap.playhead);
      const ids = await api.clipsPaste(at, target?.track, target?.song);
      setStatus(`Đã dán ${ids.length}`);
      setSelected(new Set(ids));
      await refreshCues();
    } catch (e) { setStatus(`Dán thất bại · ${e}`); }
  };
  const doDuplicate = async (ids = [...selected]) => {
    if (!api.isTauri || ids.length === 0) return;
    try {
      const copies = await api.clipsDuplicate(ids);
      setStatus(`Đã nhân bản ${copies.length}`);
      setSelected(new Set(copies));
      await refreshCues();
    } catch (e) { setStatus(`Nhân bản thất bại · ${e}`); }
  };
  const deleteSelection = async (ids = [...selected], musicOnly = false) => {
    if (!api.isTauri || ids.length === 0) return;
    try {
      const audioIds = new Set(snapRef.current.clips.filter(c => c.media_id).map(c => c.id));
      const music = ids.filter(id => audioIds.has(id));
      if (musicOnly && music.length !== ids.length) throw new Error('Danh sách nhạc đã thay đổi.');
      if (music.length) {
        await api.clipsDelete(music, true);
        setStatus(`Đã gỡ ${music.length} clip nhạc, giữ nguyên timecode`);
      } else {
        await api.clipsDelete(ids);
        setStatus(`Đã xóa ${ids.length}`);
      }
      setSelected(new Set());
      await refreshCues();
    } catch (e) { setStatus(`Xóa thất bại · ${e}`); }
  };

  /** "+ Cue": definition only. It never lands on a timeline by itself. */
  const addCue = (folderId?: string) => act(async () => {
    if (!api.isTauri) return;
    const id = await api.addCue(folderId ?? activeSong);
    setSelected(new Set([id]));
  }, 'add cue');

  const addFolder = () => act(async () => {
    if (!api.isTauri) return;
    // A new song is a new context: a selection that pointed into the previous
    // song must not survive into an empty timeline.
    setSelected(new Set());
    await api.addFolder();
  }, 'thêm bài');

  const selectSong = (id: string) => act(async () => {
    if (!api.isTauri) { setSnap((s) => ({ ...s, active_folder: id })); setSelected(new Set()); return; }
    setSelected(new Set());
    await api.selectFolder(id);
  }, 'chọn bài');

  const setSongColor = (id: string, color: string) => act(async () => {
    if (!api.isTauri) {
      setSnap((s) => ({ ...s, folders: s.folders.map((f) => (f.id === id ? { ...f, color } : f)) }));
      return;
    }
    await api.setFolderColor(id, color);
  }, 'màu bài');

  const setSongOffset = async (id: string, timecode: string, frames: number) => {
    if (!api.isTauri) {
      setSnap((s) => ({ ...s, folders: s.folders.map((f) => (f.id === id ? { ...f, offset_frames: frames } : f)) }));
      return;
    }
    await api.setFolderOffset(id, timecode);
    await refreshCues();
    setStatus('đã đổi OFFSET bài');
  };

  /**
   * Delete a song, after confirmation.
   *
   * The dialog says what goes with it (cues and appearances) and whether that song
   * is the one being played, because deleting what the audience is hearing should
   * never happen on a stray click. The shared music library is not listed as lost
   * because it survives. Undo can bring the whole thing back.
   */
  const [musicRemoval, setMusicRemoval] = useState<{ id: string; name: string; ids: string[] } | null>(null);
  const deleteSong = (id: string) => {
    const current = snapRef.current;
    const ids = current.clips.filter(c => c.media_id && (c.folder_id ?? current.active_folder) === id).map(c => c.id);
    if (ids.length) {
      setMusicRemoval({ id, name: current.folders.find(f => f.id === id)?.name ?? id, ids });
      return;
    }
    deleteWholeSong(id);
  };

  const deleteWholeSong = (id: string) => {
    if (!api.isTauri) return;
    const folders = snapRef.current.folders;
    if (folders.length <= 1) { setStatus('phải giữ ít nhất một bài'); return; }
    const song = folders.find((f) => f.id === id);
    const cues = snapRef.current.cues.filter((c) => c.folder_id === id).length;
    const insts = (snapRef.current.instances ?? []).filter((i) => i.folder_id === id).length;
    const playing = snapRef.current.playing_song === id;
    const lines = [
      `Xoá "${song?.name ?? id}"?`,
      '',
      `• ${cues} cue và ${insts} lần xuất hiện trên timeline sẽ bị xoá`,
      '• Nhạc trong thư viện dùng chung vẫn được giữ',
    ];
    if (playing) lines.push('• Bài này ĐANG PHÁT — sẽ dừng trước khi xoá');
    lines.push('', 'Có thể hoàn tác bằng Undo.');
    if (!window.confirm(lines.join('\n'))) { setStatus('đã huỷ xoá bài'); return; }
    void act(async () => { await api.removeFolder(id); }, 'xoá bài');
  };

  /** Rename a song. Duplicate names are allowed; the id is the identity. */
  const renameSong = (id: string, name: string) => act(async () => {
    if (!api.isTauri) {
      setSnap((s2) => ({ ...s2, folders: s2.folders.map((f) => (f.id === id ? { ...f, name } : f)) }));
      return;
    }
    await api.renameFolder(id, name);
  }, 'đổi tên bài');

  /**
   * Reorder the cue list of a Bài. The cue knows its folder, so the id is enough;
   * this changes reading order only, never a position on any timeline.
   */
  const reorderCue = (_folderId: string, cueId: string, index: number) => act(async () => {
    if (!api.isTauri) return;
    await api.moveCueTo(cueId, index);
  }, 'đổi thứ tự cue');

  /** Reorder the Bài list itself. */
  const reorderFolder = (id: string, index: number) => act(async () => {
    if (!api.isTauri) return;
    await api.moveFolderTo(id, index);
  }, 'đổi thứ tự bài');

  const addLane = (kind: 'video' | 'audio' | 'record') => act(async () => {
    if (!api.isTauri) return;
    await api.addLane(kind);
  }, `thêm line ${kind}`);

  const [cleanup,setCleanup] = useState<{
    song:string; name:string; lanes:[string,string][]; error?:string;
  } | null>(null);
  const [cleaning,setCleaning] = useState(false);
  const previewCleanup = async () => {
    setCleaning(true);
    const name = snap.folders.find(f=>f.id===activeSong)?.name ?? activeSong;
    try {
      const lanes = await api.emptyLanes(activeSong);
      setCleanup({ song:activeSong, name, lanes });
    } catch (e) { setStatus(String(e)); }
    finally { setCleaning(false); }
  };
  const confirmCleanup = async () => {
    if (!cleanup || cleaning || cleanup.song !== activeSong || !cleanup.lanes.length) return;
    setCleaning(true);
    try {
      await api.cleanEmptyLanes(cleanup.song,cleanup.lanes);
      setCleanup(null);
      await refreshCues();
      setStatus(`Đã xóa ${cleanup.lanes.length} lane trống`);
    } catch (e) { setCleanup({...cleanup,error:String(e)}); }
    finally { setCleaning(false); }
  };

  const removeLane = (id: string) => act(async () => {
    if (!api.isTauri) return;
    // Deleting a populated lane also deletes its appearances. Confirm first so a
    // single mis-click in the gutter cannot destroy the timeline contents.
    const items = songInstances.filter((i) => i.track === id).length
      + songClips.filter((c) => c.track === id).length;
    if (items > 0) {
      const lane = activeLanes.find((l) => l.id === id);
      const { confirm } = await import('@tauri-apps/plugin-dialog');
      const ok = await confirm(
        `Line ${lane?.name ?? id} đang có ${items} item. Xoá cả line và nội dung?`,
        { title: 'Xoá line', kind: 'warning' },
      );
      if (!ok) { setStatus('đã huỷ xoá line'); return; }
    }
    await api.removeLane(id);
  }, `xoá line ${id}`);

  const toggleLaneLock = (id: string, locked: boolean) => act(async () => {
    if (!api.isTauri) return;
    await api.setLaneLocked(id, locked);
  }, locked ? `khoá ${id}` : `mở khoá ${id}`);

  const copyCueToSong = (cueId: string, target: string) => act(async () => {
    if (!api.isTauri) return;
    await api.copyCueToFolder(cueId, target);
  }, 'copy cue sang bài');

  /** Place a cue definition on the timeline of the song being edited. */
  const placeCue = (cueId: string, frame: number) => act(async () => {
    if (!api.isTauri) return;
    const instId = await api.addInstance(cueId, frame, 'v1');
    setSelected(new Set([instId]));
  }, 'đặt cue vào timeline');

  /**
   * A cue definition dropped from the sidebar onto the timeline.
   *
   * Three cases, and they are genuinely different:
   *  * same song  -> a new appearance of the existing cue (the cue is untouched);
   *  * other song -> copy the cue into the current song first, then place the copy
   *                  (a cue may never be shared across songs);
   *  * audio lane -> refused by the drop target before we get here.
   */
  const dropCueOnTimeline = useCallback(async (cueId: string, frame: number, track: string) => {
    if (!api.isTauri) return;
    const cue = snapRef.current.cues.find((c) => c.id === cueId);
    if (!cue) { setStatus('cue không còn tồn tại'); return; }
    const song = snapRef.current.active_folder;
    try {
      let targetCueId = cueId;
      if (cue.folder_id && cue.folder_id !== song) {
        targetCueId = await api.copyCueToFolder(cueId, song);
        setStatus(`đã copy cue sang bài hiện tại`);
      }
      const instId = await api.addInstance(targetCueId, Math.max(0, Math.round(frame)), track);
      setSelected(new Set([instId]));
      await refreshCues();
    } catch (e) { setStatus(`thả cue thất bại: ${e}`); }
  }, [refreshCues]);

  /** A Music-library file dropped onto an audio lane. */
  const dropAudioOnTimeline = useCallback(async (mediaId: string, frame: number, track: string) => {
    await placeAudio(mediaId, frame, track);
  }, [placeAudio]);

  /** Right-click on a cue lane: create a cue *and* its first appearance. */
  /**
   * Move every selected block by one delta.
   *
   * Lanes keep their relative spacing: the backend expresses the vertical move in
   * cue lanes, so a group spanning V1..V2 stays a group. Locked lanes are skipped
   * by the model, not by the UI, so one locked block cannot freeze the rest.
   */
  const nudgeGroup = (ids: string[], dFrames: number, dLanes: number) => act(async () => {
    if (!api.isTauri) return;
    const n = await api.nudgeInstances(ids, dFrames, dLanes);
    setStatus(`đã di chuyển ${n} block`);
  }, 'di chuyển cụm');

  const addCueAt = (frame: number, track: string) => act(async () => {
    if (!api.isTauri) return;
    const r = await api.addCueAt(frame, track);
    setSelected(new Set([r.instance_id]));
  }, 'add cue tại vị trí');

  // Stop the browser from highlighting the whole UI while a drag is in flight.
  //
  // A pointer drag is indistinguishable from "press and sweep" to the engine, so
  // without this the readouts, tabs and cue rows get selected blue as the cursor
  // crosses them. Selection is only blocked during a drag: ordinary clicks must
  // still select text normally.
  useEffect(() => {
    const onSelectStart = (e: Event) => {
      if (shouldSuppressSelection()) e.preventDefault();
    };
    const onDragStart = (e: Event) => {
      // Native element dragging would start its own, invisible drag session.
      if (shouldSuppressSelection()) e.preventDefault();
    };
    document.addEventListener('selectstart', onSelectStart);
    document.addEventListener('dragstart', onDragStart);
    return () => {
      document.body.classList.remove('hs-dragging');
      document.removeEventListener('selectstart', onSelectStart);
      document.removeEventListener('dragstart', onDragStart);
    };
  }, []);

  const [quitPrompt, setQuitPrompt] = useState<{ working: boolean; error?: string } | null>(null);
  const quitRequested = useRef(false);
  const quitSaving = useRef(false);
  const [recoveryPrompt, setRecoveryPrompt] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const [recoveryError, setRecoveryError] = useState('');

  const requestQuit = useCallback(() => {
    if (!api.isTauri || quitRequested.current) return;
    quitRequested.current = true;
    void (async () => {
      if (!(await (documentQuitGuard.current?.() ?? true))) return false;
      if ((await api.projectStatus()).dirty) {
        setQuitPrompt({ working: false });
        return true;
      }
      await api.saveAndQuit();
      return false;
    })().then((waitingForChoice) => {
      if (!waitingForChoice) quitRequested.current = false;
    }).catch((error) => {
      quitRequested.current = false;
      setStatus(`Không thể đóng app: ${error}`);
    });
  }, []);

  const cancelQuit = () => {
    if (quitSaving.current) return;
    quitRequested.current = false;
    setQuitPrompt(null);
  };

  const answerQuit = async (saveChanges: boolean) => {
    if (quitSaving.current) return;
    quitSaving.current = true;
    setQuitPrompt({ working: true });
    try {
      if (!saveChanges) {
        await api.quitNow();
        return;
      }
      const current = await api.projectStatus();
      if (current.dirty && !current.package) {
        const { save } = await import('@tauri-apps/plugin-dialog');
        const path = await save({ title: 'Lưu project để thoát',
          filters: [{ name: 'Show project', extensions: ['showproj'] }] });
        if (!path) {
          setQuitPrompt({ working: false });
          return;
        }
        await api.saveAndQuit(path);
      } else {
        await api.saveAndQuit();
      }
    } catch (error) {
      setQuitPrompt({ working: false, error: String(error) });
    } finally {
      quitSaving.current = false;
    }
  };

  useEffect(() => {
    if (!api.isTauri) return;
    const scope = ipcListeners();
    void api.recoveryAvailable().then((available) => {
      if (!scope.disposed && available === true) setRecoveryPrompt(true);
    }).catch(() => { /* File > Khôi phục can retry */ });
    void import('@tauri-apps/api/event').then(({ listen }) => {
      if (scope.disposed) return;
      return Promise.all([
        scope.track(listen('close-requested-dirty', () => {
          if (!scope.disposed) requestQuit();
        })),
        scope.track(listen('document-batch-quit-requested', () => {
          if (!scope.disposed) requestQuit();
        })),
        scope.track(listen<string>('ltc-lost', event => {
          if (!scope.disposed) setStatus(event.payload);
        })),
      ]);
    }).catch(error => { if (!scope.disposed) setStatus(String(error)); });
    return scope.dispose;
  }, [requestQuit]);

  const recoverAtStartup = async () => {
    setRecovering(true);
    setRecoveryError('');
    try {
      await api.recoverFromAutosave();
      setSelected(new Set());
      await refreshCues();
      setRecoveryPrompt(false);
      setStatus('Đã khôi phục autosave');
    } catch (error) {
      setRecoveryError(String(error));
    } finally {
      setRecovering(false);
    }
  };

  // keyboard: mirrors the reference's verified shortcuts
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === 'q') {
        e.preventDefault();
        requestQuit();
        return;
      }
      if (modalIsOpen()) return;
      const t = e.target as HTMLElement;
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT')) return;
      if (e.code === 'Space' && t?.closest('button[data-testid="ltc-toggle"]')) return;
      if ((followingLtc || ltcBusyRef.current) && (e.code === 'Space' || e.key === 'Home')) {
        e.preventDefault();
        return;
      }
      if (e.code === 'Space') { e.preventDefault(); snapRef.current.state === 'playing' ? pause() : play(); }
      // Escape abandons a multi-selection, which is the escape hatch after a marquee.
      else if (e.key === 'Escape') { setSelected((s2) => (s2.size ? new Set() : s2)); setStatus(''); }
      else if (e.key === 'Home') { e.preventDefault(); seek(0); }
      else if (e.key === 'ArrowRight') { e.preventDefault(); nudge(e.shiftKey ? 5 : 1); }
      else if (e.key === 'ArrowLeft') { e.preventDefault(); nudge(e.shiftKey ? -5 : -1); }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'c') {
        e.preventDefault(); void doCopy();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'x') {
        e.preventDefault(); void doCut();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'v') {
        e.preventDefault(); void doPaste();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'd') {
        e.preventDefault(); void doDuplicate();
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        if (api.isTauri) { (e.shiftKey ? api.redo() : api.undo()).then(() => { setStatus('history'); refreshCues(); }); }
      }
      else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'y') {
        e.preventDefault();
        if (api.isTauri) api.redo().then(() => setStatus('redo'));
      }
      else if (e.key === 'Delete' || e.key === 'Backspace') {
        e.preventDefault();
        void deleteSelection();
      }
    };
    // V / C / B arm the timeline tool. Ignored while typing, so a cue name containing
  // "v" does not silently switch the pointer to select mode.
  const onToolKey = (e: KeyboardEvent) => {
    if (modalIsOpen()) return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const el = e.target as HTMLElement | null;
    if (el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable)) return;
    const k = e.key.toLowerCase();
    if (k === 'v') { e.preventDefault(); setTool('select'); }
    else if (k === 'c') { e.preventDefault(); setTool('cut'); }
    else if (k === 'b') { e.preventDefault(); setTool('split'); }
  };
  window.addEventListener('keydown', onToolKey);
  window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('keydown', onToolKey);
    };
  });

  // ---- what the inspector is looking at ------------------------------------
  //
  // Three cases, all resolved here so the component stays dumb:
  //  * an instance id  -> INSTANCE mode for that appearance;
  //  * a cue id        -> CUE mode, whose editability depends on how many times
  //                       the cue appears (0 or 1 = full, 2+ = colour only);
  //  * nothing         -> empty state.
  /** Blocks (cue appearances) in the selection, for the group colour band. */
  const selectedInstances = useMemo(
    () => instances.filter((i) => selected.has(i.id)),
    [instances, selected]);

  const inspected = useMemo(() => {
    // Two or more blocks: the band switches to the group colour row.
    if (selectedInstances.length > 1) {
      const colors = new Set(selectedInstances.map((i) => i.color ?? null));
      return {
        kind: 'multi' as const,
        ids: selectedInstances.map((i) => i.id),
        color: colors.size === 1 ? [...colors][0] : null,
      };
    }
    const id = [...selected][0];
    if (!id) return { kind: 'none' as const };
    const inst = instances.find((i) => i.id === id);
    if (inst) {
      const cue = snap.cues.find((c) => c.id === inst.cue_id);
      return cue ? { kind: 'instance' as const, cue, instance: inst } : { kind: 'none' as const };
    }
    const cue = snap.cues.find((c) => c.id === id);
    if (cue) {
      const count = instances.filter((i) => i.cue_id === cue.id).length;
      const only = instances.find((i) => i.cue_id === cue.id);
      return { kind: 'cue' as const, cue, count, instance: only };
    }
    // An audio clip is selectable too, and its properties are different from a cue's:
    // the panel switches to a music sheet rather than showing cue fields for it.
    const clip = snap.clips.find((c) => c.id === id);
    if (clip) return { kind: 'audio' as const, clip };
    return { kind: 'none' as const };
  }, [selected, selectedInstances, snap.cues, snap.clips, instances]);

  const nextCue = useMemo(() => {
    const up = [...songInstances]
      .filter((i) => i.enabled && i.start_frame >= viewFrame)
      .sort((a, b) => a.start_frame - b.start_frame)[0];
    if (!up) return null;
    return { instance: up, cue: snap.cues.find((c) => c.id === up.cue_id) ?? null };
  }, [songInstances, snap.cues, viewFrame]);

  const remaining = useMemo(() => {
    const last = songInstances.filter((i) => i.enabled)
      .reduce((m, i) => Math.max(m, i.start_frame + i.duration_frames), 0);
    return Math.max(0, last - viewFrame);
  }, [songInstances, viewFrame]);

  /**
   * The feed lives in its own window. It used to also have a strip above the
   * timeline, but that spent timeline height on a diagnostic the operator reads
   * on a second screen — the strip is gone, and every entry point points here.
   */
  const openMonitor = useCallback(() => {
    if (api.isTauri) { void api.monitorToggle(true); return; }
    window.open('monitor.html', 'hs-monitor', 'width=440,height=560');
  }, []);

  return (
    <div className="app">
      {cleanup && (
        <Modal className="modal-backdrop" aria-labelledby="clean-lanes-title"
               onDismiss={() => { if (!cleaning) setCleanup(null); }}>
          <section className="modal clean-lanes-dialog">
            <h3 id="clean-lanes-title">{cleanup.lanes.length
              ? `Xóa ${cleanup.lanes.length} lane trống?` : 'Không có lane trống để dọn'}</h3>
            <p>Bài <b>{cleanup.name}</b></p>
            {cleanup.lanes.length > 0 && <ul>{cleanup.lanes.map(([id,name]) =>
              <li key={id}>{name && name.toLowerCase() !== id.toLowerCase()
                ? `${id.toUpperCase()} · ${name}` : id.toUpperCase()}</li>)}</ul>}
            <p>Giữ nguyên V1, V2, V3, A1, R1 và các lane đang khóa.</p>
            {(cleanup.error || cleanup.song !== activeSong) &&
              <p role="alert">{cleanup.error || 'Bài đang xem đã thay đổi. Hãy mở lại Dọn lane.'}</p>}
            <div className="actions">
              <button data-modal-focus disabled={cleaning} onClick={() => setCleanup(null)}>
                {cleanup.lanes.length ? 'Hủy' : 'Đóng'}</button>
              {!!cleanup.lanes.length && <button className="danger" data-testid="confirm-clean-lanes"
                disabled={cleaning || !!cleanup.error || cleanup.song !== activeSong}
                onClick={confirmCleanup}>Xóa</button>}
            </div>
          </section>
        </Modal>
      )}
      {musicRemoval && (
        <Modal className="modal-backdrop" aria-labelledby="song-music-title" onDismiss={() => setMusicRemoval(null)}>
          <section className="modal media-remove-dialog">
            <h3 id="song-music-title">Gỡ nhạc khỏi “{musicRemoval.name}”?</h3>
            <p>Chỉ gỡ {musicRemoval.ids.length} clip nhạc của bài này. Giữ nguyên bài timecode, toàn bộ cue, mốc thời gian và nhạc trong thư viện.</p>
            <div className="actions">
              {snap.folders.length > 1 && (
                <button className="danger" onClick={() => {
                  setMusicRemoval(null);
                  deleteWholeSong(musicRemoval.id);
                }}>Xóa cả bài timecode…</button>
              )}
              <button data-modal-focus onClick={() => setMusicRemoval(null)}>Huỷ</button>
              <button data-testid="song-remove-music" onClick={() => {
                setMusicRemoval(null);
                void deleteSelection(musicRemoval.ids, true);
              }}>Chỉ gỡ nhạc</button>
            </div>
          </section>
        </Modal>
      )}
      {quitPrompt && (
        <Modal className="modal-backdrop" aria-labelledby="quit-title" onDismiss={cancelQuit}>
          <div className="modal">
            <p id="quit-title">Project có thay đổi chưa lưu. Bạn muốn lưu trước khi thoát?</p>
            {quitPrompt.error && <p role="alert">{quitPrompt.error}</p>}
            <div className="actions">
              <button type="button" data-testid="discard-quit" disabled={quitPrompt.working}
                onClick={() => void answerQuit(false)}>Thoát không lưu</button>
              <button type="button" data-testid="cancel-quit" disabled={quitPrompt.working}
                onClick={cancelQuit}>Huỷ</button>
              <button type="button" className="primary" data-testid="save-quit" data-modal-focus
                disabled={quitPrompt.working} onClick={() => void answerQuit(true)}>
                {quitPrompt.working ? 'Đang xử lý…' : 'Lưu và thoát'}
              </button>
            </div>
          </div>
        </Modal>
      )}
      {recoveryPrompt && !quitPrompt && (
        <Modal className="modal-backdrop" aria-labelledby="recovery-title"
          onDismiss={() => { if (!recovering) setRecoveryPrompt(false); }}>
          <div className="modal">
            <p id="recovery-title">Có bản tự lưu từ phiên trước. Bạn muốn khôi phục?</p>
            {recoveryError && <p role="alert">{recoveryError}</p>}
            <div className="actions">
              <button type="button" disabled={recovering} onClick={() => setRecoveryPrompt(false)}>Để sau</button>
              <button type="button" className="primary" data-modal-focus disabled={recovering}
                onClick={() => void recoverAtStartup()}>{recovering ? 'Đang khôi phục…' : 'Khôi phục'}</button>
            </div>
          </div>
        </Modal>
      )}
      <MenuBar
        snap={snap}
        fps={fps}
        pxPerFrame={pxPerFrame}
        onPxPerFrame={setPxPerFrame}
        rowHeight={rowHeight}
        onRowHeight={setRowHeight}
        masterPct={masterPct}
        onMasterPct={setMasterPctPct}
        tool={tool}
        onTool={setTool}
        onAddCue={() => addCue()}
        onCopy={() => void doCopy()}
        onCut={() => void doCut()}
        onPaste={() => void doPaste()}
        onDuplicate={() => void doDuplicate()}
        onDelete={() => void deleteSelection()}
        onSelectAll={() => setSelected(new Set([
          ...songInstances.map((instance) => instance.id),
          ...songClips.map((clip) => clip.id),
        ]))}
        ltc={ltc}
        ltcBusy={ltcBusy}
        onToggleLtc={() => void toggleLtc()}
        onPlay={play}
        onPause={pause}
        onStop={stop}
        onHome={() => seek(0)}
        onToggleMode={setMode}
        onView={setLeftView}
        onOpenCueLists={() => setCueListsOpen(true)}
        onQuit={requestQuit}
        onOpenPanel={setToolPanel}
        onOpenMonitor={openMonitor}
        onAfterChange={() => void refreshCues()}
        onStatus={setStatus}
      />

      {toolPanel === 'document-images' && (
        <DocumentImagesPanel onClose={() => setToolPanel(null)} onStatus={setStatus} quitGuard={documentQuitGuard} />
      )}

      {toolPanel === 'bpm' && <BpmPanel key={activeSong} snap={snap} fps={fps} close={()=>setToolPanel(null)} refresh={refreshCues} />}
      {toolPanel === 'conv' && (
        <ConvertPanel onClose={() => setToolPanel(null)} onStatus={setStatus} />
      )}

      {toolPanel === 'ltc' && (
        <LtcPanel status={ltc} busy={ltcBusy} error={ltcError}
          onToggle={(device) => void toggleLtc(device)} onClose={() => setToolPanel(null)} />
      )}

      <div className="main" style={{
        '--side-l': `${sidebar.left}px`,
        // When hidden the right column is a 32px strip: the point of hiding is to
        // give the timeline the width back, so the saved drag width is not used.
        '--side-r': sideHidden ? '32px' : `${sidebar.right}px`,
      } as React.CSSProperties}>
        <LeftColumn
          snap={snap} fps={fps} view={leftView} onView={setLeftView}
          selected={selected} onSelect={setSelected}
          onAddCue={(fid) => addCue(fid)} onAddFolder={addFolder}
          onCopy={() => void doCopy()} onCut={() => void doCut()}
          onPaste={() => void doPaste()} onDelete={() => void deleteSelection()}
          onPlaceAudio={placeAudio} audioFrame={viewFrame}
          audioOutput={audioOutput}
          onSelectSong={selectSong}
          onSetSongColor={setSongColor}
          onLockSong={(id,locked) => void act(() => api.setFolderSwitch(id, 'edit_locked', locked),
            locked ? 'Đã khóa bài' : 'Đã mở khóa bài')}
          onSetSongOffset={setSongOffset}
          onDeleteSong={deleteSong}
          onRenameSong={renameSong}
          onCopyCueToSong={copyCueToSong}
          onPlaceCue={placeCue}
          onReorderSong={reorderFolder}
          onReorderCue={reorderCue}
          onDeleteCue={(cueId) => act(async () => {
            if (!api.isTauri) return;
            await api.removeCue(cueId);
            setSelected(new Set());
          }, 'xoá cue')}
          onOpenCueLists={() => setCueListsOpen((v) => !v)}
          cueListsOpen={cueListsOpen}
        />

        <div className="side-divider" role="separator" aria-orientation="vertical"
             aria-label="Đổi rộng sidebar trái"
             onPointerDown={(e) => beginResize('left', e)}
             onDoubleClick={() => resetSidebar('left')} />

        {cueListsOpen && (
          <CueListDrawer
            folderId={activeSong}
            folderName={snap.folders.find((f) => f.id === activeSong)?.name ?? 'Bài'}
            onLoaded={() => void refreshCues()}
            onClose={() => setCueListsOpen(false)}
          />
        )}

        <section className="center">
          <div className="readouts">
            <div className="readout now">
              <div className="lbl">NOW</div>
              <div className="val" data-testid="tc-big">{snap.timecode}</div>
            </div>
            <div className={`readout cue${nextCue ? '' : ' none'}`}>
              <div className="name" data-testid="next-cue">
                {nextCue?.cue?.name ?? 'không có cue nào'}
              </div>
              <div className="val" data-testid="next-cue-time">
                {nextCue ? formatTimecode(nextCue.instance.start_frame - viewFrame, fps) : '--:--:--:--'}
              </div>
            </div>
            <div className="readout left">
              <div className="lbl">LEFT</div>
              <div className="val" data-testid="remaining">{formatTimecode(remaining, fps)}</div>
            </div>
          </div>

          {/* Transport and edit tools live in the chrome (MenuBar); this line only
              reports what the timeline is showing so the area below stays canvas. */}
          <div className="statusline">
            <span className="who" data-testid="who">
              Xem: <b>{snap.folders.find((f) => f.id === activeSong)?.name ?? activeSong}</b>
              {playingSong && playingSong !== activeSong && (
                <> · Đang phát: <b>{snap.folders.find((f) => f.id === playingSong)?.name ?? playingSong}</b></>
              )}
            </span>
            <span className="hint">{songCues.length} cue · {songInstances.length} lần · {songClips.length} clip · {fps} fps</span>
            <span className="spacer" />
            <span className="hint" data-testid="status" title={status}>{status}</span>
          </div>

          <AudioFollowControls snap={snap}>
          {(audioControls, correction) => <>
          <MidiRecBar
            snap={snap}
            armedPorts={midiLive.ports}
            recording={midiLive.recording}
            follow={followTimeline}
            audioFollow={audioControls}
            onFollow={() => setFollowTimeline((on) => !on)}
            onEndMusic={(enabled) => {
              if (!api.isTauri) {
                setSnap((prev) => ({ ...prev, end_music: enabled, auto_next: enabled && prev.auto_next }));
                return;
              }
              void api.setEndMusic(enabled)
                .catch((error) => setStatus(`END NHẠC: ${error}`));
            }}
            onRecord={(on) => {
              void api.setMidiRecord(on)
                .then(() => setMidiLive((m) => ({ ...m, recording: on })))
                .catch((e) => setStatus(`không ghi được: ${e}`));
            }}
            onAutoNext={(enabled) => {
              if (!api.isTauri) {
                setSnap((prev) => ({ ...prev, auto_next: enabled }));
                return;
              }
              void api.setAutoNext(enabled).catch((error) => setStatus(`AUTO NEXT: ${error}`));
            }}
            onScanResolume={() => { /* the bar re-reads the map itself */ }}
          />

          {/* Lane toolbar: create lanes, and show which song they belong to. */}
          <div className="lanebar" data-testid="lane-toolbar">
            {songLocked ? <span className="song-lock-notice">🔒 Bài đã khóa</span> :
            <span className="lanebar-label">LINE</span>}
            <button disabled={songLocked} data-testid="add-lane-v" title="thêm line video" onClick={() => addLane('video')}>+V</button>
            <button disabled={songLocked} data-testid="add-lane-a" title="thêm line audio" onClick={() => addLane('audio')}>+A</button>
            <button disabled={songLocked} data-testid="add-lane-r" title="thêm line record" onClick={() => addLane('record')}>+R</button>
            <div className="lane-nudge" role="group" aria-label="Dịch playhead">
              <span className="lanebar-label">DỊCH</span>
              {PLAYHEAD_STEPS.map(({ id, label, seconds, description }) => (
                <button key={id} type="button" data-testid={`playhead-nudge-${id}`}
                        title={description} aria-label={description}
                        onKeyDown={(e) => { if (e.code === 'Space') e.stopPropagation(); }}
                        onClick={() => void nudge(seconds)}>{label}</button>
              ))}
              {correction}
            </div>
            <button className="clean-lanes" data-testid="clean-lanes" disabled={cleaning || songLocked}
              title="Dọn các lane trống của bài đang xem" onClick={previewCleanup}>Dọn lane</button>
          </div>
          </>}
          </AudioFollowControls>

          <div className="tlwrap">
            <Timeline
              advanceCount={snap.advance_count}
              cues={songCues}
              instances={songInstances}
              clips={songClips}
              peaks={peaks}
              frame={viewFrame}
              fps={fps}
              followPlayhead={followTimeline && snap.state === 'playing'
                && (!api.isTauri || playingSong === activeSong)}
              selected={selected}
              onSelect={setSelected}
              onSeek={seek}
              onEnvelopeChange={(id, points) => {
                if (!api.isTauri) return;
                void act(() => api.setInstanceField(id, 'envelope', points), 'chỉnh keyframe Float');
              }}
              clipboardCount={clipboardCount}
              pxPerFrame={pxPerFrame}
              onPxPerFrame={setPxPerFrame}
              rowHeight={rowHeight}
              onTrim={async (id, edge, frame, commit = true) => {
                if (!api.isTauri) return;
                try {
                  await api.trimAny(id, edge, frame, commit);
                  // Intermediate frames come from the 33 ms revision poll; only the
                  // closing command needs a fetch, and only the closing command
                  // should reach the undo stack (the backend decides that with the
                  // same `commit` flag).
                  if (commit) await refreshCues();
                } catch (e2) { setStatus(`trim failed: ${e2}`); }
              }}
              onTrimCue={async (id, edge, frame, commit = true) => {
                if (!api.isTauri) return;
                try {
                  await api.trimAny(id, edge, frame, commit);
                  if (commit) await refreshCues();
                } catch (e2) { setStatus(`trim failed: ${e2}`); }
              }}
              tool={tool}
              onSplit={async (id, frame) => {
                if (!api.isTauri) return;
                try {
                  const right = await api.splitBlock(id, frame);
                  await refreshCues();
                  setSelected(new Set([right]));
                  setStatus('Đã cắt đôi');
                } catch (err) { setStatus(`Không thể cắt đôi: ${err}`); }
              }}
              onCutAfter={async (id, frame) => {
                if (!api.isTauri) return;
                try {
                  await api.cutAfter(id, frame);
                  await refreshCues();
                } catch (e2) { setStatus(`cut failed: ${e2}`); }
              }}
              onContextAction={(action, target) => {
                if (action === 'paste') {
                  if (target.track) void doPaste({ frame: target.frame, track: target.track, song: activeSong });
                  return;
                }
                if (!target.id) return;
                const ids = [target.id];
                if (action === 'copy') void doCopy(ids);
                else if (action === 'cut') void doCut(ids);
                else if (action === 'duplicate') void doDuplicate(ids);
                else void deleteSelection(ids);
              }}
              onAddCueAt={(frame, track) => void addCueAt(frame, track)}
              onDropCue={(cueId, frame, track) => void dropCueOnTimeline(cueId, frame, track)}
              onDropAudio={(mediaId, frame, track) => void dropAudioOnTimeline(mediaId, frame, track)}
              onMoveInstance={(id, f, track) => {
                if (!api.isTauri) return;
                return api.moveInstance(id, f, track).then(refreshCues)
                  .catch((error) => setStatus(`Không di chuyển được cue: ${error}`));
              }}
              onNudgeGroup={nudgeGroup}
              onMoveAudio={(id, f, lane) => {
                if (!api.isTauri) return;
                void api.moveAudio(id, f, lane)
                  .then(refreshCues)
                  .catch((e2) => setStatus(`không di chuyển được: ${e2}`));
              }}
              lanes={activeLanes}
              onRemoveLane={songLocked ? undefined : removeLane}
              onToggleLaneLock={songLocked ? undefined : toggleLaneLock}
            />
          </div>

          {/* Inspector lives under the timeline, per the specification. */}
          <Inspector
            songLocked={songLocked}
            midiModeLearn={midiLive.modeLearn}
            cue={inspected.kind === 'cue' || inspected.kind === 'instance'
              ? inspected.cue ?? null : null}
            audio={inspected.kind === 'audio' ? inspected.clip : null}
            onAudioField={(id, field, value) => {
              if (!api.isTauri) return;
              return api.setAudioField(id, field, Number(value)).then(() => refreshCues());
            }}
            instance={inspected.kind === 'instance' ? inspected.instance : null}
            instanceLocked={inspected.kind === 'instance'
              && activeLanes.some(lane => lane.id === inspected.instance.track && lane.locked)}
            fps={fps}
            dropFrame={snap.timecode?.includes(';')}
            mode={inspected.kind}
            multi={inspected.kind === 'multi' ? { ids: inspected.ids, color: inspected.color } : undefined}
            onMultiColor={(c) => {
              if (inspected.kind !== 'multi') return;
              void act(async () => {
                if (!api.isTauri) return;
                const n = await api.setInstancesColor(inspected.ids, c);
                setStatus(`đổi màu ${n} block`);
              }, 'đổi màu cụm');
            }}
            count={inspected.kind === 'instance'
              ? (inspected.cue ? instances.filter((i) => i.cue_id === inspected.cue!.id).length : 1)
              : inspected.kind === 'cue' ? inspected.count : 0}
            outputs={snap.osc_outputs ?? []}
            song={(() => {
              const f = snap.folders.find((x) => x.id === activeSong);
              return f ? {
                id: f.id,
                oscInEnabled: !!f.osc_in_enabled,
                autoTrigger: !!f.auto_trigger,
              } : null;
            })()}
            onChanged={() => void refreshCues()}
          />
        </section>

        {!sideHidden && (
          <div className="side-divider" role="separator" aria-orientation="vertical"
               aria-label="Đổi rộng sidebar phải"
               onPointerDown={(e) => beginResize('right', e)}
               onDoubleClick={() => resetSidebar('right')} />
        )}
        {sideHidden && <span className="side-divider-hidden" aria-hidden="true" />}

        {sideHidden ? (
          <SidePanel
            tab={sideTab} onTab={setSideTab}
            hidden onHide={setSideHidden}
            outputs={snap.osc_outputs ?? []}
            audio={{ level, diag: audioDiag, changing: audioDeviceBusy, error: audioOutput.error }}
            audioDevice={audioDevice}
            onAudioDevice={setAudioDevice}
            onAudioStart={() => void act(async () => {
              if (!api.isTauri) return; await api.audioStart(audioDevice || null); setAudioDeviceError(null); setStatus('audio started');
            }, 'audio start')}
            onAudioStop={() => void act(async () => {
              if (!api.isTauri) return; await api.audioStop(); setStatus('audio stopped');
            }, 'audio stop')}
            onChange={() => void refreshCues()} onStatus={setStatus}
          />
        ) : (
          <SidePanel
            tab={sideTab} onTab={setSideTab}
            hidden={false} onHide={setSideHidden}
            outputs={snap.osc_outputs ?? []}
            audio={{ level, diag: audioDiag, changing: audioDeviceBusy, error: audioOutput.error }}
            audioDevice={audioDevice}
            onAudioDevice={setAudioDevice}
            onAudioStart={() => void act(async () => {
              if (!api.isTauri) return; await api.audioStart(audioDevice || null); setAudioDeviceError(null); setStatus('audio started');
            }, 'audio start')}
            onAudioStop={() => void act(async () => {
              if (!api.isTauri) return; await api.audioStop(); setStatus('audio stopped');
            }, 'audio stop')}
            onChange={() => void refreshCues()} onStatus={setStatus}
          />
        )}
      </div>
    </div>
  );
}

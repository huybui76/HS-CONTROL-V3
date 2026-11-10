# PHASE 0 — REVERSE ENGINEERING REPORT: 404TimeCode

**Status:** Complete for Phase 0 scope
**Date:** 2026-11-10
**Analyst method:** REA static analysis of shipped artifact + extraction of embedded frontend assets + live process/runtime observation
**Subject SHA-256:** `37b8e44480a004d33decbaea2528807f561b897d874d31afa772bf22131bafc8`
**Evidence directory:** `evidence/404/`

> **Scope rule honored:** No new application code was written in this phase. No file of 404TimeCode was modified or deleted. No OSC/MIDI was transmitted to any external device; only local loopback HTTP GET probes were issued to the running app's own server.

---

# 1. 404TIMECODE IDENTIFICATION

| Property | Value | Status |
|---|---|---|
| Path | `/Applications/404TimeCode.app` | VERIFIED (filesystem) |
| Executable | `Contents/MacOS/404TimeCode` | VERIFIED |
| Bundle identifier | `com.team404.timecode` | VERIFIED (`Info.plist`) |
| Version | `3.0.1` (CFBundleShortVersionString = CFBundleVersion) | VERIFIED |
| Architecture | `arm64` only, thin Mach-O (`Mach-O 64-bit executable arm64`) | VERIFIED (`file`, `lipo -info`) |
| `minos` | `11.0`; `LSMinimumSystemVersion` `10.15`; built with SDK 15.5 | VERIFIED (`otool -l` LC_BUILD_VERSION) |
| Size | 12 MB app, 11,670,128-byte binary | VERIFIED |
| Code signature | `codesign` could not query (`host has no guest with the requested attributes`) | UNKNOWN |
| Bound frameworks | AppKit, Foundation, CoreMIDI, **CoreAudio**, WebKit, AudioUnit, CoreVideo, Carbon, ApplicationServices, ColorSync, CoreServices | VERIFIED (`otool -L`) |
| **Framework / runtime** | **Tauri 2 (Rust) + WKWebView + React 19 + Vite** | VERIFIED (see §2) |
| Native linguistic runtime | Objective-C + Rust; **no Swift runtime symbols** (`nm | grep -c swift` = 0) | VERIFIED |
| Embedded docs type | `404tc` → `404TimeCode Project`, role Editor, `LSHandlerRank Owner` | VERIFIED |
| Permissions declared | Camera (view-only capture), Microphone (LTC reading), Local Network (OSC to Resolume + Web Remote) | VERIFIED (`Info.plist`) |
| `NSAppSleepDisabled` | `1` | VERIFIED |
| Bundle resources | `icon.icns` only — **all app assets are embedded in the executable** | VERIFIED |
| Symbol table | Stripped: 1 exported symbol (`__mh_execute_header`) | VERIFIED (`nm -gU`) |

## 1.1 Framework determination — how it was proven

This was **not** assumed. Three independent proofs:

1. **Rust dependency paths in binary strings**: `/Users/404teamvj/.cargo/registry/src/index.crates.io-.../tauri-2.x`, `tauri-runtime-wry-2.11.4`, `tao-0.35.3`, `wry-0.55.1`, `objc2-web-kit-0.3.2`, `rosc-0.10.1`, `coreaudio-rs-0.11.3`, `serde_json-1.0.151`, `plist-1.10.1`, `ring-0.17.14`.
2. **Build machine identity leaked by the toolchain paths**: `/Users/404teamvj/.rustup/toolchains/1.88.0-aarch64-apple-darwin/`.
3. **Extracted frontend**: `index.html` declares `<script type="module" crossorigin src="/assets/main-CdzID8Os.js">`, the asset table lists Vite chunk names (`main-CdzID8Os.js`, `mini-CkEkl8IP.js`, `core-SwWLTXZB.js`), and the JS bundle contains React 19 (`createRoot`, 89× `useState`, 83× `useEffect`, 24× `useMemo`).

## 1.2 Rust module map of the application's own code (VERIFIED)

Recovered from `src/*.rs` panic-location strings. Vendor modules were filtered out; these are **only** the app's own source files:

| Module | Domain |
|---|---|
| `src/main.rs` | entry, window + menu construction, quit guard |
| `src/app.rs` | application shell, event wiring |
| `src/commands.rs` | Tauri command registration surface |
| `src/timecode.rs` | **timecode core** (frames, fps, offset) |
| `src/cue_sched.rs` | **cue scheduler** (`SchedClip/Follow/Hold/Ramp/Patch/Folder`) |
| `src/ltc_decode.rs` | **LTC/SMPTE decoder** |
| `src/midi.rs` | CoreMIDI input/output |
| `src/osc_engine.rs` | OSC TX/RX, forwarding |
| `src/resolume_map.rs` | **Resolume OSC address mapping** |
| `src/bpm_link.rs` | BPM/tempo link |
| `src/audio_probe.rs`, `src/audio_devices.rs`, `src/audio_analyze.rs` | audio device enumeration, decode probe, **waveform peak analysis** |
| `src/project_io.rs` | project load/save |
| `src/autosave.rs`, `src/backup.rs` | crash autosave, peer backup/sync |
| `src/web_server.rs` | embedded HTTP remote (`tiny-http`) |
| `src/window.rs`, `src/menu.rs`, `src/selftest.rs`, `src/license.rs` | windows, native menu, self-test, licensing |

This module map is the single most important architectural finding: **the reference app is a thin React UI over a Rust real-time core.** All timing-critical work (timecode, cue scheduling, LTC, MIDI, OSC, audio analysis) lives in Rust, not in the webview.

---

# 2. REVERSE ENGINEERING REPORT — METHOD & EVIDENCE

## 2.1 REA status

| Item | State |
|---|---|
| REA MCP server | **Connected** — `rea-agents` 6.8.0, server `rea` 6.8.0, protocol 2026-07-28, client `dsh-mcp-client` |
| REA catalog | 175 CLI commands, 229 MCP tools |
| `open_binary` | **Succeeded** on the target executable (sha256 recorded) |
| Hopper provider | Available, but macOS TCC **denied Apple Events** to Hopper (`Cannot launch Hopper! Not authorized to send Apple events`) → deep decompilation blocked |
| Ghidra provider | Not configured (`GHIDRA_INSTALL_DIR` unset, no Java runtime) |
| Other engines | No rizin/radare2; `objdump` present |

**Consequence, stated honestly:** I could **not** run full function-level decompilation of the Rust core. The TCC block is a machine permission I must not override. I therefore did not guess. Instead I obtained evidence from sources that are *stronger than decompilation for behavior questions*:

1. The **serde schema strings** in the binary — these are the literal field names and element counts the Rust structs serialize, i.e. the actual wire/data model.
2. The **Tauri command registry** string table — the literal IPC contract.
3. The **extracted React bundle** (496,718 bytes, byte-exact, zero control characters) — the literal UI logic, shortcut handlers, state stores, and synchronization loops.
4. **Live runtime observation** of the running process (windows, listening sockets, HTTP behavior, on-disk state).

For each finding below I mark **VERIFIED** (directly observed), **INFERRED** (reasoned from code/runtime but not executed end-to-end), or **UNKNOWN**.

## 2.2 How the embedded frontend was recovered

The binary stores its web assets as Brotli streams after a serve-dir index table (the only `asset path → blob` reference surviving is `/assets/pointerShim-hSuoMz6_.js`; the Tauri `Content-Length`/`MimeType` tables were compiled to binary form). I scanned the `__const` section at 8-byte alignment, attempted Brotli decompression at each candidate, and filtered results by printable-ratio and control-character count.

- 1,244,263 offsets tried → 13 candidate streams.
- 4 were genuine app assets (verified by zero control characters and coherent content):
  - `index.html` — 4,336 bytes
  - `main.js` (React app bundle) — **496,718 bytes**
  - two CSS payloads
- The remainder were false positives: Brotli's decompressor can emit bytes from a non-stream prefix.

Preserved at: `evidence/404/assets/index.html`, `evidence/404/assets/main.js`.

## 2.3 Live runtime observation (VERIFIED)

Process was already running as PID 33685.

| Observation | Value |
|---|---|
| Windows (CGWindowList) | main window **1667×1000** at (195,314); second window **500×500** at (0,829); 4 thin 2056×43 layer-0 windows at y=0 |
| Listening TCP | **`*:40405`** (LAN, IPv4) and **`127.0.0.1:47405`** (loopback) |
| HTTP server banner | `Server: tiny-http (Rust)` |
| `GET /` on 40405 | `404 Not Found` |
| `GET /` on 47405 | `403 Forbidden` |
| App Support dir | `~/Library/Application Support/com.team404.timecode/` → `backup.json`, `backup-id`, `autosave/boot.json`, `autosave/audio/` |
| WebKit data | `~/Library/WebKit/com.team404.timecode/WebsiteData/Default/.../LocalStorage/localstorage.sqlite3` |

**Verified window behavior:** the app runs a **main window plus a separate 500×500 mini window**, and four full-width 43-pt layer-0 windows that correspond to **borderless full-screen "LED/fullscreen output" surfaces** (INFERRED from layer-0 + full width + zero chrome; not confirmed by interaction).

## 2.4 Persisted user state (VERIFIED)

`backup.json` (peer/sync configuration):

```json
{"enabled": true, "group": "404TC", "role": 1,
 "name": "Huy's MacBook Pro (2)", "peers": [], "follow": true}
```

This confirms a **timecode-sharing / follow feature between machines** on the LAN.

`backup-id`: `c400e85504beb0e6` (16-hex-digit machine identity).

`autosave/boot.json`: `0` (1 byte). `autosave/audio/` empty at time of capture.

localStorage keys present (VERIFIED): `404tc.lang`, `404tc.layout`, `404tc.notesLane`, `404tc.midiRec`, `404tc.mini.geom`, `404tc.mini.pin`, `404tc.mini.zoom`, `404tc.mini.zoom.s`, `404tc.panels`. The values are WebKit-encoded (UTF-16 markers), so exact payloads were not readable from the DB copy; the key set itself is the reliable finding.

---

# 3. VERIFIED FEATURES

| # | Feature | Evidence |
|---|---|---|
| V1 | Native macOS app, arm64, bundle `com.team404.timecode` v3.0.1 | Info.plist, `file`, `lipo` |
| V2 | Tauri 2 + WKWebView + React 19 + Vite frontend | binary strings, extracted `main.js` |
| V3 | Rust real-time core with dedicated modules for timecode, cue scheduling, LTC, MIDI, OSC, Resolume mapping, audio analysis | `src/*.rs` strings |
| V4 | Project document type `.404tc`, JSON with `__format: "404timecode-project"`, `version: 1` | bundle JS `exportProject` |
| V5 | Full round-trip validation of project fields on load (`validateProjectData`) | bundle JS |
| V6 | Projects contain **folders → tracks → clips**, with cues as a separate dictionary | bundle JS normalize |
| V7 | Track kinds are exactly `video` and `audio`; default project tunes **V3, V2, V1 (video) + A1 (audio)** | bundle JS `function On()` |
| V8 | Tracks have `id, name, kind, locked`; folders add `offsetFrames`, `children`, `color` | bundle JS |
| V9 | Cues have `protocol` (default `OSC`), `oscAddress`, `args[]`, `enabled`, `durationFrames`, `triggerFrame`, `color`, and one of three `mode` values: `trigger` / `hold` / `float` | bundle JS |
| V10 | Clips have `folderId, track, startFrame, durationFrames, cueId | musicId, isMusic`, plus `keyframes`, `audioOffset`, `audioData/audioUrl`, `peaks`, `note`, `startOnly`, `hidden`, `follow*` | bundle JS |
| V11 | Frame-accurate integer model: `fps` + `startFrame`/`durationFrames`/`triggerFrame`/`offsetFrames` | bundle JS |
| V12 | Supported LTC frame rates are exactly **23.976, 24, 25, 29.97, 30** (`var cp=[23.976,24,25,29.97,30]`) | bundle JS |
| V13 | LTC input via CoreAudio audio-input device, with channel / stereo-pair selection and device names (`Input channel N`, `Stereo (a+b)`) | bundle JS + CoreAudio link |
| V14 | MIDI Time Code and other TC outputs are referenced by name only | strings — see §5 UNKNOWN |
| V15 | OSC output configuration: `resolumeInstances[] {id,name,host,port,connected}` default `127.0.0.1:7001` | bundle JS |
| V16 | OSC input configuration: `oscInputs[] {id,name,host,port}` default `0.0.0.0:7000` | bundle JS |
| V17 | **OSC listener is OFF until explicitly started** (`osc_start_listener` is a separate command; web server likewise separate) | command registry + bundle JS |
| V18 | Four built-in OSC address presets: `columns` `/composition/columns/*/connect`, `clips` `/composition/layers/*/clips/*/connect`, `layer_opacity` `/composition/layers/*/video/opacity`, `decks` `/composition/decks/*/select` | bundle JS `oscAddresses` defaults |
| V19 | Resolume address parsing recognises `/composition/layers/{L}/clips/{C}/connect`, `/composition/columns/{C}/connect`, `/composition/groups/{G}/columns/{C}/connect` | bundle JS `zt()`/`Bt()` |
| V20 | Follow modes are exactly `loop, bounce, random, once, hold` | bundle JS `Vt` set |
| V21 | Undo/redo with snapshot-based edit coalescing (900 ms `_beginEdit` debounce, `_history`/`_future`) | bundle JS |
| V22 | Project save/load + Save As + autosave session mirror (`v:3`) every 1000 ms idle / 2500 ms playing | bundle JS |
| V23 | Audio playback uses HTMLAudioElement pool with active drift correction | bundle JS `ki()` |
| V24 | Embedded HTTP Web Remote on a configurable port, with start/stop, local-IP discovery, firewall helper, self-test | bundle JS + `web_server.rs` |
| V25 | Mini window with its own geometry/zoom/pin persistence (`404tc.mini.*`) | localStorage keys + 500×500 window |
| V26 | Licence gating with edition, machine code, offline grace, demo seconds | serde `License` fields |
| V27 | Global shortcuts: ⌘N new, ⌘O open, ⌘S save, ⇧⌘S save-as, ⌘F fullscreen, ⌘Z undo, ⇧⌘Z redo, ⌘Y redo, `C` scissor, `V` normal, Space play/pause, Home seek 0, Esc cancel, F5/⌘R reload suppressed | bundle JS `Di()` |
| V28 | Arrow keys nudge ±1 frame, Shift+Arrow ±5 frames (fps when shift in timeline context) | bundle JS |
| V29 | Delete/Backspace deletes selected cues; ↑/↓ move cue order in cue list | bundle JS |
| V30 | Cue list supports copy, cut, paste, move-up, move-down, delete | bundle JS cue panel |
| V31 | Dark "glass" skin only (light skin retired), 7 accent themes incl. custom hex | `index.html` inline script |
| V32 | Internationalisation with EN/VI strings; Vietnamese font subset shipped | asset table, `ui_strings` |
| V33 | App Support holds peer-backup group config + autosave | filesystem |

---

# 4. INFERRED FEATURES

| # | Feature | Inference basis | Why not VERIFIED |
|---|---|---|---|
| I1 | Cue dispatch is driven by the **native Rust scheduler**, not the webview | `cue_sched.rs`, `rec_osc_set`, `sched_prefire`, `sched_forget`, `clock-cues` event, `_pushNative()` | Not stepped through at runtime |
| I2 | The native `timecode-tick` event is the authoritative show clock; the UI mirrors it | `onTick` → `setCurrentFrame(e.total_frames)` guarded by `!ltc.reading && running` | Emission source inferred from Rust module, not traced |
| I3 | LTC can **drive** the transport (chase), overriding internal clock | `ltc.reading` gates transport shortcuts, `ltc_set_schedule`, `ltc_patch_schedule`, `body.ltcmode` CSS, "the show follows external timecode" CSS comment | Not exercised without an LTC source |
| I4 | Four 2056×43 layer-0 windows are fullscreen LED/cue output surfaces | geometry + layer 0 + no chrome | Not opened/interacted with |
| I5 | `follow*` fields implement follow-cue behaviour (delay in seconds, per-layer clip follow, auto) | field names + `Vt` modes + `Kt()` normaliser constraining `layer 1..999`, `secs 0..86400` | Semantics of each field not executed |
| I6 | `hold` cue mode keeps an OSC parameter asserted for `durationFrames`, `float` animates/keyframes it | `mode` enum + `keyframes` + `SchedHold(7)`/`SchedRamp(13)` structs | Not executed |
| I7 | Keyframes are `{min,max,curve,kf}` on floats (`struct Kf with 2 elements`, `SchedRamp with 13`) | serde field runs | Struct-to-field mapping is partial |
| I8 | Audio waveform peaks are computed in Rust (`audio_analyze.rs`) and cached on the music item as `peaks[]` | `audio_analyze` command + `peaks` persisted per music item | Algorithm/resolution unknown |
| I9 | Backup/peer feature shares timecode across machines in a group with a role and `follow` flag | `backup.rs` + `backup.json` contents | Protocol unknown |
| I10 | Web Remote serves a mobile UI + `/state` + `/clock` JSON + commands `play/pause/stop` | extracted `mobile.html/js` (`fetch('/state')`, `cmd('play')`), `web_server.rs` | Server disabled by default here, so routes returned 404 |
| I11 | Project media can be **embedded** (`audioData` data URL) as well as referenced (`musicId` → `musicLibrary[].dataUrl`) | `exportProject` strips `url`, nulls `audioData` only when `musicId` resolves | Storage policy per save mode not exercised |
| I12 | Frame rate is user-selectable and default 30 | `fps` default `30` in store, `[23.976,24,25,29.97,30]` for LTC | Defaults verified; UI range beyond LTC list inferred |

---

# 5. UNKNOWN FEATURES

| # | Unknown | Why it stays UNKNOWN |
|---|---|---|
| U1 | Exact native scheduler look-ahead window and late-event policy | Requires decompilation of `cue_sched.rs` (Hopper TCC-blocked) or live OSC capture |
| U2 | Whether MIDI **Time Code output** exists (vs. only MIDI note/CC I/O) | `midi.rs` + `midi_inject` confirmed; an MTC *encoder* has no confirmed string. `MTC` never appears. Must not be assumed |
| U3 | Whether OSC timecode in/out exists as a distinct feature | No `osc_timecode` string; `/composition/tempocontroller/tempo` is Resolume tempo, not TC |
| U4 | MIDI learn implementation | `midi_list`, `midi_set_enabled`, `midi_inject`, `resolume_midi_map` exist; a "learn" workflow string was not recovered |
| U5 | Waveform peak resolution / levels per second | `audio_analyze` present; numeric policy not recovered |
| U6 | Audio formats actually decodable end-to-end | `audio/mpeg` default mime in upload path; Asset strings list many mimes (those belong to a vendored `infer` crate, **not** proof of audio support). Only `audio/mpeg` is directly evidenced |
| U7 | Loop / playback-range semantics as a *project* concept | `loop` exists only as a **follow mode** (`Vt` set). A separate transport loop/range was not found → do **not** claim one |
| U8 | Snapping behaviour | `SNAP: 1.2` exists but is an audio drift **snap threshold in frames**, not UI snapping. UI snapping not evidenced |
| U9 | Cut/copy/paste for clips vs cues | Cue-list copy/cut/paste VERIFIED; clip-level cut/paste inferred from scissor mode + `clipsClipboard` but not fully mapped |
| U10 | Whether `29.97` is drop-frame or non-drop in the timeline | LTC list includes 29.97; there is a `// 29.97 drop-frame:` comment in CSS/JS, but DF timecode arithmetic for the main transport is not proven |
| U11 | Code signature / notarisation state | `codesign` could not query on this host |
| U12 | Exact mini-window contents | Window exists (500×500); rendering not readable on this model (no image input) |
| U13 | Licence enforcement strength (offline grace, machine binding) | Fields recovered; enforcement logic not decompiled |

---

# 6. PROJECT MODEL (VERIFIED)

Source: `validateProjectData` + `exportProject` + `_normalizeProject` in the bundle.

```
404timecode-project  (file: *.404tc, JSON)
├── __format: "404timecode-project"      // literal magic
├── version: 1
├── savedAt: ISO-8601
├── projectName: string
├── fps: number                          // integer frames/sec for the transport
├── offsetFrames: number                 // global timecode offset (frames)
├── activeFolderId: string
├── tracks: Track[]                      // top-level/legacy track list
├── folders: Folder[]                    // songs/shows; each owns its own tracks
├── cues: { [id]: Cue }
├── clips: { [id]: Clip }
├── musicLibrary: MusicItem[]
├── ltc: { ...settings }                 // minus reading/generating/locked
├── panels: {...}                        // UI panel layout
├── resolumeInstances: OscTarget[]       // minus connecting
├── oscInputs: OscInput[]
├── oscOutputs: OscOutput[]
└── oscAddresses: OscAddress[]
```

### Folder (song/show) — VERIFIED

```
Folder { id, isFolder:true, name, color, offsetFrames, children: cueId[], tracks: Track[] }
```
- `offsetFrames` is per-folder and is pushed natively via `tcSetOffset` when a folder starts.
- `children` is the ordered cue list for that folder.
- Default folder name: `store.mainFolderName` ("Main").

### Track — VERIFIED

```
Track { id, name, kind: 'video'|'audio', locked: boolean }
```
- Default new project: `V3, V2, V1` (video, in that order) then `A1` (audio).
- `kind` is normalised by `vn()`; anything else is coerced.

### Store-level state beyond the file — VERIFIED (runtime)

`_history`, `_future` (undo), `clipsClipboard`, `oscLog`, `followModes`, `blackmagic` (capture-card device state), `latency`-style diagnostics.

**Optional capture-card subsystem (INFERRED):** `blackmagic` state includes `videoDevices`, `activeDeviceId`, `quadDevices`, `inputs[{signal,resolution,fps}]`, `showPreview`, `quadMode`, `quads[4]`. This matches `NSCameraUsageDescription` "shows live video from connected capture cards". Whether it is functional in v3.0.1 or a preview stub is **UNKNOWN** — the `connectBlackmagic()` function injects **hard-coded sample inputs** (`SDI 1 1080p59.94`, …), which suggests it is at least partly a demonstration path.

---

# 7. TIMELINE MODEL (VERIFIED)

| Aspect | Finding | Status |
|---|---|---|
| Time unit | **Integer frames** throughout the domain model (`startFrame`, `durationFrames`, `triggerFrame`, `offsetFrames`, `total_frames`) | VERIFIED |
| Seconds | Derived only for display/audio: `frame / fps` | VERIFIED |
| Frame rate | `fps` in project, default **30**; LTC list `[23.976, 24, 25, 29.97, 30]` | VERIFIED |
| Timecode string | `HH:MM:SS:FF` rendered from `Math.floor(totalFrames / fps)` with `frames = totalFrames % fps` | VERIFIED |
| Timeline origin | `frame 0`; `offsetFrames` shifts displayed timecode | VERIFIED |
| Playhead | `currentFrame` in store; `seekTo(frame)` | VERIFIED |
| Zoom / scroll | UI-managed; `404tc.mini.zoom` persists mini zoom. Horizontal scale not recovered numerically | INFERRED |
| Snapping | **No UI snapping evidence.** `SNAP: 1.2` is the audio drift snap threshold in frames | VERIFIED (negative result) |
| Multi-select | `selectedClipIds[]`, `selectedCueIds[]`, `setClipsStartOnly(ids)` | VERIFIED |
| Drag / move | `move` remote op (`case 'move'`), pointer-drag handlers, `_beginEdit()` coalescing | VERIFIED |
| Trim / resize | `durationFrames` editing in inspector; `durationFrames: Math.max(1, …)` | VERIFIED |
| Cut / copy / paste | Cue list: full copy/cut/paste/move-up/move-down. Clips: `clipsClipboard`, scissor mode (`C`/`V`) | VERIFIED (cues) / INFERRED (clips) |
| Duplicate | `duplicate` UI action present | VERIFIED |
| Delete | Delete/Backspace on cue selection; trash action for clips | VERIFIED |
| Markers | **No marker concept found** (string count 0 for `marker`) | VERIFIED (negative) |
| Loop / range | **No transport loop found.** `loop` is a follow-cue mode only | VERIFIED (negative) |
| Cue ordering | Per-folder `children[]` array order; ↑/↓ reorder | VERIFIED |
| Scissor mode | `setScissorMode(true|false)` bound to `C`/`V` | VERIFIED |

## 7.1 The two clocks — the single most important finding

The reference app runs **two distinct time domains**, and the split is deliberate:

**(a) Browser side — presentation clock.** In `main.js`:

```js
var L = 0, ie = 30, R = false;                 // currentFrame, fps, running
function z(){                                  // tcStart() when NOT in Tauri
  R = true;
  let e = performance.now(), t = 0;
  const n = r => {
    if(!R){ I = null; return }
    let i = (r - e)/1000;
    for(e = r, t += i*ie; t >= 1; ){ L += 1, --t }
    oe();                                       // emit timecode to subscribers
    I = requestAnimationFrame(n);               // ← rAF, i.e. display refresh
  };
  I = requestAnimationFrame(n);
}
```

**(b) Native side — show clock.** When `window.__TAURI_INTERNALS__` exists, `onTick` subscribes to the native **`timecode-tick`** event and drives the UI:

```js
B.onTick(e => {
  const n = K.getState();
  if(!n.ltc.reading && n.running) n.setCurrentFrame(e.total_frames);
})
```

**Conclusion (VERIFIED by code):** the reference app **does not** use the rAF loop as the show clock in the packaged application. The rAF loop is a **mock/preview fallback** used only when Tauri is absent (the code path is guarded by `await F()` returning false, and every native call has a `console.log('[mock …')` branch). The authoritative frame counter is `total_frames` emitted by Rust.

**Assessment for our own design:** even so, the reference's *UI* frame counter still advances on `requestAnimationFrame` in preview mode, and the audio-sync monitor runs on a **100 ms `setInterval`**. Both patterns are acceptable for *display* and *supervision*, but neither is acceptable as the master clock for a cue scheduler. Our design must invert this: a native monotonic clock owns time; the UI only renders it.

## 7.2 Pause / resume / seek semantics (VERIFIED)

- `pause` → `transportMode:'paused'`, `running:false`; position is retained in `currentFrame`.
- `playSmart()` resumes; `tcStart()` is only issued on a *fresh* start after `tcStop() + tcSeek()`.
- `tcSeek(frame, {scrub})` clamps to `>= 0` and rounds to integer; `scrub` defaults **true**.
- Folder start sequence is explicit and ordered:
  `tcStop → tcSetFps(fps) → tcSetOffset(folder.offsetFrames) → tcSeek(frame) → set state → seekTo → _pushNative → tcStart`.
- `_ensureStopped()` performs: `tcStop`, `tcSeek(0)`, stop LTC generation, `releaseAllHolds()`, `resetFired()`.

That `releaseAllHolds()` is important: **hold-mode cues must be released on stop**, otherwise parameters stay asserted in Resolume.

---

# 8. CUE MODEL (VERIFIED)

```
Cue {
  id
  name: string                    // default "Cue"
  protocol: 'OSC' | 'MIDI'        // default 'OSC'
  oscAddress: string
  args: OscArg[]                  // default [{type:'int', value:1}]
  enabled: boolean                // default true
  durationFrames: number          // default 90, min 1
  triggerFrame: number            // default 0, min 0
  color: string                   // default 'var(--neon-green)'
  mode: 'trigger' | 'hold' | 'float'
}
```

`OscArg` is a serde **adjacently tagged enum** with `variant identifier` + `string` tag fields, and its `string` variant carries the value — i.e. `{ type: 'float'|'int'|'string', value: … }`.

**Mode selection is derived, not purely manual** (VERIFIED): on load, for cues whose mode is not already one of `trigger|hold|float`, the app inspects the OSC address's declared argument kind — a `float` typed address, or the presence of keyframes on any clip using that cue, promotes the cue to `float`; otherwise `trigger`.

**Hold/float support structures** (serde, VERIFIED by name and arity):

| Struct | Fields | Arity |
|---|---|---|
| `SchedClip` | `strict, ord` + … | 6 |
| `SchedHold` | `up` + … | 7 |
| `Kf` | `min, max, cur` + `kf` | 2 (+3) |
| `SchedRamp` | `layerexactpianoignoreColcueDur` + … | 13 |
| `SchedFollow` | `holds, ramps, follows` + … | 18 |
| `SchedFolder` | `machineCode` … | 6 |
| `SchedPatch` | `detail, num, val, str` … | 11 |
| `FolderPatch` | `errors, lastError, lastOkAgoMs, lastErrAgoMs, netmask, sameSubnet, via` | 7 |
| `Target` | `session, requestedDevice, fallbackToDefault`(?) | 2 |
| `SchedMsg` | `count, present, listenPort, localTarget, route` | 4 |
| `ProjectDoc` | … | 3 |
| `AudioRef` | `peaks, sampleRate` (context-adjacent) | 2 |
| `MeasureReq` | `audioId, clipAbsStart, audioOffset, maxMs, ltcChannel, advanceMs` … | 9 |

> Field-to-struct mapping above is **partial** (serde concatenates field names without repeated delimiters, so grouping is inferred where adjacent). The *names* and *arities* are VERIFIED; the *exact assignment of each name to each struct* is INFERRED for the ambiguous middle of the list. I flag this rather than overstate it.

---

# 9. AUDIO MODEL (VERIFIED + INFERRED)

## 9.1 What is verified

- **Engine:** HTML5 `Audio` elements, one pooled instance per music clip, always `preload='auto'`, `volume=1`.
- **Sink routing:** `setSinkId()` per element to a user-chosen `audioOutput` device (matched by label prefix) or the LTC `outputDeviceId`.
- **Sound check / unlock:** `AudioContext` created and resumed on first `pointerdown`/`keydown` (autoplay policy handling).
- **Per-clip sync state machine:** `_sync = { mode: 'idle'|'starting'|'locked', last: ms }`.
- **Monitoring constants (VERIFIED values):**

```js
var Oi = { SNAP: 1.2, SEEK_TOL: .08, PARK_TOL: .06, CHECK_MS: 500, PARK_MS: 120 };
```

  - `SNAP` = 1.2 **frames** — hard re-seek threshold when |audio − timeline| exceeds it.
  - `SEEK_TOL` = 0.08 s — re-seek threshold while user is actively scrubbing (`n - v < 400 ms`).
  - `CHECK_MS` = 500 — minimum interval between drift inspections per clip.
  - `PARK_TOL` = 0.06 s — tolerance before re-parking a paused element.
  - `PARK_MS` = 120 — minimum interval between parked re-alignments.
- **Supervision loop:** `K.subscribe(S)` plus `setInterval(…, 100)` while `running`.
- **Correction policy:** while `|error| > SNAP` → `currentTime = target`; otherwise leave alone; **`playbackRate` is always forced back to 1** (`t.playbackRate!==1 && (t.playbackRate=1)`) — i.e. the reference app does **not** do gradual rate-based drift correction; it snaps and holds rate at 1.0.
- **Transport change detection:** a 48 ms throttle (`n - b < 48`) guards the whole reconcile pass.
- **Start scheduling:** plays only when the playhead is inside `[startFrame, startFrame+durationFrames)` **and** the playhead is at/after the clip start; guard `.03 s` end margin; `AbortError` → `mode='idle'` (benign); other errors → `_blocked` + user-facing log `audio.startBlocked`.
- **Failure handling:** one automatic retry after 700 ms preserving `currentTime`; after that, log `audio.cannotLoadMusic`.
- **Waveform:** `peaks[]` persisted per music item; `audio_analyze` Rust command produces them; `audio_wave` command exists for PCM access. **Resolution/algorithm UNKNOWN.**
- **Trim / offset:** `audioOffset` per clip, expressed in **seconds** (`(clip.audioOffset||0)` added to the frame-derived time).
- **Formats:** only `audio/mpeg` is directly evidenced (default upload mime). Broader format support is **UNKNOWN**.

## 9.2 What this means for the verdict "same clock?"

**VERIFIED:** audio is **not** slaved to a separate timeline clock; it is re-aligned against the timeline frame position with an explicit, bounded correction loop. **INFERRED:** the reference therefore tolerates audio-element jitter by snapping rather than by steering.

**Design note (mine, not 404's):** snapping a media element while the show is running is audibly risky for music. A native `AVAudioEngine`/`AVAudioPlayerNode` under a shared host clock, scheduled ahead with sample-accurate render timestamps, removes the need to snap at all. That is the approach our application should take; it is a deliberate **improvement over** the reference, and must be documented as such rather than described as "same as 404".

---

# 10. MIDI MODEL (VERIFIED partial)

| Aspect | Finding | Status |
|---|---|---|
| Framework | CoreMIDI (`/System/Library/Frameworks/CoreMIDI.framework`) linked; `src/midi.rs` | VERIFIED |
| Device discovery | `midi_list` → `{ports, open}` | VERIFIED |
| Enable/disable | `midi_set_enabled {on}` — **MIDI input is off unless enabled** | VERIFIED |
| Input event | Tauri event `midi-in`, consumed by `onMidiIn` | VERIFIED |
| Raw injection | `midi_inject {port, bytes[]}` (test/inject path) | VERIFIED |
| Resolume MIDI map | `resolume_midi_map` command | VERIFIED |
| Cue protocol field | `protocol` can be `'MIDI'`; only one occurrence in bundle vs 11 for `OSC` → MIDI cues are a **secondary path** | VERIFIED (weak) |
| MIDI recording | `404tc.midiRec` localStorage key exists; `rec_osc_set` exists for OSC recording | INFERRED |
| Program change / CC / note specifics | Not enumerated in recoverable strings | UNKNOWN |
| MTC (MIDI Time Code) | `MTC` never appears; no encoder string found | **UNKNOWN — do not claim** |

---

# 11. OSC MODEL (VERIFIED)

| Aspect | Finding |
|---|---|
| Output targets | `resolumeInstances[] {id, name, host, port, connected}` — default `OSC Out 1` → `127.0.0.1:7001` |
| Output TX | `osc_send {host, port, address, args}` |
| Input | `oscInputs[] {id, name, host, port}` — default `OSC In 1` → `0.0.0.0:7000` |
| Listener lifecycle | `osc_start_listener {port}` — **explicit start only**; `osc_status` reports `[port|null, target]` |
| Forwarding | `osc_set_forward {on}` |
| Incoming event | `osc-in`; errors `osc-error`; status `osc_status` |
| Discovery | `osc_discover`, `osc_link_test`, `osc_route_check` |
| Recording | `rec_osc_set {on}` → `rec-osc` event (captures incoming OSC as cues) |
| Argument model | adjacently-tagged `OscArg` with `float` / `int` / `string` (implicit `bool` not evidenced) |
| Address templates | `*` wildcard substitution; presets `columns`, `clips`, `layer_opacity`, `decks` |
| `ignoreZero` | per-address flag: ignore argument 0 (used for `connect`/`select` style addresses) |
| Resolume parsing | layer/clip, column, group/column connect forms recognised for follow-cue logic |
| Network diagnostics | `netmask`, `sameSubnet`, `via`, `lastOkAgoMs`, `lastErrAgoMs` |
| Ports observed live | `40405` (LAN HTTP web remote), `47405` (loopback). **No OSC UDP socket was bound** at observation time → consistent with listener-off-by-default |
| Transport | UDP (`rosc`, `src/socket.rs`, UDP framing) |

**Verified against the task's safety requirement:** OSC listener and web server are both **separate, explicit** commands. Nothing auto-listens on project open. This matches the requested "listener OFF by default" design goal, and our app should adopt the same invariant.

---

# 12. TIMECODE MODEL (VERIFIED)

| Aspect | Finding |
|---|---|
| Internal transport | Integer `total_frames`; `fps`; `offsetFrames` |
| Timecode format | `HH:MM:SS:FF` |
| Frame rates (LTC input) | `23.976, 24, 25, 29.97, 30` — hard list `cp` |
| Frame rates (transport) | any integer ≥ 1 via `tc_set_fps` (`Math.max(1, Math.round(fps))`) |
| Drop-frame | A `// 29.97 drop-frame:` comment exists in the UI code and CSS; **DF arithmetic is not proven** |
| LTC input | Rust decoder `ltc_decode.rs`; CoreAudio input device + channel/stereo-pair selection; `ltc_start_read(cfg)`, `ltc_stop`, `ltc_status` |
| LTC events | `ltc-frame`, `ltc-cues`, `ltc-stop`, `ltc-status` |
| LTC drives transport | Yes — when `ltc.reading` is true, manual transport shortcuts are disabled and the UI enters `body.ltcmode` |
| LTC scheduling | `ltc_set_schedule`, `ltc_patch_schedule`, `ltc_clear_schedule` — cue schedules are **pushed to the native LTC chaser** |
| LTC measurement | `ltc_measure`, `ltc_set_comp`, `scope_set` (calibration/scope) |
| LTC failure strings | "cannot start LTC thread: no audio input device found", "no audio input device", "no audio arrived from that input", "the LTC stopped during the…", "the audio input did not open within 6…" |
| MTC output | **UNKNOWN** (not evidenced) |
| OSC timecode | **UNKNOWN** (not evidenced) |
| Timecode sharing | Peer backup: `group`, `role`, `peers`, `follow` — multi-machine timecode distribution (INFERRED protocol) |

---

# 13. PLAYBACK MODEL (VERIFIED)

```
                 ┌─────────────────────────────────────────┐
                 │  Rust: timecode.rs + cue_sched.rs        │
                 │  authoritative frame counter + scheduler │
                 └───────────────┬─────────────────────────┘
                                 │ event `timecode-tick` {total_frames}
                                 │ event `clock-cues`
                                 │ event `osc-in` / `osc-error`
                                 │ event `midi-in`
                                 │ event `ltc-frame` / `ltc-cues`
                                 ▼
                 ┌─────────────────────────────────────────┐
                 │  React store (zustand-like)              │
                 │  currentFrame, running, transportMode    │
                 │  → renders playhead, cue states          │
                 └───────────────┬─────────────────────────┘
                                 │ (supervision only, 100 ms)
                                 ▼
                 ┌─────────────────────────────────────────┐
                 │  HTMLAudioElement pool                   │
                 │  drift snap at |err| > 1.2 frames        │
                 └─────────────────────────────────────────┘
```

Source of truth: **native frame counter**. UI is a mirror. Audio is a follower that is snapped.

Transport state machine (VERIFIED names): `transportMode ∈ {stopped, playing, paused}`; flags `running`, `playingFolderId`, `playingSeq`, per-folder `folderPlayheads{}`.

Commands that move transport: `tcStart`, `tcStop`, `tcSeek`, `tcSetFps`, `tcSetOffset`, plus `_pushNative()` state push, plus `sched_prefire`/`sched_forget` to pre-arm/retire cue ids.

Cancellation/cleanup on stop: `releaseAllHolds()`, `resetFired()`, `_ensureStopped()`.

**Window independence:** because the clock lives in Rust, hiding/minimising the main window does not stop the show. In the preview (browser) fallback it *would*, because the clock is rAF — a known limitation of the mock path only.

---

# 14. WINDOW / UI MODEL (VERIFIED + INFERRED)

| Aspect | Finding | Status |
|---|---|---|
| Main window | 1667×1000, layer 0 | VERIFIED |
| Mini window | 500×500 at bottom-left, separate window, own geometry/zoom/pin persistence | VERIFIED |
| Mini window title | `404TimeCode · Mini` | VERIFIED (string) |
| Output surfaces | 4 × 2056×43 layer-0 windows | INFERRED (LED/fullscreen strips) |
| Always-on-top / pin | `404tc.mini.pin` | VERIFIED (persisted flag) |
| Fullscreen | ⌘F toggles Tauri window fullscreen, DOM fullscreen fallback | VERIFIED |
| Native menu | Built with `muda`; strings `&Copy`, `&Paste`, `Select &All`, `&Minimize`, `Toggle Full Screen`, `Hide Others`, `C&lose Window`, `Bring All to Front` | VERIFIED |
| Unresponsive guard | custom dialog: "The interface is not responding. Quit the application now? (unsaved changes will be lost)" | VERIFIED |
| Quit guard | native quit flow with unsaved-changes dialog | VERIFIED |
| Layout regions | `topbar`, `clockline`, `timeline-wrap`, `timeline-head`, `cue-bar`, `inspector`, `panels`, `views`, `folder`, `meters` | VERIFIED (CSS + JSX class names) |
| Cue bar | `cue-bar-fill`, `imminent`, `passed`, `selected` | VERIFIED |
| Theme | dark glass only, 7 accents, custom hex; CSS vars `--orange*`, `--accent-rgb` | VERIFIED |
| Playback across window hide | **continues** (native clock) | INFERRED (strong: clock is native) |

---

# 15. FILE FORMAT (VERIFIED)

**Decision (mine for the new app):** the reference uses a **single JSON document** with embedded base64 audio (`audioData`) or an external music library. For our application I will use a **package directory** with a manifest plus a media folder, because:

- large audio as base64 inside JSON inflates memory and makes atomic saves slow;
- a package gives us a natural place for waveform caches (which must be regenerable and therefore *not* part of the canonical document);
- relative media paths survive moving the show folder between machines — an explicit product requirement in the brief.

**Proposed on-disk shape for the new app** (design choice, not a 404 fact):

```
Show.4050show/                  (package)
├── project.json                # manifest: schemaVersion, timeline, tracks, cues, routes
├── media/                      # audio, copied or referenced (relative paths)
│   └── <sha256>.wav
├── cache/
│   └── peaks/<sha256>@<lvl>.pk # regenerable waveform pyramid
└── notes/                      # optional sidecar text
```

with `project.json` carrying `schemaVersion` and a `mediaReferences` table of `{id, relativePath | sha256, originalPath}` so a machine-specific absolute path is only a *fallback*, never canonical.

**Migration contract:** `schemaVersion` integer, monotonic; loader accepts `<= current`, runs ordered migrations, never silently drops unknown fields (preserve under `_unknown` for forward-compat round-trip).

---

# 16. KEYBOARD WORKFLOW (VERIFIED)

| Shortcut | Action | Source |
|---|---|---|
| `Space` | Play / Pause (smart; 180 ms debounce, ignores key repeat) | `Di()` |
| `Home` | Seek to frame 0 | `Di()` |
| `←` / `→` | Nudge −1 / +1 frame | `Di()` |
| `Shift+←` / `Shift+→` | Nudge −5 / +5 frames (one fps in some contexts) | `Di()`, timeline |
| `⌘N` | New project | `Di()` |
| `⌘O` | Open project | `Di()` |
| `⌘S` | Save | `Di()` |
| `⇧⌘S` | Save As | `Di()` |
| `⌘Z` | Undo | `Di()` |
| `⇧⌘Z` / `⌘Y` | Redo | `Di()` |
| `⌘F` | Toggle fullscreen | `Di()` |
| `C` | Scissor (cut) mode | `Di()` |
| `V` | Normal (pointer) mode | `Di()` |
| `Esc` | Cancel scissor / close dialog | multiple |
| `Delete` / `Backspace` | Delete selected cues | cue panel |
| `↑` / `↓` | Move selected cue up/down in list | cue panel |
| `⌘R`, `F5` | **Suppressed** (reload disabled) | `Di()` |

Shortcuts are disabled while `ltc.reading` (external timecode owns transport) and while focus is in a text field (`Ti()` guard).

---

# 17. PROPOSED ARCHITECTURE FOR THE NEW APP

## 17.1 Language and framework decision

I considered three options:

| Option | Verdict |
|---|---|
| **Swift / SwiftUI + AppKit** | **Chosen.** Native clock (`mach_absolute_time`/`DispatchTime`), `AVAudioEngine` with `AVAudioPlayerNode` render-timestamp scheduling, CoreMIDI with timestamped packets, `NWConnection`/POSIX UDP for OSC, `CoreText`/`CALayer` timeline. No webview in the timing path. |
| Rust core + web UI (like 404) | Rejected: inherits the webview/JS boundary for the UI, and the audio path would still be `AVAudioEngine` — so the Rust layer buys nothing for timing while costing IPC complexity. |
| Electron | Rejected: cannot meet real-time guarantees for show use. |

**Stack:** Swift 6 (strict concurrency), SwiftUI for the shell, **AppKit `NSView` + `CALayer` for the timeline** (SwiftUI cannot sustain 5,000 cue marks with drag/zoom), AVFoundation for audio, CoreMIDI for MIDI, `Network.framework` for UDP, `os.log` for diagnostics, SwiftPM for builds, XCTest for tests.

**Critical rule:** no `Timer`, no `DispatchQueue.asyncAfter`, no `CADisplayLink` in the timing path. The UI observes the engine; it never drives it.

## 17.2 Layer diagram

```
┌──────────────────────────────────────────────────────────────┐
│ UI (SwiftUI shell + AppKit timeline canvas)                  │
│  · observes EngineState via AsyncStream (coalesced, not per-frame for lists)
│  · sends Intent to Controller, never mutates engine state    │
└───────────────────────────────┬──────────────────────────────┘
                                │ Intents / observations
┌───────────────────────────────▼──────────────────────────────┐
│ ShowController (application state, undo/redo, document)       │
└───────────────────────────────┬──────────────────────────────┘
                                │
┌───────────────────────────────▼──────────────────────────────┐
│ PlaybackEngine           ←── single authority over time ──    │
│  ├── ShowClock        monotonic frame clock (rational time)   │
│  ├── CueScheduler     lookahead window, look-back guard      │
│  ├── TransportState   stopped/playing/paused + seek epochs    │
│  └── OutputRouter     SAFE/LIVE gate, per-destination enable   │
└──────┬──────────┬──────────┬──────────┬──────────────────────┘
       │          │          │          │
   AudioEngine  MidiEngine  OscEngine  TimecodeEngine
   (AVAudioEngine) (CoreMIDI) (UDP)    (LTC in/out, MTC out)
```

### Clock design (the core requirement)

- Time is kept as **`FramePosition` = (ticks: Int64, rate: RationalRate)** where `ticks` counts in a fixed high-resolution unit (e.g. 1/2400 of a frame for 24/25/30/…, or directly in *samples at a nominal rate*) and `RationalRate` preserves 30000/1001 for 29.97.
- The clock is advanced **only** by a monotonic source: `DispatchTime.now().uptimeNanoseconds` sampled once per scheduler pass, **not** by counting callbacks.
- Scheduler runs on a dedicated high-priority serial queue with a **look-ahead horizon** (default 120 ms) and an **idempotent fire ledger** keyed by `(cueID, occurrenceIndex)` so a late pass cannot double-fire or miss.
- UI gets a **coalesced** observation stream at ≤ 60 Hz for the playhead and ≤ 10 Hz for text readouts; cue lists are push-diffed, never rebuilt per frame.
- Pause stores `FramePosition` exactly; resume sets a new monotonic anchor without adding wall-clock elapsed during pause. `seek` bumps an **epoch** counter so in-flight scheduled events for the old epoch are dropped.

### Audio design

- One `AVAudioEngine`; one `AVAudioPlayerNode` per audio clip; `scheduleSegment` at a **sample-accurate** `AVAudioTime` computed from `hostTime` anchored to the show clock.
- No drift snapping during playback: the anchor + render timestamp is the sync mechanism.
- Waveform: compute peaks once, off-main, into a **multi-resolution pyramid** (e.g. 32/256/2048 samples per bin) persisted in `cache/`; renderer picks the level from pixels-per-second. Never re-decode on zoom.
- Formats: WAV/AIFF/CAF natively, MP3/M4A via `AVAudioFile`/`AVAssetReader`.

### MIDI design

- `MIDIClientCreate` + `MIDIInputPortCreateWithProtocol` (event-list) for timestamps in `mach_absolute_time` domain → converted to show frames. No polling.
- Output scheduling via `MIDISend` with `MIDITimeStamp` ahead of need.
- MIDI learn: match `(channel, status, data1)` from the last inbound packet, store as a binding on the cue/transport action.

### OSC design

- UDP socket created **only** when the user enables the listener; `SO_REUSEADDR` off, bound to the configured port on a dedicated queue; torn down on disable.
- RX parsing is allocation-light and never touches the main thread.
- TX: one `NWConnection`-free raw `sendto` socket per destination, destination table separate from cue payloads.
- **SAFE mode:** the router drops all TX and logs it. LIVE mode required for real output; never auto-enabled by opening a project.

### Persistence design

- `ProjectDocument` codable structs, `schemaVersion` first field, atomic write via temp file + `replaceItemAt`.
- Autosave mirror separate from user saves (like the reference's session mirror), with explicit recovery prompt on launch.
- Undo: snapshot-diff on the document with 900 ms coalescing for continuous gestures (matches the reference's coalescing window).

### Safety

- `OutputRouter` has `mode: .safe | .live` persisted per project but **defaulting to `.safe`**.
- On document open: no sockets, no MIDI output, no audio.
- A single visible SAFE/LIVE indicator; switching to LIVE requires a deliberate action and is logged.

## 17.3 What we deliberately do *better* than the reference

| Area | 404TimeCode | New app |
|---|---|---|
| Master clock | native Rust counter (good) but UI fallback is rAF and audio sync is a 100 ms polling snapper | monotonic native clock; audio scheduled at render timestamps; no polling in the fire path |
| Drift policy | snap `currentTime` at > 1.2 frames, rate forced to 1.0 | no snapping; anchor-based scheduling |
| Waveform | peaks array per track; resolution unknown | multi-level pyramid cache, zoom-independent |
| Project media | base64 embed or external library | package with relative media + content-addressed cache |
| Undo | snapshot with 900 ms coalesce | same concept, explicit per-gesture transaction IDs |
| Snapping/loop | absent | add only if we can verify it's wanted; **not** silently invented |

---

# 18. IMPLEMENTATION ROADMAP

Phase 1 → 11, each phase ends with build + run + test + regression + commit.

| Phase | Deliverable | Exit criteria |
|---|---|---|
| **0** | This report + evidence | Done |
| **1** | Architecture + data model | `ProjectDocument` + `FramePosition`/`RationalRate` + `TimelineModel` compiled; unit tests for frames/TC conversion incl. 29.97 |
| **2** | Project system | create/open/save/save-as/duplicate/rename/delete; package format; schemaVersion; round-trip test |
| **3** | Timeline | AppKit canvas: ruler, tracks V/A/R, clips, cues, playhead, zoom, scroll, drag, trim, multi-select; 5,000-cue perf test |
| **4** | Cue engine | trigger/hold/float; args; enabled; ordering; `releaseAllHolds` on stop; deterministic fire ledger tests |
| **5** | Audio | AVAudioEngine pool, sample-accurate scheduling, waveform pyramid, seek/trim/volume; pause/resume drift test |
| **6** | MIDI | discovery, in/out, learn, recording with monotonic timestamps, playback |
| **7** | OSC | UDP in/out, address book, Resolume templates, listener lifecycle, SAFE/LIVE gate, log |
| **8** | Timecode | internal clock, LTC input (CoreAudio), MTC out, frame-rate abstraction, DF handling |
| **9** | Playback integration | single engine drives audio+MIDI+OSC+UI+TC; epoch-based seek; window-hide test |
| **10** | UI polish + show operation | mini window (always-on-top), diagnostics panel, SAFE/LIVE, cue list |
| **11** | QA + perf + packaging | full matrix, 100/500/1000/5000 cue benchmarks, signed app bundle |

**Ordering rationale:** the clock and data model come first because every later subsystem subscribes to them. Audio (5) precedes cue integration (9) so the scheduling primitive is proven before composition.

---

# 19. QA PLAN

## 19.1 Behavioural test matrix (to be filled with real results per phase)

| Feature | Reference (404) | New app | Result |
|---|---|---|---|
| Open project | `*.404tc` JSON, `__format` validated | package manifest | pending |
| Save / Save As | ⌘S / ⇧⌘S, atomic | same | pending |
| Create cue | default OSC/trigger, dur 90f | same semantics | pending |
| Cue modes | trigger/hold/float | same | pending |
| Move cue | drag + inspector frame field | same | pending |
| Copy/cut/paste cue | cue list ops | same | pending |
| Undo/redo | ⌘Z / ⇧⌘Z, 900 ms coalesce | same | pending |
| Add V/A track | V3,V2,V1 + A1 defaults | configurable, no hard-coded single track | pending |
| Play | native clock authority | native clock | pending |
| Pause / Resume | position preserved, no time added | must preserve exactly | pending |
| Stop | tcStop + seek 0 + releaseAllHolds | same | pending |
| Seek | integer frame, scrub flag | epoch bump | pending |
| Audio sync | snap at 1.2 frames | render-timestamp scheduled | pending |
| Waveform zoom | peaks cached | pyramid cache | pending |
| MIDI in | `midi-in` event, off by default | off by default | pending |
| OSC listener | explicit start only | explicit start only | pending |
| OSC output | per-instance host/port | destination table | pending |
| Resolume templates | 4 presets + wildcards | same set | pending |
| LTC in | CoreAudio, 5 rates | same | pending |
| Window hide → playback | continues | must continue | pending |
| Mini window | 500×500, pin, own zoom | same | pending |
| Project reopen | state restored | same | pending |

## 19.2 Required automated tests

- **Time:** frame↔timecode for 23.976/24/25/29.97/30/50/59.94/60; DF vs NDF; 24 h rollover; negative clamp.
- **Clock:** 60 s play, pause 5 s, resume → position equals 60 s ± < 1 frame. (The acceptance test in the brief.)
- **Scheduler:** ordering at equal timestamps; idempotent fire ledger under delayed passes; epoch invalidation on seek; `releaseAllHolds` on stop.
- **Persistence:** round-trip equality; relative path resolution after moving the package; unknown-field preservation; migration from v1.
- **Undo:** each listed operation, plus coalescing of a continuous drag into one undo step.
- **OSC:** encoder/decoder for int/float/string/bool; wildcard template expansion; `ignoreZero`; malformed packet rejection.
- **MIDI:** packet parse/serialise; timestamp↔frame conversion; learn matching.
- **Performance:** 100/500/1000/5000 cues — timeline pan/zoom frame time, scheduler jitter, audio underrun count.

## 19.3 Performance acceptance thresholds

| Metric | Target |
|---|---|
| Scheduler tick jitter (p99) | < 2 ms |
| Cue fire latency from scheduled frame | < 5 ms |
| Timeline pan/zoom with 5,000 cues | ≥ 50 fps, no main-thread hitch > 16 ms |
| Audio underruns in 10-min run | 0 |
| Peak memory with 5,000 cues + 1 h waveform pyramid | < 600 MB |
| Idle CPU with listener off, transport stopped | < 2 % |

---

# 20. RISK REGISTER

| Risk | Mitigation |
|---|---|
| Hopper TCC block prevents deep Rust decompilation | Not required: command registry + serde schema + UI bundle already answer behaviour questions. If deeper detail is later needed, the user can grant Automation permission or install Ghidra |
| Over-fitting to the reference's weaker timing design | Deliberate divergences documented in §17.3; clock/audio design follows real-time requirements, not the reference |
| Inventing features not present (loop, snap, markers, MTC) | Phase 0 explicitly records these as absent/unknown; they will not be implemented unless separately requested |
| Licence/asset contamination | No 404 asset, icon, logo, string table, or source is copied. Only behavioural findings are carried forward. New app has its own name, bundle id, data model and UI |

---

# 21. EVIDENCE INDEX

| Artifact | Path |
|---|---|
| Full string inventory of the binary | `evidence/404/strings_all.txt` |
| Extracted frontend index | `evidence/404/assets/index.html` |
| Extracted React bundle (496,718 B) | `evidence/404/assets/main.js` |
| Web remote mobile UI + logic | `evidence/404/assets/mobile.html`, `mobile.js`, `mobile.css` |
| Windows/Resolume helper page | `evidence/404/assets/win.html`, `win.bat` |
| Captured localStorage DB | `evidence/404/localStorage.sqlite3` |
| Peer-backup config | `evidence/404/backup.json` |

**Not modified:** `/Applications/404TimeCode.app` untouched. No preference, database, project or system setting was altered. The only writes were to this workspace's `docs/` and `evidence/`, plus temporary files under `/tmp`.

---

# 22. PHASE 0 VERDICT

Phase 0 exit criteria are met for the scope that this environment permits:

- Environment identified.
- REA verified connected; target bound and hashed.
- Target identified at framework level **with proof**, not assumption.
- Behaviour recovered from authoritative strings, the literal IPC registry, the literal serde schema, and the byte-exact frontend — plus live runtime observation.
- Every finding classified VERIFIED / INFERRED / UNKNOWN, with an explicit list of things the reference does **not** have.
- Architecture proposed with a clock design that meets the stated real-time requirements and explicitly improves on the reference where the reference is weak.
- Roadmap and QA plan defined.

**No application code has been written.** Phase 1 may begin on approval.

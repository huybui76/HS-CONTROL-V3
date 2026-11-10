# PHASE 0 — 404TIMECODE REVERSE ENGINEERING (v2, evidence-reverified)

**Date:** 2026-11-11
**Subject:** `/Applications/404TimeCode.app`, `com.team404.timecode` 3.0.1, arm64
**Subject SHA-256:** `37b8e44480a004d33decbaea2528807f561b897d874d31afa772bf22131bafc8`
**Method:** static artifact analysis (REA/Ghidra + extracted bundle) **and live workflow testing** of the running app via Accessibility-tree observation and synthetic HID events.
**Evidence:** `evidence/404/live/*.ax.txt` (AX snapshots), `evidence/404/live/clock-*.txt`, `evidence/404/live/osc-capture*.txt`.

> **Why this document exists.** A prior Phase 0 pass (`PHASE0-REVERSE-ENGINEERING.md`) reached a technology conclusion of "Swift/SwiftUI", which is **incompatible with the macOS + Windows requirement** in the brief. That conclusion has therefore been discarded. In re-verifying its *factual* claims against the artifact, **four claims were found to be wrong** and are corrected below. Everything retained here was re-checked against the binary, the extracted bundle, or the running app.

---

# 0. CORRECTIONS TO THE PRIOR PHASE 0 REPORT

These are not stylistic differences. Each was re-tested.

| # | Prior claim | Actual finding | Evidence |
|---|---|---|---|
| C1 | "OSC listener is OFF until explicitly started; nothing auto-listens on project open" | **WRONG.** The app starts the OSC UDP listener automatically on mount, whether or not a project is open. On a port conflict it raises a **blocking modal dialog**. | Bundle: `useEffect → B.oscStartListener(oscInputs[0].port \|\| 7000)`. Live: modal `Không mở được port OSC IN / UDP 7000: cannot listen on UDP port 7000: Address already in use (os error 48)` at launch; sockets `UDP *:40404` + `UDP 127.0.0.1:47404` bound by PID 33685/86891 at startup. |
| C2 | "Arrow keys nudge ±1 frame, Shift+Arrow ±5 frames" | **WRONG for transport.** Transport arrows nudge **±1 second** / **±5 seconds**. A *separate* handler nudges selected **clips** by ±1 frame / ±1 fps. | Bundle `nudge=(e)=>s(max(0,pos+e*round(fps)))`; `let e=t.shiftKey?5:1`. Live: 3×`→` moved `00:00:00:00`→`00:00:03:00`. |
| C3 | "Cue `mode` ∈ trigger/hold/float" (UI assumed to say "hold") | Data model is `trigger\|hold\|float` but the **UI labels `hold` as "Piano"** and adds a distinct **Trigger/Piano/Float** segmented control. There is also a 4th MIDI-REC header mode set `auto\|trigger\|hold` labelled `Auto/Trigger/Piano`. | AX: buttons `◉ Trigger`, `⌷ Piano`, `∿ Float`. Bundle: ``h={auto:`…`,trigger:`Trigger`,hold:`Piano`}[p]`` |
| C4 | "OSC args are float/int/string; bool not evidenced" | **`bool` is a first-class OSC arg type.** | Bundle: `type:\`bool\`` (2 sites), plus `float` (17), `int` (42), `string` (3). |
| C5 | "Four 2056×43 layer-0 windows are fullscreen LED/cue output surfaces" | **Not supported.** All four are `onscreen=false`, at origin `0,0`, 43 pt tall. Nothing in the shipped UI creates or addresses them (no window labels exist in the bundle; only `mini_toggle/mini_is_open/mini_set_state`). | `tools/winlist`; bundle window-command surface. Treat as **UNKNOWN** (likely helper/IME/offscreen host windows), **not** as a verified LED feature. |
| C6 | "Mini window is 500×500" | The app *creates* a 500×500 window that stays **offscreen**; the mini window the user actually gets is **787×435**, onscreen, titled `404TimeCode · Mini`, and it contains a **miniature of the real timeline editor**, not a stripped transport. | `tools/winlist` before/after clicking `MINI`. |

---

# 1. IDENTIFICATION — VERIFIED

| Property | Value |
|---|---|
| Bundle ID | `com.team404.timecode` |
| Version | 3.0.1 (short = bundle version) |
| Architecture | arm64 thin Mach-O (no x86_64 slice, no universal binary) |
| Size | 11,670,128 byte executable |
| Runtime | **Tauri 2** (`tauri-2.11.5`, `tauri-runtime-wry`, `tao-0.35`, `wry-0.55`) + WKWebView + React 19 + Vite |
| Native languages | Rust + Objective-C. **Zero Swift symbols.** |
| Linked frameworks | AppKit, Foundation, CoreMIDI, CoreAudio, WebKit, AudioUnit, CoreVideo, Carbon |
| Document type | `.404tc` → `404TimeCode Project`, role Editor, rank Owner |
| Declared permissions | Camera, Microphone (LTC), Local Network (OSC + Web Remote) |
| Sleep | `NSAppSleepDisabled = true` |
| Distribution | Trial build (edition gate present; **cannot save**) |

**App's own Rust modules** (from `src/*.rs` panic-location strings): `main`, `app`, `commands`, `timecode`, `cue_sched`, `ltc_decode`, `midi`, `osc_engine`, `resolume_map`, `bpm_link`, `audio_probe`, `audio_devices`, `audio_analyze`, `project_io`, `autosave`, `backup`, `web_server`, `window`, `menu`, `selftest`, `license`.

**Architectural reading (VERIFIED):** a thin React UI over a **native Rust real-time core**. Timecode, cue scheduling, LTC, MIDI, OSC and audio peak analysis all live in Rust. This is the single most important structural fact about the reference.

---

# 2. PROJECT MODEL — VERIFIED (exact serializer)

Recovered byte-exactly from `exportProject()` in the shipped bundle:

```jsonc
{
  "__format": "404timecode-project",   // literal magic, validated on load
  "version": 1,
  "savedAt": "ISO-8601",
  "projectName": "string",
  "fps": 30,
  "offsetFrames": 0,
  "tracks": [ /* Track[] */ ],
  "ltc": { /* settings minus reading/generating/locked */ },
  "panels": { /* UI layout */ },
  "folders": [ /* Folder[] */ ],
  "cues": { "<id>": Cue },
  "clips": { "<id>": Clip },          // `audioUrl` and `fired` stripped on export
  "musicLibrary": [ /* MusicItem[] minus url */ ],
  "resolumeInstances": [ /* OscTarget[] minus connecting */ ],
  "oscInputs": [ /* {id,name,host,port} */ ],
  "oscOutputs": [ /* {id,name,host,port} */ ],
  "oscAddresses": [ /* {id,preset,template,ignoreZero,color} */ ],
  "activeFolderId": "string"
}
```

Loader contract: `__format` must equal the literal; `folders` must be an array; `cues`/`clips` must be objects (not arrays); `musicLibrary` must be an array. Errors: `invalidEmpty`, `invalidNotProject`, `invalidFolders`, `invalidCues`, `invalidClips`, `invalidMusic`.

**Media policy (VERIFIED):** audio is either embedded as a `data:` URL in `audioData`, or referenced by `musicId` into `musicLibrary[].dataUrl`. On export, when a clip has a `musicId` that resolves in the library, its inline `audioData` is **nulled** (deduplicated). `url` fields (blob URLs) are always stripped — they are non-portable.

**Size limit:** a 30 s WAV (2.6 MB) becomes ≈3.5 MB of base64 *inside the JSON document*. This is a structural scalability limit of the reference format.

---

# 3. TIMELINE MODEL — VERIFIED

| Aspect | Finding |
|---|---|
| Time unit | **Integer frames** everywhere in the domain model |
| Storage | `startFrame`, `durationFrames`, `triggerFrame`, `offsetFrames`, `total_frames` |
| Default fps | 30 |
| LTC-supported rates | `[23.976, 24, 25, 29.97, 30]` |
| Track kinds | exactly `video` \| `audio` |
| Track fields | `{id, name, kind, locked}` |
| Folder fields | `{id, isFolder:true, name, color, offsetFrames, children: cueId[], tracks: Track[]}` |
| Default project tracks | `V3, V2, V1` (video) + `A1` (audio) |
| Zoom readout | live `px/f` shown in the timeline footer (observed `3.88 px/f`, `4.00 px/f`) — this is an **exposed, measurable** zoom model |
| Selection | `selectedClipIds[]`, `selectedCueIds[]`; multi-select verified by "N đã chọn" in both the cue list and the timeline toolbar |
| Track lock | per-lane lock toggle ("Khóa lane") |
| Move / trim | pointer-drag on clips; integer-frame quantisation on release |
| Scissor | `C` enters cut mode ("Kéo: click vào clip cue để cắt — phần phía sau vết cắt sẽ bị xóa"), `V` returns to pointer |
| **Markers** | **ABSENT** (`marker`/`Marker` = 0 occurrences in the shipped bundle) |
| **Transport loop / range** | **ABSENT**. `loop` exists only inside the follow-mode set `{loop, bounce, random, once, hold}` |
| **UI snapping** | **ABSENT as a distinct feature.** The identifier `SNAP:1.2` is an **audio drift threshold in frames**, not a timeline snap |
| Undo/redo | snapshot-based, ~900 ms coalescing (`_beginEdit`/`_flushEdit`) |

---

# 4. CUE MODEL — VERIFIED

```
Cue {
  id, name,                          // default "Cue mới"
  protocol: 'OSC' | 'MIDI',
  mode: 'trigger' | 'hold' | 'float', // UI labels: Trigger | Piano | Float
  oscAddress: string,
  args: OscArg[],                     // {type:'float'|'int'|'string'|'bool', value}
  enabled: boolean,
  durationFrames: number,             // default 90
  triggerFrame: number,
  color: string
}
```

Observed live defaults for a new cue: name `Cue mới`, start `00:00:00:11`, length `00:00:03:00` (= 90 frames @30fps), checkbox "Bật (gửi khi connect / auto trigger)" checked, colour `#46f0b0`, OSC output scope dropdown defaulting to *"Tất cả OSC out"*.

**Mode semantics (UI wording is the authority):**
- **Trigger ⌷→ "◉ Trigger"** — send once at the trigger frame.
- **Piano ("⌷ Piano", data `hold`)** — assert a value and hold it for `durationFrames`; released on stop (`releaseAllHolds`).
- **Float ("∿ Float")** — keyframed parameter ramp.

**Dead-output diagnostics (VERIFIED live):** if a cue targets an OSC output that is switched off, the inspector states it explicitly:
> "Không gửi tới OSC Out 1 (127.0.0.1:7001) — đang TẮT trong Địa chỉ OSC. Bấm nút Kết nối (● BẬT) của nó để gửi kèm."

That "will not send" pre-flight is a good pattern and is adopted for the new app.

**Resolume address semantics (VERIFIED in UI copy):** follow/cut behaviour applies only to clip-enable (`…/clips/N/connect`) and column-enable (`…/columns/N/connect`, `…/groups/G/columns/N/connect`) addresses.

---

# 5. AUDIO MODEL — VERIFIED (including live measurement)

| Aspect | Finding |
|---|---|
| Playback engine | HTML5 `Audio` element pool — **one element per music clip** |
| Sink routing | `setSinkId()` per element |
| Formats accepted | `audio/*,.mp3,.wav,.aac,.m4a,.flac,.ogg,.aiff,.aif` (file input `accept`) |
| Waveform | `peaks[]` persisted per music item; `Ss` renders peaks directly from the array |
| Drift constants | `SNAP 1.2` frames (hard re-seek), `SEEK_TOL 0.08 s`, `PARK_TOL 0.06 s`, `CHECK_MS 500`, `PARK_MS 120` |
| Correction policy | while `abs(error) > SNAP` → `currentTime = target`; `playbackRate` forced to 1 |
| Supervision | 100 ms `setInterval` + 48 ms throttle on the reconcile pass |

**Assessment (design opinion, clearly labelled):** polling a media element every 100 ms and hard-seeking when it slips more than 1.2 frames is audible on music. This is the reference's weakest subsystem. The new app should schedule audio **sample-accurately against a render clock** and never re-seek during playback except on explicit seek.

**Live audio-import test:** imported `tone-30s.wav` via the native Open dialog → the item appeared in the music list with duration and peaks preview. **Audio → timeline placement could NOT be completed** (see §11 limitations).

---

# 6. MIDI MODEL — VERIFIED / UNKNOWN

| Aspect | Status |
|---|---|
| Framework | CoreMIDI (linked) — VERIFIED |
| Discovery / enable | `midi_list`, `midi_set_enabled` — VERIFIED (strings) |
| Inbound event | Tauri event `midi-in` — VERIFIED |
| Injection / test | `midi_inject {port, bytes[]}` — VERIFIED |
| **MIDI REC** | UI panel exists with per-lane header mode set `Auto / Trigger / Piano` and a `● REC` arm control — VERIFIED (AX + bundle) |
| Cue `protocol:'MIDI'` | VERIFIED |
| **MTC output** | **ABSENT / UNKNOWN.** `MTC` = 0 occurrences in the shipped UI bundle. Do **not** claim it exists. |
| Note/CC/PC message grammar | UNKNOWN (not enumerable from shipped UI text) |
| MIDI learn workflow | UNKNOWN |

**Hardware limitation for this pass:** `system_profiler SPMIDIDataType` reports **no MIDI devices** attached to this machine, so input/output latency could not be measured against the reference. This must not be reported as "tested".

---

# 7. OSC MODEL — VERIFIED (corrected)

| Aspect | Finding |
|---|---|
| Output targets | `resolumeInstances[] {id,name,host,port,connected}`, default `OSC Out 1 → 127.0.0.1:7001` |
| Output TX | `osc_send {host, port, address, args}` |
| Input | `oscInputs[]`, first input's port (default **7000**) |
| **Listener lifecycle** | **Auto-started on mount** with a **blocking error modal** on failure |
| Forwarding | `osc_set_forward {on}` |
| Events | `osc-in`, `osc-error`, `osc_status` |
| Discovery | `osc_discover`, `osc_link_test`, `osc_route_check` |
| Recording | `rec_osc_set {on}` → `rec-osc` |
| Arg types | `float`, `int`, `string`, **`bool`** |
| Address templates | wildcard `*`; presets `columns`, `clips`, `layer_opacity`, `decks`; per-address `ignoreZero` |
| Transport | UDP (`rosc`) |

**Live wire capture (new evidence).** With my own UDP listener bound on `7001`, clicking **Kết nối** on `OSC Out 1` produced exactly one datagram:

```
/composition/tempocontroller/tempo ,s  →  0x3f ("?")
host 127.0.0.1:55975, 44 bytes
```

So "connect" performs a **reachability probe**, not just a UI flag. **No cue datagram was captured** because the trial's inspector flow did not commit the typed address (see §11). The TX path is proven; full cue delivery is **PARTIAL**.

**Second live finding — the app auto-binds `7000` at launch.** Because `hs-control` already held `UDP *:7000`, 404TimeCode failed to bind and showed the modal. This is a genuine **reliability defect class** the new app must not reproduce: a show app must never let an optional listener block startup, and must never surface a modal at launch for a background subsystem.

---

# 8. TIMECODE MODEL — VERIFIED

| Aspect | Finding |
|---|---|
| Internal transport | integer `total_frames`, `fps`, `offsetFrames` |
| Display | `HH:MM:SS:FF` |
| Global offset | `OFFSET` field, format `hh:mm:ss:ff` |
| Per-folder offset | every folder has its own OFFSET (`hh:mm:ss:ff`) |
| LTC input | CoreAudio input channel / stereo pair; `ltc_start_read`, `ltc_stop`, `ltc_status`; events `ltc-frame`, `ltc-cues`, `ltc-stop`, `ltc-status` |
| LTC drives transport | yes — while `ltc.reading`, manual transport is gated and `body.ltcmode` styling applies |
| Drop-frame | UI emits LTC rate `29.97` and the timing model is a single integer counter — **drop-frame arithmetic is not evidenced**. UNKNOWN. |
| MTC out | ABSENT/UNKNOWN |

**Measured clock accuracy on the reference (new evidence).** Sampling the displayed timecode at 30–60 Hz while playing:

| Window | Frames observed | Wall | Effective fps | Error |
|---|---|---|---|---|
| 15 s | 449 | 14.984 s | 29.9659 | −0.114 % |
| 60 s | 1800 | 59.987 s | **30.0065** | **+0.022 %** |

Interpretation: the reference's native clock is **accurate** (~20 ms drift per minute, within measurement noise). The per-frame sampling "jitter" I measured (mean interval ≈33.5 ms, sd ≈2.5–10 ms, p95 ≈40–46 ms) is **not** app jitter — it is quantization from polling the AX value faster than the UI repaints and from frame-boundary aliasing. **Limitation stated explicitly:** AX polling cannot measure sub-frame scheduling jitter. Sub-millisecond scheduler measurement requires an in-process instrumented prototype (Phase 2), not black-box UI sampling.

---

# 9. PLAYBACK MODEL — VERIFIED

```
native Rust: timecode.rs + cue_sched.rs
        │  events: timecode-tick {total_frames}, clock-cues
        ▼
React store (currentFrame, running, transportMode ∈ stopped|playing|paused)
        ▼
HTMLAudioElement pool  ← 100 ms supervision, hard seek at |drift| > 1.2 frames
```

**The UI is not the clock.** Directly tested:

| Test | Result |
|---|---|
| Play → Pause | position frozen exactly (`00:03:42:09` stable over 3 s) — PASS |
| Pause → Play | resumed from the same position — PASS |
| Stop | reset to `00:00:00:00` — PASS |
| Home | seek to 0 — PASS |
| Hide the whole app for 3 s while playing | clock advanced `00:00:06:02` → `00:00:10:09` — **PASS: playback survives loss of visibility/focus** |
| Mini window open while main plays | mini clock advanced `77:20` → `80:07` → `82:07` — **PASS: one clock, two windows** |

**Cleanup contract on stop (VERIFIED by names):** `releaseAllHolds()`, `resetFired()`, `_ensureStopped()` = `tcStop + tcSeek(0) + stop LTC gen + release holds + reset fired set`. Releasing held ("Piano") values on stop is essential and is adopted by the new app.

---

# 10. WINDOW / UI MODEL — VERIFIED

| Item | Finding |
|---|---|
| Main window | 1600–1667 × 972–1000 |
| Mini window | **787×435**, title `404TimeCode · Mini`, contains a real miniature timeline editor: `▶ ❚❚ ■`, 📌 pin, folder switcher, `↶ ↷`, `⧉` duplicate, `✂` cut, `⎘` copy, `🗑` trash, zoom `− / +`, current/next/remaing readouts |
| Offscreen windows | one 500×500 (unused), four 2056×43 at origin (purpose UNKNOWN) |
| Layout regions | topbar, clock line, counters, timeline header, cue list, inspector, panels |
| Language | **Vietnamese UI by default on this machine** (EN/VI shipped) |
| Unsaved-changes guard | modal with `Không lưu` / `Hủy` / `Lưu và tiếp tục` — VERIFIED live |
| Trial gate | modal `Bản dùng thử (TRIAL) không lưu được show` with `OK` / `Nhập key` — VERIFIED live |
| Unresponsive guard | "The interface is not responding. Quit now? (unsaved changes will be lost)" |

---

# 11. TEST HONESTY: WHAT I COULD NOT EXECUTE

These are **not** claims of absence. They are blockers with named causes.

| Blocked step | Cause | Consequence |
|---|---|---|
| **Save / Save As / Close / Reopen** | Trial build refuses to write shows; autosave dir stays empty | The documented format is recovered from the **serializer** (authoritative), but no real `.404tc` file was produced by me |
| **Audio → timeline drop** | Placement uses HTML5 `onDrop` on the lane. CGEvent cannot synthesize an HTML5 DragEvent, and the music card's only other handler is `onDoubleClick → open notes` | Clip creation, waveform rendering in the lane, and click-drag/trim of an audio clip are **UNVERIFIED** |
| **MIDI in/out latency** | No MIDI device attached | MIDI timing against the reference **UNVERIFIED** |
| **LTC chase** | No LTC source available | LTC transport ownership **UNVERIFIED** (model VERIFIED only) |
| **Cue OSC delivery end-to-end** | Inspector text entry + commit was unreliable under synthetic events (address not committed, save-gate modal interleaved) | "Connect probe" TX is VERIFIED; per-cue TX is **PARTIAL** |
| **Sub-ms scheduler jitter** | AX polling cannot resolve it | Deferred to Phase 2 in-process instrumentation |

---

# 12. FEATURE CLASSIFICATION

### VERIFIED
Tauri2/WKWebView/React19 runtime · Rust real-time core with per-domain modules · integer-frame timeline · folders→tracks→clips + cue dictionary · `.404tc` JSON with `__format`/`version:1` exactly as §2 · tracks `video|audio` with `locked` · cue modes `trigger|hold(Piano)|float` · OSC args `float|int|string|bool` · Resolume address templates with `ignoreZero` · OSC TX probe on connect · OSC listener auto-start on mount with blocking modal on failure (defect) · MIDI REC panel with `Auto/Trigger/Piano` · audio element pool + 1.2-frame snap policy · waveform `peaks[]` persisted · play/pause/resume/stop/seek exact semantics · playback survives window hide · mini window is a real editor with its own transport, one shared clock · undo/redo ~900 ms coalescing · unsaved-changes and trial modals · Vietnamese-first UI with EN/VI.

### INFERRED
Native scheduler look-ahead window and late-event policy · hold/float release semantics beyond `releaseAllHolds` · `follow*` fields implementing follow cues · waveform peak resolution · peer/backup timecode sharing protocol · whether `29.97` is drop-frame · meaning of the four 2056×43 offscreen windows.

### UNKNOWN
Exact scheduler constants · MIDI message grammar · MIDI learn · LTC decoder robustness · encryption/signing of licence · behaviour on show > 2 h · memory behaviour with embedded base64 media.

### ABSENT (checked, zero occurrences)
Markers · transport loop/range · dedicated UI snapping mode · MTC output · OSC timecode channel · Swift runtime.

---

# 13. WHAT THE NEW APP MUST KEEP, FIX, AND NOT INVENT

**Keep (parity):** folders-as-songs, integer-frame model, trigger/Piano/float cue modes, per-cue args with four types, hold-release on stop, transport instantly reflecting a native clock, mini window sharing one clock, Resolume address templates, save-gate and unsaved-changes guards, pre-flight "will not send" diagnostics.

**Fix (documented improvements, not parity):**
1. **No launch-time blocking modal for a background subsystem.** OSC bind failure must be a non-modal, dismissible status with retry.
2. **No 100 ms polling + hard audio re-seek.** Schedule against the render clock.
3. **No base64 audio inside the project document.** Package + relative media + content-addressed cache.
4. **No far-future offscreen windows.** Create auxiliary surfaces lazily and destroy them.

**Do not invent:** markers, loop/range, snapping, MTC, OSC timecode. If any is added later it must be labelled **NEW FEATURE** and kept out of the parity gate.

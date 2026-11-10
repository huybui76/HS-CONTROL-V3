# 404TimeCode Feature Matrix — Phase 0

Every row carries an evidence class. `—` = not applicable / not present.

Legend: **V** = VERIFIED · **I** = INFERRED · **U** = UNKNOWN · **N** = verified ABSENT

| # | Feature | Observed behaviour | Evidence | Class |
|---|---|---|---|---|
| 1 | App identity | native arm64 app, `com.team404.timecode` 3.0.1, minos 11.0 | Info.plist, `file`, `otool` | V |
| 2 | Framework | Tauri 2 + WKWebView + React 19 + Vite; Rust core | crate paths, extracted JS | V |
| 3 | Deep providers | Hopper present but TCC-blocked; Ghidra absent | REA `binary_session` | V |
| 4 | Bundle resources | only `icon.icns`; app assets embedded in binary | `find`, asset extraction | V |
| 5 | Project extension | `.404tc`, "404TimeCode Project", Editor/Owner | Info.plist | V |
| 6 | Project magic | `__format: "404timecode-project"`, `version: 1` | `exportProject` | V |
| 7 | Project validation | rejects wrong magic, non-array folders, bad cues/clips/music | `validateProjectData` | V |
| 8 | Project fields | projectName, fps, offsetFrames, tracks, ltc, panels, folders, cues, clips, musicLibrary, resolumeInstances, oscInputs, oscOutputs, oscAddresses, activeFolderId | `exportProject` | V |
| 9 | Hierarchy | Project → folders(songs) → tracks → clips; cues are a flat dictionary referenced by clips | normaliser | V |
| 10 | Default project | folder "Main"; tracks `V3,V2,V1` (video) + `A1` (audio) | `function On()` | V |
| 11 | Track kinds | exactly `video` and `audio` | `vn()` coercion | V |
| 12 | Track fields | id, name, kind, locked | normaliser | V |
| 13 | Folder fields | id, isFolder, name, color, offsetFrames, children[], tracks[] | normaliser | V |
| 14 | Cue fields | id, name, protocol, oscAddress, args[], enabled, durationFrames, triggerFrame, color, mode | normaliser | V |
| 15 | Cue defaults | protocol `OSC`, enabled true, args `[{int,1}]`, duration 90f, trigger 0f | normaliser | V |
| 16 | Cue modes | `trigger`, `hold`, `float` | enum set + count | V |
| 17 | Mode auto-promotion | float if address arg is float or clip has keyframes | normaliser | V |
| 18 | Clip fields | folderId, track, startFrame, durationFrames, cueId/musicId, isMusic, keyframes, audioOffset, audioData, peaks, note, startOnly, hidden, follow* | normaliser | V |
| 19 | Time unit | integer frames everywhere | schema | V |
| 20 | Timecode string | HH:MM:SS:FF from floor(total/fps), total%fps | clock fn | V |
| 21 | Transport fps | any int ≥ 1; default 30 | `tcSetFps`, store | V |
| 22 | LTC fps list | 23.976, 24, 25, 29.97, 30 | `var cp=[...]` | V |
| 23 | Drop-frame arithmetic | comment present; arithmetic unproven | `// 29.97 drop-frame:` | U |
| 24 | Offset | global `offsetFrames` + per-folder `offsetFrames` | `tcSetOffset` | V |
| 25 | Playhead | `currentFrame`; `seekTo(frame)` | store | V |
| 26 | Native show clock | `timecode-tick` event `{total_frames}` drives UI | `onTick` guard | V |
| 27 | UI fallback clock | rAF loop with fractional accumulator, Tauri-absent only | `function z()` | V |
| 28 | Audio supervision | 100 ms `setInterval` + store subscribe, 48 ms throttle | `ki()` | V |
| 29 | Audio sync constants | SNAP 1.2f, SEEK_TOL .08s, PARK_TOL .06s, CHECK_MS 500, PARK_MS 120 | `var Oi` | V |
| 30 | Drift policy | hard `currentTime` snap; `playbackRate` forced to 1.0 | `ki()` | V |
| 31 | Audio retry | one retry after 700 ms preserving currentTime | `ki()` | V |
| 32 | Audio sink routing | `setSinkId` per element to chosen output | `ki()` | V |
| 33 | Audio autoplay unlock | AudioContext resume on pointerdown/keydown | `D()` | V |
| 34 | Waveform peaks | `peaks[]` per music item, produced by `audio_analyze` | command + schema | I |
| 35 | Waveform resolution | unknown | — | U |
| 36 | Audio formats | only `audio/mpeg` evidenced | upload default mime | U |
| 37 | Transport states | stopped / playing / paused | `transportMode` | V |
| 38 | Play | tcStop→setFps→setOffset→seek→state→pushNative→tcStart | start fn | V |
| 39 | Pause | retain position, running=false | transport | V |
| 40 | Resume | `playSmart()` without tcStop | `Di()` | V |
| 41 | Stop | tcStop + seek 0 + releaseAllHolds + resetFired | `_ensureStopped` | V |
| 42 | Seek | integer, ≥0, scrub flag default true | `tcSeek` | V |
| 43 | Cue prearm | `sched_prefire(ids)` / `sched_forget(ids)` | commands | V |
| 44 | Hold release | `releaseAllHolds()` on stop | store | V |
| 45 | Undo/redo | snapshot `_history`/`_future`, 900 ms coalesce | store | V |
| 46 | Undo scope | folders, cues, clips, musicLibrary, fps, activeFolderId | `_snapshot` | V |
| 47 | Autosave | session mirror `v:3`, 1000 ms idle / 2500 ms playing | `qi()`/`Ji()` | V |
| 48 | Recovery | restore path / fallback / missing-media count, `setAside` | `pa()`, `autosaveStatus` | V |
| 49 | Save flow | save_project_file / read_project_file / save_dialog | commands | V |
| 50 | OSC output model | `resolumeInstances[] {id,name,host,port,connected}` | store | V |
| 51 | OSC output default | `OSC Out 1` → 127.0.0.1:7001 | store | V |
| 52 | OSC input default | `OSC In 1` → 0.0.0.0:7000 | store | V |
| 53 | OSC listener default | **OFF** — explicit `osc_start_listener` only | commands, missing UDP socket | V |
| 54 | OSC TX | `osc_send {host,port,address,args}` | API | V |
| 55 | OSC RX event | `osc-in`; errors `osc-error`; status `osc_status` | API | V |
| 56 | OSC forward | `osc_set_forward {on}` | API | V |
| 57 | OSC discovery/test | `osc_discover`, `osc_link_test`, `osc_route_check` | commands | V |
| 58 | OSC recording | `rec_osc_set {on}` → `rec-osc` | commands | V |
| 59 | OSC arg types | float, int, string (adjacently tagged) | `OscArg` | V |
| 60 | OSC bool arg | not evidenced | — | U |
| 61 | OSC presets | columns, clips, layer_opacity, decks (4) | store defaults | V |
| 62 | OSC templates | `*` wildcard; `/composition/{layers|columns|groups}/…/connect` | template fns | V |
| 63 | `ignoreZero` | per-address flag | store | V |
| 64 | OSC diagnostics | netmask, sameSubnet, via, lastOkAgoMs, lastErrAgoMs | serde | I |
| 65 | OSC transport | UDP | rosc + src/socket.rs | V |
| 66 | MIDI framework | CoreMIDI | linked framework | V |
| 67 | MIDI discovery | `midi_list` → {ports, open} | API | V |
| 68 | MIDI enable | `midi_set_enabled {on}` — off by default | API | V |
| 69 | MIDI input | `midi-in` event | API | V |
| 70 | MIDI inject/test | `midi_inject {port, bytes}` | API | V |
| 71 | MIDI Resolume map | `resolume_midi_map` | command | V |
| 72 | MIDI recording | `404tc.midiRec` key; mechanism unproven | localStorage | I |
| 73 | MIDI learn | not evidenced | — | U |
| 74 | MIDI program change | not evidenced | — | U |
| 75 | MTC output | **not evidenced** (MTC never appears) | strings | U |
| 76 | LTC input | CoreAudio device + channel/stereo-pair | module + UI | V |
| 77 | LTC start/stop/status | `ltc_start_read`, `ltc_stop`, `ltc_status` | commands | V |
| 78 | LTC events | ltc-frame, ltc-cues, ltc-stop, ltc-status | API | V |
| 79 | LTC drives transport | yes; shortcuts disabled while reading | `Di()`, CSS | V |
| 80 | LTC scheduling | `ltc_set_schedule`, `ltc_patch_schedule`, `ltc_clear_schedule` | commands | V |
| 81 | LTC calibration | `ltc_measure`, `ltc_set_comp`, `scope_set` | commands | V |
| 82 | LTC error states | no device / no audio / stopped / timeout 6s | strings | V |
| 83 | Peer timecode share | `backup.json {enabled,group,role,name,peers,follow}` | file | V |
| 84 | Peer protocol | unknown | — | U |
| 85 | Web remote | embedded tiny-http server, explicit start/stop | `web_server.rs` | V |
| 86 | Web remote default | **not serving** (404/403 observed) | curl probes | V |
| 87 | Web remote ports seen | 40405 (LAN), 47405 (loopback) | lsof | V |
| 88 | Web remote routes | `/state`, `/clock`, commands play/pause/stop (from mobile client) | mobile.js | I |
| 89 | Web remote client | mobile HTML/CSS/JS + Vietnamese strings + Montserrat subset | extracted assets | V |
| 90 | Web remote selftest | `web_selftest {port}` | command | V |
| 91 | Firewall helper | PowerShell script + macOS helper for OSC inbound | `win.bat`, `webFixFirewall` | V |
| 92 | Windows in app | main 1667×1000; mini 500×500; 4× 2056×43 layer-0 | CGWindowList | V |
| 93 | Output surfaces | 4 full-width strips = LED/fullscreen outputs | geometry | I |
| 94 | Mini window state | geometry, pin, zoom, zoom.s persisted | localStorage | V |
| 95 | Fullscreen | ⌘F toggles Tauri fullscreen, DOM fallback | `Ei()` | V |
| 96 | Native menu | muda menu with standard edit/window items | strings | V |
| 97 | Quit guard | unresponsive + unsaved-changes dialogs | strings | V |
| 98 | Themes | dark glass only; 7 accents + custom hex | index.html | V |
| 99 | i18n | EN/VI | assets, `set_ui_strings` | V |
| 100 | Licensing | edition, machineCode, expiresAt, offline grace, demo secs | serde fields | V |
| 101 | Capture cards | `blackmagic` state, quad mode, 4 inputs | store | V |
| 102 | Capture cards functional | `connectBlackmagic()` injects hard-coded sample inputs | store fn | U |
| 103 | Markers | **absent** | 0 hits for `marker` | N |
| 104 | Transport loop/range | **absent**; `loop` only a follow-cue mode | enum scope | N |
| 105 | UI snapping | **absent**; `SNAP` is audio drift threshold | constant use | N |
| 106 | Space = play/pause | yes, smart, 180 ms debounce | `Di()` | V |
| 107 | Arrow nudge | ±1 frame, Shift ±5 | `Di()` | V |
| 108 | Home | seek 0 | `Di()` | V |
| 109 | ⌘N/⌘O/⌘S/⇧⌘S | new/open/save/save-as | `Di()` | V |
| 110 | ⌘Z / ⇧⌘Z / ⌘Y | undo / redo / redo | `Di()` | V |
| 111 | C / V | scissor mode / normal mode | `Di()` | V |
| 112 | Delete/Backspace | delete selected cues | cue panel | V |
| 113 | ↑/↓ | reorder cue in list | cue panel | V |
| 114 | ⌘R / F5 | suppressed reload | `Di()` | V |
| 115 | Shortcut gating | disabled in text fields and during LTC reading | `Ti()`, `Di()` | V |
| 116 | Cue list ops | copy, cut, paste, move up/down, delete | cue panel UI | V |
| 117 | Clip clipboard | `clipsClipboard`, `cut` flag | store | V |
| 118 | Keyframes | `Kf {min,max,cur}`, `SchedRamp(13)` | serde | I |
| 119 | Follow-cue modes | loop, bounce, random, once, hold | `Vt` | V |
| 120 | Follow limits | layer 1..999, secs 0..86400 | `Kt()` | V |
| 121 | Diagnostics | `scope_set`, `ltc_measure`, `__404TC__.music()`, `__404TC__.musicEv` | API | V |
| 122 | Frame-rate independence | fps settable per project and per LTC session | commands | V |

## Summary counts

| Class | Count |
|---|---|
| VERIFIED | 100 |
| INFERRED | 7 |
| UNKNOWN | 12 |
| Verified ABSENT | 3 |

## The four things a careless clone would invent — and this app will not

1. **Timeline snapping** — the reference has none; `SNAP` is an audio constant.
2. **Transport loop / playback range** — no such feature; `loop` is a follow mode.
3. **Markers** — zero occurrences.
4. **MIDI Time Code output** — never referenced; only receipt of MIDI is evidenced. MTC must be a clearly-labelled new capability if we add it, not a "restored" one.

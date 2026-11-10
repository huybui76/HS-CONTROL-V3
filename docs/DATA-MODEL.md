# Reference Data Model & IPC Contract — 404TimeCode 3.0.1

Reconstructed from the shipped artifact. This is the **observed** model; it is a behavioural specification, not copied source. Our app will define its own types (§17 of the main report) but must reproduce these **semantics**.

---

## 1. Project document

```jsonc
{
  "__format": "404timecode-project",   // literal magic string, validated on load
  "version": 1,
  "savedAt": "2026-11-10T16:00:00.000Z",
  "projectName": "Untitled Workspace",
  "fps": 30,                            // integer transport frame rate
  "offsetFrames": 0,                    // global timecode offset
  "activeFolderId": "<id>",

  "tracks": [ Track ],                  // legacy/top-level track list
  "folders": [ Folder ],                // songs/shows — each owns tracks
  "cues":   { "<id>": Cue },
  "clips":  { "<id>": Clip },
  "musicLibrary": [ MusicItem ],

  "ltc": { /* settings; reading/generating/locked stripped on save */ },
  "panels": { /* UI layout */ },

  "resolumeInstances": [ OscTarget ],   // `connecting` stripped on save
  "oscInputs":  [ OscInput ],
  "oscOutputs": [ OscOutput ],
  "oscAddresses": [ OscAddress ]
}
```

**Load-time normalisation (all observed):**

| Field | Rule |
|---|---|
| `fps` | `> 0 ? value : 30` |
| ids | must be non-empty strings; duplicates are regenerated (8-char id) |
| `tracks` | if empty/absent → inherit top-level tracks; if still empty → default `V3,V2,V1,A1` |
| `folders` | if empty → one folder named `store.mainFolderName` |
| `offsetFrames` | `max(0, round(value))` |
| `children` | filtered to ids that exist in `cues`; duplicates removed across folders; orphan cues appended to folder[0] |
| `cues[id].enabled` | `!== false` (default true) |
| `cues[id].durationFrames` | `max(1, round(value ?? 90))` |
| `cues[id].triggerFrame` | `max(0, round(value ?? 0))` |
| `cues[id].oscAddress` | default `""` |
| `cues[id].args` | default `[{type:"int", value:1}]` |
| `cues[id].mode` | if not in {trigger,hold,float}: `float` when address arg is float **or** any clip has keyframes, else `trigger` |
| `clips[id].startFrame` | `max(0, round(...))` |
| `clips[id].durationFrames` | `max(1, round(value ?? fps))` |
| `clips[id].folderId` | if folder missing → `folders[0].id` |
| `clips[id].track` | if track missing → track of matching kind (audio for music) else `tracks[0]` |
| clip with no such cue and not music | **dropped** |
| music clip fields | `note, startOnly, hidden, follow, followSecs, followMode, followClips, followAuto` **deleted** |
| cue clip fields | `note`, `startOnly:true`, `hidden:true`, `follow:true`, `followSecs>0`, `followMode ∈ Vt`, `followClips`, `followAuto:true` kept only when truthy |
| `resolumeInstances[].port` | clamp `1..65535`, default `7001` |
| `oscInputs[].port` | clamp `1..65535`, default `7000` |
| `oscInputs[].host` | default `0.0.0.0` |

---

## 2. Folder (song / show)

```swift
struct Folder {
    var id: String
    var isFolder: Bool = true
    var name: String            // default "Folder"
    var color: String           // default var(--orange)
    var offsetFrames: Int       // >= 0
    var children: [String]      // ordered cue ids
    var tracks: [Track]         // own track stack
}
```

`offsetFrames` is *per folder*, pushed to the transport via `tc_set_offset` when that folder starts. This is how a song carries its own start timecode.

---

## 3. Track

```swift
struct Track {
    var id: String
    var name: String            // "V1".."V3", "A1", or free text
    var kind: TrackKind         // .video | .audio
    var locked: Bool
}
```

Default project track stack, in order: `V3(video), V2(video), V1(video), A1(audio)`.

`kind` is the only behavioural discriminator; there is no separate "cue track" type — cues live in the folder, and clips on any track reference a cue id.

---

## 4. Cue

```swift
enum CueMode { case trigger, hold, float }

struct Cue {
    var id: String
    var name: String                    // default "Cue"
    var protocol: CueProtocol           // .osc (default) | .midi
    var oscAddress: String              // default ""
    var args: [OscArg]                  // default [.int(1)]
    var enabled: Bool                   // default true
    var durationFrames: Int             // default 90, min 1
    var triggerFrame: Int               // default 0, min 0
    var color: String                   // default var(--neon-green)
    var mode: CueMode
}

// adjacently-tagged enum with a `string` value field
enum OscArg {
    case float(Double)      // {"type":"float","value":1.0}
    case int(Int)           // {"type":"int","value":1}
    case string(String)     // {"type":"string","value":""}
}
```

**Semantics:**
- `trigger` — fire once at `triggerFrame`.
- `hold` — assert the value for `durationFrames`, then release. Stop/re-seek must release all holds.
- `float` — keyframed ramp over the clip's `keyframes`.

---

## 5. Clip

```swift
struct Clip {
    var id: String
    var folderId: String
    var track: String
    var startFrame: Int
    var durationFrames: Int
    var isMusic: Bool

    // cue clip
    var cueId: String?
    var keyframes: [Keyframe]?
    var note: String?
    var startOnly: Bool?
    var hidden: Bool?
    var follow: Bool?
    var followSecs: Double?
    var followMode: FollowMode?         // loop|bounce|random|once|hold
    var followClips: [FollowClip]?
    var followAuto: Bool?

    // music clip
    var musicId: String?
    var audioOffset: Double?            // seconds
    var audioData: String?              // data: URL (embedded)
    var audioUrl: String?               // runtime only, stripped on save
    var audioDuration: Double?
    var peaks: [Double]?
}

struct Keyframe { var min: Double; var max: Double; var cur: Double; var curve: String }
struct FollowClip { var layer: Int; var secs: Double; var rel: Bool?; var mode: FollowMode? }
```

`audioOffset` is in **seconds**, added to the frame-derived target time — this is the mechanism that aligns a recorded music file that starts before/after its clip.

---

## 6. Music library item

```swift
struct MusicItem {
    var id: String
    var name: String
    var duration: Double        // seconds
    var size: Int
    var peaks: [Double]
    var dataUrl: String?        // `url` stripped on save
    var notes: [Note]?
}
```

`exportProject` removes `url` from every music item, and nulls `clip.audioData` when the clip's `musicId` resolves to a library item — i.e. **audio may live in the library or be embedded per clip, and the library wins**.

---

## 7. OSC structures

```swift
struct OscTarget   { var id: String; var name: String; var host: String; var port: Int; var connected: Bool }
struct OscInput    { var id: String; var name: String; var host: String; var port: Int }
struct OscOutput   { var id: String; var name: String; var host: String; var port: Int }

struct OscAddress {
    var id: String
    var preset: String        // columns | clips | layer_opacity | decks | custom
    var template: String      // may contain `*` placeholders
    var ignoreZero: Bool
    var color: String
}
```

**Default address book:**

| preset | template | ignoreZero | color |
|---|---|---|---|
| `columns` | `/composition/columns/*/connect` | true | `var(--orange)` |
| `clips` | `/composition/layers/*/clips/*/connect` | true | `var(--neon-green)` |
| `layer_opacity` | `/composition/layers/*/video/opacity` | false | `var(--neon-purple)` |
| `decks` | `/composition/decks/*/select` | true | `var(--neon-red)` |

**Recognised Resolume address forms** (used to derive follow-cue identity and defaults):

```
/composition/layers/{layer}/clips/{clip}/connect
/composition/columns/{column}/connect
/composition/groups/{group}/columns/{column}/connect
```

**Wildcard rule:** `*` in a template is replaced by `1` to derive a default address, and the declared argument kind of that address determines the default `OscArg` type (`int` → 1, `string` → "", else `float` → 1.0).

---

## 8. LTC settings

```swift
struct LtcSettings {
    var active: Bool
    var reading: Bool            // runtime only
    var generating: Bool         // runtime only
    var locked: Bool             // runtime only
    var inputDeviceId: String?
    var inputChannel: Int?       // "Input channel N"
    var stereoPair: (Int, Int)?  // "Stereo (a+b)"
    var outputDeviceId: String?
    var audioOutput: String?
    var compensationMs: Double?
}
```

Supported LTC rates: `23.976, 24, 25, 29.97, 30`.

---

## 9. Tauri IPC command registry (VERIFIED, exact)

Recovered verbatim from the binary's command string table:

```
save_project_file        read_project_file       save_dialog
audio_begin              audio_end               audio_abort
audio_get                audio_info              session_put_light
autosave_put_state       backup_set_config       backup_applied
backup_set_folder        audio_analyze           audio_wave
ltc_set_comp             ltc_measure             scope_set
osc_start_listener       osc_set_forward         midi_inject
bpm_link_state           rec_osc_set             sched_prefire
sched_forget             osc_route_check         osc_discover
osc_link_test            tc_seek                 tc_set_fps
tc_set_offset            ltc_start_read          ltc_patch_schedule
web_start                web_selftest            web_set_state
mini_toggle              mini_state              mini_set_state
mini_edit                set_ui_strings          open_site
```

Additional commands referenced by the UI layer:

```
osc_send      osc_status      osc_stop        midi_list
midi_set_enabled              tc_start        tc_stop
ltc_stop      ltc_status      ltc_set_schedule  ltc_clear_schedule
resolume_midi_map             web_stop        web_local_ip
web_list_ips  web_diag        web_fix_firewall
bpm_link_linked                autosave_status pending_open_path
session_put_light              audio_chunk
```

### Events (UI → subscription name)

| Event | Payload | Purpose |
|---|---|---|
| `timecode-tick` | `{total_frames, ...}` | authoritative show clock |
| `clock-cues` | cue state | scheduler output |
| `osc-in` | `{address, args, ...}` | incoming OSC |
| `osc-error` | error | OSC failures |
| `midi-in` | `{bytes/…}` | incoming MIDI |
| `rec-osc` | captured OSC | recording |
| `ltc-frame` | frame | LTC decoded frame |
| `ltc-cues` | cue state | LTC-chase cue output |
| `ltc-stop` | reason | LTC lost |
| `ltc-status` | `[generating, reading]`-style tuple | LTC state |
| `bpm-link` / `bpm-pads` | tempo/pad data | external tempo link |

---

## 10. Native scheduler serialised structs (serde, names + arity VERIFIED)

| Struct | Arity | Recovered field names in the run |
|---|---|---|
| `ProjectDoc` | 3 | — |
| `AudioRef` | 2 | `peaks, sampleRate` |
| `MeasureReq` | 9 | `audioId, clipAbsStart, audioOffset, maxMs, ltcChannel, advanceMs, score, ratio` + 1 |
| `SchedMsg` | 4 | `count, present, listenPort, localTarget, route` |
| `SchedClip` | 6 | `strict, ord` + 4 |
| `SchedHold` | 7 | `up` + 6 |
| `Kf` | 2 (+3) | `min, max, cur` + `kf` |
| `SchedRamp` | 13 | `layer, exact, piano, ignore, col, cueDur` + 7 |
| `SchedFollow` | 18 | `holds, ramps, follows` + 15 |
| `SchedFolder` | 6 | + 6 |
| `SchedPatch` | 11 | `detail, num, val, str` + 7 |
| `FolderPatch` | 7 | `errors, lastError, lastOkAgoMs, lastErrAgoMs, netmask, sameSubnet, via` |
| `Target` | 2 | `session`, + 1 |
| `BackupConfig` | — | `enabled, group, role, name, peers, follow` (matches `backup.json`) |
| `License` | — | `machineCode, licenseId, edition, issued, expires, expiresAt, hoursLeft, anyMachine, keyMasked, keyExpiresAt, productName, maxMachines, offlineUntil, offlineUntilAt, offlineDaysLeft, offlineSecsLeft, offlineWarn, shopUrl, accountUrl, demoStartedAt, demoSecsLeft, trialBuild, checkError, checkDetail` |
| `Beat` | — | `detail, num, val, str` |

> **Honesty note:** serde emits field names contiguously with no per-struct delimiter for many structs. Names and arities above are VERIFIED; the exact **assignment** of every name to its struct is INFERRED for the ambiguous middle of the list. Nothing in the design depends on an inferred assignment — only on the existence of hold/ramp/follow/patch concepts and their key fields.

---

## 11. Persisted runtime state (non-project)

| Location | Content |
|---|---|
| `~/Library/Application Support/com.team404.timecode/backup.json` | `{enabled, group, role, name, peers[], follow}` |
| `…/backup-id` | 16-hex-digit machine id |
| `…/autosave/boot.json` | boot counter |
| `…/autosave/audio/` | autosave audio blobs |
| localStorage `404tc.*` | `lang, layout, panels, notesLane, midiRec, mini.geom, mini.pin, mini.zoom, mini.zoom.s` |

Session mirror payload (autosave):

```jsonc
{ "v": 3, "at": 1731234567890, "path": "/abs/project.404tc",
  "dirty": false, "discarded": false, "project": { /* exportProject() */ } }
```

---

## 12. Behaviours our implementation must reproduce exactly

1. Integer-frame domain model; no float accumulation of show time.
2. Per-folder `offsetFrames` applied to the transport on folder start.
3. `trigger` / `hold` / `float` cue modes with **hold release on stop and seek**.
4. Cue pre-arm (`sched_prefire`) and retire (`sched_forget`) around transport changes.
5. Transport change sequence: stop → set fps → set offset → seek → state → resume.
6. Undo coalescing window of ~900 ms so a drag is one undo step.
7. OSC listener and MIDI input **off until explicitly enabled**.
8. SAFE/LIVE distinction before any real output (strengthening of the reference, which gates only OSC/MIDI enablement).
9. Resolume address book with wildcard templates and `ignoreZero` semantics.
10. Autosave mirror separate from the user's document, with an explicit recovery prompt.

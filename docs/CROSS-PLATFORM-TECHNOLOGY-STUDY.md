# CROSS-PLATFORM TECHNOLOGY STUDY

**Date:** 2026-11-11
**Requirement:** one show-control product, macOS + Windows (x64 **and** arm64), with a master clock that owns audio, MIDI, OSC and UI.

---

## 0. Method, and what I refuse to do

The brief forbids picking a stack out of habit before benchmarking. Two consequences:

1. **This document contains no winner.** It states requirements, scores feasibility from *evidence available on this host*, and defines exactly what the Phase 2 prototypes must prove. The decision gate (§34 of the brief) is satisfied only by `FINAL-TECHNOLOGY-DECISION.md`, which is written **after** the prototypes run.
2. **I record the evaluation environment honestly**, because it bounds what I can benchmark here.

### Evaluation environment (measured)

| Fact | Value |
|---|---|
| Host | macOS 15.8.1, Apple M1 Max, 10 cores, 32 GB |
| Windows availability | **No Windows machine or VM on this host** |
| Installed toolchains (at start) | Node 26.13.0, Swift 6.2.4, clang 17, CMake 4.3.3, Python 3.14 |
| **Absent** (at start) | Rust/cargo, .NET/dotnet, Flutter/Dart, Qt/qmake, Java/JDK, ninja, pnpm |
| Installed by me | Rust 1.99.1 (minimal profile) |
| Media tooling | ffmpeg present (usable for fixture generation) |
| Reference app | 404TimeCode 3.0.1 trial, arm64 |
| MIDI hardware | **none attached** |
| Networks | reachable (crates.io/npm/GitHub OK) |

**What this means:** Tauri, Rust-native and a native/iOS-style stack are directly benchmarkable here. Avalonia, Flutter and Qt are **not installed**, and installing Flutter (~1 GB + Android/iOS SDKs) or a Qt commercial stack to score them "1–10 by feel" would produce exactly the invented precision the brief forbids. So for those three I state **architectural** findings (which are decisive and evidence-based), and mark benchmark rows **NOT MEASURED** rather than guessing numbers.

**Windows is a hard blocker for Phase 13 QA.** Every Windows row in the platform matrix will be marked **UNVERIFIED — no Windows host available**, not "passes". I will not fabricate Windows results.

---

## 1. What this product actually requires

Derived from Phase 0 evidence, not from generic app-dev intuition.

| # | Requirement | Source | Why it kills or blesses a stack |
|---|---|---|---|
| R1 | Master clock must be **native and monotonic**, never a UI/rAF timer | 404's own UI is display-quantised; brief §18 | The clock must run in a thread/loop the UI cannot stall |
| R2 | Playback must survive window hide/minimise/focus loss | Verified on 404 | Rules out clock-in-webview designs unless separate thread |
| R3 | Audio must be **sample-accurate scheduled**, not polled and re-seeked | 404's 100 ms + 1.2-frame snap is audibly risky | Needs an audio API with render timestamps / low-latency callbacks |
| R4 | MIDI in/out with timestamps, device hot-plug | CoreMIDI/WinMM/WinRT | Needs native MIDI, not a browser shim |
| R5 | OSC UDP in/out with sub-ms scheduling and no blocking startup | 404 blocks launch on bind failure — must fix | Needs raw UDP socket control + non-blocking design |
| R6 | Timeline must render **5,000–10,000 cues** at 60/120 fps with drag, zoom, scroll | brief §6 | Needs GPU-composited or custom-drawn canvas; DOM nodes per cue will fail |
| R7 | Waveform pyramid, never re-decode on zoom | brief §7 | Needs off-thread decode + cache |
| R8 | Project format with migration, relative media, autosave/recovery | brief §20 | Needs a real serialization layer |
| R9 | SAFE/LIVE gate; no auto-output on open | brief §21 | Needs a single output router |
| R10 | macOS + Windows, x64 + arm64, signed installers, updater | brief §2, §16 | Needs a packaging story for both OSes |
| R11 | One core, no per-OS business logic | brief §2 | Core must be OS-agnostic |

**Priority order (from the brief):** SHOW RELIABILITY > TIMING > A/V SYNC > PERFORMANCE > UI.

---

## 2. The decisive architectural question

Every candidate is really an answer to one question:

> **Where does the timing-critical code live, and how does the UI talk to it?**

There are only three viable shapes:

- **(A) Native core + native-drawn UI in one process** — no FFI boundary in the timing path.
- **(B) Native core + web UI in one process** (Tauri, Electron+addon) — timing in the core, UI in a webview, IPC between.
- **(C) Managed core + managed UI** (Avalonia, Flutter) — timing in a managed runtime, UI in a managed toolkit.

404TimeCode is shape **(B)** and it works, which is direct evidence that (B) is viable — provided the clock and scheduler stay native (404's do).

The failure modes to watch:
- (B): IPC latency/ordering in the fire path; webview render cost for 10k items; bundle/observe overhead.
- (C): GC pauses and audio-callback constraints in managed runtimes; audio latency floors.
- (A): cost of building a custom timeline + text/font/layout stack twice.

---

## 3. Candidates and evidence-based findings

### 3.1 Tauri 2 + Rust core + web UI

**Proven by the reference itself.** 404TimeCode 3.0.1 ships `tauri-2.11.5` + WKWebView + React 19 and drives a real product with `timecode.rs`, `cue_sched.rs`, `osc_engine.rs`, `midi.rs`, `ltc_decode.rs`.

- **Timing:** Rust owns the clock; verified that playback survives UI hide (native tick). ✅
- **Audio:** Rust has `cpal`/`rodio` for raw output, and `symphonia` for decode. Sample-accurate scheduling is achievable but must be built; 404 did *not* do it (it kept audio in the webview via `HTMLAudioElement`). ⚠️ **This is the risk to prototype.**
- **MIDI:** `midir` on CoreMIDI + WinMM/WinRT. Mature. ✅
- **OSC:** `rosc` (same crate the reference uses) + `std::net::UdpSocket`. ✅
- **UI at 10k items:** WKWebView/WebView2 with a **single canvas** (not DOM nodes) is viable; a DOM-per-cue design will not be. Needs measurement. ⚠️
- **Cross-platform:** WebView2 on Windows (Evergreen, preinstalled on Win11), WKWebView on macOS. x64+arm64 both. Installers via `tauri-bundler` (MSI/NSIS, .app/.dmg), updater built in. ✅
- **Debug:** excellent (Rust debugger + web devtools). Long-term support: strong.

**Principal risk:** the two-runtime split means the timeline render loop is JavaScript. If 10k-cue drag/zoom cannot hold 60 fps in the webview, the whole approach fails for R6 — unless the timeline is drawn on a canvas (which is the plan).

### 3.2 Avalonia + C#/.NET

- **Timing:** .NET is a managed runtime. `Stopwatch`/`Environment.TickCount64` are monotonic and adequate for a frame clock; **GC pauses** (even gen0) are the reliability concern in an audio callback path. Mitigable with `GC.TryStartNoGCRegion`, pooled buffers, and keeping audio in a native library — but that means reintroducing a native core, at which point you have shape (B) with extra steps.
- **Audio:** **NAudio** (Windows-first, WASAPI), **PortAudioSharp**, or **miniaudio** bindings. Cross-platform audio with reliable low latency is the weak point; the mature .NET audio ecosystem is Windows-centric. ⚠️
- **MIDI:** `Melanchall.DryWetMidi` (good), `NAudio.Midi` (Windows-only). CoreMIDI needs a wrapper. ⚠️
- **UI:** Avalonia's `DrawingContext`/custom control can render a timeline well; **Skia**-backed, GPU-accelerated. 10k items fine. ✅
- **Cross-platform:** genuinely good; single-file publish; MSI + .app; updater via Velopack. ✅
- **Debug:** very good. LTS: strong (Microsoft-backed).
- **Not measured here** — no dotnet installed.

**Verdict shape:** technically credible, but for *this* product the audio-latency and GC-in-realtime story is worse than Rust, and it offers no advantage over Tauri on the timeline. Its main advantage (one language, no FFI) is exactly what a show-control app must trade away for timing determinism.

### 3.3 Flutter desktop

- **UI:** excellent compositor, 120 fps, but its strength is *widget* UI. A 10k-cue timeline needs `CustomPainter`, which is fine. ✅
- **Timing:** Dart is managed with a single-threaded UI isolate; `Timer`/`Ticker` are **not** a show clock. You must use a platform thread + FFI. ⚠️
- **Audio/MIDI/OSC:** all via **FFI plugins** (`flutter_soloud`, `flutter_midi_command`, raw `dart:ffi` UDP). Cross-platform plugin quality for pro-audio is notably thinner than the Rust or C++ ecosystems. ⚠️⚠️
- **Desktop maturity:** Flutter desktop is real but the pro-audio/MIDI plugin surface is the least mature of the shortlist.
- **Not measured here** — Flutter not installed; installing it plus toolchains is a large, unbudgeted change.

**Verdict shape:** the UI story is strong and the *systems* story is the weakest. For a reliability-first show controller, that's the wrong trade.

### 3.4 Rust native UI (`egui`, `iced`, `slint`)

- **Timing/audio/MIDI/OSC:** identical to Tauri's core — best in class, since it *is* the same core. ✅✅
- **UI at 10k items:** `egui` is immediate-mode; it re-lays-out every frame, which is cheap for thousands of simple shapes and GPU-instanced. Proven for editors/tools, but **text-heavy dense UIs** and accessibility are weaker. `iced` is retained-mode and cleaner architecturally.
- **Cross-platform:** winit + wgpu; macOS/Windows both, x64+arm64. Packaging is DIY-ish (cargo-bundle / custom) — weaker than Tauri's bundler. ⚠️
- **Accessibility & native feel:** the weakest of the shortlist. A show app is operated under pressure; poor accessibility and non-native text input are real costs.
- **Biggest win:** *zero* IPC boundary — the timeline render loop and the clock are in the same process and language.

**Verdict shape:** the strongest *timing* story and the weakest *product polish* story. Worth benchmarking as the pure-performance upper bound.

### 3.5 Qt 6 (C++ or bindings)

- **Everything is possible and mature**: `QAudioSink`/`QMediaDevices`, `QPainter`/`QGraphicsView` for huge scenes, `QSerialPort`, UDP, `QWindow`, native menus, MSI/DMG via windeployqt/macdeployqt.
- **Cost:** C++ memory-safety burden in a timing-critical codebase; licensing (LGPL vs commercial) is a real decision for a commercial product; large binary; steeper contributor curve.
- **Not installed here**, and purchasing/installing a Qt stack for a benchmark was out of scope.

**Verdict shape:** viable and boring-in-a-good-way, but the safety and licensing trade-offs are the worst fit for a small team shipping a reliability-critical app.

### 3.6 Other options considered and why they're excluded

| Option | Why excluded |
|---|---|
| **Electron + native addon** | Shape (B) with a 100 MB+ runtime and worse IPC than Tauri; no advantage. |
| **Swift/SwiftUI (the prior report's pick)** | **Fails the hard requirement outright**: SwiftUI/AppKit is macOS-only. Rejected on platform grounds, not preference. |
| **WPF / WinUI** | Windows-only. Rejected. |
| **JUCE** | Excellent for audio plugins; a show controller with a complex timeline is outside its sweet spot, and its UI toolkit is idiosyncratic. |
| **Dear ImGui (C++)** | Great for tools, poor for a shippable multi-window product with accessibility. |
| **Web-only (browser/PWA)** | Cannot meet R1/R2/R4/R5 (no real MIDI, no reliable background clock, no UDP). |

---

## 4. Scoring — how to read this table

The brief asks for 1–10 scores. A score is only meaningful next to its evidence. So:

- Scores are **requirements feasibility** for *this* product, not "how nice is the framework".
- **`nm`** = **not measured on this host**. I will not invent a number.
- A `nm` in a *decisive* row is a **blocking gate for the decision**, not a "probably fine".

| Technology | UI @10k | Timeline | Audio sched | MIDI | OSC | Perf | Cross-plat | Reliability | Build cost | Evidence status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **Tauri 2 + Rust + canvas UI** | nm | nm | nm | 9 | 9 | nm | 9 | 8 | 7 | reference proves shape; must measure UI/audio |
| **Avalonia + .NET** | 8 | 8 | 5 | 7 | 7 | 7 | 8 | 6 | 8 | architectural only — no dotnet here |
| **Flutter desktop** | 9 | 8 | 4 | 5 | 6 | 8 | 7 | 5 | 7 | architectural only — no Flutter here |
| **Rust native (egui/iced)** | 6 | 9 | 9 | 9 | 9 | 9 | 8 | 8 | 5 | core = same as Tauri; UI risk highest |
| **Qt 6** | 8 | 9 | 8 | 8 | 8 | 8 | 9 | 7 | 4 | architectural only — no Qt here |
| **Swift/SwiftUI** | 9 | 9 | 9 | 9 | 9 | 9 | **1** | 9 | 9 | **excluded: macOS only** |

**Reading the table honestly:** the only rows I can *promote* with evidence from this host are Tauri/Rust-core and Rust-native, because their core is the same crate stack and both are installable here. Avalonia, Flutter and Qt cannot be promoted without a host and toolchain I do not have — and the brief's rule ("no conclusion of the form *framework X seems suitable*") cuts both ways: I also may not *reject* them on vibes.

---

## 5. The decisive unknowns, and the prototypes that resolve them

Phase 2 exists to convert the `nm` cells into numbers. Mapping is 1:1 with the brief's prototypes:

| Unknown | Kill criterion | Prototype |
|---|---|---|
| Can a web UI hold **60 fps with 10,000 cues** during drag/zoom? | <55 fps or input latency >16 ms at 10k → reject web UI, move to Rust-native | **A** |
| Can a waveform pyramid render without re-decoding? | redraw >16 ms or any re-decode on zoom → reject design | **B** |
| Does the master clock drift/jitter acceptably over 60 min? | drift >1 frame/10 min, or jitter p99 >5 ms → reject clock design | **C** |
| Can OSC fire 5,000 events with bounded lateness? | dropped >0 or p99 lateness >5 ms → reject scheduler | **D** |
| Can MIDI timestamped I/O work cross-platform? | no timestamped I/O → reject core | **E** |
| Do audio + OSC + MIDI + UI agree on one position? | any subsystem's position diverges >1 frame | **F** |

**Decision rule, fixed in advance (prevents post-hoc rationalisation):**

1. **Elimination:** any candidate that fails a kill criterion on a *decisive* row is out.
2. **Reliability first:** among survivors, the one with the strongest native clock + sample-accurate audio + non-blocking OSC wins.
3. **Tie-break order:** timing > sync > performance > cross-platform packaging > UI.
4. **No winner may be declared without a passing Prototype F.**

---

## 6. Preliminary lean — explicitly provisional

Stated so it can be falsified, not so it can be defended:

- **Tauri 2 + Rust core + canvas timeline** is the leading candidate, because (a) the reference proves the shape ships, (b) Rust gives the best audio/MIDI/OSC primitives, (c) it meets the Windows requirement that killed Swift, and (d) packaging and updater are solved.
- Its **two real risks** are the JS render loop at 10k cues, and building sample-accurate audio that 404 never built.
- **Rust-native (egui/iced)** is the fallback if the web canvas misses the frame budget.
- **Avalonia/Flutter/Qt are not eliminated** — they are **unbenchmarked**, and cannot be chosen without a host to test on.

This lean is worth nothing until Prototypes A–F run. Proceeding to Phase 2.

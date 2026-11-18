# HS Control — Cấu trúc code đầy đủ

> Tài liệu mô tả cấu trúc code của dự án **HS Control**, dành để hand-off cho một AI khác (Claude) nắm được toàn bộ bố cục trước khi đụng vào code.
> Sinh ra bằng cách đọc trực tiếp source code (không phải từ graphify cũ).

---

## 1. Tổng quan

**HS Control** là một ứng dụng *show-control* (điều khiển ánh sáng / video / audio cho live show), macOS‑first trên Apple Silicon. Nó là bản viết lại của ứng dụng tham chiếu **404TimeCode 3.0.1** (được reverse‑engineer ở Phase 0). Mục tiêu chính: điều khiển **Resolume** qua **OSC**, thiết bị **MIDI**, phát **audio**, và đọc/tạo **LTC timecode**.

**Stack công nghệ (đã quyết định trong `docs/FINAL-TECHNOLOGY-DECISION.md`):**

| Lớp | Công nghệ |
|---|---|
| Core engine | **Rust** — một crate, độc lập hoàn toàn với UI/platform |
| App shell | **Tauri 2** (WKWebView trên macOS, WebView2 trên Windows) |
| UI | **React 19 + TypeScript + Vite**; timeline/waveform vẽ bằng **`<canvas>`** |
| Clock | Rust monotonic rational clock `(num, den)` |
| Audio | `cpal` (output) + `symphonia` (decode) |
| MIDI | `midir` (CoreMIDI / WinMM) |
| OSC | `std::net::UdpSocket` + `rosc` |
| Persistence | package directory + manifest + media lưu content‑addressed |

Ứng dụng có **2 cửa sổ**: cửa sổ chính và cửa sổ **Mini** (mini show-control, dùng chung một engine clock).

---

## 2. Kiến trúc 3 lớp

```
┌───────────────────────────────────────────────────────────────┐
│  app/src            React 19 + TS + Vite (UI, canvas timeline) │
│                     api.ts → gọi Tauri invoke                   │
└──────────────────────────────┬────────────────────────────────┘
                               │ IPC (Tauri commands)
┌──────────────────────────────▼────────────────────────────────┐
│  app/src-tauri      Tauri shell (Rust) — thin bridge            │
│                     KHÔNG có logic timing; chỉ dịch command     │
│                     thành intent + đọc snapshot về              │
└──────────────────────────────┬────────────────────────────────┘
                               │ showcore::*
┌──────────────────────────────▼────────────────────────────────┐
│  crates/showcore     Core engine (Rust) — OS-agnostic           │
│                     clock · scheduler · router · audio · MIDI   │
│                     OSC · LTC · persist · edit · model          │
└───────────────────────────────────────────────────────────────┘
```

### 3 bất biến kiến trúc (khai báo ở `crates/showcore/src/lib.rs`)

1. Không gì trong `showcore` được phụ thuộc UI toolkit, windowing hay platform API.
2. **Thời gian chỉ thuộc sở hữu của module `clock`** — mọi hệ con khác chỉ *đọc* nó.
3. **Mọi output ra ngoài phải đi qua `router`** — nên SAFE/LIVE được thực thi tại đúng một chỗ.

---

## 3. Cây thư mục (tổng quan)

```
HS CONTROL V3/
├── CODE-STRUCTURE.md          ← tài liệu này
├── app/                       ← frontend + Tauri shell
│   ├── index.html             ← entry cửa sổ chính → /src/main.tsx
│   ├── mini.html              ← entry cửa sổ mini → /src/mini-entry.tsx
│   ├── package.json / tsconfig.json / vite.config.ts
│   ├── src/                   ← toàn bộ code React/TS
│   ├── src-tauri/             ← toàn bộ code Rust của shell
│   ├── public/                ← pointer-probe.html (test)
│   └── dist/                  ← build output (gitignored)
├── crates/showcore/           ← core engine Rust (crate độc lập)
│   ├── Cargo.toml
│   └── src/                   ← lib + model + audio + bin
├── docs/                      ← tài liệu phase, data model, quyết định
├── evidence/                  ← file bằng chứng đo đạc (Phase 2/3/…)
├── tools/                     ← script kiểm tra / build / audit / Swift
├── prototypes/                ← clockcore, timeline (benchmark Phase 2)
├── design/                    ← left-column.html (mockup UI)
├── srctest/ · wavetest/ · testmedia/   ← fixtures & phân tích test
├── graphify-out/              ← phân tích graph cũ (gitignored, đã lỗi thời)
└── .superpowers/ · docs/superpowers/   ← artifacts skill superpowers (sdd/plans/specs)
```

---

## 4. `crates/showcore` — Core engine (Rust)

Crate: `showcore` (`src/lib.rs`). Không phụ thuộc UI/platform. Re‑export các type chính: `ShowClock`, `TransportState`, `PlaybackEngine`, `Emission`, `EmissionKind`, `Sink`, `Cue`, `CueMode`, `Project`, `OutputMode`, `OutputRouter`, `CueScheduler`, `SchedAction`, `History`, `load_package`, `save_package`, `FramePos`, `Rate`, `Timecode`.

### 4.1 Các module chính (`src/*.rs`)

| File | Trách nhiệm |
|---|---|
| `clock.rs` | **Master playback clock** — chủ sở hữu duy nhất của thời gian. `ShowClock`, `TransportState`. |
| `time.rs` | Time base: frame rate hữu tỉ, `FramePos`, `Rate`, SMPTE `Timecode` (kể cả drop‑frame). |
| `engine.rs` (94 KB) | **`PlaybackEngine`** — kết hợp clock + scheduler + router thành một authority điều khiển show. `Emission`, `EmissionKind`, trait `Sink`. Không tự làm I/O. |
| `scheduler.rs` | **`CueScheduler`**, `SchedAction` — bắn cue đúng biên frame. |
| `router.rs` | **`OutputRouter`**, `OutputMode` (SAFE/LIVE), `RouteDecision` — choke point duy nhất cho mọi side effect ra ngoài. |
| `chase.rs` | Drive transport theo timecode đến (slew/hold/jump). |
| `cue_list.rs` | Reusable cue lists (snapshot định nghĩa cue). |
| `edit.rs` | Thao tác edit timeline trên model project — các pure function. |
| `history.rs` | Undo/redo bằng project snapshot + gesture coalescing 900 ms. |
| `integrity.rs` | Data integrity: media content‑addressed (`media/<sha256>.wav`). |
| `persist.rs` (50 KB) | Persistence: package layout, atomic save, schema migration, recovery. `load_package`, `save_package`. |
| `recovery.rs` | Fault recovery (mất audio device giữa show…). |
| `learn.rs` | **OSC learn** — dạy địa chỉ OSC của một control bằng cách bấm nó (Resolume). |
| `record.rs` | Biến luồng event MIDI thành gestures mà document áp dụng được. |
| `midi.rs` | Model/encoding MIDI. |
| `midi_in.rs` | MIDI input: arm port, decode, đưa vào queue (đối xứng với `osc_in`). |
| `midi_record.rs` | Biến gestures đã ghi thành cue/blocks thật. |
| `media.rs` | Media library: import audio vào package, build waveform pyramid, resolve media. |
| `osc_in.rs` | OSC listener (start/stop, không block show). |
| `osc_map.rs` | Map địa chỉ OSC đến → transport action (module an toàn riêng). |
| `resolume_map.rs` | Đọc tên clip + duration từ file Resolume `.avc` (XML). |
| `ltc.rs` | **LTC decoder** (SMPTE 12M, biphase‑mark). |
| `ltc_input.rs` | Capture audio input → đưa vào LTC decoder (decoder giữ nguyên là pure function). |
| `ltc_capture.rs` | Thread capture device feed LTC decoder (`cpal::Stream` là `!Send`). |

### 4.2 `src/model/` — Domain model

| File | Nội dung |
|---|---|
| `mod.rs` | Re‑export các type. |
| `cue.rs` | `Cue`, `CueArgs`, `CueId`, `CueMode` (Trigger/Hold/Float), `Protocol` (Osc/Midi), `OscArg` (Int/Float/Str/Bool), `LengthSource`. |
| `instance.rs` | `CueInstance` (một *appearance* của cue trên timeline), `EnvPoint`, `InstanceId`, helper `is_audio_lane`/`is_cue_lane`. |
| `project.rs` | `Project`, `MediaRef`, `SCHEMA_VERSION`. |
| `timeline.rs` | `Clip`, `ClipId`, `Folder`, `FolderId`, `Track`, `TrackId`, `TrackKind`. |
| `midi_capture.rs` | `MidiCapture`, `MidiConfig`, `MidiControlKey`, `MidiControlKind`, `MidiLane`. |

### 4.3 `src/audio/` — Audio subsystem (backend‑agnostic)

| File | Trách nhiệm |
|---|---|
| `mod.rs` | Điểm vào audio subsystem. |
| `mixer.rs` | **Mixer** — render audio theo vị trí master clock; audio được schedule từ clock, không tự tính giờ. |
| `source.rs` | Audio sources (một clip phát gì) — nhỏ, test được. |
| `bridge.rs` | Cầu giữa master clock và device callback thread (wait‑free). |
| `schedule.rs` | Lịch audio theo clock. |
| `decode.rs` | Decode file audio (symphonia). |
| `resample.rs` | Resample. |
| `peak.rs` | `PeakPyramid` — waveform multi‑resolution (không decode lại khi zoom). |
| `backend/cpal_backend.rs` | Backend CPAL. |

### 4.4 `src/bin/` — ~50 binary test/benchmark

Các binary trong `src/bin/` (khai báo trong `Cargo.toml`) là harness đo đạc/e2e: `audio_*` (xrun, deadline, rt, sync, load, multi, device), `ltc_*` (verify, play, loopback, app_path, trace, dbg), `clock_verify`, `clock_drift`, `chase_e2e`, `slew_e2e`, `edit_e2e`, `edit_stress`, `perf10k`, `core_demo`, `project_fidelity`, `id_consistency`, `cut_path`, `midi_e2e`, `hold_release`, `cue_osc_e2e`, `media_e2e`, `e2e_osc`, `src_*` (readchk/oneshot/seekchk/isolate/trace/dump/real/harness), `devlist*`, `list_inputs/outputs`, `hw_validate`, `profiling`, `endurance`, `load_check`, `dbg_fire`, `hist_dbg`, `revtest`, `app_load_big`, … Đây là các phép kiểm chứng lưu kết quả vào `evidence/`.

### 4.5 Cấu hình crate (`Cargo.toml`)

- Dependencies: `rosc`, `cpal` (optional), `symphonia` (optional, nhiều codec), `serde`+`serde_json`, `thiserror`, `midir`, `quick-xml`.
- Features: `default = ["cpal-backend", "decode"]`, `cpal-backend`, `decode`.

---

## 5. `app/src-tauri` — Tauri shell (Rust)

Crate: `showcontrol` (`showcontrol_lib`). Bridge mỏng: **không chứa logic timing**.

| File | Nội dung |
|---|---|
| `main.rs` (5 dòng) | Entry — gọi `showcontrol_lib::run()`. |
| `lib.rs` (3566 dòng) | `AppState`, `Inner` (engine + project + next_id), `OscSink` (impl `Sink`, gửi UDP thật), **~120 `#[tauri::command]`**, phát events. |
| `convert.rs` (1568 dòng) | "Convert nhạc": batch transcode audio bằng **FFmpeg**, chạy thread ưu tiên thấp, tách biệt khỏi show. |
| `tauri.conf.json` | `productName: HS Control`, identifier `com.showcontrol.app`, cửa sổ 1280×800 dark, frontendDist `../dist`. |
| `capabilities/default.json`, `gen/schemas/*`, `build.rs`, `icons/` | Cấu hình Tauri + ACL + icon. |

### 5.1 Các nhóm command (IPC) chính

- **Transport:** `transport`, `full_snapshot`, `cues`, `transport_play/pause/stop/seek/nudge`, `set_output_mode`, `set_rate`, `available_rates`, `send_cue_now`.
- **Cue / Folder / Lane / Instance CRUD:** `add_cue`, `add_cue_at`, `add_instance`, `remove_instance`, `move_instance`, `nudge_instances`, `set_instances_color`, `set_instance_field`, `add/select/remove/rename_folder`, `set_folder_color`, `copy_cue_to_folder`, `move_cue_to`, `move_folder_to`, `add/remove_lane`, `set_lane_locked`, `remove_cue`, `set_cue_field`, `set_folder_switch`.
- **Cue lists:** `cue_lists`, `save_cue_list`, `load_cue_list`, `delete_cue_list`.
- **Edit / clipboard:** `trim_any`, `cut_after`, `clips_copy/paste/cut/duplicate/delete`, `clipboard_size`, `move_audio`, `set_audio_field`.
- **Project:** `save_project`, `load_project`, `new_project`, `project_status`, `delete_project_file`, `recovery_available`, `recover_from_autosave`, `save_and_quit`, `quit_now`.
- **Media:** `library`, `import_media`, `relink_media`, `waveform`, `place_audio`.
- **Audio:** `audio_start`, `audio_add_clip`, `audio_stop`, `audio_level`, `set_master_db`, `get_master_db`, `preview_play/stop/speed`.
- **OSC:** `osc_listen_start/stop/status`, `osc_in_log`, `osc_bind/unbind/bind_defaults`, `osc_bindings`, `remote_actions`, `add/set/remove/ping_osc_output`.
- **MIDI:** `midi_ports`, `midi_arm/disarm`, `midi_record`, `midi_status`, `midi_learn_arm/status`, `set_learn_window_ms`.
- **Resolume:** `resolume_map`, `resolume_apply_clip`, `dedupe_cues`.
- **LTC:** `ltc_devices`, `ltc_start/stop`, `ltc_set_chase/device`, `ltc_config`, `ltc_status`.
- **Convert:** `ffmpeg_status`, `convert_probe/files/clear/start/pause/resume/cancel`.
- **Khác:** `can_undo/undo/redo`, `mini_toggle`, `mini_set_pinned`, `monitor_log`, `clear_monitor`, `diagnostics`.

---

## 6. `app/src` — Frontend (React 19 + TypeScript)

Hai entry:
- `index.html` → `main.tsx` → `App` (cửa sổ chính)
- `mini.html` → `mini-entry.tsx` → `Mini` (cửa sổ mini; file bootstrap tách tên vì macOS filesystem case‑insensitive làm `mini.tsx`/`Mini.tsx` trùng path)

### 6.1 Components (`.tsx`)

| File (dòng) | Vai trò |
|---|---|
| `App.tsx` (1001) | Component gốc — ghép toàn bộ layout, polling state, điều phối. |
| `Timeline.tsx` (1437) | **Timeline vẽ bằng canvas** — hiển thị cue blocks, lanes, playhead, kéo/thả. |
| `Inspector.tsx` (668) | Bảng chỉnh thuộc tính của cue/instance đang chọn. |
| `LeftColumn.tsx` (510) | Cột trái (danh sách cue/folder, `LeftView`). |
| `SidePanel.tsx` (572) | Panel bên (`SideTab`). |
| `MenuBar.tsx` (423) | Thanh menu (`ToolPanel`). |
| `ConvertPanel.tsx` (625) | UI "Convert nhạc" (FFmpeg). |
| `MediaLibrary.tsx` (281) | Thư viện media (hiện import với tên `MediaLibraryUnused`). |
| `OscPanel.tsx` (177) | Cấu hình OSC input/output. |
| `LtcPanel.tsx` (135) | Cấu hình LTC (device, chase). |
| `CueListDrawer.tsx` (99) | Drawer quản lý cue lists. |
| `ProjectBar.tsx` (247) | Thanh thông tin project. |
| `Mini.tsx` (718) | Cửa sổ mini show-control. |
| `EnvelopeEditor.tsx` (144) | Editor float envelope (mới, chưa commit). |
| `MidiRecBar.tsx` (127) | Thanh ghi MIDI (mới, chưa commit). |

### 6.2 Bridge & utils (`.ts`)

| File | Vai trò |
|---|---|
| `api.ts` (524) | **Typed bridge đến Rust core** — `call()` bọc `invoke`, có `isTauri` và `makeMock()` để chạy UI trên browser thường (không Tauri). Định nghĩa tất cả DTO (`Cue`, `CueInstance`, `Snapshot`, …). |
| `timecode.ts` / `miniTimecode.ts` | Format SMPTE timecode. |
| `uiFormat.ts` | Chuyển frame ↔ vị trí hiển thị. |
| `viewScale.ts` / `rulerStep.ts` | Scale viewport / bước thước timeline. |
| `dragPayload.ts` | Payload drag/drop + `shouldSuppressSelection`. |
| `pressFlash.ts` | Flash khi bấm block. |
| `oscPort.ts` / `oscTarget.ts` | Helpers OSC. |
| `cuePalette.ts` | Bảng màu cue. |
| `useSidebarWidths.ts` | Hook resize sidebar. |

### 6.3 Tests (`.test.ts`, 11 tests đơn vị frontend)

`dragPayload.test.ts`, `miniTimecode.test.ts`, `model.test.ts`, `oscTarget.test.ts`, `pressFlash.test.ts`, `rulerStep.test.ts`, `timecode.test.ts`, `timelineInteraction.test.ts`, `viewScale.test.ts`, `waveform.test.ts`.

---

## 7. Data model (tóm tắt)

Xem chi tiết `docs/DATA-MODEL.md`. Tóm tắt:

- **`Project`**: magic `__format: "404timecode-project"`, `version`, `fps`, `offsetFrames`, `activeFolderId`, `tracks[]`, `folders[]`, `cues{}`, `clips{}`, `musicLibrary[]`, `ltc{}`, `panels{}`, `resolumeInstances[]`, `oscInputs[]`, `oscOutputs[]`, `oscAddresses[]`.
- **`Folder`** (song/show): `id`, `name`, `color`, `offsetFrames` (per‑folder), `children[]` (ordered cue ids), `tracks[]` riêng.
- **`Track`**: `id`, `name`, `kind` (`video|audio`), `locked`. Stack mặc định: `V3, V2, V1, A1`.
- **`Cue`** (định nghĩa, không có vị trí): `id`, `name`, `protocol` (osc|midi), `osc_address`, `args[]`, `enabled`, `duration_frames`, `trigger_frame`, `color`, `mode` (**trigger|hold|float**), `smpte_frame`, `osc_out_ids`, `midi_key`, `clip_name`, `video_length_frames`, `length_source`.
- **`CueInstance`** (appearance/block trên timeline): `id`, `folder_id`, `cue_id`, `start_frame`, `duration_frames`, `track`, `args`, `mode`, `enabled`, `hidden`, `color` override, `envelope[]` (float breakpoints), `recorded`.
- **`Clip`**: video cue clip (`cue_id`, `keyframes[]`, `follow*`, `note`…) hoặc audio music clip (`music_id`, `audio_offset`, `peaks[]`…).
- **`OscArg`**: `Int(i32) | Float(f32) | Str(String) | Bool(bool)`.
- **`MidiCapture`**: lanes ghi MIDI (`r{N}`).

**Semantic quan trọng:**
- `trigger` bắn 1 lần; `hold` (nhãn UI là "Piano") giữ giá trị trong `duration_frames` rồi nhả; `float` ramp theo keyframes/envelope.
- Stop/re‑seek **phải nhả mọi hold**.
- `recorded_cue` / `recorded` = dữ liệu performance, **không nằm trong undo snapshot**.

---

## 8. Luồng dữ liệu

**Playback (realtime):**
```
clock (master) ──▶ scheduler (bắn cue tại biên frame) ──▶ router (SAFE/LIVE)
                                                              │
                                    ┌─────────────────────────┴─────────────┐
                                    ▼                                          ▼
                              OscSink (UDP, rosc)                       audio mixer (cpal)
```

**UI → command:**
```
React component ─▶ api.ts (call → invoke) ─▶ tauri command (lib.rs)
        ─▶ engine / edit / persist ─▶ snapshot + event ─▶ UI re-render
```

Events chính (theo `docs/DATA-MODEL.md`): `timecode-tick`, `clock-cues`, `osc-in`, `osc-error`, `midi-in`, `rec-osc`, `ltc-frame`, `ltc-cues`, `ltc-stop`, `ltc-status`, `bpm-link`.

---

## 9. Build / run / test

**Frontend** (trong `app/`):
```bash
pnpm install
pnpm dev        # vite dev (port 5183, strictPort)
pnpm build      # vite build → dist/ (multi-entry: main + mini)
```

**Core engine** (test 216 bài):
```bash
cargo test --release --manifest-path crates/showcore/Cargo.toml
```

**App** (Tauri, trong `app/src-tauri`):
```bash
cargo build          # hoặc tauri dev / tauri build
```

**Một lệnh kiểm tra toàn bộ:**
```bash
tools/check.sh
```
Chạy: core test suite, revision+engine audit, UI wiring audit, rust build, frontend unit tests (11), typescript typecheck. Hai audit là guard chống lại 2 lớp bug tái diễn: (a) command mutate mà không notify UI, (b) command không được UI gọi.

**Đóng gói:** `tools/bundle_macos.sh` → `.app` + `.dmg`.

---

## 10. Thư mục hỗ trợ

- **`docs/`** — `DATA-MODEL.md` (đặc tả model), `FEATURE-MATRIX.md`, `FINAL-TECHNOLOGY-DECISION.md`, `MEASURED-RESULTS.md`, `OBJECTIVE-STATUS.md`, `PHASE*` (báo cáo từng phase), `AUDIO-ARCHITECTURE-NOTE.md`.
- **`evidence/`** — file bằng chứng đo đạc (`CLOCK-VERIFY.txt`, `LTC-ROUNDTRIP.txt`, `AUDIO-SYNC.txt`, …).
- **`tools/`** — `check.sh`, `bundle_macos.sh`, `audit_revision.py`, `audit_ui_wiring.py`, `audit_command_registration.py`, các tool Swift accessibility (`axclock`, `uictl`, `winlist`, `axdump`, …), `cdp.mjs`, `make_icon.py`, …
- **`prototypes/`** — `clockcore`, `timeline` (benchmark Phase 2).
- **`design/left-column.html`** — mockup UI cột trái.
- **`srctest/`, `wavetest/`, `testmedia/`** — fixtures âm thanh + script phân tích (không phải code sản phẩm).
- **`graphify-out/`** — phân tích graph cũ (đã lỗi thời, gitignored).

---

## 11. Lưu ý nhanh cho người mới

1. **Sửa logic show** → vào `crates/showcore` (engine, scheduler, router, edit, persist, model, audio).
2. **Sửa command/API** → `app/src-tauri/src/lib.rs` (đăng ký `#[tauri::command]` + `invoke_handler`) và `app/src/api.ts` (thêm vào object `api`).
3. **Sửa UI** → `app/src/*.tsx` (timeline là `Timeline.tsx`, vẽ canvas).
4. **Không bao giờ** đưa logic timing vào `src-tauri` hay UI — thời gian chỉ ở `clock`.
5. **SAFE/LIVE** được chặn ở `router.rs` — đừng gửi output trực tiếp ra ngoài bypass router.
6. Có **2 file chưa commit**: `app/src/EnvelopeEditor.tsx`, `app/src/MidiRecBar.tsx` (và `docs/superpowers/`).
7. Nhánh đang làm việc: `feat/midi-rec-osc-learn` (MIDI cue recording, OSC learn, Resolume map).

# OSC Monitor Panel + Mini Window Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move the MIDI/OSC event feed into the tool panel “Giám sát OSC”, drop the sidebar MONITOR tab, and add a second, pinnable monitor window that mirrors the feed.

**Architecture:** The feed state becomes one pure reducer (`monitorFeed.ts`) and one presentational component (`MonitorFeed.tsx`). The tool panel and the new Tauri window `watch` both render that component, each with its own polling hook instance. The sidebar keeps OSC/MIDI tabs and gains the AUDIO/HỆ THỐNG cards at the bottom of the OSC tab.

**Tech Stack:** React 19 + TypeScript, Vite multi-page input, Tauri 2 window builder, existing `@tauri-apps/api`.

**Spec:** `docs/superpowers/specs/2026-11-17-osc-monitor-panel-design.md`

## Global Constraints

- One `PlaybackEngine`, one clock. The monitor window is a second view and must not own time or state beyond its own feed subscription.
- No new backend logging: use `monitor_log(midi, osc, limit)` and `clear_monitor` exactly as they are today.
- Every new Tauri command must be registered in `generate_handler!`, wrapped in `app/src/api.ts`, and called from a `.tsx` file — `tools/check.sh` fails otherwise.
- Poll only while the view is active and not paused; a pause must also stop in-flight data from repopulating the list.
- `localStorage['side.tab']` can still contain `"monitor"` from the previous build; reading it must land on `"osc"` and never crash the sidebar.
- UI copy is Vietnamese and uses the existing operator vocabulary (`Giám sát OSC`, `MIDI`, `OSC`, `Tạm dừng`, `Xoá`).
- Do not add dependencies; `@tauri-apps/api` is already present.
- Frontend unit tests run with `node --test --experimental-strip-types src/`; the whole gate is `./tools/check.sh`.

## Review Focus

- A saved sidebar tab of `"monitor"` (every existing install) opens OSC instead of a blank right column — Task 2 `sideTabs.test.ts`.
- Pausing while a 400 ms request is in flight must not let that response repopulate the list; resuming keeps what was on screen — Task 1 `monitorFeed.test.ts`.
- Closing the panel, hiding the sidebar, or closing the mini window stops its polling; reopening must not leave two intervals running — Task 1 `pollingActive` test plus the effect cleanup; Task 3 open/close verification.
- Closing the mini window with its own OS button and reopening it from the panel must build a fresh window (label `watch`), not silently do nothing — Task 3 manual verification.
- Long OSC lines and the 200-row cap must ellipsize and scroll without horizontal overflow — Task 1 CSS and Task 3 compact check.

---

### Task 1: Shared feed + tool panel body

**Files:**
- Create: `app/src/monitorFeed.ts`
- Create: `app/src/monitorFeed.test.ts`
- Create: `app/src/useMonitorFeed.ts`
- Create: `app/src/MonitorFeed.tsx`
- Modify: `app/src/App.tsx:754-771` (the `toolPanel === 'osc'` block)
- Modify: `app/src/MenuBar.tsx:232` (Tools menu subtitle)
- Modify: `app/src/styles.css` (after `.toolpanel .tp-body`, line 1050)

**Interfaces:**
- Produces:
  - `export interface MonitorTotals { midi: number; osc: number }`
  - `export type MonitorFeedAction = { type: 'data'; lines: MonitorLine[]; totals: MonitorTotals } | { type: 'pause' } | { type: 'resume' } | { type: 'clear' }`
  - `export interface MonitorFeedState { lines: MonitorLine[]; totals: MonitorTotals; paused: boolean }`
  - `export function initialMonitorState(): MonitorFeedState`
  - `export function reduceMonitor(state: MonitorFeedState, action: MonitorFeedAction): MonitorFeedState`
  - `export function pollingActive(active: boolean, paused: boolean): boolean`
  - `export function useMonitorFeed(active: boolean): { state: MonitorFeedState; showMidi: boolean; showOsc: boolean; setShowMidi(v: boolean): void; setShowOsc(v: boolean): void; togglePaused(): void; clear(): void }`
  - `export default function MonitorFeed({ compact }: { compact?: boolean }): JSX.Element`
- Consumes: `api.monitorLog(midi, osc, 200)` → `{ lines, midi_total, osc_total }`, `api.clearMonitor()`; `MonitorLine` from `app/src/api.ts`.

- [ ] **Step 1: Write the failing reducer tests**

```ts
// app/src/monitorFeed.test.ts
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { initialMonitorState, pollingActive, reduceMonitor } from './monitorFeed.ts';
import type { MonitorLine } from './api.ts';

const line = (t: number): MonitorLine => ({ src: 'osc', t, text: `/x ${t}` });
const totals = (midi: number, osc: number) => ({ midi, osc });

test('a data frame replaces the list and counters while running', () => {
  const s = reduceMonitor(initialMonitorState(), { type: 'data', lines: [line(1)], totals: totals(2, 3) });
  assert.deepEqual(s.lines, [line(1)]);
  assert.deepEqual(s.totals, totals(2, 3));
});

test('a data frame that lands after pause is ignored', () => {
  const paused = reduceMonitor(initialMonitorState(), { type: 'pause' });
  const s = reduceMonitor(paused, { type: 'data', lines: [line(9)], totals: totals(9, 9) });
  assert.deepEqual(s.lines, [], 'a response in flight must not repopulate a paused feed');
  assert.deepEqual(s.totals, totals(0, 0));
});

test('resume keeps what was on screen and clear empties it', () => {
  let s = reduceMonitor(initialMonitorState(), { type: 'data', lines: [line(1)], totals: totals(1, 1) });
  s = reduceMonitor(s, { type: 'pause' });
  s = reduceMonitor(s, { type: 'resume' });
  assert.equal(s.lines.length, 1, 'resuming is not clearing');
  s = reduceMonitor(s, { type: 'clear' });
  assert.deepEqual(s.lines, []);
  assert.deepEqual(s.totals, totals(0, 0));
});

test('polling stops when the view is not active or is paused', () => {
  assert.equal(pollingActive(true, false), true);
  assert.equal(pollingActive(true, true), false);
  assert.equal(pollingActive(false, false), false);
});
```

- [ ] **Step 2: Run the tests, expect failure**

Run: `cd app && node --test --experimental-strip-types src/monitorFeed.test.ts`
Expected: `Cannot find module ... monitorFeed.ts` / `ERR_MODULE_NOT_FOUND`.

- [ ] **Step 3: Implement the reducer and polling predicate in `app/src/monitorFeed.ts`**

`reduceMonitor` returns the same state object for `pause` when already paused and for `resume` when running, so React does not re-render on a no-op. A `data` action while `paused` returns `state` unchanged. `clear` zeroes both `lines` and `totals`.

- [ ] **Step 4: Run the reducer tests, expect pass**

Run: `cd app && node --test --experimental-strip-types src/monitorFeed.test.ts`
Expected: `pass 4`, `fail 0`.

- [ ] **Step 5: Implement the polling hook `app/src/useMonitorFeed.ts`**

`useMonitorFeed(active)` holds `useReducer(reduceMonitor, undefined, initialMonitorState)`, plus `showMidi`/`showOsc` state (both default `true`). Its effect polls every 400 ms only when `pollingActive(active, state.paused)`; it dispatches `{type:'data'}` with the response and disposes the interval on cleanup. `togglePaused` dispatches `pause`/`resume` from `state.paused`. `clear` runs `api.clearMonitor()` then dispatches `{type:'clear'}`; when `api.isTauri` is false it only dispatches locally.

- [ ] **Step 6: Implement `app/src/MonitorFeed.tsx`**

Render `.monctl` with `MIDI`/`OSC` checkboxes (reuse `.switchrow`, `.chk`), `Tạm dừng`/`▶ Tiếp`, `Xoá`, then `.counters` with `midi`, `osc`, and `mới nhất ở trên`, then `.monlist` with `.mline` rows using the same classes SidePanel used (`m` for MIDI, `o` for OSC, `.t` time `toFixed(2)`, `.src` label `MIDI` / `OSC←` / `OSC→`). `compact` hides the counters hint and uses `height: 190px` for the list; `data-testid="monitor-feed"`.

- [ ] **Step 7: Replace the empty panel body in `App.tsx`**

In the `toolPanel === 'osc'` block, replace the `TP-BODY` placeholder with `<MonitorFeed />` inside `<div className="tp-body monitor">`; import `MonitorFeed` at the top. Keep the header, the two tab buttons and the close button unchanged.

- [ ] **Step 8: Update the Tools menu subtitle**

In `MenuBar.tsx`, change the `Giám sát OSC` row's detail from `'panel trống — chờ nối chức năng'` to `'MIDI + OSC feed — mở panel ngay trên timeline'`.

- [ ] **Step 9: Style the panel body**

In `styles.css`, add `.toolpanel .tp-body.monitor{display:block;height:auto;padding:10px 12px 12px;background:none}` and let `.monlist` keep its existing flex/scroll rules. The list gets `max-height:240px` in the panel.

- [ ] **Step 10: Verify**

Run: `cd app && npx tsc --noEmit` → no errors.
Run: `cd app && npm run build` → build succeeds.
Run: `./tools/check.sh` → all checks pass.
Manual: open Công cụ → Giám sát OSC; feed shows new lines, pause freezes them, Xoá empties, and the panel stays above the timeline.

- [ ] **Step 11: Commit**

```bash
git add app/src/monitorFeed.ts app/src/monitorFeed.test.ts app/src/useMonitorFeed.ts app/src/MonitorFeed.tsx app/src/App.tsx app/src/MenuBar.tsx app/src/styles.css
git commit -m "feat(ui): move the MIDI/OSC monitor feed into the OSC tool panel"
```

---

### Task 2: Sidebar loses MONITOR, keeps AUDIO/SYSTEM on the OSC tab

**Files:**
- Create: `app/src/sideTabs.ts`
- Create: `app/src/sideTabs.test.ts`
- Modify: `app/src/SidePanel.tsx` (tab type/labels/icons, hidden strip, tab render, delete `MonitorTab`, move audio/system into `OscTab`, remove monitor polling state)
- Modify: `app/src/App.tsx:58-61` (initial tab) and the two `SidePanel` renders (`:1009`, `:1025`)
- Modify: `app/src/styles.css` if the OSC tab needs a section divider (optional)

**Interfaces:**
- Produces:
  - `export type SideTab = 'osc' | 'midi'`
  - `export function readSideTab(raw: string | null): SideTab` — `'midi'` stays `'midi'`; everything else (including `'monitor'`, `null`, `'bogus'`) becomes `'osc'`.
- Consumes: nothing from Task 1.
- `SidePanel` props change: `onOpenPanel: (p: 'osc') => void` added; `audio`, `system`, `machine`, `onAudioStart`, `onAudioStop` remain.

- [ ] **Step 1: Write the failing tab-coercion tests**

```ts
// app/src/sideTabs.test.ts
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { readSideTab } from './sideTabs.ts';

test('an old MONITOR tab opens OSC', () => {
  assert.equal(readSideTab('monitor'), 'osc');
});

test('MIDI survives a reload', () => {
  assert.equal(readSideTab('midi'), 'midi');
});

test('missing or unknown values fall back to OSC', () => {
  assert.equal(readSideTab(null), 'osc');
  assert.equal(readSideTab('bogus'), 'osc');
});
```

- [ ] **Step 2: Run the test, expect failure**

Run: `cd app && node --test --experimental-strip-types src/sideTabs.test.ts`
Expected: module not found.

- [ ] **Step 3: Implement `app/src/sideTabs.ts`**

```ts
export type SideTab = 'osc' | 'midi';

export function readSideTab(raw: string | null): SideTab {
  return raw === 'midi' ? 'midi' : 'osc';
}
```

- [ ] **Step 4: Run the test, expect pass**

Run: `cd app && node --test --experimental-strip-types src/sideTabs.test.ts`
Expected: `pass 3`.

- [ ] **Step 5: Strip MONITOR from `SidePanel.tsx`**

- Import `SideTab` from `./sideTabs`; keep `export type { SideTab } from './sideTabs';` so `App.tsx`'s existing import still compiles.
- `TAB_LABEL` becomes `{ osc: 'OSC', midi: 'MIDI' }`.
- `TabIcon` drops the monitor branch.
- The tabs array becomes `(['osc', 'midi'] as SideTab[])`.
- The hidden strip loses its `LOG` button; keep `OSC` and `MIDI`.
- Delete `MonitorTab` and every monitor-specific state: `lines`, `totals`, `showMidi`, `showOsc`, `paused`, `pollRef`, and the 400 ms monitor effect.
- `tabBadge` no longer has a monitor case.

- [ ] **Step 6: Move AUDIO and HỆ THỐNG into the OSC tab**

Extract the two `<section className="sidecard">` blocks from `MonitorTab` into `function AudioSystemCards({ audio, system, machine, onAudioStart, onAudioStop })` and render them at the end of `OscTab`, below the OSC outputs. Add a button at the top of `OscTab` labelled `Mở Giám sát OSC ↗` with `data-testid="open-monitor-panel"` calling `onOpenPanel('osc')`. `OscTab` and `SidePanel` gain the five props they now need.

- [ ] **Step 7: Wire the initial tab and panel opener in `App.tsx`**

- Replace the `sideTab` initialiser with `readSideTab(localStorage.getItem('side.tab'))`, importing `readSideTab` from `./sideTabs`.
- Pass `onOpenPanel={setToolPanel}` to both `<SidePanel>` renders.
- Keep the `localStorage.setItem('side.tab', sideTab)` effect.

- [ ] **Step 8: Verify**

Run: `cd app && npx tsc --noEmit` → no errors.
Run: `cd app && node --test --experimental-strip-types src/` → all pass.
Run: `cd app && npm run build` → succeeds.
Run: `./tools/check.sh` → all checks pass.
Manual: set `localStorage['side.tab'] = 'monitor'` in devtools, reload → OSC tab; AUDIO/HỆ THỐNG appear under OSC outputs; “Mở Giám sát OSC ↗” opens the panel.

- [ ] **Step 9: Commit**

```bash
git add app/src/sideTabs.ts app/src/sideTabs.test.ts app/src/SidePanel.tsx app/src/App.tsx app/src/styles.css
git commit -m "feat(ui): drop the sidebar MONITOR tab and keep audio/system on OSC"
```

---

### Task 3: Pinnable monitor window

**Files:**
- Modify: `app/src-tauri/src/lib.rs` (new commands near `mini_toggle`, register near `mini_toggle, mini_set_pinned`)
- Modify: `app/src/api.ts` (near `miniToggle`)
- Create: `app/src/MonitorMini.tsx`
- Create: `app/src/monitor-entry.tsx`
- Create: `app/monitor.html`
- Modify: `app/vite.config.ts` (input map)
- Modify: `app/src/MonitorFeed.tsx` (accept and honour `compact` in the window)
- Modify: `app/src/App.tsx` (button in the panel header/body)
- Modify: `app/src/styles.css` (window chrome)
- Test: `cargo check --manifest-path app/src-tauri/Cargo.toml`, `npm run build`, `./tools/check.sh`

**Interfaces:**
- Produces (Tauri):
  - `fn monitor_toggle(app: tauri::AppHandle, show: Option<bool>) -> bool`
  - `fn monitor_set_pinned(app: tauri::AppHandle, pinned: bool)`
- Produces (api.ts):
  - `monitorToggle: (show?: boolean) => Promise<boolean>`
  - `monitorSetPinned: (pinned: boolean) => Promise<void>`
- Consumes: `<MonitorFeed compact />` from Task 1.

- [ ] **Step 1: Add the Rust window commands**

Copy the shape of `mini_toggle` (line 1852) with: label `"watch"`, URL `"monitor.html"`, title `"HS Control · Giám sát"`, `inner_size(560.0, 520.0)`, `min_inner_size(380.0, 260.0)`, `always_on_top(false)`, `resizable(true)`. `monitor_set_pinned` mirrors `mini_set_pinned` for label `"watch"`. Register both in `generate_handler!` next to `mini_toggle, mini_set_pinned`.

- [ ] **Step 2: Add the api wrappers**

```ts
monitorToggle: (show?: boolean) => call<boolean>('monitor_toggle', { show }),
monitorSetPinned: (pinned: boolean) => call<void>('monitor_set_pinned', { pinned }),
```

- [ ] **Step 3: Verify the shell compiles before building the frontend against it**

Run: `cargo check --manifest-path app/src-tauri/Cargo.toml`
Expected: `Finished` with no errors.

- [ ] **Step 4: Add the page and entry**

`app/monitor.html` mirrors `app/mini.html` with `<title>HS Control · Giám sát</title>` and `<script type="module" src="/src/monitor-entry.tsx">`. `monitor-entry.tsx` mirrors `mini-entry.tsx`, rendering `<MonitorMini />` under `React.StrictMode` and importing `./styles.css`. Add `monitor: 'monitor.html'` to `vite.config.ts`'s `input` map.

- [ ] **Step 5: Implement `app/src/MonitorMini.tsx`**

Layout: `.monmini` root; header `.monmini-head` with title `GIÁM SÁT`, a pin button (`data-testid="mon-pin"`) toggling local `pinned` and calling `api.monitorSetPinned(v)`, and a close button (`data-testid="mon-close"`) calling `getCurrentWindow().close()` from `@tauri-apps/api/window`. The button closes the window rather than hiding it: a hidden webview keeps its 400 ms interval alive, which would contradict “closing the window stops its polling”, and `monitor_toggle` already rebuilds a destroyed window. Body is `<MonitorFeed compact />`. Header heights and rows reuse the `.mline` styles; the window is its own document, so no app shell.

- [ ] **Step 6: Add the opener to the panel**

In `App.tsx`'s `toolPanel === 'osc'` block, add a button `Mở cửa sổ mini` (`data-testid="monitor-open-window"`) that calls `api.monitorToggle(true)` when `api.isTauri`. Place it in the panel header before the close button.

- [ ] **Step 7: Verify**

Run: `cd app && npm run build` → the build emits `dist/monitor.html`.
Run: `cargo check --manifest-path app/src-tauri/Cargo.toml` → clean.
Run: `./tools/check.sh` → all checks pass (both new commands appear in the wiring audit).
Manual lifecycle: open the window from the panel; pin it; close it with the window's OS button; open it again from the panel and confirm a new window appears and keeps receiving lines. Close the panel and confirm the panel feed stops polling (network tab silent) while the mini window continues independently.

- [ ] **Step 8: Commit**

```bash
git add app/src-tauri/src/lib.rs app/src/api.ts app/src/MonitorMini.tsx app/src/monitor-entry.tsx app/monitor.html app/vite.config.ts app/src/MonitorFeed.tsx app/src/App.tsx app/src/styles.css
git commit -m "feat(app): add a pinnable OSC/MIDI monitor window"
```

---

## Self-review notes

- Spec coverage: panel feed → Task 1; sidebar change + AUDIO/HỆ THỐNG → Task 2; separate mini window → Task 3.
- Type consistency: `MonitorFeedState`/`reduceMonitor` used only by `useMonitorFeed`; `SideTab` lives in `sideTabs.ts` and is re-exported by `SidePanel`.
- The design doc's optional filter-sync question is settled: each window keeps its own MIDI/OSC checkboxes in local state (no persistence), matching the current MONITOR tab behaviour.
- No new backend log source; no engine change.

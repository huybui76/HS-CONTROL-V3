# PHASE 9 — OSC INPUT

**Date:** 2026-11-11 · macOS arm64
**Evidence:** `evidence/phase9-osc-in.txt`, `crates/showcore/src/osc_in.rs` (9 tests), engine tests (5).

---

## What the reference did, and what changed

Phase 0 recorded two defects in 404TimeCode's OSC input:

1. **It auto-binds UDP on launch** and raises a **blocking modal** if the port is busy.
2. The listener lifecycle is entangled with project open.

This implementation inverts both:

| | 404TimeCode | This app |
|---|---|---|
| Listener start | automatic on mount | **explicit operator action only** |
| Bind failure | blocking modal dialog | **inline status text**, app keeps running |
| Busy port | operator must fix it manually | probes upward and reports the port it used |
| Blocking | launch blocked | never blocks the UI or the show |

## Verified end-to-end in the running app

With `hs-control` holding UDP 7000 and `Arena` holding 7001, pressing start:

```
showcontr 44902  huy  7u  IPv4  UDP *:7002     ← the app bound 7002
● listening
```

Four real datagrams sent from an external process, all decoded and displayed:

| Sent | Displayed |
|---|---|
| `/composition/layers/1/clips/1/connect` `,i 1` | ✅ |
| `/composition/layers/2/video/opacity` `,f 0.75` | ✅ `0.750` |
| `/td/note` `,s "hello"` | ✅ `"hello"` |
| `/td/trigger` `,T` | ✅ |

## Design

```
UdpSocket  ──►  osc-listener thread  ──►  bounded channel  ──►  engine log
                (owns the socket)         (4096, counted)      (1000 entries)
```

- **Never on the show thread.** The socket lives on a dedicated `osc-listener` thread;
  the tick loop calls `pump_osc_input()` which is non-blocking (`try_recv`).
- **Bounded twice.** The channel caps at 4096 pending and counts drops; the engine log
  caps at 1000 entries and drops the oldest. A flood cannot grow memory without limit.
- **Decode is total.** Malformed datagrams are counted (`decode_errors`) and skipped —
  never fatal. The decoder handles `i f s T F N` plus `d t b` by skipping them safely.
- **`T`/`F` carry no payload.** A naive decoder reads 4 bytes past the tags; there is a
  test for exactly that (`decodes_bool_tags_without_payload`).

## Tests (14 new, 131 total)

Listener: receive, drain non-blocking + ordering, bind failure is a value, stop releases
the port, malformed counted. Decoder: int/float/string, bool tags, no-args, garbage,
truncated packet. Engine: off until started, idempotent start, pump collects, pump is a
no-op without a listener, log stays bounded under a 1200-message flood.

## Bugs found while wiring the UI

All real, all fixed:

1. **Stale error persisted after success** — the panel kept showing "Address already in
   use" for a port that had become free. Success now clears it.
2. **Port field hidden after a failure** — the operator could not change the port to
   recover. The field is now always visible.
3. **`toggle` and the row button used different code paths**, so the auto-advance only
   worked from one of them. Unified into `startAt(p)`.
4. **Tauri does not re-embed `dist/` on a plain `cargo build`** — three rounds of
   "the fix isn't working" were actually a stale embedded frontend. `touch build.rs`
   before building is required; this is now a documented step, not a guess.

## Not done

- Received OSC is **displayed and logged but does not yet trigger anything**. There is no
  mapping from an incoming address to a transport action or a cue. That is the next step
  and the point where input becomes useful rather than diagnostic.
- No OSC-over-TCP, no bundling (`#bundle`) — messages only.

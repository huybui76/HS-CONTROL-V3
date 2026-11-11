# PHASE 9b — OSC INPUT DRIVES THE TRANSPORT

**Date:** 2026-11-11 · macOS arm64
**Evidence:** `evidence/phase9b-osc-actions.txt`; 18 new tests (149 total).

Phase 9 delivered a listener that received and logged OSC. This closes the gap
noted at the end of that report: received messages now **do something**.

---

## The safety model (the reason this is a separate module)

An OSC port is reachable by anything on the network. A show controller that acts on
unrecognised packets is a show that a stray laptop can stop mid-cue. So `osc_map`:

- **starts empty.** An inbound address is inert unless explicitly bound.
- uses a **private prefix** for its defaults (`/showcontrol/…`), so it never squats on a
  media server's address space. A test asserts every default starts with that prefix.
- **counts** matched / suppressed / unmapped, so the operator can see what is arriving.
- performs **no I/O** — it returns a decision; the engine performs it in exactly one place.

## Verified in the running app

Bindings installed (4), listener bound on **7002** (7000 and 7001 were held by other
apps), then datagrams sent from an external process:

| Address sent | Observed transition |
|---|---|
| `/showcontrol/play` | `STOPPED 00:00:00:00` → **`PLAYING 00:00:01:26`** |
| `/showcontrol/pause` | `PLAYING` → **`PAUSED 00:00:15:08`** |
| `/showcontrol/toggle` | `PAUSED` → **`PLAYING 00:00:16:26`** |
| `/showcontrol/toggle` | `PLAYING` → **`PAUSED 00:00:16:29`** |
| `/showcontrol/stop` | `PAUSED` → **`STOPPED 00:00:00:00`** |

## Negative test (the one that matters)

Seven near-miss addresses were sent at a stopped transport:

```
/play   /PLay   /showcontrol/pla   /composition/layers/1/clips/1/connect
'/showcontrol/play '   /showcontrol/play/extra   /showcontrol/PLAY
```

**Result: state remained `STOPPED`.** Matching is exact-string and case-sensitive, so
fuzzy or spoofed addresses cannot start a show.

## Triggers

Three modes, each tested:

| Mode | Behaviour | Use |
|---|---|---|
| `every` | fires on every match | transport buttons |
| `truthy` | fires only when arg 0 is non-zero; **no argument never fires** | Resolume-style `/connect` addresses that send 1/0 |
| `once` | fires once until `reset_once_flags` | a one-shot advance |

The `truthy` rule has an explicit test for the dangerous case: a message with **no
arguments** must not fire, otherwise every unrelated packet on that address would.

## What is deliberately not here

- **No cue-level control.** Only transport (play/pause/stop/toggle/seek/nudge). Binding an
  OSC address to a specific cue id is a different feature and would need the cue
  scheduler's fire ledger involved; it is not attempted here.
- **No learn mode.** Bindings are typed, not captured from traffic.
- **Bindings are not persisted** in the project file yet — they live for the session. This
  is a real gap: reopening the app loses them.
- **No OSC bundles** (`#bundle`) and no OSC-over-TCP.

## Bug found

`OscAction` used `#[serde(tag = "kind")]` with newtype variants (`SeekFrame(u64)`), which
serde cannot represent internally-tagged. The serialisation test failed immediately with
`cannot serialize tagged newtype variant`. Fixed with adjacent tagging
(`tag = "kind", content = "value"`), which also produces readable JSON.

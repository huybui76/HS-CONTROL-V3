# PHASE — PROJECT LIFECYCLE (New / Open / Save / Guard / Autosave)

**Date:** 2026-11-11 · macOS arm64
**Evidence:** `evidence/PROJECT-LIFECYCLE.txt`
**Status: New = PASS · Open = PASS · Save / Save As = PASS · Unsaved guard = PASS · Autosave = PASS (written) · Recovery prompt = UNVERIFIED**

---

## 1. What was actually broken

The objective listed "project" as a priority, and the previous reports described the
package format as done. Auditing the UI showed something worse than incomplete:

```
grep -c "api.save\|api.load" app/src/App.tsx   ->  0
```

`save_project` and `load_project` existed in Rust and had passing unit tests, but **the
application never called them**. There was no New, no Open, no Save button, no unsaved
indicator, and no way for a user to keep their work. A "completed project data model"
that the user cannot reach is not a completed feature.

## 2. What was added

| Piece | Behaviour |
|---|---|
| **Project bar** | New / Open… / Save / Save As… plus the current file name |
| **Dirty marker** | a `●` appears the moment anything mutates (cue add/remove/move/edit, media import, clip placement) and clears on save |
| **Unsaved guard** | New and Open both ask *"This project has unsaved changes. Continue without saving?"* — Cancel keeps everything, OK discards |
| **Autosave mirror** | every save also writes `autosave/session.json`, separate from the user document |
| **Recovery hooks** | `recovery_available` / `recover_from_autosave` commands and a Recover button that appears only when the autosave is newer |

## 3. Verified end to end (driven through the accessibility tree)

1. add a cue → **dirty marker appears**, cue count 1
2. Save As → native panel → **`saved demo-show.showproj`**, marker clears
3. package on disk: `project.json` + `autosave/session.json`
4. add another cue → dirty again (2 cues)
5. **New** → guard dialog appears
   - **Cancel** → 2 cues kept, still dirty, same project open — **PASS**
   - **OK** → 0 cues, dirty cleared, name `Untitled` — **PASS**
6. **Open…** → `demo-show.showproj` → `opened demo-show.showproj`, cues=1, dirty=0,
   cue list shows **`Cue 1 @ 0f`** — **PASS**

The manifest written is schema v1 with `rate 30/1`, `drop_frame false`, and — the
safety-critical detail — **`osc_input enabled=false`**. Opening a project never starts
a listener, which is the reference defect this app deliberately does not reproduce.

## 4. Bugs found while doing this

- The first UI attempt had **no dirty tracking at all**, so the guard could never fire.
  Dirty had to be threaded through every mutating command, not just `save`.
- `remove_cue` was left calling an undefined `engine.replace_project_sync()` from an
  earlier edit; the compiler caught it, but it shows the mutation path had never been
  exercised end to end.
- Synthetic CGEvents would not activate buttons inside macOS save/open sheets. The fix
  was a small Swift tool using `AXUIElementPerformAction(AXPress)` — clicks alone were
  silently ignored and looked like the app was broken.

## 5. Known gaps

| gap | status |
|---|---|
| **Recovery prompt UI** — commands exist, the button only appears when an autosave is newer; the actual recovery flow has not been exercised | UNVERIFIED |
| **Periodic autosave** — currently written on save only, not on a timer while editing | not implemented |
| **Quit guard** — closing the window does not yet intercept and ask | not implemented |
| `project.name` stays `Untitled` because New always passes that name; the file name is correct | cosmetic, documented |
| Rename project | not implemented |

#!/usr/bin/env python3
"""Audit that every document-mutating Tauri command notifies the UI.

The UI re-reads the cue list, LTC settings and rate only when `revision` changes.
A command that mutates the project without bumping it looks to the operator like
"the app ignored my edit" and no unit test can catch it, because the tests never
cross the IPC boundary. This script is the guard.

Exit code 1 when an unsynced mutating command is found.
"""
import re, sys, pathlib

SRC = pathlib.Path(__file__).resolve().parent.parent / "app/src-tauri/src/lib.rs"
s = SRC.read_text()

CMDS = re.findall(r'#\[tauri::command\]\s*\n(?:async )?fn (\w+)\(([^)]*)\)[^{]*\{(.*?)\n\}', s, re.S)

MUTATES = re.compile(
    r'g\.project\s*=\s|p\.add_cue|p\.remove_cue'
    r'|c\.(name|osc_address|trigger_frame|mode|args|color|enabled|duration_frames)\s*='
    r'|project\.media\.push|\.cues\.get_mut|engine\.set_rate\('
    # Direct writes to the timeline tables bypass `edit()`, which is how a placed
    # audio clip once stayed invisible to the UI: revision never changed, so the
    # refetch never happened. Any write to these maps must be synced.
    r'|(g\.)?project\.clips\.(insert|remove|retain)'
    r'|(g\.)?project\.instances\.(insert|remove|retain)'
    r'|(?:^|[^.\w])p\.clips\.(insert|remove|retain)'
)
# edit() bumps the revision AND calls engine.replace_project, so a command routed
# through it is synced on both counts.
SYNCED = ('edit(&mut g', 'edit_gesture(&mut g', 'revision', 'touch(&mut g)')

# The engine holds a copy of the project for scheduling. A command that changes
# cues/rate must refresh it, or the scheduler keeps firing the old document.
NEEDS_ENGINE = re.compile(
    r'p\.add_cue|p\.remove_cue'
    r'|c\.(osc_address|trigger_frame|mode|args|enabled|duration_frames)\s*='
    r'|engine\.set_rate\('
)
# `edit()` only counts as engine-synced if its own body actually calls
# replace_project. Checking for the call site alone let a broken edit() pass.
_edit_body = re.search(r'fn edit<F>\(.*?\n\}', s, re.S)
# A drag closes with `edit_gesture(.., true, ..)`, which shares the same
# replace_project + revision body; the audit must accept either entry point.
_gesture_body = re.search(r'fn edit_gesture<F>\(.*?\n\}', s, re.S)
EDIT_SYNCS_ENGINE = bool(
    (_edit_body and 'engine.replace_project' in _edit_body.group(0))
    or (_gesture_body and 'engine.replace_project' in _gesture_body.group(0))
)
ENGINE_SYNCED = ('engine.replace_project', 'engine.set_rate')
if EDIT_SYNCS_ENGINE:
    ENGINE_SYNCED = ENGINE_SYNCED + ('edit(&mut g', 'edit_gesture(&mut g')

bad = []
bad_engine = []
checked = 0
for name, _args, body in CMDS:
    if not MUTATES.search(body):
        continue
    checked += 1
    if not any(tok in body for tok in SYNCED):
        bad.append(name)
    if NEEDS_ENGINE.search(body) and not any(tok in body for tok in ENGINE_SYNCED):
        bad_engine.append(name)

print(f"mutating commands checked: {checked}")
if bad:
    print("UNSYNCED (mutate the document but never bump revision):")
    for b in bad:
        print(f"  - {b}")
if bad_engine:
    print("ENGINE STALE (change scheduling data but never refresh the engine):")
    for b in bad_engine:
        print(f"  - {b}")
if bad or bad_engine:
    sys.exit(1)
print("all mutating commands bump the revision")
print("all scheduling-affecting commands refresh the engine")

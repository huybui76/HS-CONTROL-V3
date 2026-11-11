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
)
SYNCED = ('edit(&mut g', 'revision', 'touch(&mut g)')

bad = []
checked = 0
for name, _args, body in CMDS:
    if not MUTATES.search(body):
        continue
    checked += 1
    if not any(tok in body for tok in SYNCED):
        bad.append(name)

print(f"mutating commands checked: {checked}")
if bad:
    print("UNSYNCED (mutate the document but never bump revision):")
    for b in bad:
        print(f"  - {b}")
    sys.exit(1)
print("all mutating commands bump the document revision")

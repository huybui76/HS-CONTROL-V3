#!/usr/bin/env python3
"""Every #[tauri::command] must be listed in generate_handler!.

This exists because `add_folder` was defined, exposed in api.ts, called by the UI,
and still did nothing: Tauri refuses unknown commands, the invoke rejected, and the
failure was swallowed by a catch. The existing wiring audit only checked
registered -> UI, never defined -> registered, so it passed.
"""
import re, sys, pathlib

src = pathlib.Path('app/src-tauri/src/lib.rs').read_text()
defined = re.findall(
    r'#\[tauri::command[^\]]*\]\s*(?:\n\s*)*?(?:pub )?(?:async )?fn (\w+)', src)
m = re.search(r'generate_handler!\[(.*?)\]', src, re.S)
if not m:
    print("FAIL: no generate_handler! block found")
    sys.exit(1)
registered = [n.strip() for n in m.group(1).split(',') if n.strip()]

missing = sorted(set(defined) - set(registered))
unknown = sorted(set(registered) - set(defined))
dupes = sorted({n for n in registered if registered.count(n) > 1})

print(f"defined: {len(defined)}  registered: {len(registered)}")
for label, items in (("defined but NOT registered", missing),
                     ("registered but not defined", unknown),
                     ("registered twice", dupes)):
    print(f"  {label}: {items if items else 'none'}")

if missing or unknown or dupes:
    print("FAIL")
    sys.exit(1)
print("PASS every command is registered and unique")

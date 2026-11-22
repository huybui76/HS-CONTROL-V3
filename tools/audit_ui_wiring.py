#!/usr/bin/env python3
"""Audit that every command the API layer exposes is actually reachable from the UI.

Five separate failures in this project had the same shape: a Rust command existed,
was registered, was exposed in api.ts — and no UI file ever called it. The feature
was therefore invisible to the operator while every unit test passed.

This checks three links in the chain:
  1. the command is registered in generate_handler!
  2. it is exposed as a method in api.ts
  3. some .tsx file calls that method

Exit code 1 on any break.
"""
import re, sys, pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
LIB = ROOT / "app/src-tauri/src/lib.rs"
API = ROOT / "app/src/api.ts"
UI_DIR = ROOT / "app/src"

lib = LIB.read_text()
api = API.read_text()
ui = {p.name: p.read_text() for p in UI_DIR.glob("*.tsx")}

reg_match = re.search(r"generate_handler!\[(.*?)\]", lib, re.S)
if not reg_match:
    print("could not find generate_handler!")
    sys.exit(2)
registered = {
    path.strip().split("::")[-1]
    for path in reg_match.group(1).split(",") if path.strip()
}

# api method -> command
# Match every method whose body invokes a command, regardless of the generic's
# shape (call<Record<string, unknown>> broke a naive <[^>]*> pattern).
methods = dict(re.findall(
    r"(\w+):\s*(?:\([^)]*\))?\s*=>\s*call<.*?>\('([a-z_]+)'", api, re.S))

# Commands deliberately retired from the interface.
#
# The sidebar used to expose an OSC binding table and a raw inbound-packet log.
# Both were removed on purpose (the monitor window owns observation; the OSC tab
# now only sets the receive port and the send destinations), but the Rust
# commands stay: they are still the supported way to drive these from scripts.
# Listing them here keeps the audit honest — a NEW dead link still fails.
RETIRED_FROM_UI = {
    "diagnostics",
    "osc_bind",
    "osc_bind_defaults",
    "osc_bindings",
    "osc_in_log",
    "osc_unbind",
    "remote_actions",
}

problems = []

# link 1 -> 2: registered commands that the api layer never exposes
for cmd in sorted(registered - set(methods.values())):
    problems.append(("NOT IN API", cmd, "registered in Rust but no api.ts method"))

# link 2 -> 3: api methods no UI file calls
for meth, cmd in sorted(methods.items(), key=lambda x: x[1]):
    if cmd in RETIRED_FROM_UI:
        continue
    if not any(f"api.{meth}(" in t for t in ui.values()):
        problems.append(("NOT CALLED", cmd, f"api.{meth}() is never used by any .tsx"))

print(f"registered commands      : {len(registered)}")
print(f"api methods              : {len(methods)}")
if problems:
    print("\nBROKEN LINKS:")
    for kind, cmd, why in problems:
        print(f"  [{kind:<11}] {cmd:<22} {why}")
    sys.exit(1)
if RETIRED_FROM_UI:
    print(f"retired from UI on purpose   : {len(RETIRED_FROM_UI)}")
print("every other registered command is exposed and called by the UI")

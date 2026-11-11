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
registered = set(re.findall(r"\b([a-z_][a-z0-9_]*)\b", reg_match.group(1)))
registered -= {"tauri", "generate_handler"}

# api method -> command
# Match every method whose body invokes a command, regardless of the generic's
# shape (call<Record<string, unknown>> broke a naive <[^>]*> pattern).
methods = dict(re.findall(
    r"(\w+):\s*(?:\([^)]*\))?\s*=>\s*call<.*?>\('([a-z_]+)'", api, re.S))

problems = []

# link 1 -> 2: registered commands that the api layer never exposes
for cmd in sorted(registered - set(methods.values())):
    problems.append(("NOT IN API", cmd, "registered in Rust but no api.ts method"))

# link 2 -> 3: api methods no UI file calls
for meth, cmd in sorted(methods.items(), key=lambda x: x[1]):
    if not any(f"api.{meth}(" in t for t in ui.values()):
        problems.append(("NOT CALLED", cmd, f"api.{meth}() is never used by any .tsx"))

print(f"registered commands      : {len(registered)}")
print(f"api methods              : {len(methods)}")
if problems:
    print("\nBROKEN LINKS:")
    for kind, cmd, why in problems:
        print(f"  [{kind:<11}] {cmd:<22} {why}")
    sys.exit(1)
print("every registered command is exposed and called by the UI")

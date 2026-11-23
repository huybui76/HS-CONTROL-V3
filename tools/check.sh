#!/usr/bin/env bash
# Single entry point for every automated check in this repository.
#
# Why one script: the two audits below exist because the same class of bug kept
# slipping through (a command that nothing calls; a mutation nobody is told
# about). Having them behind one command means "it passes" is one statement,
# not a list someone can run selectively and quietly skip.
set -uo pipefail
cd "$(dirname "$0")/.."

# cargo/npx are often not on PATH for non-interactive shells
export PATH="$HOME/.cargo/bin:$PATH"

# Sanity: a missing tool must be a loud failure, not a silent "no tests ran".
for tool in cargo python3 npx; do
  command -v "$tool" >/dev/null 2>&1 || { echo "missing required tool: $tool"; exit 2; }
done

RED=$'\033[31m'; GREEN=$'\033[32m'; DIM=$'\033[2m'; OFF=$'\033[0m'
fail=0
step() { printf '%s==> %s%s\n' "$DIM" "$1" "$OFF"; }
ok()   { printf '  %sPASS%s %s\n' "$GREEN" "$OFF" "$1"; }
bad()  { printf '  %sFAIL%s %s\n' "$RED" "$OFF" "$1"; fail=1; }

step "core test suite"
# Run once and keep the output: running the suite twice wasted seconds and made
# the two invocations able to disagree.
core_out=$(cargo test --release --manifest-path crates/showcore/Cargo.toml 2>&1)
core_sum=$(printf '%s' "$core_out" | grep -o "test result: ok\. [0-9]* passed; [0-9]* failed" | head -1)
if printf '%s' "$core_out" | grep -q "test result: FAILED"; then
  printf '%s\n' "$core_out" | grep -A6 "^---- " | head -20
  bad "core tests"
elif [ -n "$core_sum" ]; then
  ok "$core_sum"
else
  printf '%s\n' "$core_out" | tail -10
  bad "core tests produced no summary (build error?)"
fi

step "core Clippy (all targets)"
if clippy_out=$(cargo clippy --manifest-path crates/showcore/Cargo.toml --all-targets 2>&1); then
  ok "core Clippy completed"
else
  printf '%s\n' "$clippy_out" | tail -60
  bad "core Clippy"
fi

step "core build with decode only"
if decode_out=$(cargo build --manifest-path crates/showcore/Cargo.toml --no-default-features --features decode 2>&1); then
  ok "core builds with decode and without CPAL"
else
  printf '%s\n' "$decode_out" | tail -60
  bad "core decode-only build"
fi

step "revision + engine sync audit"
if python3 tools/audit_revision.py; then ok "all mutating commands notify the UI and refresh the engine"; else bad "revision audit"; fi

step "UI wiring audit"
if python3 tools/audit_command_registration.py
python3 tools/audit_ui_wiring.py; then ok "every command is exposed and called"; else bad "ui wiring audit"; fi

step "rust build (app)"
if (cd app/src-tauri && cargo build 2>&1 | grep -qE "^error"); then
  (cd app/src-tauri && cargo build 2>&1 | grep -E "^error" | head -10)
  bad "app build"
else
  ok "app builds"
fi

step "frontend unit tests"
ui_out=$(cd app && node --test --experimental-strip-types src/ 2>&1)
ui_sum=$(printf '%s' "$ui_out" | grep -oE "pass [0-9]+" | head -1)
if printf '%s' "$ui_out" | grep -qE "^. fail [1-9]" || printf '%s' "$ui_out" | grep -q "fail [1-9]"; then
  printf '%s\n' "$ui_out" | grep -E "✖|AssertionError" | head -10
  bad "frontend tests"
elif printf '%s' "$ui_out" | grep -qE "pass [0-9]+"; then
  ok "frontend $ui_sum, 0 failed"
else
  printf '%s\n' "$ui_out" | tail -10
  bad "frontend tests produced no summary"
fi

step "typescript types (app)"
if (cd app && npx tsc --noEmit 2>&1 | head -10 | grep -q .); then
  (cd app && npx tsc --noEmit 2>&1 | head -10)
  bad "tsc"
else
  ok "no type errors"
fi

step "typescript types (tests)"
if (cd app && npx tsc -p tsconfig.test.json --noEmit 2>&1 | head -10 | grep -q .); then
  (cd app && npx tsc -p tsconfig.test.json --noEmit 2>&1 | head -10)
  bad "tsc (tests)"
else
  ok "no type errors in tests"
fi

echo
if [ "$fail" -eq 0 ]; then
  printf '%sALL CHECKS PASSED%s\n' "$GREEN" "$OFF"
else
  printf '%sCHECKS FAILED%s\n' "$RED" "$OFF"
fi
exit "$fail"

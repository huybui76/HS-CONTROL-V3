#!/bin/bash
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
OUT=evidence/priority678-suite.txt
: > "$OUT"
echo "# Priorities 6/7/8 — full suite on macOS $(sw_vers -productVersion) $(uname -m)" >> "$OUT"
echo "# host: $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores" >> "$OUT"
echo "# date: $(date -Iseconds)" >> "$OUT"
echo "# rust: $(rustc --version)" >> "$OUT"
echo >> "$OUT"
echo "## automated tests" >> "$OUT"
(cd crates/showcore && cargo test --release 2>&1) >> "$OUT"
echo >> "$OUT"; echo "## audio sync vs master clock" >> "$OUT"
crates/showcore/target/release/audio_sync >> "$OUT" 2>&1 || true
echo >> "$OUT"; echo "## real device playback" >> "$OUT"
( crates/showcore/target/release/audio_device >> "$OUT" 2>&1 & P=$!; sleep 18; kill -9 $P 2>/dev/null ) || true
echo >> "$OUT"; echo "## osc e2e (regression)" >> "$OUT"
crates/showcore/target/release/e2e_osc >> "$OUT" 2>&1 || true
grep -E "test result: ok" "$OUT" | head -1

#!/bin/bash
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
OUT=evidence/phase6-suite.txt
: > "$OUT"
echo "# showcore Phase 6 (audio sync) test suite" >> "$OUT"
echo "# host: $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores" >> "$OUT"
echo "# date: $(date -Iseconds)  rust: $(rustc --version)" >> "$OUT"
echo >> "$OUT"
(cd crates/showcore && cargo test --release 2>&1) >> "$OUT"
echo >> "$OUT"; echo "# ---- audio sync vs clock ----" >> "$OUT"
crates/showcore/target/release/audio_sync >> "$OUT" 2>&1 || true
echo >> "$OUT"; echo "# ---- real device playback ----" >> "$OUT"
( crates/showcore/target/release/audio_device >> "$OUT" 2>&1 & P=$!; sleep 20; kill -9 $P 2>/dev/null ) || true
grep -E "test result: ok. [0-9]+ passed" "$OUT" | head -2

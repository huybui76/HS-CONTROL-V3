#!/bin/bash
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
OUT=evidence/phase3-suite.txt
: > "$OUT"
echo "# showcore Phase 3 test suite" >> "$OUT"
echo "# host: $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores" >> "$OUT"
echo "# date: $(date -Iseconds)" >> "$OUT"
echo "# rust: $(rustc --version)" >> "$OUT"
echo >> "$OUT"
(cd crates/showcore && cargo test --release 2>&1) >> "$OUT"
echo >> "$OUT"
echo "# ---- e2e osc ----" >> "$OUT"
crates/showcore/target/release/e2e_osc >> "$OUT" 2>&1
echo >> "$OUT"
echo "# ---- behaviour demo ----" >> "$OUT"
crates/showcore/target/release/core_demo >> "$OUT" 2>&1
grep -E "test result|running [0-9]+ tests" "$OUT"

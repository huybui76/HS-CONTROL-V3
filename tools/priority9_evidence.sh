#!/bin/bash
set -e
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
OUT=evidence/priority9-suite.txt
: > "$OUT"
echo "# Priority 9 — sample-rate conversion (macOS $(sw_vers -productVersion) $(uname -m))" >> "$OUT"
echo "# date: $(date -Iseconds)  rust: $(rustc --version)" >> "$OUT"
echo >> "$OUT"; echo "## automated tests" >> "$OUT"
(cd crates/showcore && cargo test --release 2>&1) >> "$OUT"
echo >> "$OUT"; echo "## SRC on a real 44.1k file at 48k device rate" >> "$OUT"
crates/showcore/target/release/src_real testmedia/rate-44k-1khz.wav >> "$OUT" 2>&1 || true
echo >> "$OUT"; echo "## independent analysis of the rendered device output" >> "$OUT"
crates/showcore/target/release/src_dump testmedia/rate-44k-1khz.wav /tmp/src_verify.wav >> "$OUT" 2>&1
python3 - >> "$OUT" 2>&1 <<'PY'
import wave, array
w=wave.open('/tmp/src_verify.wav'); sr=w.getframerate(); ch=w.getnchannels()
a=array.array('h'); a.frombytes(w.readframes(w.getnframes()))
mono=a[0::ch]; mid=mono[len(mono)//3:2*len(mono)//3]
cross=sum(1 for i in range(1,len(mid)) if (mid[i-1]<=0)!=(mid[i]<=0))
print(f"device output {sr}Hz {ch}ch -> measured {(cross/2.0)*sr/len(mid):.2f} Hz (target 1000)")
PY
grep -E "test result: ok" "$OUT" | head -1

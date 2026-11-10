#!/bin/bash
# Runs a benchmark binary N times, recording load state so results are self-describing.
OUT="$1"; shift
N="${1:-3}"; shift
: > "$OUT"
echo "# host: $(sysctl -n machdep.cpu.brand_string) | cores=$(sysctl -n hw.ncpu)" >> "$OUT"
echo "# cut: $(date -Iseconds)" >> "$OUT"
for i in $(seq 1 "$N"); do
  echo "===== RUN $i  load_before: $(sysctl -n vm.loadavg | tr -d '{}')  $(uptime | sed 's/.*load averages://')" >> "$OUT"
  "$@" >> "$OUT" 2>&1
  echo "----- load_after: $(uptime | sed 's/.*load averages://')" >> "$OUT"
done

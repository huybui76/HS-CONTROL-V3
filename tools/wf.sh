#!/bin/bash
# workflow helper: fg <app>, snap <name>, clickc <path> etc.
ROOT="/Users/huy/Documents/HS CONTROL V3"
R="$ROOT/evidence/404/live"
T="$ROOT/tools"
PID=${PID:-33685}
fg() { osascript -e "tell application \"System Events\" to tell process \"404TimeCode\" to set frontmost to true" >/dev/null 2>&1; sleep 0.35; }
snap() { "$T/axdump" "$PID" 40 > "$R/$1.ax.txt" 2>/dev/null; echo "[$1] $(wc -l < "$R/$1.ax.txt" | tr -d ' ') nodes"; }
clickel() { # clickel <axpath>  — looks up center coords then clicks
  local p="$1"
  local line
  line=$("$T/axdump" "$PID" 40 2>/dev/null | grep -F "$p|" | head -1)
  local c
  c=$(echo "$line" | grep -oE 'c=[0-9]+,[0-9]+' | head -1 | sed 's/c=//')
  if [ -z "$c" ]; then echo "NO GEOM for $p"; return 1; fi
  local x=${c%,*} y=${c#*,}
  "$T/uictl" click "$x" "$y" >/dev/null
  echo "clicked $p at $x,$y"
}
key() { "$T/uictl" key "$@" >/dev/null; }

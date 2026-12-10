#!/usr/bin/env bash
# Measure how heavy a Firefox-based browser is: install size, start time and
# memory with a few sites open. Runs headless with a fresh profile, so it does
# not touch anyone's real profile. Used to compare Lobster releases with each
# other and with stock Firefox ESR.
#
#   scripts/measure.sh <unpacked-browser-dir> <binary-name> [label]
#   e.g. scripts/measure.sh /tmp/m060/lobster lobster "Lobster 0.6.0"
#
# Prints one line per measurement and a final CSV line.
set -uo pipefail
DIR=$1; BIN=$2; LABEL=${3:-$BIN}
SITES=(https://en.wikipedia.org/wiki/Lobster https://github.com/quietbytehq/LoboBrowser
       https://www.bbc.com/news https://www.youtube.com/)
WAIT=${MEASURE_WAIT:-45}

size_mb=$(du -sm "$DIR" | cut -f1)

# One profile for all runs, warmed up first: the first start of a new profile
# does one-off work (uBlock compiles its filter lists, caches are built) that
# a real profile has done long ago.
P=$(mktemp -d)
"$DIR/$BIN" --headless --no-remote --profile "$P" about:blank >/dev/null 2>&1 &
W=$!; sleep "${MEASURE_WARMUP:-60}"; kill $W 2>/dev/null; wait $W 2>/dev/null; sleep 2

# Start time: median of 5 runs of a headless start that loads about:blank,
# takes a screenshot and quits. Includes shutdown, so treat it as relative.
starts=()
for i in 1 2 3 4 5; do
  t0=$(date +%s%N)
  timeout 60 "$DIR/$BIN" --headless --no-remote --profile "$P" --screenshot "$P/s.png" about:blank >/dev/null 2>&1
  t1=$(date +%s%N)
  starts+=($(( (t1 - t0) / 1000000 )))
done
start_ms=$(printf '%s\n' "${starts[@]}" | sort -n | sed -n 3p)

# Memory: open the sites in one headless session, wait, add up the PSS of the
# browser and all its child processes (PSS shares libraries fairly).
"$DIR/$BIN" --headless --no-remote --profile "$P" "${SITES[@]}" >/dev/null 2>&1 &
MAIN=$!
sleep "$WAIT"
pids() { echo "$1"; for c in $(cat /proc/"$1"/task/*/children 2>/dev/null); do pids "$c"; done; }
pss_kb=0; procs=0; details=()
for p in $(pids $MAIN | sort -u); do
  k=$(awk '/^Pss:/{print $2}' /proc/"$p"/smaps_rollup 2>/dev/null)
  [ -n "$k" ] || continue
  pss_kb=$((pss_kb + k)); procs=$((procs + 1))
  # The process name says what it is: Web Content, Isolated Web Co, WebExtensions, RDD Process...
  details+=("$((k / 1024)) MB  $(cat /proc/"$p"/comm)")
done
kill $MAIN 2>/dev/null; sleep 3; kill -9 $MAIN 2>/dev/null
rm -rf "$P"

printf '  %s\n' "${details[@]}" | sort -rn
echo "$LABEL: install ${size_mb} MB, start ${start_ms} ms (runs: ${starts[*]}), memory $((pss_kb / 1024)) MB in $procs processes with ${#SITES[@]} sites after ${WAIT}s"
echo "csv,$LABEL,$size_mb,$start_ms,$((pss_kb / 1024)),$procs"

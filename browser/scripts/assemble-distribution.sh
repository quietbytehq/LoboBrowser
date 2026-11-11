#!/usr/bin/env bash
# Writes Lobster's distribution folder into a browser directory:
#   <dir>/distribution/policies.json            (search engines, uBlock settings, telemetry off)
#   <dir>/distribution/extensions/uBlock0@...xpi  (uBlock Origin, so it works offline on first run)
# Usage: assemble-distribution.sh <browser dir>
set -euo pipefail
cd "$(dirname "$0")/.."
DEST="$1/distribution"
CACHE=build-logs/tools/uBlock0@raymondhill.net.xpi
mkdir -p "$DEST/extensions" build-logs/tools
cp distribution/policies.json "$DEST/policies.json"
# Refresh the cached uBlock Origin at most once a day.
if [ ! -s "$CACHE" ] || [ -n "$(find "$CACHE" -mtime +0)" ]; then
  curl -fsSL -o "$CACHE.tmp" https://addons.mozilla.org/firefox/downloads/latest/ublock-origin/latest.xpi \
    && mv "$CACHE.tmp" "$CACHE" || echo "assemble-distribution: could not refresh uBlock Origin, using the cached copy"
fi
[ -s "$CACHE" ] && cp "$CACHE" "$DEST/extensions/uBlock0@raymondhill.net.xpi"
echo "assemble-distribution: wrote $DEST"

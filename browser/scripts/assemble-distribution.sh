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

# Release builds must carry the real update keys, or the self-updater can never
# install anything. Development builds may keep the placeholders.
if [ -n "${LOBSTER_RELEASE:-}" ] && grep -qx PLACEHOLDER ../dsh/crates/updater/keys/lobster-main.pub ../dsh/crates/updater/keys/lobster-rescue.pub; then
  echo "assemble-distribution: ERROR: update keys are placeholders (dsh/crates/updater/keys). See docs/UPDATES.md." >&2
  exit 1
fi

# DSH, the AI service: built from ../dsh and placed next to the browser binary,
# where the Lobster AI add-on finds and registers it.
if command -v cargo >/dev/null 2>&1; then
  cargo build --release --quiet --manifest-path ../dsh/Cargo.toml
fi
if [ -x ../dsh/target/release/dsh ]; then
  install -m 755 ../dsh/target/release/dsh "$1/dsh"
  echo "assemble-distribution: added DSH to $1"
else
  echo "assemble-distribution: WARNING: DSH not built; Lobster AI will say it is missing"
fi

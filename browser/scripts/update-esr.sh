#!/usr/bin/env bash
# Move Lobster to the Firefox ESR version in browser/surfer.json:
# keeps the old engine as ~/lobster-engine-previous, downloads the new source,
# re-applies Lobster's changes, then runs one release build.
#   browser/scripts/update-esr.sh   (after changing the version in surfer.json)
# Stops at the first failure and says where (no retries). This is a full build:
# about 80 minutes on the dev VM.
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p ~/build-logs
LOG=~/build-logs/lobster-esr-update-$(date +%Y%m%d-%H%M).log
status() { echo "$1" > ~/build-logs/lobster-ESR_STATUS; echo "=== $(date '+%F %T') $1" >> "$LOG"; }
fail() { status "FAILED at $1 (see $LOG)"; exit 1; }
cd "$REPO/browser"
export NODE_ENV=development
VER=$(node -p 'require("./surfer.json").version.version')
status "updating to Firefox $VER"
if [ -d engine ]; then
  rm -rf ~/lobster-engine-previous
  mv engine ~/lobster-engine-previous || fail "moving the old engine"
fi
status "downloading Firefox $VER"
nice -n 10 ./node_modules/.bin/surfer download >> "$LOG" 2>&1 || fail "download"
# surfer's first commit needs a git identity; make sure the pristine source is committed.
if ! git -C engine rev-parse -q --verify HEAD >/dev/null; then
  git -C engine commit -q -m "Firefox $VER" >> "$LOG" 2>&1 || fail "committing the Firefox source"
fi
git -C "$REPO" checkout -- browser/surfer.json 2>/dev/null
./node_modules/.bin/surfer set brand lobster >> "$LOG" 2>&1 || fail "set brand"
status "release build"
"$REPO/browser/scripts/build-release.sh" >> "$LOG" 2>&1
cat ~/build-logs/lobster-STATUS >> "$LOG"
grep -q '^DONE' ~/build-logs/lobster-STATUS && status "DONE" || status "FAILED in the release build: $(cat ~/build-logs/lobster-STATUS)"

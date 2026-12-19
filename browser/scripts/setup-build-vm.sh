#!/usr/bin/env bash
# One-time setup to build Lobster on a dev machine that already has git, Node 22
# and Rust (the dev VM). No sudo: it stops and tells you if a system package is
# missing. Downloads the Firefox ESR source and Mozilla's toolchains (~/.mozbuild).
#   browser/scripts/setup-build-vm.sh
# Log: ~/build-logs/lobster-setup-<date>.log. Stops at the first failure.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p ~/build-logs
LOG=~/build-logs/lobster-setup-$(date +%Y%m%d-%H%M).log
step() { echo "=== $(date '+%F %T') $1" | tee -a "$LOG"; echo "$1" > ~/build-logs/lobster-SETUP_STATUS; }
trap 'echo "FAILED at: $(cat ~/build-logs/lobster-SETUP_STATUS) (see $LOG)" | tee ~/build-logs/lobster-SETUP_STATUS' ERR

step "checking tools"
missing=()
for c in git node npm python3 unzip zip curl pkg-config; do command -v "$c" >/dev/null || missing+=("$c"); done
if [ ${#missing[@]} -gt 0 ]; then
  echo "Missing: ${missing[*]}. Install them, e.g.: sudo apt-get install -y ${missing[*]}" | tee -a "$LOG"
  false
fi
. ~/.cargo/env

cd "$REPO/browser"
mkdir -p build-logs locales release
touch locales/supported-languages locales/language-maps

step "surfer (npm)"
export NODE_ENV=development
npm ci --include=dev >> "$LOG" 2>&1

step "Firefox ESR source download"
[ -d engine/browser ] || nice -n 10 ./node_modules/.bin/surfer download >> "$LOG" 2>&1
if ! git -C engine rev-parse -q --verify HEAD >/dev/null 2>&1; then
  git -C engine commit -q -m "Firefox source" >> "$LOG" 2>&1
fi
git -C "$REPO" checkout -- browser/surfer.json 2>/dev/null || true

step "Lobster branding"
./node_modules/.bin/surfer set brand lobster >> "$LOG" 2>&1

step "import Lobster changes"
./scripts/import.sh >> "$LOG" 2>&1

step "Mozilla bootstrap (toolchains into ~/.mozbuild)"
command -v m4 >/dev/null || { echo "Missing: m4 (needed to build). Install it: sudo apt-get install -y m4, then run this script again." | tee -a "$LOG"; false; }
cd engine
nice -n 10 ./mach --no-interactive bootstrap --application-choice=browser >> "$LOG" 2>&1

step "DSH tests"
cd "$REPO/dsh" && nice -n 10 cargo test --workspace -q -j 6 >> "$LOG" 2>&1

step "DONE"

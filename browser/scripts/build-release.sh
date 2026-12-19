#!/usr/bin/env bash
# Lobster release build: optimised build, packages, checks.
#   browser/scripts/build-release.sh
# Output: browser/release/. Log: ~/build-logs/lobster-<date>.log, status in
# ~/build-logs/lobster-STATUS ("build", "package", "DONE" or "FAILED at …").
# Follows the dev VM rules: one build at a time, >= 9000 MB memory and >= 40 GB
# disk free, nice -n 10, at most LOBSTER_JOBS (default 6) jobs. Never retries.
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
cd "$REPO/browser"
. ~/.cargo/env
export NODE_ENV=development LOBSTER_RELEASE=1 LOBSTER_JOBS=${LOBSTER_JOBS:-6}
# No Mozilla updater means no "mar" tool; surfer package still wants a MAR file.
export MAR="$REPO/browser/scripts/no-mar.sh"
mkdir -p ~/build-logs
LOG=~/build-logs/lobster-$(date +%Y%m%d-%H%M).log
ln -sf "$LOG" ~/build-logs/lobster-latest.log
status() { echo "$1" > ~/build-logs/lobster-STATUS; echo "=== $(date '+%F %T') $1" >> "$LOG"; }
fail() { status "FAILED at $1 (see $LOG)"; exit 1; }

if pgrep -x 'rustc|cc1plus|clang|clang\+\+|ld.lld' >/dev/null || pgrep -f 'mach (build|package)' >/dev/null; then
  echo "A build is already running; not starting another." >&2; exit 1
fi
avail=$(free -m | awk '/^Mem:/{print $7}')
disk=$(df -BG --output=avail / | tail -1 | tr -dc 0-9)
echo "Memory available: ${avail} MB, disk free: ${disk} GB, jobs: $LOBSTER_JOBS" >> "$LOG"
[ "$avail" -ge 9000 ] || { echo "Only ${avail} MB memory available; need 9000." >&2; exit 1; }
[ "$disk" -ge 40 ] || { echo "Only ${disk} GB disk free; need 40." >&2; exit 1; }

# surfer builds "unofficial" branding unless the brand is set (kept in .surfer/).
[ "$(cat .surfer/dynamicConfig.brand.json 2>/dev/null)" = "\"lobster\"" ] || ./node_modules/.bin/surfer set brand lobster >> "$LOG" 2>&1 || fail "set brand"
status "import"
./scripts/import.sh >> "$LOG" 2>&1 || fail import
status "build"
nice -n 10 ./node_modules/.bin/surfer build >> "$LOG" 2>&1 || fail build
./scripts/post-build.sh >> "$LOG" 2>&1 || fail post-build
status "package"
nice -n 10 ./node_modules/.bin/surfer package >> "$LOG" 2>&1 || fail package
./scripts/make-packages.sh >> "$LOG" 2>&1 || fail make-packages
echo "Memory available after: $(free -m | awk '/^Mem:/{print $7}') MB" >> "$LOG"
ls -la release >> "$LOG"
git -C "$REPO" checkout -- browser/surfer.json 2>/dev/null  # surfer rewrites it
status "DONE"

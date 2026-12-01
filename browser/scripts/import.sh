#!/usr/bin/env bash
# Runs `surfer import`, then gives back the old timestamps to every file whose
# content did not change. surfer recreates the branding folder (and re-copies
# src/ files) on each import, which otherwise makes the next build recompile
# almost everything. With this, a rebuild only redoes what really changed.
set -euo pipefail
cd "$(dirname "$0")/.."
export NODE_ENV=development
SNAP=$(mktemp -d)
trap 'rm -rf "$SNAP"' EXIT

# Engine files changed by our git patches (src/**/*.patch).
mapfile -t PATCHED < <(find src -name '*.patch' -exec grep -h '^+++ b/' {} + | sed 's#^+++ b/##' | sort -u)

# Files surfer may rewrite: the branding folder, every file under src/, and the patched files.
mapfile -t FILES < <(
  { [ -d engine/browser/branding ] && (cd engine && find browser/branding -type f);
    (cd src && find . -type f ! -name '*.patch' ! -name '.gitkeep' | sed 's#^\./##');
    printf '%s\n' "${PATCHED[@]}"; } | sort -u)
for f in "${FILES[@]}"; do
  [ -f "engine/$f" ] && { mkdir -p "$SNAP/$(dirname "$f")"; cp -p "engine/$f" "$SNAP/$f"; }
done

# surfer applies each patch on top of the current file, so a patch that changed
# fails while the old version is still applied. Put patched files back to the
# Firefox original first; their timestamps are restored below if nothing changed.
for f in "${PATCHED[@]}"; do
  git -C engine checkout -q -- "$f" 2>/dev/null || true
done

./node_modules/.bin/surfer import
./scripts/fix-branding-urls.sh

kept=0
for f in "${FILES[@]}"; do
  if [ -f "$SNAP/$f" ] && [ -f "engine/$f" ] && cmp -s "$SNAP/$f" "engine/$f"; then
    touch -r "$SNAP/$f" "engine/$f"; kept=$((kept + 1))
  fi
done
echo "import.sh: kept the old timestamp on $kept unchanged files"

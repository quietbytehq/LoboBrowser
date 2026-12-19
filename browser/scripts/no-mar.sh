#!/usr/bin/env bash
# Stand-in for Mozilla's "mar" tool. Lobster is built without Mozilla's updater
# (--disable-updater), so the real tool is not built, but surfer's packaging
# step still asks for a MAR update file. Lobster updates itself through DSH
# (signed AppImage/tarball, docs/UPDATES.md) and never ships MAR files, so an
# empty placeholder is enough. Used via MAR=… in build-release.sh.
out=""
while [ $# -gt 0 ]; do
  if [ "$1" = "-c" ]; then out="$2"; break; fi
  shift
done
[ -n "$out" ] && : > "$out"
exit 0

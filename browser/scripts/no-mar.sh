#!/usr/bin/env bash
# Stand-in for Mozilla's "mar" tool. Lobster is built without Mozilla's updater
# (--disable-updater), so the real tool is not built, but surfer's packaging
# step still asks for a MAR update file. Lobster updates itself through DSH
# (signed AppImage/tarball, docs/UPDATES.md) and never ships MAR files, so an
# empty placeholder is enough. Used via MAR=… in build-release.sh.
# make_full_update.sh calls: mar ... -C <workdir> -c output.mar <files>
dir="."; out=""
while [ $# -gt 0 ]; do
  case "$1" in
    -C) dir="$2"; shift ;;
    -c) out="$2"; break ;;
  esac
  shift
done
[ -n "$out" ] || exit 0
case "$out" in /*) : > "$out" ;; *) : > "$dir/$out" ;; esac
exit 0

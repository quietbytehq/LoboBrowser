#!/usr/bin/env bash
# Puts Lobster's distribution folder (policies, bundled uBlock Origin) next to the built browser.
# Run after `surfer build`.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/assemble-distribution.sh "$(ls -d engine/obj-*/dist/bin | head -1)"

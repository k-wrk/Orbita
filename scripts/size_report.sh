#!/usr/bin/env bash
# Reports Rust source files above the size budget. Warning only (see tests/layout.rs for the gate).
set -euo pipefail
LIMIT="${1:-800}"
cd "$(dirname "$0")/.."
echo "Files over ${LIMIT} lines:"
find src -name '*.rs' -print0 | xargs -0 wc -l | grep -v ' total$' | sort -rn \
  | awk -v l="$LIMIT" '$1 > l {printf "  %6d  %s\n", $1, $2}'

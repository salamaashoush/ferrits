#!/usr/bin/env bash
# What this can actually draw, uncapped, at the size `ttfx` published its own
# numbers against. Needs a quiet machine to mean anything, which is why it is
# not in `just ready`.
#
# Three shapes, because the answer is a different one for each: a partial update
# is bound by nothing this program does, a full repaint is bound by the cells,
# and a braille field is bound by the dots, of which there are eight to a cell.
set -eu
cd "$(dirname "$0")/../.."
cargo build --release --quiet
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
COLS=${COLS:-200}
ROWS=${ROWS:-50}
SECONDS_EACH=${SECONDS_EACH:-2}

./target/release/ferrits --release benchmarks/tui/fps.ts -o "$work/fps"
./target/release/ferrits --release benchmarks/tui/effects.ts -o "$work/effects"

echo "${COLS}x${ROWS}, uncapped, ${SECONDS_EACH}s each"
for mode in partial full plasma; do
  python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" xterm-ferrits-golden \
    "$work/fps" "$SECONDS_EACH" "$mode" >/dev/null
done
python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" xterm-ferrits-golden \
  "$work/effects" "$SECONDS_EACH" >/dev/null

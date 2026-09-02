#!/usr/bin/env bash
# The pixel gate for `tsllvm:gfx`.
#
# node has no `tsllvm:gfx`, so `conformance.sh` cannot see any of it and there
# is no reference answer to compare against. What there is instead is the
# pixels: `golden.ts` draws known shapes into a render target with no window on
# the screen and checks what came back, which is what catches a colour packed
# backwards, a rectangle whose width and height swapped, or a `Float64Array`
# window read one field out.
#
# It needs a display, because a GL context does. On a machine without one this
# skips rather than fails: the alternative is a gate that nobody can run in CI
# and that therefore stops being run anywhere.
set -euo pipefail

cd "$(dirname "$0")/../.."

if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  echo "gfx: no display, skipping the pixel gate"
  exit 0
fi

BIN=./target/release/tsllvm
[ -x "$BIN" ] || BIN=./target/debug/tsllvm
[ -x "$BIN" ] || { echo "gfx: no compiler built"; exit 1; }

out=$("$BIN" run "$@" benchmarks/gfx/golden.ts 2>&1) || {
  echo "$out"
  exit 1
}
# raylib logs its device information on every run, which is the machine's and
# not this project's; what matters is the checks and the verdict.
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^golden: ok$'

# And the frame loop, which is a claim about time rather than about pixels: a
# window drawing at the display's rate while a socket, a timer and a fetch all
# go on beside it. It fails where the loop starves any of them.
out=$("$BIN" run "$@" examples/gfx/coexist.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^coexist: ok$'

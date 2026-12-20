#!/usr/bin/env bash
# The pixel gate for `ferrits:raylib`.
#
# node has no `ferrits:raylib`, so `just conformance` cannot see any of it and there
# is no reference answer to compare against. What there is instead is the
# pixels: `golden.ts` draws known shapes into a render target with no window on
# the screen and checks what came back, which is what catches a colour packed
# backwards, a rectangle whose width and height swapped, or a `Float64Array`
# window read one field out.
#
# It needs a display, because a GL context does. On a machine without one this
# skips rather than fails: the alternative is a gate that nobody can run in CI
# and that therefore stops being run anywhere.
#
# `--no-pixels` runs everything that needs no screen and stops before the three
# programs that do. That is what `just ready` asks for: those three open a
# window, because a GL context needs one whether or not anything is drawn where
# a person can see it, and a gate that puts three windows on the desktop of
# whoever is committing is one they will stop running. `just raylib` is the whole
# of it and is meant to be asked for.
set -euo pipefail

cd "$(dirname "$0")/../.."

# Taken out of the arguments rather than passed on: everything after this goes
# to the compiler, which is how `--rc-check` reaches it.
pixels=1
args=()
for a in "$@"; do
  if [ "$a" = "--no-pixels" ]; then pixels=0; else args+=("$a"); fi
done
set -- ${args+"${args[@]}"}

out_err=$(mktemp); trap 'rm -f "$out_err"' EXIT

BIN=./target/release/ferrits
[ -x "$BIN" ] || BIN=./target/debug/ferrits
[ -x "$BIN" ] || { echo "gfx: no compiler built"; exit 1; }

# What `lib/@ferrits/math/` rests on, checked before anything that needs a screen:
# chaining `Vector2` and `Color` allocates nothing, because the escape analysis
# puts every intermediate on the stack. That is the whole reason those are
# ordinary classes rather than rows in `ty::BUILTINS`, and if it regresses the
# answer is to fix the analysis rather than to grow in-place variants.
#
# Against a baseline that imports the same module and runs no loop, so the
# allocations the colour palette makes at module load are on both sides and
# what is compared is what the loop added. Counting them raw once read as a
# regression that was not there.
allocs() {
  "$BIN" build --release --emit llvm-ir "$1" 2>/dev/null \
    | awk '/^define.*@main/,/^}/' | grep -c "ts_alloc" || true
}
chain=$(allocs benchmarks/raylib/alloc_chain.ts)
base=$(allocs benchmarks/raylib/alloc_base.ts)
if [ "$chain" != "$base" ]; then
  echo "FAIL  chaining allocates: $chain against $base for the same imports"
  exit 1
fi
echo "ok    chaining Vector2 and Color allocates nothing ($base at module load, 0 in the loop)"

# And the shaped layer held to the table, which needs no screen either.
# `overhead_shaped.ts` draws a frame through `ferrits:raylib` and `overhead_raw.ts`
# the same frame through raylib's own names; `docs/design/raylib.md` has the
# instruction counts, which are the bar and need a quiet machine. What can be
# held here is what the counts came down to: the frame body allocates nothing
# on the heap for a vector or a rectangle it hands to a draw call, and asks
# the runtime for no object at all. A `new` left on the heap there is the
# escape analysis no longer seeing through the method, which is the first
# thing that went wrong.
frame_body() { # <file> -> the MIR of the frame callback, the lambda that clears
  "$BIN" build --release --emit mir "$1" 2>/dev/null \
    | awk '/^fn lambda/{on=1; body=""} on{body=body"\n"$0} /^}/{ if (on && body ~ /Draw\.clear|ts_gfx_clear_background/) print body; on=0 }'
}
heap=$(frame_body benchmarks/raylib/overhead_shaped.ts | grep -c " = new " || true)
stack=$(frame_body benchmarks/raylib/overhead_shaped.ts | grep -c " = stack new " || true)
if [ "$heap" != 0 ] || [ "$stack" = 0 ]; then
  echo "FAIL  the shaped frame keeps $heap values on the heap and $stack in the frame"
  exit 1
fi
echo "ok    the shaped frame keeps every vector and rectangle in the frame ($stack of them)"

# And the maths, which needs no screen either. `lib/@ferrits/math/linear.ts` is a port of
# raymath rather than a binding to it -- raymath is `static inline` in C, so
# there is nothing to call -- and a port is what needs checking. A transposed
# matrix still renders, just wrongly.
out=$("$BIN" run "$@" benchmarks/raylib/math.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^ok  ' | grep -vE '^$'
echo "$out" | grep -q '^math: ok$'
echo "ok    $(echo "$out" | grep -c '^ok  ') maths identities hold"

if [ "$pixels" = 0 ]; then
  echo 'raylib: the checks that need no screen; `just raylib` is the one that draws'

  skip_pixels=1
elif [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  echo "gfx: no display, skipping the pixel gate"
  skip_pixels=1
else
  skip_pixels=0
fi

if [ "$skip_pixels" = 0 ]; then

out=$("$BIN" run "$@" benchmarks/raylib/golden.ts 2>&1) || {
  echo "$out"
  exit 1
}
# raylib logs its device information on every run, which is the machine's and
# not this project's; what matters is the checks and the verdict.
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^golden: ok$'

# And the audio, which is a device rather than a screen and is its own file
# so that the pixels can be asked of a browser, where there is no audio yet.
out=$("$BIN" run "$@" benchmarks/raylib/golden_audio.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^golden audio: ok$'

# And the frame loop, which is a claim about time rather than about pixels: a
# window drawing at the display's rate while a socket, a timer and a fetch all
# go on beside it. It fails where the loop starves any of them.
out=$("$BIN" run "$@" examples/raylib/coexist.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^coexist: ok$'

# And the same loop without the server and the fetch, which is what a page
# runs; here it is the desktop answering the same counts.
out=$("$BIN" run "$@" benchmarks/raylib/pace.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^pace: ok$'

# And the same again in a page, where the frame is the browser's animation
# frame and the interval the page's own timer, on the quiet machine the
# rate needs; the browser gate holds the pixels and leaves the rate to here.
if [ -n "${FERRITS_CHROME:-}" ] || command -v google-chrome-stable >/dev/null 2>&1 \
   || command -v google-chrome >/dev/null 2>&1 || command -v chromium >/dev/null 2>&1; then
  if [ -n "${WASI_SDK_PATH:-}" ] || [ -d /opt/wasi-sdk ] || ls -d "$HOME"/.local/share/wasi-sdk* >/dev/null 2>&1; then
    out=$(FERRITS_HEADLESS=1 "$BIN" run --target wasm32-browser "$@" benchmarks/raylib/pace.ts 2>&1) || {
      echo "$out"
      exit 1
    }
    echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
    echo "$out" | grep -q '^pace: ok$'
  else
    echo "gfx: no wasi-sdk, skipping the page's pacing"
  fi
else
  echo "gfx: no Chrome, skipping the page's pacing"
fi

# And the controls respond. `golden.ts` checks the marshalling and `coexist.ts`
# the timing; neither says whether a click does anything. raylib's automation
# events set the input state directly, so this clicks its own buttons.
out=$("$BIN" run "$@" benchmarks/raylib/interact.ts 2>&1) || {
  echo "$out"
  exit 1
}
echo "$out" | grep -vE '^(INFO|WARNING):|^ +> '
echo "$out" | grep -q '^interact: ok$'

fi

# And the examples still type-check. They are the only programs written against
# the shaped layer rather than the table, so a signature that changes under
# them is a change nothing else here would notice: `draw.text` took the raw
# `Font` struct where it meant the class, and every one of these compiled
# anyway until one of them passed a font.
for f in examples/raylib/*.ts; do
  if "$BIN" check "$f" >/dev/null 2>"$out_err"; then
    echo "ok    $f"
  else
    echo "FAIL  $f"
    sed -n 1,4p "$out_err"
    exit 1
  fi
done

#!/usr/bin/env bash
# Differential test. Every example and benchmark must produce byte-identical
# stdout under tsllvm and under a real JS engine, in both representation modes.
set -u
cd "$(dirname "$0")"
cargo build --release --quiet || exit 1
BIN=./target/release/tsllvm
# `--experimental-transform-types` rather than strip-only, because an enum
# needs code generated for it and strip-only refuses the file outright.
ENGINE=${ENGINE:-"node --no-warnings --experimental-transform-types"}
OPT=$(command -v opt || echo /opt/homebrew/opt/llvm/bin/opt)

# Runs a command with a wall-clock limit; a hang is a failure, not a hang.
TIMEOUT_S=${TIMEOUT_S:-60}
with_timeout() {
  "$@" &
  local p=$!
  local n=0
  while kill -0 $p 2>/dev/null; do
    sleep 1
    n=$((n+1))
    if [ $n -ge $TIMEOUT_S ]; then
      kill -9 $p 2>/dev/null
      wait $p 2>/dev/null
      return 124
    fi
  done
  wait $p
}
tmp=$(mktemp -d)
fail=0

# The runtime's C surface and the table the emitter writes `declare` lines from
# describe the same ABI, and neither reads the other. So do the struct layouts.
# A disagreement is IR that verifies and then miscompiles, so this runs first.
if ! $BIN abi-check; then fail=1; fi

check() { # <file> <mode-args...>
  local f=$1; shift
  if ! $BIN "$@" "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f $* (compile)"; head -3 "$tmp/err"; fail=1; return
  fi
  if ! with_timeout "$tmp/exe" > "$tmp/native" 2>&1; then
    [ $? -eq 124 ] && { echo "FAIL  $f $* (timed out after ${TIMEOUT_S}s)"; fail=1; return; }
  fi
  $ENGINE "$f" > "$tmp/js" 2>&1
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "ok    $f $*"
  else
    echo "FAIL  $f $*"; diff "$tmp/native" "$tmp/js" | head -6; fail=1
  fi
}

for f in examples/*.ts; do
  check "$f"
  check "$f" --strict-f64
done

# A program of more than one file, entered through its main. The other files
# are reached by resolving its imports, not by naming them here.
for f in examples/modules/*/main.ts; do
  [ -e "$f" ] || continue
  check "$f"
  check "$f" --strict-f64
done

# Programs that print a timing on the first line: everything after it must
# still match, but the timing itself differs by construction (that is the
# point of the fixture).
for f in examples/timing/*.ts; do
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  "$tmp/exe" 2>&1 | tail -n +2 > "$tmp/native"
  $ENGINE "$f" 2>&1 | tail -n +2 > "$tmp/js"
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then echo "ok    $f (result, timing ignored)"
  else echo "FAIL  $f"; diff "$tmp/native" "$tmp/js" | head -4; fail=1; fi
done

# Programs that are *expected* to differ, each with the reason written at the
# top of the file. Most are integer representation selection above 2^53, where
# an i64 is exact and an f64 is not, and those must still reproduce the JS
# answer under --strict-f64. One is the dense array payload, which no flag
# reconciles; it says so on its first line.
for f in examples/divergent/*.ts; do
  $BIN "$f" -o "$tmp/exe" 2>/dev/null && "$tmp/exe" > "$tmp/native" 2>&1
  $ENGINE "$f" > "$tmp/js" 2>&1
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "FAIL  $f (expected to diverge in default mode, but matched)"; fail=1
  else
    echo "ok    $f (diverges as documented)"
  fi
  if head -1 "$f" | grep -q '^// irreconcilable'; then
    continue
  fi
  check "$f" --strict-f64
done

# `--fast-math` may reorder floating point, so only integer-exact programs are
# checked for identical output there.
for f in examples/control.ts examples/hello.ts; do
  check "$f" --fast-math
done

# The IR must survive the LLVM verifier at every optimisation level.
if [ -x "$OPT" ]; then
  for f in examples/*.ts examples/modules/*/main.ts; do
    $BIN "$f" --emit-llvm > "$tmp/m.ll" 2>/dev/null || { fail=1; continue; }
    for o in -O0 -O2 -O3; do
      "$OPT" $o -S "$tmp/m.ll" -o /dev/null 2>"$tmp/err" || {
        echo "FAIL  $f (llvm verifier $o)"; head -3 "$tmp/err"; fail=1; }
    done
  done
else
  echo "note: llvm 'opt' not found, skipping verifier pass"
fi

[ $fail -eq 0 ] && echo "all green"
rm -rf "$tmp"
exit $fail

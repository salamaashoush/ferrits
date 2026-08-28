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

# `--stats` prints what the program still holds at exit. A leak shows up as a
# `live=` that grows with the turn count and moves no answer at all, so each of
# these runs at two sizes and the two have to agree. Every one of these files
# was written after a leak it now pins, and the four in `rejection_and_all.ts`
# were found exactly this way.
for f in examples/leaks/*.ts; do
  [ -e "$f" ] || continue
  if ! $BIN --stats "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  small=$("$tmp/exe" 500 2>&1 >/dev/null | sed -n '1s/.*live=\([0-9]*\).*/\1/p')
  large=$("$tmp/exe" 1000 2>&1 >/dev/null | sed -n '1s/.*live=\([0-9]*\).*/\1/p')
  if [ -z "$small" ] || [ -z "$large" ]; then
    echo "FAIL  $f (--stats printed no live=)"; fail=1
  elif [ "$small" != "$large" ]; then
    echo "FAIL  $f: live=$small at 500 turns and $large at 1000, so it leaks"
    fail=1
  else
    echo "ok    $f (live=$small, flat in the turn count)"
  fi
done

# Constructs JavaScript does not have, so no engine can run the file at all.
# Each one is paired with a `.reference.ts` next to it: the same program in
# plain TypeScript, with by hand whatever the construct does for free. tsllvm
# runs the extension, the engines run the reference, and the two have to agree.
# That keeps the semantics pinned against a real engine rather than against a
# golden file this repository wrote for itself.
for f in examples/extensions/*.ts; do
  [ -e "$f" ] || continue
  case "$f" in *.reference.ts) continue;; esac
  ref="${f%.ts}.reference.ts"
  if [ ! -e "$ref" ]; then
    echo "FAIL  $f has no $ref to check it against"; fail=1; continue
  fi
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  with_timeout "$tmp/exe" > "$tmp/native" 2>&1; mine=$?
  if [ $mine -eq 124 ]; then
    echo "FAIL  $f (timed out after ${TIMEOUT_S}s)"; fail=1; continue
  fi
  $ENGINE "$ref" > "$tmp/js" 2>&1; theirs=$?
  # The exit status as well as the output: a deadlocked scope is a program
  # whose whole observable is the status, and its reference is a plain
  # unsettled `await`, which node exits 13 on.
  if [ $mine -ne $theirs ]; then
    echo "FAIL  $f (exit $mine, the engine exits $theirs on $ref)"; fail=1; continue
  fi
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "ok    $f (exit $mine and output, vs $(basename "$ref") under the engine)"
  else
    echo "FAIL  $f vs $ref"; diff "$tmp/native" "$tmp/js" | head -6; fail=1
  fi
done

# Programs whose observable is the exit status, the output being empty: an
# `await` that nothing can ever settle. The failure these catch is a spin, so a
# timeout here is the bug rather than a slow machine. bun hangs on the same
# programs, which is why they are checked against node alone and do not live
# under examples/conformance.
for f in examples/exit_status/*.ts; do
  [ -e "$f" ] || continue
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  with_timeout "$tmp/exe" > "$tmp/native" 2>&1; mine=$?
  $ENGINE "$f" > "$tmp/js" 2>&1; theirs=$?
  if [ $mine -eq 124 ]; then
    echo "FAIL  $f (timed out: nothing can settle it and it never exited)"; fail=1
    continue
  fi
  if [ $mine -ne $theirs ]; then
    echo "FAIL  $f (exit $mine, node exits $theirs)"; fail=1; continue
  fi
  # Node's report carries a source excerpt and a stack this compiler does not
  # build. A file that says so is checked on exit status and on having printed
  # something; the text itself is not node's and does not pretend to be.
  if grep -q '^// output-diverges:' "$f"; then
    if [ -s "$tmp/native" ]; then
      echo "ok    $f (exit $mine as node, output diverges as documented)"
    else
      echo "FAIL  $f (exit $mine as node, but printed nothing)"; fail=1
    fi
  elif ! diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "FAIL  $f"; diff "$tmp/native" "$tmp/js" | head -4; fail=1
  else
    echo "ok    $f (exit $mine, as node)"
  fi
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

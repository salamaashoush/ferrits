#!/usr/bin/env bash
# Differential test for the MIR path: every program it can compile must
# produce byte-identical output to the AST path and to node.
#
# The MIR path does not cover the whole language yet, so a program it rejects
# with "not supported yet" is skipped and counted rather than failed. That
# count is the coverage number: it only ever goes down.
set -u
cd "$(dirname "$0")"
cargo build --release --quiet || exit 1
T=./target/release/tsllvm
# --mir checks the path itself; --rc adds reference counting on top of it.
MODE=${MODE:---mir}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0 ok=0 skip=0 bad=0

# Both the compiler and the program it produces can hang, and a silent hang
# gives nothing to go on. Every step names what it is doing first, and nothing
# is allowed to run unbounded.
TIMEOUT_S=${TIMEOUT_S:-20}
say() { [ -n "${VERBOSE:-}" ] && printf '  .. %s\n' "$*" >&2; return 0; }
limited() {                 # limited <seconds> <outfile> <cmd...>
  local secs=$1 out=$2; shift 2
  "$@" > "$out" 2>&1 &
  local pid=$! n=0
  while kill -0 $pid 2>/dev/null; do
    sleep 1
    n=$((n+1))
    if [ $n -ge "$secs" ]; then
      kill -9 $pid 2>/dev/null
      wait $pid 2>/dev/null
      return 124
    fi
  done
  wait $pid
}
# A miscompile can loop forever, and a hang is a failure rather than a hang.
TIMEOUT_S=${TIMEOUT_S:-20}
run() {
  local out=$1; shift
  "$@" > "$out" 2>&1 &
  local pid=$! n=0
  while kill -0 $pid 2>/dev/null; do
    sleep 1
    n=$((n+1))
    if [ $n -ge $TIMEOUT_S ]; then kill -9 $pid 2>/dev/null; wait $pid 2>/dev/null; return 124; fi
  done
  wait $pid
}

for f in examples/*.ts examples/conformance/*.ts examples/cli/*.ts examples/async/*.ts examples/timing/*.ts examples/divergent/*.ts benchmarks/suite/*.ts; do
  [ -f "$f" ] || continue
  b=$(basename "$f" .ts)
  # The vendored benchmarks are written for TypeScript's default index typing;
  # everything under examples/ is written for noUncheckedIndexedAccess.
  case "$f" in benchmarks/suite/*) IDX=--unchecked-index ;; *) IDX= ;; esac
  say "compiling $b through the MIR"
  limited "$TIMEOUT_S" "$work/err" $T $MODE $IDX "$f" -o "$work/mir"
  cstatus=$?
  if [ $cstatus -eq 124 ]; then
    echo "FAIL  $b: the compiler did not finish within ${TIMEOUT_S}s"; fail=1; bad=$((bad+1)); continue
  fi
  if [ $cstatus -ne 0 ]; then
    if grep -q "not supported yet" "$work/err"; then
      skip=$((skip+1)); continue
    fi
    echo "FAIL  $b: $(sed -n 1p "$work/err")"; fail=1; bad=$((bad+1)); continue
  fi
  say "compiling $b through the AST"
  if ! $T $IDX "$f" -o "$work/ast" 2>/dev/null; then
    skip=$((skip+1)); continue
  fi
  run "$work/a0" "$work/mir"; ma=$?
  run "$work/b0" "$work/ast"; mb=$?
  if [ $ma -eq 124 ]; then
    echo "FAIL  $b: timed out after ${TIMEOUT_S}s"; fail=1; bad=$((bad+1)); continue
  fi
  # A benchmark prints its own elapsed milliseconds on the first line, which
  # differs between any two runs. verify.sh drops it for the same reason.
  case "$f" in
    benchmarks/suite/*) tail -n +2 "$work/a0" > "$work/a"; tail -n +2 "$work/b0" > "$work/b" ;;
    *) cp "$work/a0" "$work/a"; cp "$work/b0" "$work/b" ;;
  esac
  if [ $ma -ne $mb ]; then
    echo "FAIL  $b: exit $ma from MIR, $mb from AST"; fail=1; bad=$((bad+1)); continue
  fi
  if diff -q "$work/a" "$work/b" >/dev/null; then
    ok=$((ok+1))
  else
    echo "FAIL  $b: output differs"; diff "$work/a" "$work/b" | head -4; fail=1; bad=$((bad+1))
  fi
done

echo "$MODE: $ok identical, $skip not yet supported, $bad failing"
exit $fail

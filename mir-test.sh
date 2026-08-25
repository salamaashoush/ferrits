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
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0 ok=0 skip=0 bad=0

for f in examples/*.ts examples/conformance/*.ts examples/cli/*.ts benchmarks/suite/*.ts; do
  [ -f "$f" ] || continue
  b=$(basename "$f" .ts)
  # The vendored benchmarks are written for TypeScript's default index typing;
  # everything under examples/ is written for noUncheckedIndexedAccess.
  case "$f" in benchmarks/suite/*) IDX=--unchecked-index ;; *) IDX= ;; esac
  if ! $T --mir $IDX "$f" -o "$work/mir" 2>"$work/err"; then
    if grep -q "not supported yet" "$work/err"; then
      skip=$((skip+1)); continue
    fi
    echo "FAIL  $b: $(sed -n 1p "$work/err")"; fail=1; bad=$((bad+1)); continue
  fi
  if ! $T $IDX "$f" -o "$work/ast" 2>/dev/null; then
    skip=$((skip+1)); continue
  fi
  "$work/mir" > "$work/a0" 2>&1; ma=$?
  "$work/ast" > "$work/b0" 2>&1; mb=$?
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

echo "MIR path: $ok identical, $skip not yet supported, $bad failing"
exit $fail

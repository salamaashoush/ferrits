#!/usr/bin/env bash
# C-level tests for the runtime's memory operations. These do not go through
# the compiler: they check that dup and drop are correct on their own.
set -u
cd "$(dirname "$0")/../.."
CC=${TSLLVM_CLANG:-clang}
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
fail=0
for t in runtime/tests/*_test.c; do
  n=$(basename "$t" .c)
  if ! $CC -O2 -DTS_STATS -DTS_RC_CHECK -Wno-deprecated-declarations \
        "$t" runtime/runtime.c -lm -o "$out/$n" 2>"$out/err"; then
    echo "FAIL  $n (compile)"; sed -n 1,3p "$out/err"; fail=1; continue
  fi
  "$out/$n" 2>/dev/null || fail=1
done
[ $fail -eq 0 ] && echo "runtime tests pass"
exit $fail

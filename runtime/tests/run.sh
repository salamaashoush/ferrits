#!/usr/bin/env bash
# C-level tests for the runtime's memory operations. These do not go through
# the compiler: they check that dup and drop are correct on their own.
set -u
cd "$(dirname "$0")/../.."
CC=${TSLLVM_CLANG:-clang}
# Every unit, because a test reaching one of them links the whole runtime the
# way a compiled program does. `RUNTIME_UNITS` in `src/main.rs` is the same
# list; a unit added there and not here fails at the link rather than silently.
UNITS=(runtime/core.c runtime/text.c runtime/collections.c runtime/except.c
       runtime/poll.c runtime/pool.c runtime/sys.c runtime/async.c)
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
fail=0
for t in runtime/tests/*_test.c; do
  n=$(basename "$t" .c)
  # The same standard and the same warnings the compiler builds the runtime
  # with, so a test cannot pass under a laxer setting than the real build.
  if ! $CC -O2 -std=c23 -DTS_STATS -DTS_RC_CHECK \
        -Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion \
        -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2 \
        -Wcast-function-type-strict -Wmissing-variable-declarations \
        -Wmissing-noreturn -Werror \
        "$t" "${UNITS[@]}" -lm -o "$out/$n" 2>"$out/err"; then
    echo "FAIL  $n (compile)"; sed -n 1,3p "$out/err"; fail=1; continue
  fi
  "$out/$n" 2>/dev/null || fail=1
done
[ $fail -eq 0 ] && echo "runtime tests pass"
exit $fail

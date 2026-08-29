#!/usr/bin/env bash
# C-level tests for the runtime's memory operations. These do not go through
# the compiler: they check that dup and drop are correct on their own.
set -u
cd "$(dirname "$0")/../.."
CC=${TSLLVM_CLANG:-clang}
# Every unit, because a test reaching one of them links the whole runtime the
# way a compiled program does. `RUNTIME_UNITS` in `src/main.rs` is the same
# list; a unit added there and not here fails at the link rather than silently.
UNITS=(runtime/core.c runtime/text.c runtime/encoding.c runtime/collections.c
       runtime/bytes.c runtime/except.c runtime/poll.c runtime/pool.c
       runtime/sys.c runtime/fs.c runtime/net.c runtime/stream.c
       runtime/http.c runtime/url.c runtime/json.c runtime/async.c)
# Somebody else's code, compiled without this project's warnings, exactly as
# `src/main.rs` compiles it. Turning `-Werror` on a vendored parser reports
# things nobody here can act on, and it did: every test above failed to build
# over a signedness conversion in a file this repository does not edit.
VENDOR=(runtime/vendor/picohttpparser/picohttpparser.c)
# The vendored C++ one, which is the URL parser. It takes the standard rather
# than the C one and none of the feature macros: those narrow what libc
# declares, which is the C half's business and not libc++'s.
VENDOR_CXX=(runtime/vendor/ada/ada.cpp runtime/dtoa.cpp)
INC=(-Iruntime/vendor/picohttpparser -Iruntime/vendor/ada)
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
fail=0

if ! $CC -O2 -std=c23 -D_POSIX_C_SOURCE=200809L -D_DARWIN_C_SOURCE \
     -D_DEFAULT_SOURCE -c "${VENDOR[@]}" -o "$out/vendor.o" 2>"$out/verr"; then
  echo "FAIL  the vendored parser"; sed -n 1,3p "$out/verr"; exit 1
fi
CXXOBJ=()
for f in "${VENDOR_CXX[@]}"; do
  o="$out/$(basename "$f").o"
  if ! $CC -O2 -std=c++20 -c "$f" -o "$o" 2>"$out/verr"; then
    echo "FAIL  $f"; sed -n 1,3p "$out/verr"; exit 1
  fi
  CXXOBJ+=("$o")
done
case "$(uname -s)" in Darwin) CXXLIB=-lc++ ;; *) CXXLIB=-lstdc++ ;; esac
for t in runtime/tests/*_test.c; do
  n=$(basename "$t" .c)
  # The same standard and the same warnings the compiler builds the runtime
  # with, so a test cannot pass under a laxer setting than the real build.
  if ! $CC -O2 -std=c23 -D_POSIX_C_SOURCE=200809L -D_DARWIN_C_SOURCE \
        -D_DEFAULT_SOURCE \
        -DTS_STATS -DTS_RC_CHECK \
        -Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion \
        -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2 \
        -Wcast-function-type-strict -Wmissing-variable-declarations \
        -Wmissing-noreturn -Werror \
        "${INC[@]}" \
        "$t" "${UNITS[@]}" "$out/vendor.o" "${CXXOBJ[@]}" -lm $CXXLIB \
        -o "$out/$n" 2>"$out/err"; then
    echo "FAIL  $n (compile)"; sed -n 1,3p "$out/err"; fail=1; continue
  fi
  "$out/$n" 2>/dev/null || fail=1
done

# The half of poll.c this platform does not build.
#
# Everything here was written and measured on one of the two, so the other one
# rots silently: the epoll branch spent a day uncompiled, and by the time it
# was tried it had an unused function that -Werror rejects and no unopened-poller
# case at all, which would have spun a core on every timer. Stubs from the man
# pages are enough to catch a shape, which is what rots.
if [ "$(uname -s)" = "Darwin" ] || [ "$(uname -s)" = "FreeBSD" ]; then
  other="epoll"; undef=(-U__APPLE__ -U__FreeBSD__ -U__OpenBSD__ -U__NetBSD__)
else
  other="kqueue"; undef=(-D__FreeBSD__=1)
fi
if ! $CC -fsyntax-only -O2 -std=c23 -D_POSIX_C_SOURCE=200809L \
      -D_DARWIN_C_SOURCE -D_DEFAULT_SOURCE -DTS_STATS -DTS_RC_CHECK \
      -Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion \
      -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2 \
      -Wcast-function-type-strict -Wmissing-variable-declarations \
      -Wmissing-noreturn -Werror \
      "${undef[@]}" -Iruntime -Iruntime/tests/otherplatform \
      runtime/poll.c 2>"$out/other"; then
  echo "FAIL  the $other half of poll.c"; sed -n 1,4p "$out/other"; fail=1
else
  echo "ok    the $other half of poll.c still compiles"
fi
[ $fail -eq 0 ] && echo "runtime tests pass"
exit $fail

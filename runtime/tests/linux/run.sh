#!/usr/bin/env bash
# The same runtime and the same compiled programs, on Linux.
#
# Everything here is developed on macOS, so three things rot silently: the
# epoll branch, the feature macros glibc needs, and the link line. Four bugs
# that existed only on Linux have been found this way, two of which stopped the
# runtime compiling at all.
#
# The compiler stays on the host. What crosses is the LLVM IR it emitted and
# the output this machine produced for it, so the container proves that the
# same IR links and answers the same, rather than proving the front end builds
# twice.
set -u
cd "$(dirname "$0")/../../.."
if ! command -v docker >/dev/null; then
  echo "no docker: the Linux half of the gate needs one" >&2
  exit 1
fi
BIN=./target/release/tsllvm
[ -x "$BIN" ] || { echo "build the compiler first" >&2; exit 1; }

# One from each shape the runtime has: strings and arrays, unwinding, closures
# and captured cells, control flow, objects and vtables, timers and the poller,
# the threadpool.
CASES="hello stdlib exceptions closures control objects"
ASYNC="examples/async/basic.ts examples/conformance/fs_promises.ts"

stage=runtime/tests/linux/stage
rm -rf "$stage"; mkdir -p "$stage"
for c in $CASES; do
  "$BIN" emit "examples/$c.ts" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "examples/$c.ts" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  "$stage/host-$c" > "$stage/$c.expected" 2>&1
  rm -f "$stage/host-$c"
done
for f in $ASYNC; do
  c=$(basename "$f" .ts)
  "$BIN" emit "$f" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "$f" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  (cd "$stage" && "./host-$c" > "$c.expected" 2>&1)
  rm -f "$stage/host-$c"
  CASES="$CASES $c"
done

docker build -q -t tsllvm-linux runtime/tests/linux >/dev/null || exit 1
docker run --rm -i -v "$PWD:/src:ro" tsllvm-linux bash -s "$CASES" <<'SH'
set -u
cases="$1"
cp -r /src/runtime /work/runtime
cd /work
W="-Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion
   -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2
   -Wcast-function-type-strict -Wmissing-variable-declarations
   -Wmissing-noreturn -Werror"
STD="-std=c23 -D_POSIX_C_SOURCE=200809L -D_DARWIN_C_SOURCE"
UNITS=""
fail=0

for f in core text collections bytes except poll pool sys async; do
  UNITS="$UNITS runtime/$f.c"
  if ! clang $STD -O2 $W -Iruntime -fexceptions -fno-math-errno \
       -c runtime/$f.c -o /tmp/$f.o 2>/tmp/e; then
    echo "FAIL  runtime/$f.c"; head -4 /tmp/e; fail=1
  fi
done
[ $fail -eq 0 ] && echo "ok    every unit compiles"

bash runtime/probes/readiness.sh >/tmp/probe 2>&1 \
  && echo "ok    the readiness probe, against real epoll" \
  || { echo "FAIL  the readiness probe"; tail -6 /tmp/probe; fail=1; }

for t in poll pool; do
  if clang $STD -O2 -DTS_STATS -DTS_RC_CHECK $W -Iruntime \
     "runtime/tests/${t}_test.c" runtime/poll.c runtime/pool.c -o "/tmp/$t" 2>/tmp/te; then
    "/tmp/$t" >/tmp/to 2>&1 && echo "ok    the $t tests" \
      || { echo "FAIL  the $t tests"; cat /tmp/to; fail=1; }
  else
    echo "FAIL  the $t tests did not build"; head -4 /tmp/te; fail=1
  fi
done

# The programs themselves: the IR this machine did not produce, linked and run
# here, answering what it answered there.
cd /src/runtime/tests/linux/stage 2>/dev/null || { echo "FAIL  nothing staged"; exit 1; }
cp *.ll /work/; cd /work
for c in $cases; do
  if ! clang -O3 $STD -Wno-override-module -fexceptions -fno-math-errno -flto \
       "$c.ll" $UNITS -lm -lstdc++ -o "/tmp/$c" 2>/tmp/le; then
    echo "FAIL  $c did not link"; head -3 /tmp/le; fail=1; continue
  fi
  "/tmp/$c" > "/tmp/$c.out" 2>&1
  if diff -q "/tmp/$c.out" "/src/runtime/tests/linux/stage/$c.expected" >/dev/null; then
    echo "ok    $c runs and answers as it does on the host"
  else
    echo "FAIL  $c answers differently"
    diff "/src/runtime/tests/linux/stage/$c.expected" "/tmp/$c.out" | head -6
    fail=1
  fi
done
exit $fail
SH
code=$?
rm -rf "$stage"
[ $code -eq 0 ] && echo "linux ok"
exit $code

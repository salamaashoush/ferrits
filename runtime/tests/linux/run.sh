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
#
# **Skipped where the host already is what the container provides.** The three
# things above rot because the machine they are developed on is not Linux; on
# one that is, with the same libc, the epoll branch is already taken and the
# feature macros are already the ones being used. What is left is a second
# clang and the link line under it, which is worth having and is not worth
# several minutes and four hundred BoringSSL objects on every run of the gate.
# `--force` runs it anyway, and `just linux` passes it: asking for this by name
# is asking for it.
set -u
cd "$(dirname "$0")/../../.."
force=0
[ "${1:-}" = "--force" ] || [ -n "${FERRITS_LINUX_FORCE:-}" ] && force=1
if [ $force -eq 0 ] && [ "$(uname -s)" = "Linux" ] && ldd --version 2>&1 | grep -qi "gnu libc\|glibc"; then
  echo "linux: skipped, the host is already Linux on glibc (--force to run it anyway)"
  exit 0
fi
if ! command -v docker >/dev/null; then
  echo "no docker: the Linux half of the gate needs one" >&2
  exit 1
fi
BIN=./target/release/ferrits
[ -x "$BIN" ] || { echo "build the compiler first" >&2; exit 1; }

# One from each shape the runtime has: strings and arrays, unwinding, closures
# and captured cells, control flow, objects and vtables, timers and the poller,
# the threadpool.
CASES="hello stdlib exceptions closures control objects"
# The echo server is here for one line of it: a refused connection is reported
# by epoll as EPOLLERR alone, with no writable event, and by kqueue as writable
# with EV_EOF. A connect that waited only for writable passes on the host and
# hangs here, which is the shape this whole container exists to catch.
# `url.ts` and `math.ts` are here for the C++ half rather than for what they
# test: they are the only things that reach the vendored parser and the
# vendored fdlibm, so without them those units are compiled here and never
# run. `math.ts` is also the one case whose answers are bits rather than
# behaviour, which is what a different libm on the other platform would move.
ASYNC="tests/conformance/basic.ts tests/conformance/fs_promises.ts
       tests/conformance/encoding.ts tests/conformance/url.ts
       tests/conformance/math.ts
       tests/extensions/echo.ts tests/extensions/serve.ts"

stage=runtime/tests/linux/stage
rm -rf "$stage"; mkdir -p "$stage"
# The IR is emitted for Linux on this machine's architecture, which is what
# the container is: what the compiler settles while compiling, the platform
# `process.platform` names among it, is the container's and not the host's.
TARGET=()
[ "$(uname -s)" = Linux ] || TARGET=(--target "$(uname -m | sed 's/arm64/aarch64/')-linux-gnu")
for c in $CASES; do
  "$BIN" build "${TARGET[@]}" --emit=llvm-ir "examples/$c.ts" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "examples/$c.ts" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  "$stage/host-$c" > "$stage/$c.expected" 2>&1
  rm -f "$stage/host-$c"
done
for f in $ASYNC; do
  c=$(basename "$f" .ts)
  "$BIN" build "${TARGET[@]}" --emit=llvm-ir "$f" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "$f" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  (cd "$stage" && "./host-$c" > "$c.expected" 2>&1)
  rm -f "$stage/host-$c"
  CASES="$CASES $c"
done

# The translation units and the flags each takes, from the compiler's own
# plan rather than a copy of its lists. Written by the gate's linux group,
# which links the compiler as a library, because only `runtime/` is mounted
# into the container and the compiler is on this side of it. Every unit
# carries its own flags there, which is what stopped this script keeping a
# hand-copied set: three units gained a define or an include the copy never
# did, and each failed here alone.
[ -n "${FERRITS_PLAN:-}" ] && [ -f "$FERRITS_PLAN" ] || {
  echo "linux: run through \`just linux\`, which writes the unit list this reads" >&2; exit 1; }
cp "$FERRITS_PLAN" "$stage/plan.tsv"
grep -q '^unit' "$stage/plan.tsv" || { echo "the plan names no unit" >&2; exit 1; }

docker build -q -t ferrits-linux runtime/tests/linux >/dev/null || exit 1

docker run --rm -i -v "$PWD:/src:ro" ferrits-linux bash -s "$CASES" <<'SH'
set -u
cases="$1"
cp -r /src/runtime /work/runtime
cd /work
mkdir -p /tmp/obj
fail=0
JOBS=$(nproc 2>/dev/null || echo 4)

# The plan: `include` is the `-I` list, `meta` names the ICU data unit and
# the defines the C tests are built with, and a `unit` line is its kind,
# its driver, its path under `runtime/`, the object it makes and then the
# flags the compiler gives it, one per field.
INC=()
ICU_DATA=""
TEST_DEFINES=()
while IFS=$'\t' read -r -a f; do
  case "${f[0]}" in
    include) INC=("${f[@]:1}") ;;
    meta) ICU_DATA="${f[1]}"; TEST_DEFINES=("${f[@]:2}") ;;
  esac
done < /src/runtime/tests/linux/stage/plan.tsv

# One unit, with the flags the plan gave it. The object is the plan's, named
# after the path so the two `core` files ICU and this project both have stay
# apart, and a source compiled twice under other flags has one of each.
# The runtime's own units are compiled twice, once as a program links them
# and once with the test defines, because a program linked against
# `TS_STATS` prints its allocation totals on exit.
mkdir -p /tmp/objt
compile() { # <kind> <driver> <name> <object> <flags...>
  local kind="$1" driver="$2" name="$3" o="/tmp/obj/$4"; shift 4
  if [ "$driver" = nasm ]; then
    /tmp/nasm/nasm "$@" -o "$o" "runtime/$name" 2>"/tmp/obj/$(basename "$name").err" || return 1
    return 0
  fi
  "$driver" "$@" "${INC[@]}" -c "runtime/$name" -o "$o" 2>"/tmp/obj/$(basename "$name").err" || return 1
  if [ "$kind" = runtime ]; then
    "$driver" "$@" "${TEST_DEFINES[@]}" "${INC[@]}" -c "runtime/$name" -o "/tmp/objt/$(basename "$o")" \
      2>>"/tmp/obj/$(basename "$name").err" || return 1
  fi
}

# nasm, which the codecs' x86 assembly is written for, built from the
# sources the runtime carries with the flags the plan gives them, as the
# compiler builds it on the host side before the first `asm` unit.
mkdir -p /tmp/nasm
while IFS=$'\t' read -r -a f; do
  [ "${f[0]}" = nasm ] || continue
  clang "${f[@]:2}" -c "runtime/${f[1]}" -o "/tmp/nasm/$(echo "${f[1]}" | tr '/' '_').o" &
  while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done
done < /src/runtime/tests/linux/stage/plan.tsv
wait
clang /tmp/nasm/*.o -o /tmp/nasm/nasm || { echo "FAIL  nasm did not build"; fail=1; }

# The vendored libraries in parallel, bounded by the core count for the
# reason `object_cache` has one: BoringSSL and ICU are eight hundred and
# sixty units between them, and unbounded they took the machine down.
# Everything this project wrote, serially, so a failure is reported by name
# with its first lines.
while IFS=$'\t' read -r -a f; do
  [ "${f[0]}" = unit ] || continue
  kind="${f[1]}"; driver="${f[2]}"; name="${f[3]}"; obj="${f[4]}"; flags=("${f[@]:5}")
  case "$kind" in
    boringssl|boringssl-asm|icu)
      compile "$kind" "$driver" "$name" "$obj" "${flags[@]}" &
      while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done ;;
    *)
      if ! compile "$kind" "$driver" "$name" "$obj" "${flags[@]}"; then
        echo "FAIL  runtime/$name"; head -4 "/tmp/obj/$(basename "$name").err"; fail=1
      fi ;;
  esac
done < /src/runtime/tests/linux/stage/plan.tsv
wait
for kind in boringssl icu; do
  n=$(ls /tmp/obj/vendor_${kind}_*.o 2>/dev/null | wc -l)
  if [ "$n" -gt 0 ]; then
    echo "ok    $kind builds here too ($n objects)"
  else
    echo "FAIL  $kind did not build"; cat /tmp/obj/*.err 2>/dev/null | head -4; fail=1
  fi
done
[ $fail -eq 0 ] && echo "ok    every unit compiles"

# What a test or a program links: the runtime's own units minus the graphics
# ones, the vendored C minus raylib, and the C++, with BoringSSL and ICU as
# archives the linker takes a member of at a time. The graphics, window and
# audio device units want the display server's libraries and SDL, which no
# test here opens a window or a device on; the host's tests leave out the
# same ones.
ar rcs /tmp/bssl.a /tmp/obj/vendor_boringssl_*.o 2>/dev/null
clang -O2 "${INC[@]}" -c "runtime/$ICU_DATA" -o /tmp/obj/icudata.o 2>/tmp/obj/icudata.err \
  || { echo "FAIL  the ICU data unit"; head -4 /tmp/obj/icudata.err; fail=1; }
ar rcs /tmp/icu.a /tmp/obj/vendor_icu_*.o 2>/dev/null
# The rest as an archive too, as the compiler links a program: a unit is
# taken only where something reaches it, so the canvas unit, which names the
# WebGPU one, is not pulled into a test that draws nothing.
OBJS=()
TOBJS=()
for o in /tmp/obj/*.o; do
  case "$(basename "$o")" in
    vendor_boringssl_*|vendor_icu_*|icudata.o|gfx*.o|window_*.o|webgpu*.o|audio_device.c.o|vendor_raylib_*|vendor_raygui_*) ;;
    *)
      OBJS+=("$o")
      if [ -f "/tmp/objt/$(basename "$o")" ]; then TOBJS+=("/tmp/objt/$(basename "$o")"); else TOBJS+=("$o"); fi ;;
  esac
done
ar rcs /tmp/rt.a "${OBJS[@]}"
ar rcs /tmp/rtt.a "${TOBJS[@]}"
# The data package ahead of the archives, as the compiler puts it: ICU's own
# empty package is a member of `icu.a`, and an archive asked for
# `icudt78_dat` first answers with that one, so `Intl` found no data.
LINK="/tmp/obj/icudata.o /tmp/rt.a /tmp/bssl.a /tmp/icu.a"
TLINK="/tmp/rtt.a /tmp/bssl.a /tmp/icu.a"
# The flags the runtime's own units took, for a test file beside them.
RT=()
while IFS=$'\t' read -r -a f; do
  if [ "${f[0]}" = unit ] && [ "${f[1]}" = runtime ]; then RT=("${f[@]:5}"); break; fi
done < /src/runtime/tests/linux/stage/plan.tsv

bash runtime/probes/readiness.sh >/tmp/probe 2>&1 \
  && echo "ok    the readiness probe, against real epoll" \
  || { echo "FAIL  the readiness probe"; tail -6 /tmp/probe; fail=1; }

# Every test, linked against every unit, exactly as `just runtime` does on
# the host. Naming the two units a test happens to need instead left a new
# test out of the Linux half without anything saying so.
for t in poll pool utf8 encoding; do
  if clang "${RT[@]}" "${TEST_DEFINES[@]}" -Iruntime "${INC[@]}" "runtime/tests/${t}_test.c" $TLINK -lm -lstdc++ \
     -o "/tmp/$t" 2>/tmp/te; then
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
  if ! clang -O2 -Wno-override-module "$c.ll" $LINK -lm -lstdc++ -o "/tmp/$c" 2>/tmp/le; then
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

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
[ "${1:-}" = "--force" ] || [ -n "${TSLLVM_LINUX_FORCE:-}" ] && force=1
if [ $force -eq 0 ] && [ "$(uname -s)" = "Linux" ] && ldd --version 2>&1 | grep -qi "gnu libc\|glibc"; then
  echo "linux: skipped, the host is already Linux on glibc (--force to run it anyway)"
  exit 0
fi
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
for c in $CASES; do
  "$BIN" build --emit=llvm-ir "examples/$c.ts" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "examples/$c.ts" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  "$stage/host-$c" > "$stage/$c.expected" 2>&1
  rm -f "$stage/host-$c"
done
for f in $ASYNC; do
  c=$(basename "$f" .ts)
  "$BIN" build --emit=llvm-ir "$f" > "$stage/$c.ll" 2>/dev/null || exit 1
  "$BIN" build "$f" -o "$stage/host-$c" >/dev/null 2>&1 || exit 1
  (cd "$stage" && "./host-$c" > "$c.expected" 2>&1)
  rm -f "$stage/host-$c"
  CASES="$CASES $c"
done

# The translation units, from the compiler's own plan rather than a copy of
# its lists: a unit added there and forgotten here does not fail to compile,
# it fails to link, which is a worse error a container away.
# The runtime's unit list, written by the gate's linux group from the
# compiler's own tables: the compiler is a library on this side of the
# container, and only `runtime/` is mounted into it.
[ -n "${TSLLVM_PLAN:-}" ] && [ -f "$TSLLVM_PLAN" ] || {
  echo "linux: run through \`just linux\`, which writes the unit list this reads" >&2; exit 1; }
PLAN=$(cat "$TSLLVM_PLAN")
plan() { # <python expression over d, the plan>
  python3 -c "import json,sys; d=json.load(sys.stdin); print($1)" <<<"$PLAN"
}
units_of() { plan "' '.join(u['name'] for u in d['units'] if u['kind'] == '$1')"; }
UNITS=$(units_of runtime)
VENDOR=$(units_of vendor)
# The C++ ones are why the link line here asks for the C++ standard library.
VENDOR_CXX=$(units_of cxx)
BORINGSSL=$(units_of boringssl)
BORINGSSL_ASM=$(units_of boringssl-asm)
# ICU4C: `intl.c` is ICU bound directly, so nothing here links without it;
# the container compiles the vendored copy rather than installing Debian's,
# because a second ICU is exactly what vendoring it was for. The data unit
# comes with them: it is an `.incbin` of the package and every resource
# lookup fails without it.
ICU=$(units_of icu)
ICU_DATA=$(plan "d['icu_data']")
for v in UNITS VENDOR VENDOR_CXX BORINGSSL BORINGSSL_ASM ICU ICU_DATA; do
  [ -n "${!v}" ] || { echo "the plan names no $v" >&2; exit 1; }
done

docker build -q -t tsllvm-linux runtime/tests/linux >/dev/null || exit 1
# `sys.c` names both versions and the container has neither file: only
# `runtime/` is copied in. The feature macros come from the plan too; there
# were three copies of that list once, and `pty.c` compiled everywhere except
# in here until `_XOPEN_SOURCE` reached this one.
FEATURES=$(plan "' '.join(d['features'])")
VERSION=$(plan "d['version']")
NODE_VERSION=$(plan "d['node_version']")
[ -n "$FEATURES" ] && [ -n "$VERSION" ] && [ -n "$NODE_VERSION" ] || {
  echo "the plan carries no features or versions" >&2; exit 1; }

docker run --rm -i -v "$PWD:/src:ro" tsllvm-linux bash -s \
  "$CASES" "$UNITS" "$VENDOR" "$VENDOR_CXX" "$VERSION" "$NODE_VERSION" \
  "$BORINGSSL" "$BORINGSSL_ASM" "$FEATURES" "$ICU" "$ICU_DATA" <<'SH'
set -u
cases="$1"
units="$2"
vendor="$3"
vendor_cxx="$4"
boringssl="$7"
boringssl_asm="$8"
version="$5"
node_version="$6"
features="$9"
icu="${10}"
icu_data="${11}"
cp -r /src/runtime /work/runtime
cd /work
W="-Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion
   -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2
   -Wcast-function-type-strict -Wmissing-variable-declarations
   -Wmissing-noreturn -Werror"
# The set `crates/tsllvm/src/main.rs` builds the runtime with, read out of it on the way in
# rather than repeated here. `_DEFAULT_SOURCE` is the Linux half: glibc guards
# `realpath` behind a macro POSIX 2008 does not set, and without it `fs.c`
# compiles here and not there. `_XOPEN_SOURCE` is the same story for
# `posix_openpt`, and it is what a written-down copy got wrong.
STD="-std=c23 $features"
# `sys.c` names both of these, and neither was here, so this gate has been red
# since `process.version` arrived: every unit failed on an undeclared
# identifier before any of the platform code it exists to check was reached.
# They arrive as arguments because only `/src` is mounted and the container
# copies `runtime/` alone, so `Cargo.toml` and `crates/tsllvm/src/main.rs` are not here.
STD="$STD -DTSLLVM_VERSION=\"$version\" -DTSLLVM_NODE_VERSION=\"$node_version\""
UNITS=""
fail=0

# Somebody else's code first, with the warnings off. `-Werror` over a generated
# parser reports things nobody here can act on.
# The same set `vendor_include` passes; see the note in ../run.sh.
INC="-Iruntime/vendor/picohttpparser -Iruntime/vendor/ada -Iruntime/vendor/boringssl/include -Iruntime/vendor/boringssl -Iruntime/vendor/zlib-ng -Iruntime/vendor/nghttp2 -Iruntime/vendor/nghttp2/includes -Iruntime/vendor/termbox2 -Iruntime/vendor/icu/common -Iruntime/vendor/icu/i18n -Iruntime/vendor/icu/data"
# nghttp2 reads a `config.h` for the four things it asks the platform, and the
# one beside its sources is written down rather than generated. `vendor_flags`
# in `crates/tsllvm/src/main.rs` passes the same define.
VDEF="-DHAVE_CONFIG_H"
VOBJ=""
for f in $vendor; do
  o="/tmp/$(basename "$f").o"
  if ! clang $STD -O2 $INC $VDEF -c "runtime/$f" -o "$o" 2>/tmp/ve; then
    echo "FAIL  runtime/$f"; head -4 /tmp/ve; fail=1
  fi
  VOBJ="$VOBJ $o"
done

# BoringSSL, which `crypto.c` calls into. Four hundred and five translation
# units, so this is the one place here that compiles in parallel: sequentially
# it is ten minutes and nobody would run the gate. The bound is the core count
# for the reason `object_cache` has one, which is that the unbounded version
# took the machine down.
mkdir -p /tmp/bssl
BJOBS=$(nproc 2>/dev/null || echo 4)
for f in $boringssl $boringssl_asm; do
  o="/tmp/bssl/$(echo "$f" | tr '/' '_').o"
  case "$f" in
    *.S) clang -O2 -DNDEBUG -fno-asynchronous-unwind-tables -ffunction-sections \
           -fdata-sections -Wa,--noexecstack $INC -c "runtime/$f" -o "$o" 2>>/tmp/be & ;;
    *)   clang++ -std=gnu++17 -O2 -DNDEBUG -DOPENSSL_SMALL -DBORINGSSL_IMPLEMENTATION \
           -fno-exceptions -fno-rtti -fvisibility=hidden -fno-common \
           -fno-strict-aliasing -fno-asynchronous-unwind-tables -ffunction-sections \
           -fdata-sections -Wa,--noexecstack $INC -c "runtime/$f" -o "$o" 2>>/tmp/be & ;;
  esac
  while [ "$(jobs -r | wc -l)" -ge "$BJOBS" ]; do wait -n; done
done
wait
if ! ar rcs /tmp/bssl.a /tmp/bssl/*.o 2>/dev/null; then
  echo "FAIL  BoringSSL did not build"; head -4 /tmp/be; fail=1
else
  echo "ok    BoringSSL builds here too ($(ls /tmp/bssl | wc -l) objects)"
fi
VOBJ="$VOBJ /tmp/bssl.a"

# ICU4C, the same way and for the same reason: four hundred and fifty-six
# translation units are not something to compile one after another, and the
# archive is what the link takes a member at a time. The two defines say which
# of ICU's libraries a unit is compiling into, and `-frtti` is not optional
# there: `unifiedcache.h` compares `typeid` and `uniset_props.cpp` does a
# `dynamic_cast`.
mkdir -p /tmp/icu
for f in $icu; do
  o="/tmp/icu/$(echo "$f" | tr '/' '_').o"
  case "$f" in
    runtime/vendor/icu/common/*|vendor/icu/common/*) D=-DU_COMMON_IMPLEMENTATION=1 ;;
    *) D=-DU_I18N_IMPLEMENTATION=1 ;;
  esac
  clang++ -std=c++17 -O2 -DNDEBUG -DU_STATIC_IMPLEMENTATION=1 "$D" \
    -fno-exceptions -fvisibility=hidden -ffunction-sections -fdata-sections \
    -w $INC -c "runtime/$f" -o "$o" 2>>/tmp/ie &
  while [ "$(jobs -r | wc -l)" -ge "$BJOBS" ]; do wait -n; done
done
wait
clang -O2 -c "runtime/$icu_data" -o /tmp/icu/icudata.o $INC 2>>/tmp/ie
if ! ar rcs /tmp/icu.a /tmp/icu/*.o 2>/dev/null; then
  echo "FAIL  ICU did not build"; head -4 /tmp/ie; fail=1
else
  echo "ok    ICU builds here too ($(ls /tmp/icu | wc -l) objects)"
fi
VOBJ="$VOBJ /tmp/icu.a"
# The C++ one, with the standard swapped and the feature macros dropped, which
# is what `crates/tsllvm/src/main.rs` does with the same list.
for f in $vendor_cxx; do
  o="/tmp/$(basename "$f").o"
  if ! clang -std=c++20 -O2 -c "runtime/$f" -o "$o" 2>/tmp/ve; then
    echo "FAIL  runtime/$f"; head -4 /tmp/ve; fail=1
  fi
  VOBJ="$VOBJ $o"
done
[ $fail -eq 0 ] && echo "ok    the vendored parsers compile"

for f in $units; do
  UNITS="$UNITS runtime/$f"
  if ! clang $STD -O2 $W -Iruntime $INC \
       -fexceptions -fno-math-errno \
       -c "runtime/$f" -o "/tmp/$f.o" 2>/tmp/e; then
    echo "FAIL  runtime/$f"; head -4 /tmp/e; fail=1
  fi
done
[ $fail -eq 0 ] && echo "ok    every unit compiles"

bash runtime/probes/readiness.sh >/tmp/probe 2>&1 \
  && echo "ok    the readiness probe, against real epoll" \
  || { echo "FAIL  the readiness probe"; tail -6 /tmp/probe; fail=1; }

# Every test, linked against every unit, exactly as `just runtime`
# does on the host. Naming the two units a test happens to need instead left a
# new test out of the Linux half without anything saying so.
for t in poll pool utf8 encoding; do
  if clang $STD -O2 -DTS_STATS -DTS_RC_CHECK $W -Iruntime $INC \
     "runtime/tests/${t}_test.c" $UNITS $VOBJ -lm -lstdc++ \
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
  if ! clang -O3 $STD -Wno-override-module -fexceptions -fno-math-errno -flto \
       $INC \
       "$c.ll" $UNITS $VOBJ -lm -lstdc++ \
       -o "/tmp/$c" 2>/tmp/le; then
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

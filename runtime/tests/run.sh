#!/usr/bin/env bash
# C-level tests for the runtime's memory operations. These do not go through
# the compiler: they check that dup and drop are correct on their own.
set -u
cd "$(dirname "$0")/../.."
CC=${TSLLVM_CLANG:-clang}
# Every unit, because a test reaching one of them links the whole runtime the
# way a compiled program does.
#
# Read out of `src/main.rs` rather than repeated here. This used to be a second
# copy of the list with a comment asking that the two be kept together, and
# they were not: `math.c` was added to one and not the other, and a later unit
# failed every test in this file at the link. A list nobody can forget to
# update is the only kind that stays right, which is the argument the container
# script beside this one already makes.
mapfile -t UNITS < <(sed -n '/^const RUNTIME_UNITS/,/^];/p' src/main.rs \
                     | grep -o '"[a-z_]*\.c"' | tr -d '"' | sed 's|^|runtime/|')
[ ${#UNITS[@]} -gt 0 ] || { echo "cannot read RUNTIME_UNITS from src/main.rs" >&2; exit 1; }
# Somebody else's code, compiled without this project's warnings, exactly as
# `src/main.rs` compiles it. Turning `-Werror` on a vendored parser reports
# things nobody here can act on, and it did: every test above failed to build
# over a signedness conversion in a file this repository does not edit.
# The vendored C, read from `src/main.rs` rather than listed here. It was one
# name for a long time and is twenty-eight since zlib-ng arrived; a second copy
# of the list is what stopped every one of these tests linking, because the
# archive's own copies are bitcode and this link has no LTO plugin.
mapfile -t VENDOR < <(sed -n '/^const VENDOR_UNITS/,/^];/p' src/main.rs \
                      | grep -oE '"[A-Za-z0-9_/.-]*\.c"' | tr -d '"' \
                      | sed 's|^|runtime/|')
[ ${#VENDOR[@]} -gt 0 ] || { echo "cannot read VENDOR_UNITS from src/main.rs" >&2; exit 1; }
# The C++ half, read from `src/main.rs` for the reason the C list is. It takes
# the C++ standard and none of the feature macros: those narrow what libc
# declares, which is the C half's business and not libc++'s.
#
# Both extensions, because the vendored fdlibm is a `.cc`. Matching only
# `.cpp` compiled everything except it, and the link then failed on
# `ts_math_acos`, which is the same failure `math.cpp` produced here when this
# list was written by hand and did not have it.
mapfile -t VENDOR_CXX < <(sed -n '/^const VENDOR_CXX_UNITS/,/;$/p' src/main.rs \
                          | grep -oE '"[a-z_/.0-9]*\.(cpp|cc)"' | tr -d '"' \
                          | sed 's|^|runtime/|')
[ ${#VENDOR_CXX[@]} -gt 0 ] || { echo "cannot read VENDOR_CXX_UNITS from src/main.rs" >&2; exit 1; }
# The feature macros and the version define, read from the same two places the
# build reads them: `C_FEATURE_MACROS` in `src/main.rs` and the version in
# `Cargo.toml`. Both used to be spelled out below, and the second one did not
# exist here at all, so adding `process.version` broke every test in this file
# at the compile with an undeclared identifier.
mapfile -t FEATURES < <(sed -n '/^const C_FEATURE_MACROS/,/^];/p' src/main.rs \
                        | grep -o '"-D[^"]*"' | tr -d '"')
[ ${#FEATURES[@]} -gt 0 ] || { echo "cannot read C_FEATURE_MACROS from src/main.rs" >&2; exit 1; }
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ -n "$VERSION" ] || { echo "cannot read the version from Cargo.toml" >&2; exit 1; }
FEATURES+=("-DTSLLVM_VERSION=\"$VERSION\"")
# And the node this compiler claims compatibility with, from the one place it
# is written. Same reason as the line above: `sys.c` names it, so spelling it
# out here would be a second copy that goes stale the first time it moves.
NODE_VERSION=$(sed -n 's/^const NODE_COMPAT: &str = "\(.*\)";/\1/p' src/main.rs | head -1)
[ -n "$NODE_VERSION" ] || { echo "cannot read NODE_COMPAT from src/main.rs" >&2; exit 1; }
FEATURES+=("-DTSLLVM_NODE_VERSION=\"$NODE_VERSION\"")
# The same set `vendor_include` in `src/main.rs` passes. Nothing reads both,
# which is why adding BoringSSL there and not here stopped every one of these
# tests compiling: `crypto.c` includes <openssl/digest.h> like any other unit.
INC=(-Iruntime/vendor/picohttpparser -Iruntime/vendor/ada
     -Iruntime/vendor/boringssl/include -Iruntime/vendor/boringssl
     -Iruntime/vendor/zlib-ng -Iruntime/vendor/nghttp2
     -Iruntime/vendor/nghttp2/includes -Iruntime/vendor/termbox2
     -Iruntime/vendor/sqlite)
# nghttp2 reads a `config.h` for the four things it asks the platform, and the
# one beside its sources is written down rather than generated. `vendor_flags`
# in `src/main.rs` passes the same define.
VDEF=(-DHAVE_CONFIG_H)
# raylib takes four defines of its own, the same four `raylib_flags` in
# `src/main.rs` passes: without the first two it compiles to a library with no
# platform at all, and `rglfw.c` refuses outright with "Cannot disable Wayland
# and X11 at the same time".
RAYDEF=(-DPLATFORM_DESKTOP_GLFW -DGRAPHICS_API_OPENGL_33 -D_GLFW_X11
        -D_GNU_SOURCE -fno-strict-aliasing -w)
RAYINC=(-Iruntime/vendor/raylib -Iruntime/vendor/raylib/external/glfw/include
        -Iruntime/vendor/raygui)
# sqlite takes fifteen defines of its own, and they are read out of
# `sqlite_defines.rs` rather than repeated here for the reason the unit lists
# are. Half of them decide which functions the library has at all: without
# `SQLITE_ENABLE_COLUMN_METADATA` there is no `sqlite3_column_origin_name`, so
# `runtime/sqlite.c` links against nothing, the linker falls through to the
# bitcode archive looking for it and reports `file format not recognized` about
# a file that is perfectly well formed. That is a day's worth of wrong trail
# and it is why this list is read rather than written.
mapfile -t SQLDEF < <(grep -oE '"-DSQLITE_[A-Z0-9_]*=[0-9]*"' sqlite_defines.rs | tr -d '"')
[ ${#SQLDEF[@]} -gt 0 ] || { echo "cannot read the sqlite defines from sqlite_defines.rs" >&2; exit 1; }
# `crypto.c` calls into BoringSSL, so these have to link it. Rather than
# compile 405 more translation units here, ask the compiler for the archive it
# already built: every `ts_` symbol is defined by the objects above, so the
# only members the linker takes out of it are BoringSSL's own.
BSSL=$(cargo run --release --quiet -- warm 2>/dev/null | tail -1)
[ -f "$BSSL" ] || { echo "cannot get the runtime archive from \`tsllvm warm\`" >&2; exit 1; }
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
fail=0

# One object each rather than one for all of them: `-o` takes a single output,
# and this was one source file until zlib-ng arrived.
# raylib is compiled and not linked, and `runtime/gfx*.c` with it.
#
# What these tests are is the runtime's memory operations, and linking raylib
# would put `libGL` and `libX11` on the line: a driver and a display server,
# which every machine running this gate would then have to have installed to
# check that a reference count is released. The compile still happens here,
# because it is cheap and it catches the thing that actually breaks -- a raylib
# update that no longer builds -- and the link is covered where it belongs, by
# `benchmarks/gfx/golden.sh`, which builds a real program and draws with it.
# `abi-check` covers the other half: it compiles every runtime unit to IR and
# holds its symbols against the table.
VOBJ=()
for f in "${VENDOR[@]}"; do
  o="$out/$(echo "$f" | tr / _).o"
  case "$f" in
    runtime/vendor/raylib/*|runtime/vendor/raygui/*) DEF=("${VDEF[@]}" "${RAYDEF[@]}") ;;
    runtime/vendor/sqlite/*) DEF=("${VDEF[@]}" "${SQLDEF[@]}" -w) ;;
    *) DEF=("${VDEF[@]}") ;;
  esac
  if ! $CC -O2 -std=c23 "${FEATURES[@]}" "${INC[@]}" "${RAYINC[@]}" "${DEF[@]}" \
        -c "$f" -o "$o" 2>"$out/verr"; then
    echo "FAIL  $f"; sed -n 1,3p "$out/verr"; exit 1
  fi
  case "$f" in
    runtime/vendor/raylib/*|runtime/vendor/raygui/*) ;;
    *) VOBJ+=("$o") ;;
  esac
done
# The shim over it, compiled the same way and for the same reason.
GFXOBJ=()
for f in "${UNITS[@]}"; do
  case "$f" in runtime/gfx*.c) ;; *) GFXOBJ+=("$f"); continue ;; esac
  o="$out/$(basename "$f").o"
  if ! $CC -O2 -std=c23 "${FEATURES[@]}" "${INC[@]}" "${RAYINC[@]}" "${SQLDEF[@]}" \
        -c "$f" -o "$o" \
        2>"$out/verr"; then
    echo "FAIL  $f"; sed -n 1,3p "$out/verr"; exit 1
  fi
done
UNITS=("${GFXOBJ[@]}")
CXXOBJ=()
for f in "${VENDOR_CXX[@]}"; do
  o="$out/$(basename "$f").o"
  if ! $CC -O2 -std=c++20 -c "$f" -o "$o" 2>"$out/verr"; then
    echo "FAIL  $f"; sed -n 1,3p "$out/verr"; exit 1
  fi
  CXXOBJ+=("$o")
done
case "$(uname -s)" in Darwin) CXXLIB=-lc++ ;; *) CXXLIB=-lstdc++ ;; esac
# `intl.c` is ICU4C, so a test that links the whole runtime links ICU too. The
# compiler asks for these only where a program reached `Intl`, which nothing
# here can tell; the tests take every unit, so they take the libraries with it.
ICULIB=(-licui18n -licuuc -licudata)
for t in runtime/tests/*_test.c; do
  n=$(basename "$t" .c)
  # The same standard and the same warnings the compiler builds the runtime
  # with, so a test cannot pass under a laxer setting than the real build.
  if ! $CC -O2 -std=c23 "${FEATURES[@]}" "${SQLDEF[@]}" \
        -DTS_STATS -DTS_RC_CHECK \
        -Wall -Wextra -Wpedantic -Wcast-align -Wcast-qual -Wdouble-promotion \
        -Wsign-conversion -Wshadow -Wstrict-prototypes -Wvla -Wformat=2 \
        -Wcast-function-type-strict -Wmissing-variable-declarations \
        -Wmissing-noreturn -Werror \
        "${INC[@]}" \
        "$t" "${UNITS[@]}" "${VOBJ[@]}" "${CXXOBJ[@]}" "$BSSL" -lm $CXXLIB \
        "${ICULIB[@]}" \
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
if ! $CC -fsyntax-only -O2 -std=c23 "${FEATURES[@]}" -DTS_STATS -DTS_RC_CHECK \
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

#!/usr/bin/env bash
# A published Node-API addon, linked at build time rather than opened at run
# time, against a host that implements 43 of the 161 functions and counts the
# rest.
#
#   ./benchmarks/napi/run.sh                       the two-line addon, add(2,3)
#   ./benchmarks/napi/run.sh <path/to/x.node>      register one and dump it
#   ./benchmarks/napi/run.sh <path> <export> [arg…] and call one of its exports
#   ./benchmarks/napi/run.sh --census              every .node file on this box
#   ./benchmarks/napi/run.sh --bench <path> <src>  parseSync in a loop, against
#                                                  the node one-liner beside it
#
# The point is not the 43. It is that no addon here reached more than 14 of
# them to register and 18 to answer, which is the number `NEXT-NAPI.md` is
# written around. `NAPI_TRACE=1` prints the call sequence, which is how the
# gap between one addon and the next was found.
set -u
cd "$(dirname "$0")"
INC=${NAPI_INCLUDE:-$(dirname "$(command -v node)")/../include/node}
[ -d "$INC" ] || { echo "no node headers at $INC; set NAPI_INCLUDE" >&2; exit 1; }

[ "${1:-}" = "--census" ] && exec ./census.sh

work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

# The 161 declarations the headers carry, as stubs, minus what `mini.c` has.
python3 stubs.py "$INC" implemented.txt > "$work/stubs.c" || exit 1
clang -O2 -I "$INC" -I . -c mini.c -o "$work/mini.o" || exit 1
clang -O2 -I "$INC" -I . -c "$work/stubs.c" -o "$work/stubs.o" || exit 1
main=host.c
if [ "${1:-}" = "--bench" ]; then main=bench.c; shift; fi
clang -O2 -I "$INC" -I . -c "$main" -o "$work/host.o" || exit 1

if [ $# -eq 0 ]; then
  clang -O2 -shared -fPIC -I "$INC" -o "$work/hello.node" hello.c || exit 1
  set -- "$work/hello.node" add 2 3
fi
addon=$1; shift

# A `.node` with a SONAME is recorded by that name rather than by the path it
# was linked from, so the copy has to carry it or the loader will not find it.
name=$(readelf -d "$addon" | sed -n 's/.*SONAME.*\[\(.*\)\].*/\1/p')
[ "$addon" = "$work/${name:-$(basename "$addon")}" ] || cp "$addon" "$work/${name:-$(basename "$addon")}"

# `--export-dynamic-symbol` rather than `-rdynamic`: napi-rs resolves the whole
# table with `dlsym` against the running image, so the host has to export it,
# and exporting only these names costs 8 KB of `.dynsym` where `-rdynamic`
# costs 12 KB and publishes everything else too.
clang -O2 -o "$work/host" "$work/host.o" "$work/mini.o" "$work/stubs.o" \
  "$work/${name:-$(basename "$addon")}" \
  -Wl,-rpath,'$ORIGIN' \
  -Wl,--export-dynamic-symbol=napi_'*' \
  -Wl,--export-dynamic-symbol=node_api_'*' || exit 1

"$work/host" "$@"

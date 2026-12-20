#!/usr/bin/env bash
# What an object costs once there are millions of them, which is memory rather
# than dispatch: an array of five million particles does not fit in any cache,
# and what decides the walk is the layout it is walked through.
#
# `millions`, `scattered` and `values` are one walk over three layouts, and
# together they are the whole of what an entity array costs. An array of
# pointers walked in allocation order is the best case for it; the same array
# walked in any other order is what an entity array is after a few frames of
# making and dropping, and every element is then a cache miss. `values` is the
# same walk with no pointers in it, written by hand as one array per field,
# which is what a program can already spell today.
#
# `deep_chain` is the dispatch half of the same question. Eight classes
# override one method and only the leaf is ever constructed, so the receiver
# can only be one of them: `Infer::method_impls` asks which classes the program
# builds and not which ones declare a body, which is what turns eight
# implementations into one direct call.
#
# Every row prints the same checksum under every engine, so a row that got
# faster by doing less work is reported rather than believed.
#
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
#
#   RUNS=5 ./benchmarks/objects/run.sh
#
# Check `uptime` first. Above a load average of three this measures the
# machine, and the two large cases are the worst of them for it.
set -u
cd "$(dirname "$0")/../.."

node_bin() {
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which node 2>/dev/null) && [ -x "$pinned" ] && { echo "$pinned"; return 0; }
  fi
  command -v node
}
NODE=$(node_bin) || NODE=node
cargo build --release --quiet || exit 1
T="./target/release/ferrits --release"
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }

printf "%-18s %8s %8s %8s   %s\n" case ferrits bun node checks
fail=0
for b in millions scattered values big_class arrays_in_class deep_chain; do
  f=benchmarks/objects/$b.ts
  $T --unchecked-index "$f" -o "$work/e" >/dev/null 2>&1 || {
    printf "%-18s %8s\n" "$b" "COMPILE"; fail=1; continue; }
  n="-"; u="-"
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  mine=$("$work/e" | tail -1)
  ref=$("$NODE" "$f" 2>/dev/null | tail -1)
  ok=$([ "$mine" = "$ref" ] && echo ok || { fail=1; echo "DIFFERS $mine vs $ref"; })
  printf "%-18s %8s %8s %8s   %s\n" "$b" "$(runN "$work/e")" "$u" "$n" "$ok"
done
exit $fail

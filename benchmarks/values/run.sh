#!/usr/bin/env bash
# What value-style code costs, and the assertion that keeps it at nothing.
#
# `chained` writes `a.add(b).scale(0.5)`, `fields` writes the same arithmetic
# with one object and no methods, and `scalars` writes it with no class at all.
# All three must allocate nothing and run in the same time. When `chained` was
# the only one that allocated it was 3.6x the other two, which is the whole
# reason this directory exists.
#
# The timings are printed and the allocation counts are asserted, because a
# timing needs a quiet machine and a count does not: a change can get faster
# and still allocate, and on a loaded machine the reverse reads the same. The
# count is the runtime's own, from `--stats`, so it is what actually ran rather
# than what the IR could have reached.
#
# A `grep -c 'call ptr @ts_alloc'` over the module reads two for `chained` and
# not zero. Those two are in `Vector2.add` and `Vector2.scale` themselves,
# which nothing in this program calls: every call site here takes the `.out`
# variant instead, and the ordinary body is still emitted for the call sites
# that cannot. Nothing reaches them, which is what the runtime count says.
#
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
#
#   RUNS=5 ./benchmarks/values/run.sh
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
T="./target/release/tsllvm --release"
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }

# Objects the runtime handed out over the whole run. Every one of these
# programs builds five million values and must ask for none of them.
objects() { # <exe> -> count
  "$1" 2>&1 >/dev/null | sed -n 's/^tsllvm-stats  *object  *allocs=\([0-9]*\).*/\1/p' | head -1
}

printf "%-10s %8s %8s %8s %10s   %s\n" case tsllvm bun node allocs checks
fail=0
for b in chained fields scalars; do
  f=benchmarks/values/$b.ts
  $T "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-10s %8s\n" "$b" "COMPILE"; fail=1; continue; }
  $T --stats "$f" -o "$work/s" >/dev/null 2>&1 || { printf "%-10s %8s\n" "$b" "COMPILE"; fail=1; continue; }
  n="-"; u="-"
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  got=$(objects "$work/s"); got=${got:-0}
  mine=$("$work/e" | tail -1)
  ref=$("$NODE" "$f" 2>/dev/null | tail -1)
  ok=ok
  [ "$mine" = "$ref" ] || { fail=1; ok="DIFFERS $mine vs $ref"; }
  [ "$got" = 0 ] || { fail=1; ok="$ok, ALLOCATED $got"; }
  printf "%-10s %8s %8s %8s %10s   %s\n" "$b" "$(runN "$work/e")" "$u" "$n" "$got" "$ok"
done
[ $fail -eq 0 ] && echo "value-style code allocates nothing"
exit $fail

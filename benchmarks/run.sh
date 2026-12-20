#!/usr/bin/env bash
# Compares ferrits against every engine that is installed, on Perry's own
# benchmark suite. Each cell is the median over $RUNS runs of the millisecond
# figure the benchmark prints itself (an inner-loop timing, not process time).
# A warmup run per engine is discarded.
#
#   npm i scriptc @perryts/perry     # optional, for the compiler columns
#   RUNS=7 ./benchmarks/run.sh
#
# Every timing and every size here is a `--release` build.
#
# The default became `-O1` without cross-module inlining, which builds about
# five times faster and is what a development loop wants; a published number
# taken that way would be a debug number wearing a release label. `--release`
# is the shipping configuration and is what these compare against node and bun.
set -u
cd "$(dirname "$0")/.."
# The node the benchmarks compare against is pinned in `mise.toml`, and a shell
# without mise activated would use whatever is on PATH instead. Resolving it
# here is what keeps a number comparable with the last one.
node_bin() {
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which node 2>/dev/null) && [ -x "$pinned" ] && {
      echo "$pinned"
      return 0
    }
  fi
  command -v node
}
NODE=$(node_bin) || NODE=node
RUNS=${RUNS:-7}
T="./target/release/ferrits --release"
IDX=--unchecked-index
cargo build --release --quiet || exit 1
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

have() { [ -x "./node_modules/.bin/$1" ]; }
med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }

printf "%-22s %8s %10s %8s %8s %8s %8s\n" benchmark ferrits "ferrits+fm" perry scriptc node bun
for f in benchmarks/suite/*.ts; do
  b=$(basename "$f" .ts); [ "$b" = "01_startup" ] && continue
  npx --no-install tsc --target es2022 --module esnext --outDir "$work" "$f" 2>/dev/null || true
  a="-"; c="-"; p="-"; s="-"; n="-"; u="-"
  # These sources are written for TypeScript's default index typing, where
  # `a[i]` is `T`. `tsc --noUncheckedIndexedAccess` rejects two of them at the
  # same lines ferrits does, so they are compiled in that mode.
  $T $IDX "$f" -o "$work/a" >/dev/null 2>&1 && a=$(runN "$work/a")
  $T $IDX --fast-math "$f" -o "$work/c" >/dev/null 2>&1 && c=$(runN "$work/c")
  have perry   && ./node_modules/.bin/perry compile "$f" -o "$work/p" >/dev/null 2>&1 && p=$(runN "$work/p")
  have scriptc && ./node_modules/.bin/scriptc build  "$f" -o "$work/s" >/dev/null 2>&1 && s=$(runN "$work/s")
  [ -f "$work/$b.js" ] && n=$(runN "$NODE" "$work/$b.js")
  command -v bun >/dev/null && u=$(runN bun "$f")
  printf "%-22s %8s %10s %8s %8s %8s %8s\n" "${b#*_}" "$a" "$c" "$p" "$s" "$n" "$u"
done

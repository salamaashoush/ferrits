#!/usr/bin/env bash
# A datagram round trip, against bun and node.
#
# One file per engine, because the three do not share a surface: node and bun
# have `node:dgram` and its listener, and the one here answers the datagram
# rather than delivering it. Comparing each engine's own fastest path is the
# honest comparison.
#
# Every program prints its own inner-loop milliseconds on the first line and a
# checksum on the second, which all three have to agree on: a number from a
# program that moved fewer bytes is not a number about the socket.
#
#   RUNS=5 ./benchmarks/dgram/run.sh
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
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
checksum() { "$@" 2>/dev/null | grep -oE '^check:.*' | head -1; }

printf "%-10s %10s %10s %10s   %s\n" case ferrits bun node checks
fail=0
for src in benchmarks/dgram/*.ferrits.ts; do
  [ -e "$src" ] || continue
  case=$(basename "$src" .ferrits.ts)
  $T --unchecked-index "$src" -o "$work/$case" >"$work/cerr" 2>&1 \
    || { printf "%-10s %10s\n" "$case" COMPILE; sed -n 1p "$work/cerr"; fail=1; continue; }

  ours=$(runN "$work/$case")
  mine=$(checksum "$work/$case")
  u="-"; n="-"; check=ok
  if command -v bun >/dev/null && [ -e "benchmarks/dgram/$case.bun.ts" ]; then
    u=$(runN bun "benchmarks/dgram/$case.bun.ts")
    [ "$(checksum bun "benchmarks/dgram/$case.bun.ts")" = "$mine" ] || { check="DIFFERS (bun)"; fail=1; }
  fi
  if command -v "$NODE" >/dev/null && [ -e "benchmarks/dgram/$case.node.ts" ]; then
    n=$(runN "$NODE" --no-warnings "benchmarks/dgram/$case.node.ts")
    [ "$(checksum "$NODE" --no-warnings "benchmarks/dgram/$case.node.ts")" = "$mine" ] || { check="DIFFERS (node)"; fail=1; }
  fi
  printf "%-10s %10s %10s %10s   %s\n" "$case" "$ours" "$u" "$n" "$check"
done
echo
echo "milliseconds for the inner loop, lower is better; median of $RUNS runs"
exit $fail

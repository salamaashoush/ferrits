#!/usr/bin/env bash
# A TCP echo through `node:net`, against bun and node.
#
# One file for all three, unlike `benchmarks/server` and `benchmarks/dgram`:
# the surface here is node's own on every engine, so there is nothing to adapt
# and nothing to argue about. The second line is a checksum every engine has to
# agree on, which is what says they all moved the same bytes.
#
#   RUNS=5 ./benchmarks/net/run.sh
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
sum() { "$@" 2>/dev/null | grep -oE '^check:.*' | head -1; }

printf "%-10s %10s %10s %10s   %s\n" case ferrits bun node checks
fail=0
for f in benchmarks/net/*.ts; do
  b=$(basename "$f" .ts)
  $T --unchecked-index "$f" -o "$work/$b" >"$work/err" 2>&1 \
    || { printf "%-10s %10s\n" "$b" COMPILE; sed -n 1p "$work/err"; fail=1; continue; }
  mine=$(sum "$work/$b")
  u="-"; n="-"; check=ok
  command -v bun >/dev/null && { u=$(runN bun "$f"); [ "$(sum bun "$f")" = "$mine" ] || { check="DIFFERS (bun)"; fail=1; }; }
  command -v "$NODE" >/dev/null && { n=$(runN "$NODE" --no-warnings "$f"); [ "$(sum "$NODE" --no-warnings "$f")" = "$mine" ] || { check="DIFFERS (node)"; fail=1; }; }
  printf "%-10s %10s %10s %10s   %s\n" "$b" "$(runN "$work/$b")" "$u" "$n" "$check"
done
echo
echo "milliseconds for the inner loop, lower is better; median of $RUNS runs"
exit $fail

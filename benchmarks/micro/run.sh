#!/usr/bin/env bash
# The cases the vendored suite does not cover, against bun and node.
#
# Each program prints its own inner-loop milliseconds on the first line, so the
# number is the loop rather than process start-up. These exist because the
# suite in benchmarks/suite missed alias metadata, closure devirtualisation and
# chain fusion entirely: none of its loops has the shape that exercises them.
#
#   RUNS=5 ./benchmarks/micro/run.sh
set -u
cd "$(dirname "$0")/../.."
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
cargo build --release --quiet || exit 1
T=./target/release/tsllvm
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }

printf "%-10s %10s %10s %10s   %s\n" case tsllvm bun node "checks"
for f in benchmarks/micro/*.ts; do
  b=$(basename "$f" .ts)
  $T --unchecked-index "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-10s %10s\n" "$b" "COMPILE"; continue; }
  n="-"; u="-"
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  # The second line is a checksum: every engine has to agree on it.
  mine=$("$work/e" | tail -1)
  ref=$("$NODE" "$f" 2>/dev/null | tail -1)
  ok=$([ "$mine" = "$ref" ] && echo ok || echo "DIFFERS $mine vs $ref")
  printf "%-10s %10s %10s %10s   %s\n" "$b" "$(runN "$work/e")" "$u" "$n" "$ok"
done

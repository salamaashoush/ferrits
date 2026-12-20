#!/usr/bin/env bash
# The cases the vendored suite does not cover, against bun and node.
#
# Each program prints its own inner-loop milliseconds on the first line, so the
# number is the loop rather than process start-up. These exist because the
# suite in benchmarks/suite missed alias metadata, closure devirtualisation and
# chain fusion entirely: none of its loops has the shape that exercises them.
#
#   RUNS=5 ./benchmarks/micro/run.sh
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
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
T="./target/release/ferrits --release"
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
# What every run of a benchmark that reads its input is fed. Redirected per
# invocation and not per `runN`: a single redirect is one open file shared by
# every run in the loop, so the first consumed it and the rest measured an
# empty stream.
IN=/dev/null
inner() { "$@" < "$IN" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }

# What a benchmark that reads its standard input is fed. A file says how many
# lines it wants as `// stdin-lines: 300000`, and the lines are generated the
# same way every time, so the number is the reading rather than whatever the
# shell happened to have open. Every engine is fed the same file.
input_for() { # <file> -> path, or /dev/null
  local n
  n=$(sed -n 's|^// stdin-lines: *||p' "$1" | head -1)
  [ -z "$n" ] && { echo /dev/null; return; }
  local f="$work/in-$(basename "$1" .ts)"
  [ -s "$f" ] || python3 -c "
import sys
n = int(sys.argv[1])
w = open(sys.argv[2], 'w')
for i in range(n):
    w.write('%d,%s,%d\n' % (i, 'abcdefghijklmnopqrst'[i % 20:] + 'abcdefghijklmnopqrst'[:i % 20], i * 7))
" "$n" "$f"
  echo "$f"
}

printf "%-10s %10s %10s %10s   %s\n" case ferrits bun node "checks"
for f in benchmarks/micro/*.ts; do
  b=$(basename "$f" .ts)
  $T --unchecked-index "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-10s %10s\n" "$b" "COMPILE"; continue; }
  n="-"; u="-"
  IN=$(input_for "$f")
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  # The second line is a checksum: every engine has to agree on it.
  mine=$("$work/e" < "$IN" | tail -1)
  ref=$("$NODE" "$f" < "$IN" 2>/dev/null | tail -1)
  ok=$([ "$mine" = "$ref" ] && echo ok || echo "DIFFERS $mine vs $ref")
  printf "%-10s %10s %10s %10s   %s\n" "$b" "$(runN "$work/e")" "$u" "$n" "$ok"
done

#!/usr/bin/env bash
# `node:sqlite` against the C underneath it, on the same hundred thousand rows.
#
# The C column is here for the reason `benchmarks/server/load.c` is: the
# interesting number is not which engine wins but how much of the C floor is
# left after the binding. Two of the three rows are the same work everywhere,
# and `all` deliberately is not: C reads two columns into two locals and builds
# nothing, while every engine below builds an object per row. Node spends 371
# of its 424 nanoseconds a row there walking `sqlite3_column_name` and hashing
# a key per cell, and that loop is what a column list written out in the source
# replaces with a store at a known offset.
#
#   ./benchmarks/sqlite/run.sh
#   RUNS=9 ./benchmarks/sqlite/run.sh
#
# Every timing is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/../.."
RUNS=${RUNS:-5}
N=100000
NODE=$(command -v node)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

cargo build --release --quiet || exit 1

# The vendored amalgamation and the vendored defines, so the C floor is the
# same library the compiled programs link rather than whatever the machine has
# installed. `runtime/vendor/NOTICE` measures the difference and it is large.
sq=runtime/vendor/sqlite
defines="-DSQLITE_ENABLE_COLUMN_METADATA=1 -DSQLITE_ENABLE_DBSTAT_VTAB=1
  -DSQLITE_ENABLE_FTS3=1 -DSQLITE_ENABLE_FTS3_PARENTHESIS=1 -DSQLITE_ENABLE_FTS5=1
  -DSQLITE_ENABLE_GEOPOLY=1 -DSQLITE_ENABLE_MATH_FUNCTIONS=1
  -DSQLITE_ENABLE_PERCENTILE=1 -DSQLITE_ENABLE_PREUPDATE_HOOK=1
  -DSQLITE_ENABLE_RBU=1 -DSQLITE_ENABLE_RTREE=1 -DSQLITE_ENABLE_SESSION=1
  -DSQLITE_ENABLE_UPDATE_DELETE_LIMIT=1 -DSQLITE_DEFAULT_MEMSTATUS=0
  -DSQLITE_THREADSAFE=2"
echo "building the C floor, which is one 269,668-line translation unit" >&2
# shellcheck disable=SC2086
clang -O2 -w -I"$sq" $defines -c "$sq/sqlite3.c" -o "$work/sqlite3.o" || exit 1
clang -O2 -I"$sq" benchmarks/sqlite/bench.c "$work/sqlite3.o" -o "$work/c" \
  -lpthread -lm -ldl || exit 1

./target/release/tsllvm --release benchmarks/sqlite/bench.ts -o "$work/a" || exit 1

run_one() { "$@" 2>/dev/null; }
med() {
  python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"
}
# Every engine prints the same three `name:<ms>` lines and one `check:`, so a
# column that computed something else is caught rather than compared.
column() {
  local label=$1; shift
  local sums=("" "" "") checks=()
  for _ in $(seq "$RUNS"); do
    local out; out=$(run_one "$@") || return 1
    local i=0
    for name in sqlite_insert sqlite_get sqlite_all; do
      sums[$i]="${sums[$i]} $(printf '%s\n' "$out" | grep -oE "^$name:[0-9]+" | cut -d: -f2)"
      i=$((i + 1))
    done
    checks+=("$(printf '%s\n' "$out" | grep -oE '^check:.*')")
  done
  local ins get all
  # shellcheck disable=SC2086
  ins=$(med ${sums[0]}); get=$(med ${sums[1]}); all=$(med ${sums[2]})
  printf "%-10s %10s %10s %10s   %s\n" "$label" \
    "$(ns "$ins")" "$(ns "$get")" "$(ns "$all")" "${checks[0]}"
}
ns() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1e6/$N))"; }

printf "%-10s %10s %10s %10s   %s\n" engine insert "point get" "select all" check
printf "%-10s %10s %10s %10s\n" "" "ns/row" "ns/row" "ns/row"
column C "$work/c"
column tsllvm "$work/a"
[ -n "$NODE" ] && column node "$NODE" benchmarks/sqlite/bench.mjs
command -v bun >/dev/null && column bun bun benchmarks/sqlite/bench.ts

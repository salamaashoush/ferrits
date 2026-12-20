#!/usr/bin/env bash
# `node:sqlite` against the C underneath it, on the same hundred thousand rows.
#
# The C column is here for the reason `benchmarks/server/load.c` is: the
# interesting number is not which engine wins but how much of the C floor is
# left after the binding. Two of the four columns are the same work everywhere,
# and the two `all` columns deliberately are not: C reads the columns into
# locals and builds nothing, while every engine below builds an object per row.
# Node spends 371 of its 424 nanoseconds a row there walking
# `sqlite3_column_name` and hashing a key per cell, and that loop is what a
# column list written out in the source replaces with a store at a known
# offset.
#
# `strict all` is the same statement over a `STRICT` table, and it is a
# measurement of what a schema read while compiling buys. Nothing changes for
# C or for either engine: sqlite is dynamically typed and each of them asks
# every cell what it is. This compiler does not have to, `STRICT` being the one
# thing that makes a declared type a promise, so the read is one
# `sqlite3_column_*` with no `sqlite3_column_type` in front of it and no box
# under it. On this machine, nine runs, ns/row:
#
#     engine       select all   strict all
#     C                    28           30
#     ferrits               52           47
#     node                329          318
#     bun                 142          138
#
# so the gap over the floor goes from 24 nanoseconds a row to 17, which is
# three a cell over three cells. The `STRICT` table is 2 ns/row dearer in C
# because `t` declares an `INTEGER PRIMARY KEY` and reads its `id` off the
# rowid, where `s` stores one.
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
# Read out of `sqlite_defines.rs` rather than written again here: this used to
# be a fourth copy of the list, and a define that reaches one copy and not
# another is a different library under the same name.
defines=$(grep -oE '"-DSQLITE_[A-Z0-9_]*=[0-9]*"' sqlite_defines.rs | tr -d '"' | tr '\n' ' ')
[ -n "$defines" ] || { echo "cannot read the sqlite defines from sqlite_defines.rs" >&2; exit 1; }
echo "building the C floor, which is one 269,668-line translation unit" >&2
# shellcheck disable=SC2086
clang -O2 -w -I"$sq" $defines -c "$sq/sqlite3.c" -o "$work/sqlite3.o" || exit 1
clang -O2 -I"$sq" benchmarks/sqlite/bench.c "$work/sqlite3.o" -o "$work/c" \
  -lpthread -lm -ldl || exit 1

./target/release/ferrits --release benchmarks/sqlite/bench.ts -o "$work/a" || exit 1

run_one() { "$@" 2>/dev/null; }
med() {
  python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"
}
# Every engine prints the same four `name:<ms>` lines and one `check:`, so a
# column that computed something else is caught rather than compared.
column() {
  local label=$1; shift
  local sums=("" "" "" "") checks=()
  for _ in $(seq "$RUNS"); do
    local out; out=$(run_one "$@") || return 1
    local i=0
    for name in sqlite_insert sqlite_get sqlite_all sqlite_strict; do
      sums[$i]="${sums[$i]} $(printf '%s\n' "$out" | grep -oE "^$name:[0-9]+" | cut -d: -f2)"
      i=$((i + 1))
    done
    checks+=("$(printf '%s\n' "$out" | grep -oE '^check:.*')")
  done
  local ins get all strict
  # shellcheck disable=SC2086
  ins=$(med ${sums[0]}); get=$(med ${sums[1]}); all=$(med ${sums[2]}); strict=$(med ${sums[3]})
  printf "%-10s %10s %10s %10s %10s   %s\n" "$label" \
    "$(ns "$ins")" "$(ns "$get")" "$(nsr "$all")" "$(nsr "$strict")" "${checks[0]}"
}
ns() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1e6/$N))"; }
# The two `all` columns walk the whole table twenty times inside the program,
# because one pass over a hundred thousand rows is five milliseconds and
# `Date.now()` ticks in whole ones. Same divisor, twenty times the rows.
nsr() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1e6/($N*20)))"; }

printf "%-10s %10s %10s %10s %10s   %s\n" engine insert "point get" "select all" "strict all" check
printf "%-10s %10s %10s %10s %10s\n" "" "ns/row" "ns/row" "ns/row" "ns/row"
column C "$work/c"
column ferrits "$work/a"
[ -n "$NODE" ] && column node "$NODE" benchmarks/sqlite/bench.mjs
command -v bun >/dev/null && column bun bun benchmarks/sqlite/bench.ts

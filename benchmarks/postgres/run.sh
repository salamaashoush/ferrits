#!/usr/bin/env bash
# A postgres client against the wire underneath it, on a hundred thousand rows.
#
# The floor column is what makes the read half readable. `floor.c` speaks the
# same protocol, walks the same message framing and builds nothing, so it is
# the transport and the server together and no client can go below it.
# Postgres's own `EXPLAIN ANALYZE` puts 51 nanoseconds a row of it in the
# server, and the rest is the output encoding, the socket and the read loop.
#
# What that says, and it is the whole reason `NEXT-POSTGRES.md` exists: the
# read half of a postgres client is a much smaller prize than it looks. There
# is no order of magnitude in it for anybody.
#
# The last two columns are where the order of magnitude is. Both insert the
# same hundred thousand rows inside one transaction, so what they measure is
# the client rather than the write-ahead log; the first waits for each answer
# and the second does not. At 18.3 microseconds a round trip the first column
# is the round trip and almost nothing else.
#
#   ./benchmarks/postgres/run.sh
#   RUNS=9 ./benchmarks/postgres/run.sh
#
# It starts its own postgres in docker and stops it again. `PGPORT` picks the
# port and `PGKEEP=1` leaves the container up for a second run.
#
# Every timing is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/../.."
RUNS=${RUNS:-5}
N=100000
PORT=${PGPORT:-55433}
IMAGE=${PGIMAGE:-postgres:17-alpine}
NAME=ferrits-bench-pg
work=$(mktemp -d)
cleanup() { rm -rf "$work"; [ -n "${PGKEEP:-}" ] || docker rm -f "$NAME" >/dev/null 2>&1; }
trap cleanup EXIT

command -v docker >/dev/null || { echo "this needs docker to start a postgres" >&2; exit 1; }
cargo build --release --quiet || exit 1

# Trust auth, because what is being measured is the read loop rather than
# SCRAM, and `floor.c` has no handshake in it at all.
if ! docker inspect "$NAME" >/dev/null 2>&1; then
  docker run -d --name "$NAME" -e POSTGRES_HOST_AUTH_METHOD=trust -e POSTGRES_DB=probe \
    -p "$PORT:5432" "$IMAGE" >/dev/null || exit 1
fi
export PGURL="postgres://postgres@127.0.0.1:$PORT/probe"
export PGPORT="$PORT"
echo "waiting for postgres on $PORT" >&2
for _ in $(seq 60); do
  psql "$PGURL" -tAc "select 1" >/dev/null 2>&1 && break
  sleep 1
done
psql "$PGURL" -tAc "select 1" >/dev/null 2>&1 || { echo "postgres did not come up" >&2; exit 1; }

psql "$PGURL" -q >/dev/null <<'SQL' || exit 1
DROP TABLE IF EXISTS t;
CREATE TABLE t (id integer PRIMARY KEY, name text NOT NULL, v double precision NOT NULL);
INSERT INTO t (id, name, v) SELECT g, 'row-' || g, g * 1.5 FROM generate_series(0, 99999) AS g;
ANALYZE t;
SQL

cc=${FERRITS_CLANG:-clang}
$cc -O2 -w benchmarks/postgres/floor.c -o "$work/floor" || exit 1
HAVE_PQ=0
if $cc -O2 -w benchmarks/postgres/pq.c -o "$work/pq" -lpq 2>/dev/null; then HAVE_PQ=1; fi
./target/release/ferrits --release benchmarks/postgres/bench.ts -o "$work/a" || exit 1

med() {
  python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x.isdigit());print(v[len(v)//2] if v else '-')" "$@"
}
# `pg_all` walks the table twenty times inside the program, because one pass is
# about nine milliseconds and `Date.now()` ticks in whole ones.
nsr() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1e6/($N*20)))"; }
us() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1000/$N, 1))"; }
us3() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1000/$N, 3))"; }

column() {
  local label=$1; shift
  local sums=("" "" "" "" "") checks=()
  for _ in $(seq "$RUNS"); do
    local out; out=$("$@" 2>/dev/null) || return 1
    local i=0
    for name in pg_all pg_get pg_insert pg_pipe pg_copy; do
      sums[$i]="${sums[$i]} $(printf '%s\n' "$out" | grep -oE "^$name:[0-9]+" | cut -d: -f2)"
      i=$((i + 1))
    done
    checks+=("$(printf '%s\n' "$out" | grep -oE '^check:.*')")
  done
  local a g i p y
  # shellcheck disable=SC2086
  a=$(med ${sums[0]}); g=$(med ${sums[1]}); i=$(med ${sums[2]}); p=$(med ${sums[3]})
  # shellcheck disable=SC2086
  y=$(med ${sums[4]})
  printf "%-10s %11s %10s %10s %10s %10s   %s\n" "$label" "$(nsr "$a")" "$(us "$g")" \
    "$(us "$i")" "$(us "$p")" "$(us3 "$y")" "${checks[0]}"
}

printf "%-10s %11s %10s %10s %10s %10s   %s\n" engine "select all" "point get" "insert" "pipelined" "copy" check
printf "%-10s %11s %10s %10s %10s %10s\n" "" "ns/row" "us/row" "us/row" "us/row" "us/row"
column floor "$work/floor"
[ "$HAVE_PQ" = 1 ] && column libpq "$work/pq"
column ferrits "$work/a"
command -v bun >/dev/null && column bun bun benchmarks/postgres/bench.bun.ts

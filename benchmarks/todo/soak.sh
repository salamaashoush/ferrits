#!/usr/bin/env bash
# The same API under sustained load: does it hold the rate, and what does it
# cost in CPU and in memory while it does.
#
# `run.sh` beside this answers how fast a server is over a few seconds, which
# is the number everybody publishes and is not the number that decides whether
# something can be left running. Three things only show up over minutes:
#
#   drift    the rate in the last minute against the rate in the first. A
#            server that slows down is one whose work grows with what it has
#            already done.
#   memory   the resident size sampled every second. What matters is not the
#            peak but the slope: a figure that keeps climbing under a load
#            that is not changing is a leak, and a burst is too short to see
#            one.
#   CPU      the microseconds of processor time the server spent per request,
#            which is the only fair way to compare two servers that both
#            saturate: requests a second is bounded by whichever ran out
#            first, and this is not.
#
# The client's own CPU is reported beside the server's. Where the client is
# using more, the number is about the client.
#
#   MINUTES=5 CONNS=64 ./benchmarks/todo/soak.sh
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
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

MINUTES=${MINUTES:-2}
CONNS=${CONNS:-64}
DEPTH=${DEPTH:-1}
THREADS=${THREADS:-4}
ROUTE=${ROUTE:-/todos}
BODY='{"title":"write it down","done":false}'
BODY_BYTES=${BODY_BYTES:-0}
SECS=$((MINUTES * 60))
SLICE=${SLICE:-30}

[ -r /proc/self/status ] || {
  echo "this needs procfs: it reads the server's CPU time and resident size" >&2
  exit 1
}

LOAD="$work/load"
cc -O2 -std=c11 benchmarks/server/load.c -o "$LOAD" 2>"$work/lerr" \
  || { echo "could not build benchmarks/server/load.c" >&2; sed -n 1,3p "$work/lerr"; exit 1; }
./target/release/ferrits --release --unchecked-index benchmarks/todo/server.ts -o "$work/todo" \
  > "$work/err" 2>&1 || { echo "compile failed"; sed -n 1p "$work/err"; exit 1; }

AXUM=""
cargo build --release --quiet --manifest-path benchmarks/todo/axum/Cargo.toml 2>/dev/null \
  && AXUM=benchmarks/todo/axum/target/release/todo-reference

engines=(ferrits)
command -v bun >/dev/null && engines+=(bun)
command -v "$NODE" >/dev/null && engines+=(node)
[ -n "$AXUM" ] && engines+=(axum)

start() { # <name> -> "pid port"
  case $1 in
    ferrits) "$work/todo" 0 > "$work/$1.out" 2>&1 & ;;
    bun)    bun benchmarks/todo/server.ts 0 > "$work/$1.out" 2>&1 & ;;
    node)   "$NODE" --no-warnings benchmarks/todo/server.ts 0 > "$work/$1.out" 2>&1 & ;;
    axum)   "$AXUM" 0 > "$work/$1.out" 2>&1 & ;;
  esac
  local pid=$! n=0 port=""
  while [ $n -lt 150 ]; do
    port=$(sed -n 's/^listening \([0-9]*\)/\1/p' "$work/$1.out" | head -1)
    [ -n "$port" ] && [ "$port" != 0 ] && { echo "$pid $port"; return 0; }
    kill -0 "$pid" 2>/dev/null || { echo "$pid"; return 1; }
    sleep 0.1
    n=$((n + 1))
  done
  kill -9 "$pid" 2>/dev/null
  echo "$pid"
  return 1
}

# Processor seconds a process has used. Fields 14 and 15 are its own and 16
# and 17 are those of the children it has already waited for, which is where
# the load generator's time lands when the shell is asked about itself.
cpu_s() { # <pid>
  awk '{ print ($14 + $15) / '"$(getconf CLK_TCK)"' }' "/proc/$1/stat" 2>/dev/null
}
cpu_all_s() { # <pid>
  awk '{ print ($14 + $15 + $16 + $17) / '"$(getconf CLK_TCK)"' }' "/proc/$1/stat" 2>/dev/null
}
rss_kb() { sed -n 's/^VmRSS:[[:space:]]*\([0-9]*\).*/\1/p' "/proc/$1/status" 2>/dev/null; }

field() { printf '%s\n' "$2" | tr ' ' '\n' | sed -n "s/^$1://p"; }

printf "%-8s %10s %10s %8s %8s %9s %9s %9s %9s   %s\n" \
  engine "req/s 1st" "req/s last" drift "us CPU" "rss 1st" "rss last" "rss max" "client %" note
fail=0
for e in "${engines[@]}"; do
  read -r pid port <<<"$(start "$e")"
  if [ -z "${port:-}" ]; then
    printf "%-8s %10s\n" "$e" "NO PORT"
    sed -n 1,3p "$work/$e.out"
    fail=1
    continue
  fi
  # A warm-up that is not measured, so a JIT still compiling is not the figure.
  "$LOAD" 127.0.0.1 "$port" "$CONNS" "$DEPTH" 5 "$THREADS" "$BODY_BYTES" "$ROUTE" \
    >/dev/null 2>&1

  # The resident size, sampled once a second for the whole run rather than read
  # at the end: what is being looked for is a slope.
  ( while kill -0 "$pid" 2>/dev/null; do rss_kb "$pid"; sleep 1; done ) > "$work/$e.rss" &
  sampler=$!

  cpu0=$(cpu_s "$pid")
  rss0=$(rss_kb "$pid")
  first=""
  last=""
  total=0
  slices=$((SECS / SLICE))
  [ "$slices" -lt 2 ] && slices=2
  cstart=$(cpu_all_s $$)
  for ((i = 0; i < slices; i++)); do
    out=$("$LOAD" 127.0.0.1 "$port" "$CONNS" "$DEPTH" "$SLICE" "$THREADS" "$BODY_BYTES" \
          "$ROUTE" 2>/dev/null) || { fail=1; break; }
    r=$(field rps "$out")
    n=$(field reqs "$out")
    total=$((total + ${n:-0}))
    [ -z "$first" ] && first=$r
    last=$r
  done
  cend=$(cpu_all_s $$)
  cpu1=$(cpu_s "$pid")
  kill "$sampler" 2>/dev/null
  wait "$sampler" 2>/dev/null

  read -r rssmax rsslast <<<"$(awk 'NR>0 { if ($1 > m) m = $1; l = $1 } END { print m, l }' "$work/$e.rss")"
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null

  # Microseconds of the server's processor time per request, and how much of
  # the wall clock the client used against it.
  us=$(awk -v a="$cpu0" -v b="$cpu1" -v n="$total" \
        'BEGIN { if (n > 0) printf "%.2f", (b - a) * 1e6 / n; else print "-" }')
  clientpct=$(awk -v a="$cstart" -v b="$cend" -v s="$((SLICE * slices))" \
        'BEGIN { if (s > 0) printf "%.0f", (b - a) * 100 / s; else print "-" }')
  drift=$(awk -v a="$first" -v b="$last" \
        'BEGIN { if (a > 0) printf "%+.1f%%", (b - a) * 100 / a; else print "-" }')
  note=ok
  # A rate that fell by a tenth over the run, or a resident size that grew by
  # a tenth, is the thing this exists to find. It is noted for every engine and
  # is a failure only for this one: what node's collector does with its heap is
  # an observation about node, and a harness that exits non-zero for it is a
  # harness nobody can put in front of a change.
  awk -v a="$first" -v b="$last" 'BEGIN { exit !(a > 0 && b < a * 0.9) }' \
    && { note=SLOWED; [ "$e" = ferrits ] && fail=1; }
  awk -v a="$rss0" -v b="$rsslast" 'BEGIN { exit !(a > 0 && b > a * 1.1 + 2048) }' \
    && { note="$note GREW"; [ "$e" = ferrits ] && fail=1; }

  printf "%-8s %10s %10s %8s %8s %9s %9s %9s %9s   %s\n" \
    "$e" "${first:--}" "${last:--}" "$drift" "$us" "${rss0:--}" "${rsslast:--}" \
    "${rssmax:--}" "${clientpct:--}" "$note"
done

echo
echo "$MINUTES minutes a server, $CONNS connections at depth $DEPTH on $THREADS client threads, $ROUTE"
echo "drift is the last ${SLICE}s slice against the first; us CPU is the server's processor"
echo "time per request; rss is kilobytes resident, and its slope is what a burst cannot see"
exit $fail

#!/usr/bin/env bash
# Instructions, cycles and peak resident memory per request of `node_http.ts`,
# for this compiler and for the other ahead-of-time compilers given to it.
#
#   ./benchmarks/server/instructions.sh
#   SCRIPTC=<scriptc> BUN=<bun with --aot> REQUESTS=60000 ./benchmarks/server/instructions.sh
#
# `run.sh` beside it is requests a second, which on one machine measures the
# load generator as much as the server. This is the count of work a request
# costs the server process, start-up included and amortised over the run, so
# two builds compare by what they do rather than by how the machine was
# loaded. Peak memory is read twice, at REQUESTS and at three times as many:
# a server whose peak grows with the number of requests it has served is
# holding garbage, whatever its live count at exit says.
set -u
cd "$(dirname "$0")/../.."

resolve_tool() {
  local name=$1
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which "$name" 2>/dev/null) && [ -x "$pinned" ] && { echo "$pinned"; return 0; }
  fi
  command -v "$name"
}

command -v oha >/dev/null || { echo "needs oha" >&2; exit 1; }
command -v perf >/dev/null || { echo "needs perf" >&2; exit 1; }
REQUESTS=${REQUESTS:-20000}
CONNS=${CONNS:-32}
BUN=${BUN:-$(resolve_tool bun || true)}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

FERRITS_BIN=${FERRITS_BIN:-$PWD/target/release/ferrits}
if [ -z "${FERRITS_SKIP_BUILD:-}" ] && [ ! -x "$FERRITS_BIN" ]; then
  cargo build --release --quiet || exit 1
fi
[ -x "$FERRITS_BIN" ] || { echo "missing ferrits binary: $FERRITS_BIN" >&2; exit 1; }

"$FERRITS_BIN" build --release benchmarks/server/node_http.ts -o "$work/ferrits" > /dev/null || exit 1
builds=(ferrits)
if [ -n "${SCRIPTC:-}" ] && "$SCRIPTC" build benchmarks/server/node_http.ts -o "$work/scriptc" > /dev/null; then
  builds+=(scriptc)
fi
if [ -n "$BUN" ] && [ -x "$BUN" ]; then
  if "$BUN" build --compile --aot --trim benchmarks/server/node_http.ts --outfile "$work/bun-aot-trim" > /dev/null 2>&1; then
    builds+=(bun-aot-trim)
  fi
  if "$BUN" build --compile benchmarks/server/node_http.ts --outfile "$work/bun-compile" > /dev/null 2>&1; then
    builds+=(bun-compile)
  fi
fi

port=$((20000 + RANDOM % 20000))
wait_port() {
  for _ in $(seq 1 200); do (exec 3<>/dev/tcp/127.0.0.1/"$1") 2>/dev/null && return 0; sleep 0.05; done
  return 1
}

# perf's counters for the whole process, and the requests that drove it.
count() { # <binary> <requests>
  port=$((port + 1))
  perf stat -x, -e instructions:u,cycles:u -o "$work/stat" -- "$1" "$port" "$2" > /dev/null 2>&1 &
  wait_port "$port" || return 1
  oha -n "$2" -c "$CONNS" --no-tui "http://127.0.0.1:$port/" > /dev/null 2>&1
  wait
  awk -F, -v n="$2" '/instructions/ { i = $1 } /cycles/ { c = $1 } END { printf "%8.0f %8.0f", i / n, c / n }' "$work/stat"
}

# The high-water mark the kernel keeps, read until the process is gone.
peak() { # <binary> <requests>
  port=$((port + 1))
  "$1" "$port" "$2" > /dev/null 2>&1 &
  local pid=$! hwm=0
  wait_port "$port" || return 1
  oha -n "$2" -c "$CONNS" --no-tui "http://127.0.0.1:$port/" > /dev/null 2>&1 &
  while kill -0 "$pid" 2> /dev/null; do
    local v
    v=$(awk '/VmHWM/ { print $2 }' "/proc/$pid/status" 2> /dev/null)
    [ -n "$v" ] && hwm=$v
    sleep 0.02
  done
  wait
  awk -v h="$hwm" 'BEGIN { printf "%7.1f", h / 1024 }'
}

printf "%-14s %8s %8s %9s %9s\n" build instr cycles "peak MB" "at 3x"
for b in "${builds[@]}"; do
  printf "%-14s %s %9s %9s\n" "$b" "$(count "$work/$b" "$REQUESTS")" \
    "$(peak "$work/$b" "$REQUESTS")" "$(peak "$work/$b" $((REQUESTS * 3)))"
done

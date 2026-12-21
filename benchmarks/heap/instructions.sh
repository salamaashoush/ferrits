#!/usr/bin/env bash
# Instructions and peak resident memory for each program here, built by this
# compiler and by the other ahead-of-time compilers given to it.
#
#   ./benchmarks/heap/instructions.sh
#   SCRIPTC=<scriptc> BUN=<bun with --aot> ./benchmarks/heap/instructions.sh
#
# Each program is one memory pattern, so a row is what a memory system costs
# for that pattern: counting, the cycle collector, allocation, or keeping a
# value off the heap altogether. Instructions rather than time, because the
# question is the work each build does and not how loaded the machine was.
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
command -v perf >/dev/null || { echo "needs perf" >&2; exit 1; }
BUN=${BUN:-$(resolve_tool bun || true)}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

FERRITS_BIN=${FERRITS_BIN:-$PWD/target/release/ferrits}
if [ -z "${FERRITS_SKIP_BUILD:-}" ] && [ ! -x "$FERRITS_BIN" ]; then
  cargo build --release --quiet || exit 1
fi
[ -x "$FERRITS_BIN" ] || { echo "missing ferrits binary: $FERRITS_BIN" >&2; exit 1; }

count() { # <binary>: millions of instructions, then peak MB
  perf stat -x, -e instructions:u -o "$work/stat" "$1" > "$work/out" 2>/dev/null
  local instr; instr=$(awk -F, '/instructions/ { print $1 / 1e6 }' "$work/stat")
  "$1" > /dev/null 2>&1 &
  local pid=$! hwm=0
  while kill -0 "$pid" 2>/dev/null; do
    local v; v=$(awk '/VmHWM/ { print $2 }' "/proc/$pid/status" 2>/dev/null)
    [ -n "$v" ] && hwm=$v
    sleep 0.005
  done
  wait
  awk -v i="$instr" -v h="$hwm" 'BEGIN { printf "%9.1f %7.1f", i, h / 1024 }'
}

printf "%-9s %-14s %9s %7s\n" program build "M instr" "peak MB"
for f in benchmarks/heap/*.ts; do
  name=$(basename "$f" .ts)
  "$FERRITS_BIN" build --release "$f" -o "$work/$name.ferrits" > /dev/null || continue
  builds=(ferrits)
  if [ -n "${SCRIPTC:-}" ] && "$SCRIPTC" build "$f" -o "$work/$name.scriptc" > /dev/null 2>&1; then
    builds+=(scriptc)
  fi
  if [ -n "$BUN" ] && [ -x "$BUN" ]; then
    if "$BUN" build --compile --aot --trim "$f" --outfile "$work/$name.bun-aot-trim" > /dev/null 2>&1; then
      builds+=(bun-aot-trim)
    fi
    if "$BUN" build --compile "$f" --outfile "$work/$name.bun-compile" > /dev/null 2>&1; then
      builds+=(bun-compile)
    fi
  fi
  want=$("$work/$name.ferrits")
  for b in "${builds[@]}"; do
    got=$("$work/$name.$b")
    [ "$got" = "$want" ] || echo "$name: $b printed $got, ferrits $want" >&2
    printf "%-9s %-14s %s\n" "$name" "$b" "$(count "$work/$name.$b")"
  done
done

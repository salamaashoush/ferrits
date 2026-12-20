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
command -v perf >/dev/null || { echo "needs perf" >&2; exit 1; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
cargo build --release --quiet || exit 1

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
  printf "%9.1f %7.1f" "$instr" "$(echo "$hwm / 1024" | bc -l)"
}

printf "%-9s %-8s %9s %7s\n" program build "M instr" "peak MB"
for f in benchmarks/heap/*.ts; do
  name=$(basename "$f" .ts)
  ./target/release/ferrits build --release "$f" -o "$work/$name.ferrits" > /dev/null || continue
  builds=(ferrits)
  if [ -n "${SCRIPTC:-}" ] && "$SCRIPTC" build "$f" -o "$work/$name.scriptc" > /dev/null 2>&1; then
    builds+=(scriptc)
  fi
  if [ -n "${BUN:-}" ] && "$BUN" build --compile --aot "$f" --outfile "$work/$name.bun-aot" > /dev/null 2>&1; then
    builds+=(bun-aot)
  fi
  want=$("$work/$name.ferrits")
  for b in "${builds[@]}"; do
    got=$("$work/$name.$b")
    [ "$got" = "$want" ] || echo "$name: $b printed $got, ferrits $want" >&2
    printf "%-9s %-8s %s\n" "$name" "$b" "$(count "$work/$name.$b")"
  done
done

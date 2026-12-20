#!/usr/bin/env bash
# What a method call costs, and what giving up the closed world would cost it.
#
# `virtual_slot` in `crates/ferrits/src/build/call.rs` answers `None` unless more than one
# implementation of the method being called is reachable, so most calls are
# direct and LLVM inlines them. What is left goes through the vtable, and a
# handful of implementations becomes a compare and direct calls rather than a
# jump the optimiser cannot follow.
#
# That is the whole of what class hierarchy analysis buys here, and every form
# of runtime extension is a proposal to give it up: a prototype a program can
# write to is a subclass that might exist, everywhere, always.
#
# The pairs are otherwise identical programs, and each prints the same
# checksum, so a row that got faster by doing less work is reported rather than
# believed.
#
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
#
#   RUNS=5 ./benchmarks/dispatch/run.sh
#
# Check `uptime` first. Above a load average of three this measures the
# machine.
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

printf "%-12s %9s %9s %9s %7s   %s\n" case ferrits bun node bytes checks
fail=0
for b in mono poly mixed field_mono field_poly alloc alloc_poly accessor superchain isinstance; do
  f=benchmarks/dispatch/$b.ts
  $T --unchecked-index "$f" -o "$work/e" >/dev/null 2>&1 || {
    printf "%-12s %9s\n" "$b" "COMPILE"; fail=1; continue; }
  n="-"; u="-"
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  mine=$("$work/e" | tail -1)
  ref=$("$NODE" "$f" 2>/dev/null | tail -1)
  ok=$([ "$mine" = "$ref" ] && echo ok || { fail=1; echo "DIFFERS $mine vs $ref"; })
  printf "%-12s %9s %9s %9s %7s   %s\n" \
    "$b" "$(runN "$work/e")" "$u" "$n" "$(stat -c %s "$work/e" 2>/dev/null || stat -f %z "$work/e")" "$ok"
done

# The dispatch each pair actually emitted, so the table above is read against
# what it measured rather than against what it was meant to measure.
echo
printf "%-12s %s\n" case "call sites"
for b in mono poly mixed superchain isinstance; do
  mir=$(./target/release/ferrits build --emit=mir --unchecked-index "benchmarks/dispatch/$b.ts" 2>/dev/null)
  printf "%-12s virtual %d, direct to a method %d\n" "$b" \
    "$(printf '%s' "$mir" | grep -c 'call Virtual')" \
    "$(printf '%s' "$mir" | grep -cE 'call Static\("@ts\.[A-Z][A-Za-z0-9_]*\.')"
done
exit $fail

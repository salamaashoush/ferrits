#!/usr/bin/env bash
# What value-style code costs, and the assertion that keeps it at nothing.
#
# `chained` writes `a.add(b).scale(0.5)`, `fields` writes the same arithmetic
# with one object and no methods, and `scalars` writes it with no class at all.
# All three must allocate nothing and run in the same time. When `chained` was
# the only one that allocated it was 3.6x the other two, which is the whole
# reason this directory exists.
#
# `written` is the rest of what a geometry library looks like once it is more
# than two links: a branch in the answer, a method that hands on to another, a
# static, an answer that may be absent, and a getter. Each of those was a body
# that allocated after `chained` stopped, and the row exists so that none of
# them quietly starts again.
#
# The timings are printed and the allocation counts are asserted, because a
# timing needs a quiet machine and a count does not: a change can get faster
# and still allocate, and on a loaded machine the reverse reads the same. The
# count is the runtime's own, from `--stats`, so it is what actually ran rather
# than what the IR could have reached.
#
# A `grep -c 'call ptr @ts_alloc'` over the module does not read zero for
# `chained` or `written`. What it counts is the ordinary body of each method,
# which is still emitted for the call sites that cannot hand storage over and
# which nothing in these programs calls: every call site here takes the `.out`
# variant instead. Nothing reaches them, which is what the runtime count says.
#
# `handed` is the shaped layer's own shape, a method that hands its argument
# on and reads a field of its own across the call, and it is held to one more
# thing than the others: the method's code carries no count on that field.
# `ferrits:raylib` drew a sprite through it and paid nineteen instructions there
# for an increment and a release the raw call beneath never asked for.
#
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
#
#   RUNS=5 ./benchmarks/values/run.sh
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

# Objects the runtime handed out over the whole run. Every one of these
# programs builds five million values and must ask for none of them.
objects() { # <exe> -> count
  "$1" 2>&1 >/dev/null | sed -n 's/^ferrits-stats  *object  *allocs=\([0-9]*\).*/\1/p' | head -1
}

printf "%-10s %8s %8s %8s %10s   %s\n" case ferrits bun node allocs checks
fail=0
counted() { # <file> <function> -> dup and release calls inside it
  $T --emit llvm-ir "$1" 2>/dev/null | awk -v fn="$2" '$0 ~ "^define .*@"fn"\\(" {on=1} on {print} on && /^}/ {exit}' \
    | grep -c "@ts_obj_dup\|@ts_obj_release" || true
}

for b in chained written fields scalars handed; do
  f=benchmarks/values/$b.ts
  $T "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-10s %8s\n" "$b" "COMPILE"; fail=1; continue; }
  $T --stats "$f" -o "$work/s" >/dev/null 2>&1 || { printf "%-10s %8s\n" "$b" "COMPILE"; fail=1; continue; }
  n="-"; u="-"
  command -v bun >/dev/null && u=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" "$f")
  got=$(objects "$work/s"); got=${got:-0}
  mine=$("$work/e" | tail -1)
  ref=$("$NODE" "$f" 2>/dev/null | tail -1)
  ok=ok
  [ "$mine" = "$ref" ] || { fail=1; ok="DIFFERS $mine vs $ref"; }
  # `handed` builds its texture once at the top level, which is one or two
  # objects depending on where the analysis puts the outer one; what it may
  # not do is build one per sprite.
  want=0; [ "$b" = handed ] && want=2
  [ "$got" -le "$want" ] || { fail=1; ok="$ok, ALLOCATED $got"; }
  if [ "$b" = handed ]; then
    dups=$(counted "$f" "ts.Texture.draw")
    [ "$dups" = 0 ] || { fail=1; ok="$ok, COUNTED $dups in draw"; }
  fi
  printf "%-10s %8s %8s %8s %10s   %s\n" "$b" "$(runN "$work/e")" "$u" "$n" "$got" "$ok"
done
[ $fail -eq 0 ] && echo "value-style code allocates nothing"
exit $fail

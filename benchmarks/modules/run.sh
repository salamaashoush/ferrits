#!/usr/bin/env bash
# What a module graph costs to load, against the engines that load one at
# startup.
#
# The repository has no multi-file program bigger than four files, so there was
# nothing here to measure and this generates the sample instead. `gen.py`
# writes the same graph twice, once as `.ts` and once as `.mjs`, with the same
# file count, the same import edges and the same statements in each file, so
# what is compared is two loaders rather than two languages.
#
# Two numbers per engine. `total` is the whole process, which for us is a
# compile and for an engine is a load and a run. `graph` is that minus the same
# engine on a one-file program that prints the same answer, which is what the
# graph itself cost: our own comes from the compiler's own clock under
# `FERRITS_PHASES` and needs no subtraction.
#
#   RUNS=7 ./benchmarks/modules/run.sh
# Every number here is front-end time, which `check` measures and no build flag
# changes: this one is the bare binary rather than a `--release` build.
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
RUNS=${RUNS:-7}
SIZES=${SIZES:-"16 64 256 1024"}
cargo build --release --quiet || exit 1
T=./target/release/ferrits
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

# The floor: one file, no graph, printing a number. Subtracting it is what
# leaves an engine's module work behind.
mkdir -p "$work/floor"
echo 'console.log(0);' > "$work/floor/one.mjs"
echo 'console.log(0);' > "$work/floor/one.ts"

# Median wall clock in milliseconds over $RUNS runs, one warmup discarded.
wall() {
  python3 - "$RUNS" "$@" <<'PY'
import subprocess, sys, time
runs, cmd = int(sys.argv[1]), sys.argv[2:]
def once():
    t = time.perf_counter()
    r = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return (time.perf_counter() - t) * 1000, r.returncode
_, rc = once()
if rc != 0:
    print("-"); raise SystemExit(0)
v = sorted(once()[0] for _ in range(runs))
print(f"{v[len(v)//2]:.1f}")
PY
}

# What the compiler's own clock says the load cost, median over $RUNS.
load_ms() {
  local f=$1 r=() i
  for i in $(seq "$RUNS"); do
    r+=("$(FERRITS_PHASES=1 "$T" check "$f" 2>&1 |
           sed -n 's/^load: \([0-9.]*\) ms.*/\1/p')")
  done
  python3 -c "import sys;v=sorted(float(x) for x in sys.argv[1:] if x);print(f'{v[len(v)//2]:.1f}' if v else '-')" "${r[@]}"
}

sub() { python3 -c "import sys;a,b=sys.argv[1:3];print('-' if a=='-' or b=='-' else f'{float(a)-float(b):.1f}')" "$1" "$2"; }

have_bun=0; command -v bun >/dev/null && have_bun=1

f_node=$(wall "$NODE" "$work/floor/one.mjs")
f_nodets=$(wall "$NODE" "$work/floor/one.ts")
f_bun="-"; [ $have_bun = 1 ] && f_bun=$(wall bun "$work/floor/one.ts")
f_ferrits=$(wall "$T" check "$work/floor/one.ts")

printf "%6s %7s %8s %9s %8s %9s %8s %9s %8s %9s\n" \
  files specs "ferrits" "graph" "node" "graph" "node.ts" "graph" "bun" "graph"
printf "%6s %7s %8s %9s %8s %9s %8s %9s %8s %9s\n" \
  1 0 "$f_ferrits" "-" "$f_node" "-" "$f_nodets" "-" "$f_bun" "-"

for n in $SIZES; do
  python3 benchmarks/modules/gen.py "$work/g$n" "$n" || exit 1
  ts="$work/g$n/ts/main.ts"; mjs="$work/g$n/mjs/main.mjs"
  specs=$(FERRITS_PHASES=1 "$T" check "$ts" 2>&1 | sed -n 's/.* \([0-9]*\) specifiers.*/\1/p')
  a=$(wall "$T" check "$ts");   ag=$(load_ms "$ts")
  b=$(wall "$NODE" "$mjs");     bg=$(sub "$b" "$f_node")
  c=$(wall "$NODE" "$ts");      cg=$(sub "$c" "$f_nodets")
  d="-"; dg="-"
  if [ $have_bun = 1 ]; then d=$(wall bun "$ts"); dg=$(sub "$d" "$f_bun"); fi
  printf "%6s %7s %8s %9s %8s %9s %8s %9s %8s %9s\n" \
    "$((n + 1))" "$specs" "$a" "$ag" "$b" "$bg" "$c" "$cg" "$d" "$dg"
done

echo
echo "where the load went, at the largest size:"
FERRITS_PHASES=1 "$T" check "$work/g${SIZES##* }/ts/main.ts" 2>&1 | sed -n '1,2p'

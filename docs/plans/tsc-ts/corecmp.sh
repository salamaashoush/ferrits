#!/bin/sh
# corecmp.sh <old-ferrits> <new-ferrits>: every benchmarks/core program built
# --release by both, cycles and instructions interleaved, minimum of five.
OLD=$1; NEW=$2
D=$(cd "$(dirname "$0")" && pwd)
W=${TSC_TS_WORK:-$HOME/.cache/tsc-ts-perf}; mkdir -p "$W"
REPO=${FERRITS_REPO:-$HOME/Workspace/ferrits}
SRC=${TSC_TS_SRC:-$HOME/Workspace/vendor/tsc-ts/packages/tsc-ts}
SCRIPTC=${TSC_SCRIPTC:-$W/tsc-scriptc}
export TSC_TS_LIB_DIR=${TSC_TS_LIB_DIR:-$HOME/Workspace/vendor/typescript-go/internal/bundled/libs}
C=$W/corecmp; mkdir -p "$C"
cd "$REPO/benchmarks/core"
for f in *.ts; do n=${f%.ts}
  "$OLD" build --release --unchecked-index "$f" -o "$C/$n.old" >/dev/null 2>&1 || { echo "$n old-build-failed"; continue; }
  "$NEW" build --release --unchecked-index "$f" -o "$C/$n.new" >/dev/null 2>&1 || { echo "$n new-build-failed"; continue; }
  for r in 1 2 3 4 5; do for v in old new; do
    perf stat -x, -e cycles:u,instructions:u "$C/$n.$v" 2>&1 >/dev/null | cut -d, -f1 | tr '\n' ' ' | sed "s/^/$n $v /"; echo
  done; done
done | awk '{k=$1" "$2; if(!(k in c)||$3<c[k])c[k]=$3; i[k]=$4} END{for(k in c){split(k,a," "); if(a[2]=="old"){n=a[1]; o=c[n" old"]; w=c[n" new"]; printf "%-20s cycles %8.1fM -> %8.1fM (%+.1f%%)  instr %+.2f%%\n", n, o/1e6, w/1e6, (w-o)/o*100, (i[n" new"]-i[n" old"])/i[n" old"]*100}}}' | sort

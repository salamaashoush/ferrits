#!/bin/sh
# rcsweep.sh <ferrits> <out>: every conformance fixture under --rc-check,
# compared with node; writes the ones that crash or differ to <out>.
C=$1; OUT=$2
D=$(cd "$(dirname "$0")" && pwd)
W=${TSC_TS_WORK:-$HOME/.cache/tsc-ts-perf}; mkdir -p "$W"
REPO=${FERRITS_REPO:-$HOME/Workspace/ferrits}
SRC=${TSC_TS_SRC:-$HOME/Workspace/vendor/tsc-ts/packages/tsc-ts}
SCRIPTC=${TSC_SCRIPTC:-$W/tsc-scriptc}
export TSC_TS_LIB_DIR=${TSC_TS_LIB_DIR:-$HOME/Workspace/vendor/typescript-go/internal/bundled/libs}
mkdir -p "$W/sweep"; : > "$OUT"
cd "$REPO/tests/conformance"
export C OUT W
ls *.ts | xargs -P 12 -I{} sh -c '
  f={}; n=$(basename $f .ts)
  timeout 60 node $f > "$W/sweep/$n.node" 2>/dev/null; ne=$?
  timeout 300 "$C" run --rc-check $f > "$W/sweep/$n.rc" 2>&1
  grep -q "reference counting bug\|AddressSanitizer\|Segmentation\|signal 11\|signal 6" "$W/sweep/$n.rc" && echo "RCBUG $n" >> "$OUT" && exit 0
  [ $ne -ne 0 ] && exit 0
  cmp -s "$W/sweep/$n.node" "$W/sweep/$n.rc" || echo "DIFF $n" >> "$OUT"
'

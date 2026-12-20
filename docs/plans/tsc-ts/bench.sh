#!/bin/sh
# bench.sh <tsc-ts arguments>: scriptc's build and ours on the same command,
# interleaved, five rounds, then whether the two printed the same thing.
D=$(cd "$(dirname "$0")" && pwd)
W=${TSC_TS_WORK:-$HOME/.cache/tsc-ts-perf}; mkdir -p "$W"
REPO=${FERRITS_REPO:-$HOME/Workspace/ferrits}
SRC=${TSC_TS_SRC:-$HOME/Workspace/vendor/tsc-ts/packages/tsc-ts}
SCRIPTC=${TSC_SCRIPTC:-$W/tsc-scriptc}
export TSC_TS_LIB_DIR=${TSC_TS_LIB_DIR:-$HOME/Workspace/vendor/typescript-go/internal/bundled/libs}
cd "$SRC"
for round in 1 2 3 4 5; do
  for exe in "$SCRIPTC" "$W/tsc-sym"; do
    n=$(basename "$exe")
    s=$(date +%s%N); "$exe" "$@" > "$W/out.$n.txt" 2>&1; e=$?
    echo "$n exit=$e $(( ($(date +%s%N) - s) / 1000000 )) ms"
  done
done | sort
cmp -s "$W/out.$(basename "$SCRIPTC").txt" "$W/out.tsc-sym.txt" && echo "same output" || { echo "output differs"; diff "$W/out.$(basename "$SCRIPTC").txt" "$W/out.tsc-sym.txt" | head -10; }

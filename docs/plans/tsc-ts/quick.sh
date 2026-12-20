#!/bin/sh
# Build a symbolised compiler and tsc-ts with it, time it against scriptc,
# profile it, and print per-function instruction excess against sc.prof.
set -e
D=$(cd "$(dirname "$0")" && pwd)
W=${TSC_TS_WORK:-$HOME/.cache/tsc-ts-perf}; mkdir -p "$W"
REPO=${FERRITS_REPO:-$HOME/Workspace/ferrits}
SRC=${TSC_TS_SRC:-$HOME/Workspace/vendor/tsc-ts/packages/tsc-ts}
SCRIPTC=${TSC_SCRIPTC:-$W/tsc-scriptc}
export TSC_TS_LIB_DIR=${TSC_TS_LIB_DIR:-$HOME/Workspace/vendor/typescript-go/internal/bundled/libs}
cd "$REPO" && CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_TARGET_DIR=target/prof cargo build --release -p ferrits
cd "$SRC"
FERRITS_NO_INSTALL=1 "$REPO/target/prof/release/ferrits" build --release --cflag -g src/main.ts -o "$W/tsc-sym.new" > "$W/sym-build.log" 2>&1 || { tail -20 "$W/sym-build.log"; exit 1; }
mv "$W/tsc-sym.new" "$W/tsc-sym"
"$D/bench.sh" -p . --noEmit
perf record -F 4000 -o "$W/perfp.data" "$W/tsc-sym" -p . --noEmit > /dev/null 2>&1
perf report -i "$W/perfp.data" --no-children --sort symbol --stdio 2>/dev/null | grep -E "^ +[0-9.]+%" | head -40 | cut -c1-100
for e in "$SCRIPTC" "$W/tsc-sym"; do TSC_TS_TIMELINE=1 "$e" -p . --noEmit > "$W/tl.txt" 2>&1 || true; echo "== $e"; grep -E "main (parse done|program built|all checked)" "$W/tl.txt" | cut -c1-120; done
perf stat -x, -e instructions:u,task-clock "$W/tsc-sym" -p . --noEmit 2>&1 >/dev/null | cut -d, -f1,3
perf record -e instructions:u -c 200000 -o "$W/perfi.data" "$W/tsc-sym" -p . --noEmit > /dev/null 2>&1
perf report -i "$W/perfi.data" --no-children --sort symbol --stdio 2>/dev/null | grep -E "^ +[0-9.]+%" | awk '{print $1, $3}' > "$W/us.prof"
I=$(perf stat -x, -e instructions:u "$W/tsc-sym" -p . --noEmit 2>&1 >/dev/null | cut -d, -f1)
python3 "$D/cmp.py" "$D/sc.prof" 11.85e9 "$W/us.prof" "$I" 30

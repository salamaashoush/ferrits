#!/usr/bin/env bash
# A foreign call against the C `dlsym` loop it is meant to be.
#
# The C column is not a comparison, it is the target. Everything a foreign call
# could cost is a signature, and a signature written out at the call is known
# before the program runs: what this compiler emits is the eight instructions
# the C loop is, and `ROADMAP.md` carries that disassembly beside this number.
# Node reads the same signature through libffi at every call and pays for it.
#
#   ./benchmarks/ffi/run.sh
#   RUNS=9 ./benchmarks/ffi/run.sh
#
# bun has no `node:ffi`, so its column is `bun:ffi`, which is the same
# capability under its own names. There is no column for a `node:ffi` under bun
# because there is no such thing.
#
# Every timing is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/../.."
RUNS=${RUNS:-5}
N=100000000
NODE=$(command -v node)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

cargo build --release --quiet || exit 1

# The library every column opens, built the way a real one would be.
clang -O2 -shared -fPIC benchmarks/ffi/lib.c -o "$work/libbench.so" || exit 1
clang -O2 benchmarks/ffi/floor.c -o "$work/c" -ldl || exit 1
./target/release/tsllvm --release benchmarks/ffi/bench.ts -o "$work/a" || exit 1

cat > "$work/bun.js" <<'JS'
// bun's own surface. Comparing bun through a `node:ffi` it does not have would
// measure an emulation rather than bun.
import { dlopen, FFIType } from "bun:ffi";
const { symbols: { addi } } = dlopen(process.argv[process.argv.length - 1], {
  addi: { args: [FFIType.i32, FFIType.i32], returns: FFIType.i32 },
});
const N = 100000000;
for (let w = 0; w < 3; w++) { let warm = 0; for (let i = 0; i < 1000000; i++) warm += addi(i, 1); }
const t = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += addi(i, 1);
console.log("ffi_addi:" + (Date.now() - t));
console.log("check:" + s);
JS

med() {
  python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"
}
ns() { [ "$1" = "-" ] && { echo -; return; }; python3 -c "print(round($1*1e6/$N, 2))"; }
# Every column prints the same `ffi_addi:<ms>` and `check:`, so one that
# computed something else is caught rather than compared.
column() {
  local label=$1; shift
  local runs=() check=""
  for _ in $(seq "$RUNS"); do
    local out; out=$("$@" "$work/libbench.so" 2>/dev/null) || return 1
    runs+=("$(printf '%s\n' "$out" | grep -oE '^ffi_addi:[0-9]+' | cut -d: -f2)")
    check=$(printf '%s\n' "$out" | grep -oE '^check:.*')
  done
  printf "%-10s %12s   %s\n" "$label" "$(ns "$(med "${runs[@]}")")" "$check"
}

printf "%-10s %12s   %s\n" caller "ns/call" check
column "C" "$work/c"
column tsllvm "$work/a"
[ -n "$NODE" ] && column node "$NODE" --experimental-ffi --no-warnings benchmarks/ffi/bench.mjs
command -v bun >/dev/null && column "bun:ffi" bun "$work/bun.js"

#!/usr/bin/env bash
# The same source compiled twice is the same module.
#
# A pass that walks a hash map emits what it emits in whatever order the map
# happened to be in, and the programs still behave the same, so no other gate
# here notices. What it costs is the ability to compare two builds at all: a
# refactor cannot be checked against the compiler it replaced, and a change
# meant to be free cannot be shown to be free. Both are worth a gate.
# Every program here is built `--release`, which is `-O3` with cross-module
# inlining and is what ships. The default is `-O1` without either, because a
# development loop wants the build to be five times faster; a gate that ran
# there would leave the configuration users get unexercised, and the refcount
# dup and drop that LTO inlines is exactly the code `rc-test.sh` is about.
set -uo pipefail

BIN=${BIN:-"./target/release/tsllvm --release"}
RUNS=${RUNS:-3}
# Every compilation is independent of every other, the same way `test.sh`'s
# are, so they run at once and the lines are printed in name order at the end.
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 4)}

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/res"
seq_n=0

throttle() { while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done; }

once() { # <file> <mode>
  { "$BIN" emit $2 "$1" 2>&1; "$BIN" build --emit-mir $2 "$1" 2>&1; } | sha256sum
}

check_body() { # <slot> <file> <mode>
  local res="$tmp/res/$1" f=$2 mode=$3 first="" h i
  for ((i = 0; i < RUNS; i++)); do
    h=$(once "$f" "$mode")
    if [ -z "$first" ]; then
      first=$h
    elif [ "$h" != "$first" ]; then
      echo "VARIES  $f ${mode:-default} (run $((i+1)) of $RUNS)" > "$res"
      return
    fi
  done
  echo "ok      $f ${mode:-default}" > "$res"
}

for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
         examples/extensions/*.ts examples/modules/*/main.ts \
         examples/timing/*.ts examples/divergent/*.ts; do
  [ -f "$f" ] || continue
  for mode in "" "--strict-f64" "--fast-math" "--unchecked-index"; do
    seq_n=$((seq_n + 1))
    throttle
    check_body "$(printf '%04d' $seq_n)" "$f" "$mode" &
  done
done
wait

bad=0
for r in "$tmp/res"/*; do
  case $(cat "$r") in
    VARIES*) cat "$r"; bad=1 ;;
  esac
done
[ $bad -eq 0 ] && echo "$seq_n compilations reproducible over $RUNS runs each"
exit $bad

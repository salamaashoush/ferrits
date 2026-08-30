#!/usr/bin/env bash
# The same source compiled twice is the same module.
#
# A pass that walks a hash map emits what it emits in whatever order the map
# happened to be in, and the programs still behave the same, so no other gate
# here notices. What it costs is the ability to compare two builds at all: a
# refactor cannot be checked against the compiler it replaced, and a change
# meant to be free cannot be shown to be free. Both are worth a gate.
set -uo pipefail
bin=./target/release/tsllvm
runs=${RUNS:-3}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
bad=0 n=0
for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
         examples/extensions/*.ts examples/modules/*/main.ts \
         examples/timing/*.ts examples/divergent/*.ts; do
  [ -f "$f" ] || continue
  for mode in "" "--strict-f64" "--fast-math" "--unchecked-index"; do
    first=""
    for _ in $(seq "$runs"); do
      h=$( { "$bin" emit $mode "$f" 2>&1; "$bin" build --emit-mir $mode "$f" 2>&1; } | sha256sum)
      if [ -z "$first" ]; then first=$h
      elif [ "$h" != "$first" ]; then
        echo "VARIES  $f ${mode:-default}"; bad=1; break
      fi
    done
    n=$((n+1))
  done
done
[ $bad -eq 0 ] && echo "$n compilations reproducible over $runs runs each"
exit $bad

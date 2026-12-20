#!/usr/bin/env bash
#
# What this compiler refuses about a program's postgres, and what it accepts.
#
# A gate of its own for the reason `ferrits:tui` has one. `just types` holds every
# probe to `tsc --strict` first, so a failure there is always this compiler's;
# `tsc` cannot resolve `ferrits:sql` at all, so a probe importing it would fail
# that check for a reason that says nothing about the type system. And
# `just conformance` runs a program against node and bun, neither of which has
# this surface.
#
# Nothing here needs a server. Every refusal below is decided while compiling:
# the syntax by postgres's own parser linked into the compiler, and the rest by
# the table. `benchmarks/postgres/run.sh` is the half that needs one.
#
#   ./benchmarks/postgres/check.sh
set -uo pipefail
cd "$(dirname "$0")/../.."

FERRITS=${FERRITS:-./target/release/ferrits}
[ -x "$FERRITS" ] || { echo "no $FERRITS: run \`just build\`" >&2; exit 1; }

pass=0 fail=0

# Each of these names its own refusal in its first line, which is the point of
# the file: without it a gap is a thing somebody remembers, and with it the
# refusal is pinned to its message and both directions fail. A refusal that
# stops firing is a line to delete rather than a silent pass.
for f in tests/sql/refused/*.ts tests/sql/refused/*/main.ts; do
  # The directory where one carries a `ferrits.toml` of its own, which is the
  # only way to hold a configuration error to its message: a config applies to
  # every program at or below it, so a bad one needs a directory nobody else
  # compiles from.
  base=$(basename "$(dirname "$f")")/$(basename "$f" .ts)
  want=$(sed -n 's|^// ferrits-refuses: ||p' "$f" | head -1)
  if [ -z "$want" ]; then
    echo "FAIL  $base: no \`// ferrits-refuses:\` line, so it pins nothing"
    fail=$((fail + 1))
    continue
  fi
  got=$("$FERRITS" check "$f" 2>&1)
  if [ $? -eq 0 ]; then
    echo "FAIL  $base: compiles, and declares that it does not"
    echo "        wants: $want"
    fail=$((fail + 1))
  elif ! grep -qF "$want" <<<"$got"; then
    echo "FAIL  $base: refused for a different reason than it declares"
    echo "        wants: $want"
    echo "        got:   $(grep -m1 -oP 'error: \K.*' <<<"$got" | cut -c1-90)"
    fail=$((fail + 1))
  else
    pass=$((pass + 1))
  fi
done

# The other direction, and the one that matters more: the example that uses
# every member of this surface has to stay clean. A checker that refused
# everything would pass the loop above.
for f in tests/sql/*.ts tests/sql/schema/*.ts; do
  base=$(basename "$f" .ts)
  if ! out=$("$FERRITS" check "$f" 2>&1); then
    echo "FAIL  $base: does not compile"
    echo "$out" | head -3 | sed 's/^/        /'
    fail=$((fail + 1))
  else
    pass=$((pass + 1))
  fi
done

if [ "$fail" -gt 0 ]; then
  echo "postgres: $pass ok, $fail failed"
  exit 1
fi
echo "postgres: $pass programs, checked without a server"

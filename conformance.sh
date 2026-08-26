#!/usr/bin/env bash
# Every example must produce byte-identical stdout+stderr under tsllvm and
# under *both* JavaScript engines. This is the contract: same program, same
# behaviour. Programs that are expected to differ live in examples/divergent
# and are checked separately by test.sh.
set -u
cd "$(dirname "$0")"
cargo build --release --quiet || exit 1
BIN=./target/release/tsllvm

# Runs a command with a wall-clock limit; a hang is a failure, not a hang.
TIMEOUT_S=${TIMEOUT_S:-60}
with_timeout() {
  "$@" &
  local p=$!
  local n=0
  while kill -0 $p 2>/dev/null; do
    sleep 1
    n=$((n+1))
    if [ $n -ge $TIMEOUT_S ]; then
      kill -9 $p 2>/dev/null
      wait $p 2>/dev/null
      return 124
    fi
  done
  wait $p
}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0; checked=0

# If the real TypeScript compiler is available, every example must also pass
# `tsc --strict --noUncheckedIndexedAccess` cleanly. Accepting a program tsc
# rejects, or rejecting one it accepts, is a bug in this compiler.
TSC=""
for c in ./node_modules/.bin/tsc /tmp/tsbench/node_modules/.bin/tsc; do
  [ -x "$c" ] && TSC=$c && break
done
command -v tsc >/dev/null && [ -z "$TSC" ] && TSC=tsc

engines=()
command -v bun >/dev/null && engines+=("bun")
node --experimental-transform-types -e '' >/dev/null 2>&1 && engines+=("node")
[ ${#engines[@]} -eq 0 ] && { echo "no JS engine available" >&2; exit 1; }

run_engine() { # <engine> <file>
  case $1 in
    bun) bun "$2" 2>&1 ;;
    # Transform rather than strip: an enum needs code generated for it, and
    # strip-only refuses the file rather than running it.
    node) node --no-warnings --experimental-transform-types "$2" 2>&1 ;;
  esac
}

for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
         examples/modules/*/main.ts; do
  [ -e "$f" ] || continue
  if ! $BIN "$f" -o "$work/exe" >/dev/null 2>"$work/err"; then
    echo "FAIL  $f (compile): $(sed -n 1p "$work/err")"; fail=1; continue
  fi
  if ! with_timeout "$work/exe" > "$work/mine" 2>&1; then
    [ $? -eq 124 ] && { echo "FAIL  $f: timed out after ${TIMEOUT_S}s"; fail=1; continue; }
  fi
  for e in "${engines[@]}"; do
    run_engine "$e" "$f" > "$work/$e"
    if ! diff -q "$work/mine" "$work/$e" >/dev/null; then
      echo "FAIL  $f vs $e"; diff "$work/mine" "$work/$e" | head -8; fail=1
    fi
  done
  if [ -n "$TSC" ]; then
    n=$("$TSC" --strict --noUncheckedIndexedAccess --noEmit --target es2022 \
        --lib es2022 --module esnext --moduleResolution bundler \
        --allowImportingTsExtensions --types node \
        "$f" 2>&1 | grep -c "$(basename "$f")")
    if [ "$n" != "0" ]; then
      echo "FAIL  $f: tsc --strict reports $n error(s) that tsllvm accepted"
      "$TSC" --strict --noUncheckedIndexedAccess --noEmit --target es2022 \
        --lib es2022 --module esnext --moduleResolution bundler \
        --allowImportingTsExtensions --types node \
        "$f" 2>&1 | grep "$(basename "$f")" | head -3
      fail=1
    fi
  fi
  checked=$((checked+1))
  echo "ok    $f (vs ${engines[*]}${TSC:+, tsc --strict})"
done
echo "$checked programs, engines: ${engines[*]}"
[ $fail -eq 0 ] && echo "all identical"
exit $fail

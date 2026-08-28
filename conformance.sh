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

# Every example must also pass `tsc --strict --noUncheckedIndexedAccess`
# cleanly. Accepting a program tsc rejects, or rejecting one it accepts, is a
# bug in this compiler.
#
# `bun install` puts tsc and the node type definitions in ./node_modules, and
# they are dev dependencies for exactly this reason. Without them tsc stops at
# `TS2688: Cannot find type definition file for 'node'` and reports nothing
# about the file, which read as a pass and left this half of the gate inert.
TSC=""
for c in ./node_modules/.bin/tsc /tmp/tsbench/node_modules/.bin/tsc; do
  [ -x "$c" ] && TSC=$c && break
done
command -v tsc >/dev/null && [ -z "$TSC" ] && TSC=tsc
if [ -z "$TSC" ]; then
  echo "no tsc: run \`bun install\`" >&2; exit 1
fi
# The failure this guards against is silent: without @types/node, tsc stops at
# TS2688 and says nothing about the file, so every check below counted zero
# errors and passed.
if "$TSC" --noEmit --types node --target es2024 --lib es2024 /dev/null 2>&1 \
   | grep -q TS2688; then
  echo "tsc cannot resolve @types/node: run \`bun install\`" >&2; exit 1
fi

# es2024 rather than es2022: `Promise.withResolvers` is an ES2024 addition, and
# checking it against a library that predates it would report the method as
# missing rather than checking how it is used.
tsc_flags=(--strict --noUncheckedIndexedAccess --noEmit --target es2024
           --lib es2024 --module esnext --moduleResolution bundler
           --allowImportingTsExtensions --types node)

# A file may name the diagnostics it knowingly diverges on, with the reason, in
# a `tsc-diverges: TS####` comment. Those codes are subtracted for that file
# and nothing else is; a declared code that stops firing is a failure too, so
# the list cannot rot into a blanket suppression.
check_tsc() { # <file>  -> 0 clean, 1 not
  local f=$1 base allow code out rest bad=0
  base=$(basename "$f")
  allow=$(grep -o 'tsc-diverges:[[:space:]]*TS[0-9]\+' "$f" \
          | grep -o 'TS[0-9]\+' | sort -u)
  out=$("$TSC" "${tsc_flags[@]}" "$f" 2>&1 | grep -F "$base")
  rest=$out
  for code in $allow; do
    if ! printf '%s\n' "$out" | grep -q "error $code:"; then
      echo "FAIL  $f: declares tsc-diverges $code but tsc does not report it"
      bad=1
    fi
    rest=$(printf '%s\n' "$rest" | grep -v "error $code:")
  done
  rest=$(printf '%s\n' "$rest" | grep -c 'error TS')
  if [ "$rest" != "0" ]; then
    echo "FAIL  $f: tsc --strict reports $rest error(s) that tsllvm accepted"
    "$TSC" "${tsc_flags[@]}" "$f" 2>&1 | grep -F "$base" | head -3
    bad=1
  fi
  return $bad
}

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

# `examples/extensions/*.reference.ts` are ordinary TypeScript programs the
# engines run; the extension files beside them are not, and `test.sh` is what
# checks those against these.
for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
         examples/extensions/*.reference.ts examples/modules/*/main.ts; do
  [ -e "$f" ] || continue
  # A program one of the engines cannot be run against at all, with the reason
  # written at the top of the file. `test.sh` still checks it, against whichever
  # engine can run it.
  if grep -q '^// not-in-conformance:' "$f"; then
    echo "skip  $f ($(sed -n 's|^// not-in-conformance: *||p' "$f" | head -1))"
    continue
  fi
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
  check_tsc "$f" || fail=1
  checked=$((checked+1))
  echo "ok    $f (vs ${engines[*]}${TSC:+, tsc --strict})"
done
echo "$checked programs, engines: ${engines[*]}"
[ $fail -eq 0 ] && echo "all identical"
exit $fail

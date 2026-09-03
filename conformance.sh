#!/usr/bin/env bash
# Every example must produce byte-identical stdout+stderr under tsllvm and
# under *both* JavaScript engines. This is the contract: same program, same
# behaviour. Programs that are expected to differ live in examples/divergent
# and are checked separately by test.sh.
# Every program here is built `--release`, which is `-O3` with cross-module
# inlining and is what ships. The default is `-O1` without either, because a
# development loop wants the build to be five times faster; a gate that ran
# there would leave the configuration users get unexercised, and the refcount
# dup and drop that LTO inlines is exactly the code `rc-test.sh` is about.
set -u
cd "$(dirname "$0")"
# `stdin_of`, which every gate that runs a program shares.
. ./stdin.sh
cargo build --release --quiet || exit 1
BIN="./target/release/tsllvm --release"

# Runs a command with a wall-clock limit; a hang is a failure, not a hang.
TIMEOUT_S=${TIMEOUT_S:-60}
with_timeout() {
  # `<&0` and not nothing: bash redirects an asynchronous command's standard
  # input from /dev/null unless there is an explicit redirection, so a program
  # the caller fed a file read an empty stream instead. Naming fd 0 is the
  # redirection, and it is the one the caller already set up.
  "$@" <&0 &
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

# The library is the newest one, and not the target: `Promise.withResolvers` is
# an ES2024 addition and the `Set` operations are an ES2025 one, and checking
# either against a library that predates it reports the method as missing
# rather than checking how it is used. Both engines have both at run time,
# which is what decides this rather than what the default happens to be.
#
# It is `esnext` rather than a year for that same reason. It was `es2025`, and
# `es2025` stopped being the newest: `Error.isError` and the `setFrom` pair are
# ES2026 and are in no library named for a year that tsc 7.0.2 ships, so every
# example reaching one reported the method as missing. A pinned year has to be
# moved by hand every time the edition does, and the thing being checked here
# is how a member is used rather than which edition named it.
tsc_flags=(--strict --noUncheckedIndexedAccess --noEmit --target es2024
           --lib esnext --module esnext --moduleResolution bundler
           --allowImportingTsExtensions --types node --resolveJsonModule)

# A file may name the diagnostics it knowingly diverges on, with the reason, in
# a `tsc-diverges: TS####` comment. Those codes are subtracted for that file
# and nothing else is; a declared code that stops firing is a failure too, so
# the list cannot rot into a blanket suppression.
# A fixture that is *about* `tsconfig.json` has to be checked through one:
# `compilerOptions.types` and `typeRoots` are settings, and the flag list below
# overrides them, so `tsc` never saw what the fixture is testing and reported
# every ambient name as missing. Such a fixture sets its own strictness, which
# is why the flags are dropped rather than merged; `tsc` takes one or the
# other and not both.
check_tsc() { # <file>  -> 0 clean, 1 not
  local f=$1 base allow code out rest bad=0 dir
  local -a tsc_run
  base=$(basename "$f")
  dir=$(dirname "$f")
  allow=$(grep -o 'tsc-diverges:[[:space:]]*TS[0-9]\+' "$f" \
          | grep -o 'TS[0-9]\+' | sort -u)
  if [ -f "$dir/tsconfig.json" ]; then
    tsc_run=("$TSC" -p "$dir" --noEmit)
  else
    tsc_run=("$TSC" "${tsc_flags[@]}" "$f")
  fi
  out=$("${tsc_run[@]}" 2>&1 | grep -F "$base")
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
    "${tsc_run[@]}" 2>&1 | grep -F "$base" | head -3
    bad=1
  fi
  return $bad
}

# The node the gate compares against is pinned in `mise.toml`. A shell without
# mise activated would use whatever is on PATH instead, so which node this is
# would depend on where it was run from, and the gate would pass or fail by
# that. Resolving it here is what makes a terminal and CI agree.
node_bin() {
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which node 2>/dev/null) && [ -x "$pinned" ] && {
      echo "$pinned"
      return 0
    }
  fi
  command -v node
}
NODE=$(node_bin) || NODE=node

# How this node runs a TypeScript file, which is not one answer.
#
# Before 23 it needed `--experimental-transform-types`. From 23 it strips types
# by default, and 26 removed the flag altogether, so asking for it there is an
# error rather than a no-op. Stripping is not transforming: an `enum` needs
# code generated for it and a stripping-only node refuses the file outright, so
# which of the two this is has to be known as well.
#
# The shape this replaces asked for the flag and dropped node from the engine
# list when the ask failed, so a newer node meant the whole suite quietly ran
# against bun alone and still said "all identical".

NODE_TS=""
NODE_ENUMS=0
probe_node() {
  [ -x "$NODE" ] || command -v "$NODE" >/dev/null || return 1
  if "$NODE" --experimental-transform-types -e '' >/dev/null 2>&1; then
    NODE_TS="--experimental-transform-types"
    NODE_ENUMS=1
    return 0
  fi
  local dir probe
  dir=$(mktemp -d)
  probe="$dir/probe.ts"
  printf 'const x: number = 1;\nif (x !== 1) process.exit(1);\n' > "$probe"
  if ! "$NODE" "$probe" >/dev/null 2>&1; then
    rm -rf "$dir"
    echo "node is on PATH and cannot run a TypeScript file at all" >&2
    return 1
  fi
  printf 'enum E { a }\nif (E.a !== 0) process.exit(1);\n' > "$probe"
  "$NODE" "$probe" >/dev/null 2>&1 && NODE_ENUMS=1
  rm -rf "$dir"
  return 0
}

engines=()
command -v bun >/dev/null && engines+=("bun")
if [ -n "$NODE" ]; then
  probe_node || exit 1
  engines+=("node")
fi
[ ${#engines[@]} -eq 0 ] && { echo "no JS engine available" >&2; exit 1; }

# A program that imports `node:ffi`. bun has none at all and answers
# `ERR_UNKNOWN_BUILTIN_MODULE`, so there is nothing there to compare against.
uses_ffi() { grep -q '"node:ffi"' "$1"; }

# Under the same wall-clock limit the compiled program runs under. An engine
# was outside it, so a program that hangs there hung this suite rather than
# failing it: no output, no message, and a `just ready` that never returns.
# What found it was a `watchFile` example that raced node's first stat.
run_engine() { # <engine> <file> <stdin>
  case $1 in
    bun) with_timeout bun "$2" 2>&1 < "$3" ;;
    # `--experimental-ffi` unconditionally, for the reason `test.sh` gives:
    # `--no-warnings` takes off the ExperimentalWarning it would print, and one
    # set of flags is one answer to `isBuiltin("node:ffi")` across every
    # program rather than an answer that depends on which file is running.
    node) with_timeout "$NODE" --no-warnings --experimental-ffi $NODE_TS "$2" 2>&1 < "$3" ;;
  esac
}

# What the engines run for this program.
#
# A `.reference.ts` beside it is the same program written the way an engine can
# run it, which is what a `.wasm` module with WASI imports needs: node cannot
# wire an import object through the ESM integration, so its half reads the
# bytes and instantiates them by hand. Both files are checked by `tsc`.
engine_file() { # <file>
  local ref="${1%.ts}.reference.ts"
  if [ -e "$ref" ]; then echo "$ref"; else echo "$1"; fi
}

# `examples/extensions/*.reference.ts` are ordinary TypeScript programs the
# engines run; the extension files beside them are not, and `test.sh` is what
# checks those against these.
one() {
  local f=$1
  local work="$root/$(echo "$f" | tr "/." "__")"
  local res="$root/res/$(echo "$f" | tr "/." "__")"
  mkdir -p "$work"
  # A program one of the engines cannot be run against at all, with the reason
  # written at the top of the file. `test.sh` still checks it, against whichever
  # engine can run it.
  if grep -q '^// not-in-conformance:' "$f"; then
    echo "skip  $f ($(sed -n 's|^// not-in-conformance: *||p' "$f" | head -1))" > "$res"
    return 0
  fi
  # The mirror image: a program the engines run and this compiler declines,
  # which is what an extension's reference is once the construct it stands in
  # for is a syscall rather than something a library can do by hand. There is
  # nothing to compare against tsllvm here, so what is left is the two engines
  # against each other and `tsc` against both, and `test.sh` is where the
  # extension beside it is compared to this one.
  local ef
  ef=$(engine_file "$f")
  native=1
  if grep -q '^// engines-only:' "$f"; then
    native=0
    rm -f "$work/mine"
  elif ! $BIN "$f" -o "$work/exe" >/dev/null 2>"$work/err"; then
    echo "FAIL  $f (compile): $(sed -n 1p "$work/err")" > "$res"; return 1
  fi
  local input
  input=$(stdin_of "$f" "$work")
  if [ $native -eq 1 ]; then
    if ! with_timeout "$work/exe" > "$work/mine" 2>&1 < "$input"; then
      [ $? -eq 124 ] && { echo "FAIL  $f: timed out after ${TIMEOUT_S}s" > "$res"; return 1; }
    fi
  fi
  # A file may declare that bun and node disagree with each other, with the
  # reason. node is the reference the contract names, so the comparison against
  # it stays exact; bun is only required to still differ, which is what stops
  # the declaration rotting into a blanket exemption after bun is fixed.
  bun_diverges=$(grep -c '^// bun-diverges:' "$f")
  note=""
  compared=()
  # Which order the engines run in. It matters only where there is nothing
  # native to compare against: the first one to run stands in for the compiled
  # program, and node is the reference the contract names. Taking whichever
  # engine happened to be first instead made a divergence that is bun's
  # unsayable, because the file would then be declaring that bun differs from
  # itself.
  order=("${engines[@]}")
  if [ $native -eq 0 ]; then
    order=()
    for e in "${engines[@]}"; do [ "$e" = node ] && order+=("$e"); done
    for e in "${engines[@]}"; do [ "$e" != node ] && order+=("$e"); done
  fi
  for e in "${order[@]}"; do
    # A node that only strips types cannot run an `enum` at all: it needs code
    # generated for it and the flag that did that was removed in 26. The file
    # is still checked against every other engine, and against this one as
    # soon as it can run it.
    if [ "$e" = node ] && [ "$NODE_ENUMS" -eq 0 ] \
       && grep -qE '(^|[^A-Za-z])enum [A-Za-z]' "$f"; then
      note="$note, node $("$NODE" --version) strips types and cannot run an enum"
      continue
    fi
    # A member of the standard one engine has not shipped. The file names the
    # engine and what it is missing, and every other engine still runs it:
    #
    #     // engine-lacks: node Math.sumPrecise
    #
    # Without this the only way to cover such a member was
    # `not-in-conformance:`, which drops the file from every engine at once and
    # so tests nothing. `Math.sumPrecise` is the first: it is built here and in
    # bun 1.4.0, V8 has not shipped it, and a comparison against node would
    # report a divergence that is node being behind.
    lacks=$(sed -n "s|^// engine-lacks: *$e  *||p" "$f" | head -1)
    if [ -n "$lacks" ]; then
      note="$note, $e has no $lacks"
      continue
    fi
    # bun has no `node:ffi` at all, so there is no answer of its own to compare
    # against. Skipped by name rather than declared as a divergence, which
    # would go on being declared after bun grew one.
    if [ "$e" = bun ] && uses_ffi "$ef"; then
      note="$note, bun has no \`node:ffi\`"
      continue
    fi
    compared+=("$e")
    run_engine "$e" "$ef" "$input" > "$work/$e"
    # Nothing native to compare against, so the first engine to run stands in
    # for it and the rest have to agree with that. The order above is what
    # makes that engine node wherever node is available.
    [ $native -eq 0 ] && [ ! -e "$work/mine" ] && cp "$work/$e" "$work/mine"
    if [ "$e" = bun ] && [ "$bun_diverges" -gt 0 ]; then
      if diff -q "$work/mine" "$work/$e" >/dev/null; then
        echo "FAIL  $f: declares bun-diverges and bun now agrees" >> "$res"
      else
        note=", bun diverges as declared"
      fi
      continue
    fi
    if ! diff -q "$work/mine" "$work/$e" >/dev/null; then
      { echo "FAIL  $f vs $e"; diff "$work/mine" "$work/$e" | head -8; } >> "$res"
    fi
  done
  check_tsc "$f" >> "$res" 2>&1 || echo "FAIL  $f: tsc" >> "$res"
  if [ "$ef" != "$f" ]; then
    check_tsc "$ef" >> "$res" 2>&1 || echo "FAIL  $ef: tsc" >> "$res"
  fi
  if [ $native -eq 1 ]; then
    echo "ok    $f (vs ${compared[*]}${TSC:+, tsc --strict}$note)" >> "$res"
  else
    echo "ok    $f (${compared[*]} agree${TSC:+, tsc --strict}$note, not compiled here)" >> "$res"
  fi
}

# Every program is independent of every other, and each runs bun, node and tsc,
# which is three processes waiting on nothing but themselves. In turn that was
# the whole of this script's time. The lines are printed in name order at the
# end so what it says does not depend on which finished first.
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 4)}
root=$work
mkdir -p "$root/res"
for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts examples/wasm/*/main.ts \
         examples/extensions/*.reference.ts examples/modules/*/main.ts; do
  [ -e "$f" ] || continue
  one "$f" &
  while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done
done
wait

checked=0
for r in "$root/res"/*; do
  [ -f "$r" ] || continue
  cat "$r"
  grep -q '^FAIL' "$r" && fail=1
  grep -q '^ok' "$r" && checked=$((checked+1))
done
echo "$checked programs, engines: ${engines[*]}${NODE:+ ($("$NODE" --version))}"
[ $fail -eq 0 ] && echo "all identical"
exit $fail

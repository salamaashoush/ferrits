#!/usr/bin/env bash
#
# The type system measured against `tsc`, one small program per construct.
#
# `conformance.sh` asks whether a program this compiler accepts behaves the way
# node does. This asks the question in front of that one: of the constructs
# `tsc --strict` accepts, which does this compiler accept at all, and does it
# still answer the same thing it did yesterday.
#
# Every program here must be clean under `tsc --strict`, so a failure is always
# this compiler's. A program this compiler does not build yet says so in its
# own first line:
#
#     // tsllvm-refuses: <enough of the message to name which refusal>
#
# That line is the point of the file. Without it a gap is a thing someone
# remembers; with it the gap is counted, the refusal is pinned to its message,
# and both directions fail: a refusal that stops firing is a line to delete
# rather than a silent pass, and one that starts firing is a regression. It is
# the same mechanism `conformance.sh` uses for `tsc-diverges`, and it is here
# for the same reason.
#
# A program with no such line must build and print exactly what node prints.
#
# The other direction has its own line:
#
#     // tsc-rejects: TS####
#
# which says the probe is a program `tsc` refuses, and that this compiler has
# to refuse it too. Everything else here is a program `tsc` accepts, so nothing
# here could ask the question that actually matters for soundness: accepting
# what `tsc` rejects is the direction that compiles a layout the annotation
# does not license. `const x: object = 5` is the first of these, and both
# halves fail: `tsc` no longer reporting the code means the probe has stopped
# asking anything, and this compiler accepting it is the regression.

set -uo pipefail
cd "$(dirname "$0")"

TSLLVM=${TSLLVM:-./target/release/tsllvm}
[ -x "$TSLLVM" ] || { echo "no $TSLLVM: run \`just build\`" >&2; exit 1; }

TSC=""
for c in ./node_modules/.bin/tsc /tmp/tsbench/node_modules/.bin/tsc; do
  [ -x "$c" ] && TSC=$c && break
done
command -v tsc >/dev/null && [ -z "$TSC" ] && TSC=tsc
[ -n "$TSC" ] || { echo "no tsc: run \`bun install\`" >&2; exit 1; }

# The same flags `conformance.sh` holds every example to, so a program cannot
# pass here and fail there for a reason that is only about the flags.
tsc_flags=(--strict --noUncheckedIndexedAccess --noEmit --target es2024
           --lib esnext --module esnext --moduleResolution bundler
           --allowImportingTsExtensions --types node --resolveJsonModule)

# Without `@types/node` tsc stops at TS2688, reports nothing, and every file
# below counts as clean. That is a silent pass for the whole script.
if ! "$TSC" "${tsc_flags[@]}" examples/types/g_infer_arg.ts 2>&1 |
     grep -qv "TS2688" && "$TSC" "${tsc_flags[@]}" examples/types/g_infer_arg.ts 2>&1 |
     grep -q "TS2688"; then
  echo "tsc cannot resolve @types/node: run \`bun install\`" >&2; exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

pass=0 refused=0 rejected=0 fail=0
for f in examples/types/*.ts; do
  base=$(basename "$f" .ts)

  out=$("$TSC" "${tsc_flags[@]}" "$f" 2>&1 | grep -F "$base.ts")
  rejects=$(sed -n 's|^// tsc-rejects:[[:space:]]*||p' "$f" | head -1)
  want=$(sed -n 's|^// tsllvm-refuses: ||p' "$f" | head -1)

  # A probe that names a code is one `tsc` has to refuse, and this compiler
  # with it. Both halves are checked, so the probe cannot quietly stop asking.
  if [ -n "$rejects" ]; then
    if ! grep -qF "$rejects" <<<"$out"; then
      echo "FAIL  $base: declares tsc-rejects $rejects but tsc does not report it"
      fail=$((fail + 1))
      continue
    fi
    got=$("$TSLLVM" check "$f" 2>&1)
    if [ $? -eq 0 ]; then
      echo "FAIL  $base: tsc rejects it and this compiler accepts it"
      fail=$((fail + 1))
    elif [ -n "$want" ] && ! grep -qF "$want" <<<"$got"; then
      echo "FAIL  $base: refused for a different reason than it declares"
      echo "        wants: $want"
      echo "        got:   $(grep -m1 -oP 'error: \K.*' <<<"$got" | cut -c1-80)"
      fail=$((fail + 1))
    else
      rejected=$((rejected + 1))
    fi
    continue
  fi

  # Everything else has to be valid TypeScript, or a failure below says
  # nothing about this compiler.
  if [ -n "$out" ]; then
    echo "FAIL  $base: tsc rejects the probe itself"
    echo "$out" | head -2 | sed 's/^/        /'
    fail=$((fail + 1))
    continue
  fi

  got=$("$TSLLVM" check "$f" 2>&1)
  ok=$?

  if [ -n "$want" ]; then
    if [ $ok -eq 0 ]; then
      echo "FAIL  $base: declares a refusal that no longer fires"
      echo "        delete the \`tsllvm-refuses\` line: this one builds now"
      fail=$((fail + 1))
    elif ! grep -qF "$want" <<<"$got"; then
      echo "FAIL  $base: refused for a different reason than it declares"
      echo "        wants: $want"
      echo "        got:   $(grep -m1 -oP 'error: \K.*' <<<"$got" | cut -c1-80)"
      fail=$((fail + 1))
    else
      refused=$((refused + 1))
    fi
    continue
  fi

  if [ $ok -ne 0 ]; then
    echo "FAIL  $base: tsc accepts it and this compiler does not"
    grep -m1 "error:" <<<"$got" | sed 's/^/        /'
    fail=$((fail + 1))
    continue
  fi

  # Accepted, so it has to run and answer what node answers.
  if ! "$TSLLVM" run "$f" >"$tmp/$base.tsl" 2>&1; then
    echo "FAIL  $base: checks but does not build or run"
    head -2 "$tmp/$base.tsl" | sed 's/^/        /'
    fail=$((fail + 1))
    continue
  fi
  # Against every engine that can run the file. `bun` runs all of TypeScript,
  # so it is the one that must always answer; node's `--experimental-strip-types`
  # erases types and cannot run a construct that emits code of its own, which
  # is `enum` and a parameter property. Skipping node there is not a weaker
  # test, it is the only one node can give: a file it refuses to load has no
  # behaviour to compare against.
  if ! bun "$f" >"$tmp/$base.bun" 2>&1; then
    echo "FAIL  $base: bun does not run the probe itself"
    head -2 "$tmp/$base.bun" | sed 's/^/        /'
    fail=$((fail + 1))
    continue
  fi
  bad=0
  if ! diff -q "$tmp/$base.tsl" "$tmp/$base.bun" >/dev/null; then
    echo "FAIL  $base: diverges from bun"
    diff "$tmp/$base.bun" "$tmp/$base.tsl" | head -6 | sed 's/^/        /'
    bad=1
  fi
  if node --experimental-strip-types "$f" >"$tmp/$base.node" 2>&1; then
    if ! diff -q "$tmp/$base.tsl" "$tmp/$base.node" >/dev/null; then
      echo "FAIL  $base: diverges from node"
      diff "$tmp/$base.node" "$tmp/$base.tsl" | head -6 | sed 's/^/        /'
      bad=1
    fi
  fi
  if [ $bad -ne 0 ]; then
    fail=$((fail + 1))
    continue
  fi
  pass=$((pass + 1))
done

echo
echo "types: $pass built and match the engines, $refused refused by name, $rejected refused with tsc, $fail failed"
[ "$fail" -eq 0 ]

#!/usr/bin/env bash
# The compiler's own half: a Node-API addon linked into a program tsllvm built,
# against the same addon under node.
#
#   ./benchmarks/napi/verify.sh
#
# `run.sh` beside this is the research harness and hosts a published addon in
# C. This is the thing itself: `addon.ts` imports `./addon.node`, the loader
# reads `addon.d.ts` for its surface, and the two outputs have to agree byte
# for byte. Nothing here is timed; `bench.sh` is.
set -u
cd "$(dirname "$0")/../.."
INC=${NAPI_INCLUDE:-$(dirname "$(command -v node)")/../include/node}
[ -d "$INC" ] || { echo "no node headers at $INC; set NAPI_INCLUDE" >&2; exit 1; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

cargo build --release --quiet || exit 1
cp benchmarks/napi/addon.d.ts "$work/"
clang -O2 -shared -fPIC -I "$INC" -o "$work/addon.node" benchmarks/napi/addon.c || exit 1
cp benchmarks/napi/addon.ts "$work/"

node benchmarks/napi/addon.mjs "$work/addon.node" > "$work/theirs" 2>&1

# Three builds, because the two gates that have an opinion about this boundary
# are not `cargo build`: a handle owns a count and a scope releases a run of
# them, so a leak or a double free shows under `--rc-check` and `--sanitize`
# and nowhere else. The message an addon throws was read past its end until
# the first of these said so.
for mode in "--release" "--rc-check" "--sanitize"; do
  ./target/release/tsllvm $mode "$work/addon.ts" -o "$work/exe" || exit 1
  "$work/exe" > "$work/mine" 2>&1
  if diff -q "$work/mine" "$work/theirs" >/dev/null; then
    echo "ok    addon.ts $mode is byte-identical to node"
  else
    echo "FAIL  addon.ts $mode"
    diff "$work/mine" "$work/theirs" | head -20
    exit 1
  fi
done

# The refusals, which are the other half of the contract: an addon with no
# declarations beside it, and a signature this boundary cannot carry.
mkdir -p "$work/lone" && cp "$work/addon.node" "$work/lone/"
printf 'import { add } from "./lone/addon.node";\nconsole.log(add(1, 2));\n' > "$work/lone.ts"
if ./target/release/tsllvm check "$work/lone.ts" 2>&1 | grep -q "declarations are not beside it"; then
  echo "ok    an addon with no declarations is refused by name"
else
  echo "FAIL  an addon with no declarations was not refused"
  exit 1
fi

printf 'export declare function later(x: number): Promise<number>\n' > "$work/async.d.ts"
cp "$work/addon.node" "$work/async.node"
printf 'import { later } from "./async.node";\nconsole.log(later(1));\n' > "$work/async.ts"
if ./target/release/tsllvm check "$work/async.ts" 2>&1 | grep -q "what crosses this boundary"; then
  echo "ok    a signature this boundary cannot carry is refused at the import"
else
  echo "FAIL  an uncarryable signature was not refused"
  exit 1
fi

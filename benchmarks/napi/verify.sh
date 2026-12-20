#!/usr/bin/env bash
# The compiler's own half: a Node-API addon linked into a program ferrits built,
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
# An addon's `napi_*` are the host's, bound when it is loaded. ELF leaves an
# undefined symbol in a shared object for the loader by default; Mach-O has
# to be told, which is what node-gyp's own macOS builds pass.
undefined=()
[ "$(uname)" = Darwin ] && undefined=(-undefined dynamic_lookup)
clang -O2 -shared -fPIC ${undefined[@]+"${undefined[@]}"} -I "$INC" -o "$work/addon.node" benchmarks/napi/addon.c || exit 1
cp benchmarks/napi/addon.ts "$work/"

node benchmarks/napi/addon.mjs "$work/addon.node" > "$work/theirs" 2>&1

# Three builds, because the two gates that have an opinion about this boundary
# are not `cargo build`: a handle owns a count and a scope releases a run of
# them, so a leak or a double free shows under `--rc-check` and `--sanitize`
# and nowhere else. The message an addon throws was read past its end until
# the first of these said so.
for mode in "--release" "--rc-check" "--sanitize"; do
  ./target/release/ferrits $mode "$work/addon.ts" -o "$work/exe" || exit 1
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
if ./target/release/ferrits check "$work/lone.ts" 2>&1 | grep -q "declarations are not beside it"; then
  echo "ok    an addon with no declarations is refused by name"
else
  echo "FAIL  an addon with no declarations was not refused"
  exit 1
fi

# `unknown` rather than something on the way to being built: it is the one
# type this boundary refuses by design rather than by arrears, because
# `Ty::Unknown` is six shapes and a `napi_value` is every value there is.
printf 'export declare function odd(x: unknown): number\n' > "$work/odd.d.ts"
cp "$work/addon.node" "$work/odd.node"
printf 'import { odd } from "./odd.node";\nconsole.log(odd(1));\n' > "$work/odd.ts"
if ./target/release/ferrits check "$work/odd.ts" 2>&1 | grep -q "what crosses this boundary"; then
  echo "ok    a signature this boundary cannot carry is refused at the import"
else
  echo "FAIL  an uncarryable signature was not refused"
  exit 1
fi

# The same one turn of the loop later: a promise carries exactly what a value
# does, so what it settles with is checked at the import too.
printf 'export declare function later(x: number): Promise<unknown>\n' > "$work/async.d.ts"
cp "$work/addon.node" "$work/async.node"
printf 'import { later } from "./async.node";\nconsole.log(await later(1));\n' > "$work/async.ts"
if ./target/release/ferrits check "$work/async.ts" 2>&1 | grep -q "answers \`Promise<unknown>\`"; then
  echo "ok    a promise of something this boundary cannot carry is refused too"
else
  echo "FAIL  an uncarryable promise was not refused"
  exit 1
fi

# The declarations one package away. napi-rs publishes the binary alone in a
# platform package and generates the `.d.ts` into the family beside the
# loader, so a `.node` named by its own path has nothing next to it and its
# surface is in `@swc/core`.
cache=${BUN_INSTALL_CACHE:-$HOME/.cache/.bun/install/cache}
fam=$work/family
mkdir -p "$fam/node_modules/@swc"
famok=1
for p in "@swc/core" "@swc/core-linux-x64-gnu"; do
  src=$(ls -d "$cache/$p"@*/ 2>/dev/null | head -1)
  [ -n "$src" ] || famok=0
  [ -n "$src" ] && cp -r "$src." "$fam/node_modules/$p"
done
if [ "$famok" = 1 ]; then
  printf 'import { getTargetTriple } from "@swc/core-linux-x64-gnu/swc.linux-x64-gnu.node";\nconsole.log(getTargetTriple());\n' > "$fam/p.ts"
  if ./target/release/ferrits --release "$fam/p.ts" -o "$fam/exe" > "$fam/err" 2>&1 \
     && [ "$("$fam/exe")" = "$(uname -m)-unknown-linux-gnu" ]; then
    echo "ok    an addon in a platform package finds its family's declarations"
  else
    echo "FAIL  the family's declarations were not found"; sed -n 1,3p "$fam/err"; exit 1
  fi
else
  echo "skip  the family's declarations (@swc/core not on this machine)"
fi

# And two published addons, unmodified, where this machine has them. Skipped
# rather than failed when it does not: they come from a package manager's cache
# and nothing here installs one.
#
# The addon is copied into the directory its declaration file lives in, because
# that is where the loader looks for one and neither package puts them
# together: napi-rs generates the `.d.ts` into the wrapper package while the
# binary lives in a platform package of its own. Finding it across that
# boundary is the resolution question `NEXT-NAPI.md` leaves open.
published() {
  local name=$1 addon=$2 dts=$3 export=$4 want=$5
  [ -f "$addon" ] && [ -f "$dts" ] || { echo "skip  $name (not on this machine)"; return 0; }
  local d="$work/$name"
  mkdir -p "$d"
  # The whole directory, because a generated declaration file imports its
  # siblings and its package's own types.
  cp -r "$(dirname "$dts")/." "$d/"
  cp "$addon" "$d/binding.node"
  cp "$dts" "$d/binding.d.ts"
  printf 'import { %s } from "./binding.node";\nconsole.log(%s());\n' "$export" "$export" \
    > "$d/p.ts"
  if ! ./target/release/ferrits --release "$d/p.ts" -o "$d/exe" > "$d/err" 2>&1; then
    echo "FAIL  $name did not compile"; sed -n 1,3p "$d/err"; return 1
  fi
  local got
  got=$("$d/exe" 2>&1)
  if [ "$got" = "$want" ]; then
    echo "ok    $name $export() answers $want, as node does"
  else
    echo "FAIL  $name $export() answered '$got', node answers '$want'"
    return 1
  fi
}

# `oxc-parser`'s declarations import `@oxc-project/types` for the AST, which is
# a package of its own.
types=$(ls -d "$cache"/@oxc-project/types@*/ 2>/dev/null | head -1)
if [ -n "$types" ]; then
  mkdir -p "$work/oxc-parser/node_modules/@oxc-project/types"
  cp -r "$types". "$work/oxc-parser/node_modules/@oxc-project/types/"
fi
published oxc-parser \
  "$(ls "$cache"/@oxc-parser/binding-linux-x64-gnu*/parser.linux-x64-gnu.node 2>/dev/null | head -1)" \
  "$(ls "$cache"/oxc-parser@*/src-js/index.d.ts 2>/dev/null | head -1)" \
  rawTransferSupported true || exit 1
published swc \
  "$(ls "$cache"/@swc/core-linux-x64-gnu*/swc.linux-x64-gnu.node 2>/dev/null | head -1)" \
  "$(ls "$cache"/@swc/core@*/binding.d.ts 2>/dev/null | head -1)" \
  getTargetTriple "$(uname -m)-unknown-linux-gnu" || exit 1

# The three that do real work, each through the package name rather than a path
# into anybody's cache: the loader is read for the platform package it would
# have opened, which is what `napi_loader` in the resolver is for.
#
# `program <name> <ts> <mjs> <pkg…>` compiles the first and runs the second
# under node, and the two have to agree byte for byte.
program() {
  local name=$1 ts=$2 mjs=$3
  shift 3
  local d=$work/$name
  mkdir -p "$d/node_modules"
  local p src
  for p in "$@"; do
    src=$(ls -d "$cache/$p"@*/ 2>/dev/null | head -1)
    [ -n "$src" ] || { echo "skip  $name (no $p on this machine)"; return 0; }
    mkdir -p "$d/node_modules/$(dirname "$p")"
    cp -r "$src." "$d/node_modules/$p"
  done
  cp "$ts" "$d/p.ts"
  cp "$mjs" "$d/p.mjs"
  (cd "$d" && node p.mjs) > "$d/theirs" 2>&1
  # `--rc-check` as well as `--release`, because a promise settled from a
  # thread this program does not own is where a handle can be released twice
  # and neither `cargo build` nor a release run has an opinion about that.
  #
  # Not `--sanitize`. LeakSanitizer over a published addon reports the addon's
  # own allocations, which this project neither made nor can free:
  # `oxc-parser` leaks between two and seventeen of its own objects depending
  # on the run, entirely inside `parser.linux-x64-gnu.node`. `addon.ts` is
  # where `--sanitize` earns its place, over an addon this repository builds,
  # and `Rect.edges` is there so that the one path it used to miss, a member
  # read answering an array, is covered.
  local mode
  for mode in "--release" "--rc-check"; do
    if ! ./target/release/ferrits $mode "$d/p.ts" -o "$d/exe" > "$d/err" 2>&1; then
      echo "FAIL  $name did not compile $mode"; sed -n 1,3p "$d/err"; return 1
    fi
    "$d/exe" > "$d/mine" 2>&1
    if diff -q "$d/mine" "$d/theirs" >/dev/null; then
      echo "ok    $name $mode is byte-identical to node"
    else
      echo "FAIL  $name $mode"; diff "$d/mine" "$d/theirs" | head -10; return 1
    fi
  done
}

program swc benchmarks/napi/swc.ts benchmarks/napi/swc.mjs \
  "@swc/core" "@swc/core-linux-x64-gnu" || exit 1
program oxc benchmarks/napi/oxc.ts benchmarks/napi/oxc.mjs \
  "oxc-parser" "@oxc-parser/binding-linux-x64-gnu" "@oxc-project/types" || exit 1

# The old shape, which reaches an export by name and compares one answer.
program rspack benchmarks/napi/rspack.ts benchmarks/napi/rspack.mjs \
  "@rspack/binding" "@rspack/binding-linux-x64-gnu" || exit 1

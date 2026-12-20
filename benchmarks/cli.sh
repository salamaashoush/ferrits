#!/usr/bin/env bash
# Wall-clock for the same CLI program compiled, vs run under bun and node.
# Subtract the /usr/bin/true row: that is this shell's fork+exec overhead.
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/.."
# The node the benchmarks compare against is pinned in `mise.toml`, and a shell
# without mise activated would use whatever is on PATH instead. Resolving it
# here is what keeps a number comparable with the last one.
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
cargo build --release --quiet || exit 1
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
APP=${APP:-examples/cli/wc.ts}
./target/release/ferrits build --release "$APP" -o "$work/app" >/dev/null || exit 1
npx --no-install tsc --target es2022 --module esnext --outDir "$work/js" "$APP" 2>/dev/null
JS="$work/js/$(basename "$APP" .ts).js"

t() { local n=$1; shift
  local s e
  s=$(python3 -c 'import time;print(time.time())')
  for _ in $(seq "$n"); do "$@" >/dev/null 2>&1; done
  e=$(python3 -c 'import time;print(time.time())')
  python3 -c "print(f'{($e-$s)*1000/$n:7.1f} ms')"
}

for input in "$@"; do
  echo "== $input ($(stat -f%z "$input" 2>/dev/null || stat -c%s "$input") bytes)"
  printf "   exec baseline  "; t 15 /usr/bin/true
  printf "   ferrits         "; t 7 "$work/app" "$input"
  command -v bun >/dev/null && { printf "   bun            "; t 7 bun "$APP" "$input"; }
  [ -f "$JS" ] && { printf "   node           "; t 7 "$NODE" "$JS" "$input"; }
done

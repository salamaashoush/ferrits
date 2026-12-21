#!/usr/bin/env bash
# Wall-clock for the same CLI program compiled, vs run under bun and node.
# Subtract the /usr/bin/true row: that is this shell's fork+exec overhead.
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/.."
# The node and bun the benchmarks compare against are pinned in `mise.toml`, and
# a shell without mise activated would use whatever is on PATH instead. Resolving
# them here is what keeps a number comparable with the last one.
resolve_tool() {
  local name=$1
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which "$name" 2>/dev/null) && [ -x "$pinned" ] && {
      echo "$pinned"
      return 0
    }
  fi
  command -v "$name"
}
NODE=${NODE:-$(resolve_tool node || echo node)}
BUN=${BUN:-$(resolve_tool bun || true)}
FERRITS_BIN=${FERRITS_BIN:-$PWD/target/release/ferrits}
if [ -z "${FERRITS_SKIP_BUILD:-}" ] && [ ! -x "$FERRITS_BIN" ]; then
  cargo build --release --quiet || exit 1
fi
[ -x "$FERRITS_BIN" ] || { echo "missing ferrits binary: $FERRITS_BIN" >&2; exit 1; }
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
APP=${APP:-examples/cli/wc.ts}
"$FERRITS_BIN" build --release "$APP" -o "$work/app" >/dev/null || exit 1
if [ -n "$BUN" ] && [ -x "$BUN" ]; then
  "$BUN" build --compile --aot --trim "$APP" --outfile "$work/app_bun_aot" >/dev/null 2>&1 || true
  "$BUN" build --compile "$APP" --outfile "$work/app_bun_cmp" >/dev/null 2>&1 || true
fi
[ -x ./node_modules/.bin/tsc ] && ./node_modules/.bin/tsc --target es2022 --module esnext --outDir "$work/js" "$APP" >/dev/null 2>&1 || true
JS="$work/js/$(basename "$APP" .ts).js"

t() { local n=$1; shift
  local s e
  s=$(python3 -c 'import time;print(time.time())')
  for _ in $(seq "$n"); do "$@" >/dev/null 2>&1; done
  e=$(python3 -c 'import time;print(time.time())')
  python3 -c "print(f'{($e-$s)*1000/$n:7.1f} ms')"
}

for input in "$@"; do
  echo "== $input ($(stat -c%s "$input" 2>/dev/null || stat -f%z "$input") bytes)"
  printf "   %-20s" "exec baseline"; t 15 /usr/bin/true
  printf "   %-20s" "ferrits"; t 7 "$work/app" "$input"
  [ -x "$work/app_bun_aot" ] && { printf "   %-20s" "bun --aot --trim"; t 7 "$work/app_bun_aot" "$input"; }
  [ -x "$work/app_bun_cmp" ] && { printf "   %-20s" "bun --compile"; t 7 "$work/app_bun_cmp" "$input"; }
  [ -n "$BUN" ] && [ -x "$BUN" ] && { printf "   %-20s" "bun"; t 7 "$BUN" "$APP" "$input"; }
  if [ -f "$JS" ]; then
    printf "   %-20s" "node"; t 7 "$NODE" --no-warnings "$JS" "$input"
  else
    printf "   %-20s" "node"; t 7 "$NODE" --no-warnings "$APP" "$input"
  fi
done

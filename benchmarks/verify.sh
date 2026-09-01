#!/usr/bin/env bash
# Every benchmark must produce byte-identical output under tsllvm and node.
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
fail=0

# Reference engine: bun runs TypeScript directly; otherwise transpile for node.
if command -v bun >/dev/null; then
  ref() { bun "$1"; }
elif npx --no-install tsc --version >/dev/null 2>&1; then
  ref() { npx --no-install tsc --target es2022 --module esnext --outDir "$work" "$1" 2>/dev/null
          "$NODE" "$work/$(basename "$1" .ts).js"; }
else
  echo "need bun, or typescript installed, to produce reference output" >&2; exit 1
fi

for f in benchmarks/suite/*.ts; do
  b=$(basename "$f" .ts)
  if ! ./target/release/tsllvm --release --unchecked-index "$f" -o "$work/exe" >/dev/null 2>"$work/err"; then
    echo "FAIL  $b (compile): $(sed -n 1p "$work/err")"; fail=1; continue
  fi
  # Drop the first line: it is the timing, which differs by construction.
  if ! with_timeout "$work/exe" > "$work/raw" 2>&1; then
    [ $? -eq 124 ] && { echo "FAIL  $b: timed out after ${TIMEOUT_S}s"; fail=1; continue; }
  fi
  tail -n +2 "$work/raw" > "$work/mine"
  ref "$f" 2>&1 | tail -n +2 > "$work/theirs"
  if diff -q "$work/mine" "$work/theirs" >/dev/null; then echo "ok    $b"
  else echo "FAIL  $b"; diff "$work/mine" "$work/theirs" | head -4; fail=1; fi
done
[ $fail -eq 0 ] && echo "all outputs identical to the reference engine"
exit $fail

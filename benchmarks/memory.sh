#!/usr/bin/env bash
# Peak RSS and total bytes allocated, for every benchmark and CLI app, against
# bun and node.
#
# Two different numbers are reported and they answer different questions:
#
#   rss     peak resident set size of the whole process, which is the only
#           figure comparable across all three engines. It includes the
#           engine itself, so read the deltas between rows and not the
#           absolute values: node and bun carry a JIT and a heap before the
#           program starts, and ferrits carries a ~40 KB binary.
#
#   bytes   what the program asked the allocator for, cumulative, and
#           `live` at exit. Only ferrits reports these, via `--stats`.
#           `live` is the number this project is actually trying to move:
#           today it equals `bytes` exactly, because the bump allocator
#           never frees anything. A memory system that works drives `live`
#           at exit to approximately zero without moving `rss` up.
#
#   RUNS=3 ./benchmarks/memory.sh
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
T="./target/release/ferrits --release"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

# macOS reports max RSS in bytes, GNU time in kilobytes.
if /usr/bin/time -l /bin/echo >/dev/null 2>&1; then
  rss_of() { /usr/bin/time -l "$@" 2>&1 >/dev/null \
             | awk '/maximum resident set size/ {print $1; exit}'; }
elif /usr/bin/time -v /bin/echo >/dev/null 2>&1; then
  rss_of() { /usr/bin/time -v "$@" 2>&1 >/dev/null \
             | awk '/Maximum resident set size/ {print $NF * 1024; exit}'; }
else
  echo "need BSD or GNU /usr/bin/time to measure RSS" >&2; exit 1
fi

human() { python3 -c '
import sys
n = sys.argv[1]
if not n or not n.isdigit(): print("-"); raise SystemExit
n = int(n)
for u in ("B","K","M","G"):
    if n < 1024 or u == "G": print(f"{n:.0f}{u}" if u=="B" else f"{n:.1f}{u}"); break
    n /= 1024
' "${1:-}"; }

# `bytes` and `live` come from the stats line the runtime prints on exit.
stat_field() { sed -n 's/.*ferrits-stats .*'"$1"'=\([0-9]*\).*/\1/p' "$2" | tail -1; }

row() { printf "  %-14s %10s %12s %12s\n" "$1" "$2" "$3" "$4"; }

report() {           # report <label> <ts-exe> <ts-stats-exe> <src> <args...>
  local label=$1 exe=$2 sexe=$3 src=$4; shift 4
  echo "== $label"
  printf "  %-14s %10s %12s %12s\n" engine rss bytes live

  "$sexe" "$@" >/dev/null 2>"$work/st"
  row ferrits "$(human "$(rss_of "$exe" "$@")")" \
             "$(human "$(stat_field bytes "$work/st")")" \
             "$(human "$(stat_field live  "$work/st")")"

  command -v bun >/dev/null && \
    row bun "$(human "$(rss_of bun "$src" "$@")")" - -
  # node 22.18 and later strip types from a .ts file directly, so the
  # comparison needs no transpile step.
  row node "$(human "$(rss_of "$NODE" "$src" "$@")")" - -
  echo
}

# ---- the benchmark suite, compiled in --unchecked-index mode as run.sh does
for f in benchmarks/suite/*.ts; do
  b=$(basename "$f" .ts); [ "$b" = "01_startup" ] && continue
  $T --unchecked-index "$f"          -o "$work/e" >/dev/null 2>&1 || continue
  $T --unchecked-index --stats "$f"  -o "$work/s" >/dev/null 2>&1 || continue
  report "${b#*_}" "$work/e" "$work/s" "$f"
done

# ---- CLI apps, which is where a leak actually shows up
APP=${APP:-examples/cli/wc.ts}
if [ -f "$APP" ] && [ "$#" -gt 0 ]; then
  a=$(basename "$APP" .ts)
  $T "$APP"         -o "$work/e" >/dev/null 2>&1
  $T --stats "$APP" -o "$work/s" >/dev/null 2>&1
  for input in "$@"; do
    report "$a $(basename "$input")" "$work/e" "$work/s" "$APP" "$input"
  done
fi

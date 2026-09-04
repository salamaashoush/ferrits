#!/usr/bin/env bash
# A parallel map over a large array, against bun, node and Rust's rayon.
#
# `NEXT-CONCURRENCY.md` asks for exactly this and says a microbenchmark will not
# answer it: spawning a thread and passing a message are both fast enough here
# to measure nothing on their own, and what a parallel runtime is for is a real
# workload split eight ways.
#
# Every column runs the same kernel over the same eight million doubles, and
# every one of them prints the same checksum: `Math.sqrt` is correctly rounded
# everywhere, so a difference in the last line is a bug rather than a rounding
# choice. The array is a `SharedArrayBuffer` and nothing is copied.
#
# rayon is built on demand and skipped where cargo cannot reach the network.
#
#   RUNS=5 ./benchmarks/threads/run.sh
set -u
cd "$(dirname "$0")/../.."

node_bin() {
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which node 2>/dev/null) && [ -x "$pinned" ] && { echo "$pinned"; return 0; }
  fi
  command -v node
}
NODE=$(node_bin) || NODE=node
cargo build --release --quiet || exit 1
T="./target/release/tsllvm --release"
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

best() { python3 -c "import sys;v=[int(x) for x in sys.argv[1:] if x];print(min(v) if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
# The minimum rather than the median: three worktrees share this machine, and
# what another one's gate does to a run is add to it and never take away.
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; best "${r[@]}"; }
sumof() { "$@" 2>/dev/null | grep -oE '^check:.*' | head -1; }

# Rust and rayon, which is the floor this is measured against rather than a
# competitor: it is the same eight threads over the same bytes with no
# language in the way.
rayon_dir="$work/rayon"
build_rayon() {
  mkdir -p "$rayon_dir/src"
  cat > "$rayon_dir/Cargo.toml" <<'TOML'
[package]
name = "raymap"
version = "0.0.0"
edition = "2021"
[dependencies]
rayon = "1"
[profile.release]
opt-level = 3
lto = true
codegen-units = 1
TOML
  cat > "$rayon_dir/src/main.rs" <<'RS'
use rayon::prelude::*;
use std::time::Instant;

fn kernel(x: f64) -> f64 {
    let mut y = x;
    for _ in 0..24 {
        y = (y + 1.0).sqrt() * 1.5;
    }
    y
}

fn main() {
    const N: usize = 8_000_000;
    rayon::ThreadPoolBuilder::new().num_threads(8).build_global().unwrap();
    let mut data: Vec<f64> = (0..N).map(|i| i as f64).collect();
    let start = Instant::now();
    data.par_iter_mut().for_each(|x| *x = kernel(*x));
    let ms = start.elapsed().as_millis();
    let sum: f64 = data.iter().sum();
    println!("parallel_map_ms:{ms}");
    println!("check:{}", sum.round());
}
RS
  (cd "$rayon_dir" && cargo build --release --quiet) 2>/dev/null
}

# Every column is pinned to the same width, because a comparison between two
# runtimes on different numbers of threads is not one. rayon's builder takes
# eight and so does this; `TSLLVM_PAR_THREADS` is the same knob under this
# project's own name, and a machine with more cores than that answers faster
# than the table says.
W=${W:-8}
export TSLLVM_PAR_THREADS=$W
export RAYON_NUM_THREADS=$W

printf "%-14s %10s %10s %10s %10s\n" case tsllvm bun node rayon
for pair in "serial:benchmarks/threads/map_serial.ts" \
            "parallel:benchmarks/threads/map.ts" \
            "tsllvm:parallel:benchmarks/threads/map_par.ts"; do
  # The last field is the file and everything before it is the name, so that a
  # case called `tsllvm:parallel` can carry the colon its specifier has.
  name=${pair%:*}
  f=${pair##*:}
  $T "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-14s %10s\n" "$name" "COMPILE"; continue; }
  b="-"; n="-"; r="-"
  if [ "$name" != "tsllvm:parallel" ]; then
    command -v bun >/dev/null && b=$(runN bun "$f")
    command -v "$NODE" >/dev/null && n=$(runN "$NODE" --no-warnings "$f")
  fi
  # rayon is the floor and it is built once, for whichever parallel row comes
  # first. Only `map.ts` prints it, so the two parallel rows are not each
  # claiming the same measurement twice.
  if [ "$name" = parallel ] && [ ! -x "$rayon_dir/target/release/raymap" ]; then
    build_rayon
  fi
  [ "$name" = parallel ] && [ -x "$rayon_dir/target/release/raymap" ] \
    && r=$(runN "$rayon_dir/target/release/raymap")
  # The `tsllvm:parallel` row has no counterpart in an engine: what it replaces
  # there is the worker program the row above already measures.
  if [ "$name" = "tsllvm:parallel" ]; then b="-"; n="-"; fi
  printf "%-14s %10s %10s %10s %10s\n" "$name" "$(runN "$work/e")" "$b" "$n" "$r"
  # Every column has to agree on the answer, which is what makes the times
  # comparable at all. The `tsllvm:parallel` row is checked against the worker
  # program's checksum instead, node having no `parMap` to run.
  mine=$(sumof "$work/e")
  if [ "$name" = "tsllvm:parallel" ]; then
    ref=$(sumof "$NODE" --no-warnings benchmarks/threads/map.ts)
  else
    ref=$(sumof "$NODE" --no-warnings "$f")
  fi
  [ "$mine" = "$ref" ] || echo "  DIFFERS: $mine against node's $ref"
done

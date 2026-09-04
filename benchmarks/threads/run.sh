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

printf "%-14s %10s %10s %10s %10s\n" case tsllvm bun node rayon
for pair in "serial:benchmarks/threads/map_serial.ts" "parallel:benchmarks/threads/map.ts"; do
  name=${pair%%:*}
  f=${pair#*:}
  $T "$f" -o "$work/e" >/dev/null 2>&1 || { printf "%-14s %10s\n" "$name" "COMPILE"; continue; }
  b="-"; n="-"; r="-"
  command -v bun >/dev/null && b=$(runN bun "$f")
  command -v "$NODE" >/dev/null && n=$(runN "$NODE" --no-warnings "$f")
  if [ "$name" = parallel ] && [ ! -x "$rayon_dir/target/release/raymap" ]; then
    build_rayon
  fi
  [ "$name" = parallel ] && [ -x "$rayon_dir/target/release/raymap" ] \
    && r=$(runN "$rayon_dir/target/release/raymap")
  printf "%-14s %10s %10s %10s %10s\n" "$name" "$(runN "$work/e")" "$b" "$n" "$r"
  # Every engine has to agree on the answer, which is what makes the times
  # comparable at all.
  mine=$(sumof "$work/e")
  ref=$(sumof "$NODE" --no-warnings "$f")
  [ "$mine" = "$ref" ] || echo "  DIFFERS: $mine against node's $ref"
done

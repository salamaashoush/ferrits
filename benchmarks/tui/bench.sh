#!/usr/bin/env bash
# The frame cost table. Needs a quiet machine to mean anything, which is why
# this is not in `just ready`.
set -eu
cd "$(dirname "$0")/../.."
cargo build --release --quiet
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
./target/release/ferrits --release benchmarks/tui/bench.ts -o "$work/bench"
python3 benchmarks/tui/slope.py "$work/bench"

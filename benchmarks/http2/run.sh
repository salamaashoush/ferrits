#!/usr/bin/env bash
# Requests a second over HTTP/2, against bun and node.
#
# The library is the same in all three: `process.versions.nghttp2` reports
# 1.70.0 under node and `runtime/vendor/nghttp2` is 1.70.90, so this is not a
# comparison of HTTP/2 implementations. It is a comparison of what each engine
# costs around one, which is the same thing `benchmarks/server` measures one
# protocol version down.
#
# The load generator is this compiler's own client against every server, so
# whatever it costs, it costs the same three times. `benchmarks/server` builds
# a C client instead, because there it is the server that has to be made to run
# out first; here the client is one connection and the depth is what decides
# whether the server is multiplexing or answering one at a time.
#
#   ./benchmarks/http2/run.sh
#   RUNS=5 TOTAL=200000 ./benchmarks/http2/run.sh
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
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
T="./target/release/ferrits --release"
RUNS=${RUNS:-3}
TOTAL=${TOTAL:-200000}
PORT=${PORT:-8532}
work=$(mktemp -d); trap 'rm -rf "$work"; kill $(jobs -p) 2>/dev/null' EXIT

$T benchmarks/http2/load.ts -o "$work/load" >"$work/err" 2>&1 \
  || { echo "could not build the load generator"; sed -n 1,3p "$work/err"; exit 1; }
$T benchmarks/http2/hello.ferrits.ts -o "$work/srv" >"$work/err" 2>&1 \
  || { echo "could not build the server"; sed -n 1,3p "$work/err"; exit 1; }

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
field() { sed -n "s/^$1://p" "$2" | head -1; }

# One server, three depths, the best of $RUNS at each. The server is started
# fresh per engine so that nothing it accumulated is charged to the next one.
measure() { # <label> <start-cmd...>
  local label=$1; shift
  "$@" "$PORT" > "$work/srv.log" 2>&1 &
  local pid=$!
  # The port has to be listening before the first request, and a server that
  # died has to be said so rather than reported as zero.
  local ready=0
  for _ in $(seq 60); do
    sleep 0.1
    grep -q ready "$work/srv.log" && { ready=1; break; }
    kill -0 $pid 2>/dev/null || break
  done
  if [ $ready -eq 0 ]; then
    printf "%-10s %10s %10s %10s   %s\n" "$label" - - - "would not start"
    sed -n 1,2p "$work/srv.log"
    kill $pid 2>/dev/null; wait $pid 2>/dev/null
    return
  fi
  local out=()
  local check=""
  for d in 1 8 64; do
    local r=()
    for _ in $(seq "$RUNS"); do
      "$work/load" "$PORT" "$TOTAL" "$d" > "$work/l" 2>/dev/null || continue
      r+=("$(field rate "$work/l")")
      check=$(field check "$work/l")
    done
    out+=("$(med "${r[@]}")")
  done
  printf "%-10s %10s %10s %10s   %s\n" "$label" "${out[0]}" "${out[1]}" "${out[2]}" "check:$check"
  kill $pid 2>/dev/null; wait $pid 2>/dev/null
}

printf "%-10s %10s %10s %10s   %s\n" engine "depth 1" "depth 8" "depth 64" checksum
measure ferrits "$work/srv"
command -v bun >/dev/null && measure bun bun benchmarks/http2/hello.node.ts
command -v "$NODE" >/dev/null && measure node "$NODE" --no-warnings benchmarks/http2/hello.node.ts
echo
echo "requests a second, higher is better; median of $RUNS runs of $TOTAL requests"
echo "the checksum is the bytes read back, which every engine has to agree on"

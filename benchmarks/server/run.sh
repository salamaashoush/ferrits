#!/usr/bin/env bash
# Requests a second and the tail latency, against bun and node.
#
# This exists before the server it measures does, which is deliberate: a server
# written first and measured six weeks later is a server whose regressions
# nobody can date. `benchmarks/micro/run.sh` is the model, and the difference is
# that the number here cannot come from the program's own clock: a server does
# nothing on its own, so the measurement is a load generator on the outside.
#
#   ./benchmarks/server/run.sh              # 32 connections, 5 seconds
#   CONNS=64 DEPTH=1 SECS=10 ./benchmarks/server/run.sh
#
# One file per case per engine, because the three do not share a surface: node
# has `node:http`, bun has `Bun.serve`, and the one here is the Web-standard
# handler. Comparing each engine's own fastest path is the honest comparison;
# comparing all three through node's compatibility layer would measure bun's
# emulation of it rather than bun.
#
# The response body has to be identical across all of them, which is what makes
# the numbers about the server rather than about what it answered. That is this
# file's version of the checksum every micro benchmark prints.
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/../.."

# The pipelining client is built here rather than installed, because the
# obvious ones cannot saturate a server on one machine: `oha` at 64 connections
# burns 147% of a core keeping a server at 74% of one, and a hand-written C
# server, node and bun then all answer within 3% of each other. See the top of
# `load.c`.
LOAD=$(mktemp -d)/load
if ! cc -O2 -std=c11 benchmarks/server/load.c -o "$LOAD" 2>/dev/null; then
  echo "could not build benchmarks/server/load.c" >&2
  exit 1
fi
# `oha` is the second opinion and is optional: it is a real HTTP client, so it
# is what says the server is not merely fast at answering this one program.
HAVE_OHA=0
command -v oha >/dev/null && HAVE_OHA=1

# The node and bun the benchmarks compare against are pinned in `mise.toml`. A
# shell without mise activated would use whatever is on PATH, so which version
# this is would decide the number.
resolve_tool() {
  local name=$1
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which "$name" 2>/dev/null) && [ -x "$pinned" ] && { echo "$pinned"; return 0; }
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
T="$FERRITS_BIN --release"
CONNS=${CONNS:-32}
SECS=${SECS:-5}
# Sixteen is TechEmpower's plaintext depth and is what makes the server rather
# than the client the thing that runs out.
DEPTH=${DEPTH:-16}
THREADS=${THREADS:-4}
work=$(mktemp -d); trap 'rm -rf "$work"; pkill -P $$ 2>/dev/null' EXIT

# A number taken while something else is running is a number about that other
# thing. The docs record the load average beside every table for this reason.
LOADAVG=$(uptime | sed 's/.*load averages*: *//' | cut -d' ' -f1 | tr -d ',')

# Starts a server and answers the port it bound. Every server prints `port:N`
# on its first line once it is listening, which is what makes an ephemeral port
# usable: a fixed one collides with whatever else on the machine has it, and
# that failure looks like a slow server rather than a busy port.
start() { # <logfile> <command...>
  local log=$1; shift
  "$@" > "$log" 2>&1 &
  local pid=$!
  local n=0
  while [ $n -lt 100 ]; do
    local p
    p=$(sed -n 's/^port:\([0-9]*\).*/\1/p' "$log" | head -1)
    if [ -n "$p" ]; then echo "$pid $p"; return 0; fi
    kill -0 $pid 2>/dev/null || { echo "$pid"; return 1; }
    sleep 0.1
    n=$((n+1))
  done
  kill -9 $pid 2>/dev/null
  echo "$pid"
  return 1
}

# `requests_per_sec p99_ms`, with a short unmeasured run first so that neither
# a JIT still warming up nor a process still on an efficiency core is what the
# figure describes.
measure() { # <url>
  oha --no-tui --output-format quiet -c "$CONNS" -z 1s "$1" >/dev/null 2>&1
  oha --no-tui --output-format json -c "$CONNS" -z "${SECS}s" "$1" 2>/dev/null \
    | python3 -c '
import json, sys
d = json.load(sys.stdin)
m = d["metrics"]
print(f'"'"'{m["requests_per_sec"]:.0f} {m["latency_ms"]["p99"]:.3f} {m["success_rate"]:.3f}'"'"')
'
}

# The peak resident size, in kilobytes. `VmHWM` is the kernel's own high water
# mark and is exact; where there is no procfs, `ps` is sampled and so is a
# floor rather than a peak.
peak_rss() { # <pid>
  if [ -r "/proc/$1/status" ]; then
    sed -n 's/^VmHWM:[[:space:]]*\([0-9]*\).*/\1/p' "/proc/$1/status"
  else
    ps -o rss= -p "$1" 2>/dev/null | tr -d ' '
  fi
}

printf "%-8s %-12s %12s %12s %8s %8s %9s   %s\n" \
  case engine "req/s d=1" "req/s d=$DEPTH" "p50 us" "p99 us" "rss KiB" body
fail=0
for src in benchmarks/server/*.ferrits.ts; do
  [ -e "$src" ] || continue
  case=$(basename "$src" .ferrits.ts)
  # How many bytes of request body this case wants, declared in the file the
  # case is named after so that the client and the server cannot disagree about
  # whether there is one. Zero, and the request is the plaintext GET.
  LOADBODY=$(sed -n 's|^// load-body: *\([0-9]*\).*|\1|p' "$src" | head -1)
  LOADBODY=${LOADBODY:-0}
  expected=""
  for engine in ferrits bun-aot-trim bun node; do
    file="benchmarks/server/$case.$engine.ts"
    cmd=()
    case $engine in
      ferrits)
        file="$src"
        $T --unchecked-index "$file" -o "$work/$case" >"$work/cerr" 2>&1 \
          || { printf "%-8s %-12s %12s\n" "$case" "$engine" "COMPILE"; sed -n 1p "$work/cerr"; fail=1; continue; }
        cmd=("$work/$case") ;;
      bun-aot-trim)
        file="benchmarks/server/$case.bun.ts"
        [ -n "$BUN" ] && [ -x "$BUN" ] && [ -e "$file" ] || continue
        "$BUN" build --compile --aot --trim "$file" --outfile "$work/$case.bun-aot" >"$work/cerr" 2>&1 \
          || { printf "%-8s %-12s %12s\n" "$case" "$engine" "COMPILE"; sed -n 1p "$work/cerr"; continue; }
        cmd=("$work/$case.bun-aot") ;;
      bun) [ -n "$BUN" ] && [ -x "$BUN" ] || continue; [ -e "$file" ] || continue; cmd=("$BUN" "$file") ;;
      node) [ -x "$NODE" ] || command -v "$NODE" >/dev/null || continue
            [ -e "$file" ] || continue; cmd=("$NODE" --no-warnings "$file") ;;
    esac
    read -r pid port <<<"$(start "$work/log" "${cmd[@]}")"
    if [ -z "${port:-}" ]; then
      printf "%-8s %-12s %12s\n" "$case" "$engine" "NO PORT"; sed -n 1,3p "$work/log"; fail=1; continue
    fi
    url="http://127.0.0.1:$port/"
    body=$(curl -s --max-time 5 "$url")
    # One request at a time, which is the realistic shape and which on one
    # machine says more about the loopback than about the server, and then the
    # pipelined one, which is what separates them.
    # `load.c` answers one line of `key:value` pairs, so each column is read
    # out of it by name rather than by position.
    flat=$("$LOAD" 127.0.0.1 "$port" "$CONNS" 1 "$SECS" "$THREADS" "$LOADBODY" 2>/dev/null)
    deep=$("$LOAD" 127.0.0.1 "$port" "$CONNS" "$DEPTH" "$SECS" "$THREADS" "$LOADBODY" 2>/dev/null)
    field() { printf '%s\n' "$2" | tr ' ' '\n' | sed -n "s/^$1://p"; }
    rss=$(peak_rss "$pid")
    lat50=$(field p50 "$flat"); lat99=$(field p99 "$flat")
    flat=$(field rps "$flat"); deep=$(field rps "$deep")
    rate="1.000"
    if [ $HAVE_OHA -eq 1 ]; then
      read -r _ _ rate <<<"$(measure "$url")"
    fi
    kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null
    # The body every engine has to agree on, and the first one to run is what
    # the rest are held against.
    if [ -z "$expected" ]; then expected=$body; check=ok
    elif [ "$body" = "$expected" ]; then check=ok
    else check="DIFFERS"; fail=1
    fi
    # Anything short of every request succeeding makes the rate meaningless.
    [ "${rate:-0}" = "1.000" ] || { check="$check (success $rate)"; fail=1; }
    printf "%-8s %-12s %12s %12s %8s %8s %9s   %s\n" "$case" "$engine" "${flat:--}" "${deep:--}" \
      "${lat50:--}" "${lat99:--}" "${rss:--}" "$check"
  done
done
echo
echo "$CONNS connections, ${SECS}s, $THREADS client threads, load average $LOADAVG at the start"
echo "the latency columns are microseconds at d=1 and rss is the server's peak resident size"
echo "d=1 is one request at a time and d=$DEPTH pipelines that many; the first is"
echo "bounded by the loopback here and the second by the server, which is the point"
echo "a figure taken above a load average of about three is about the machine"
exit $fail

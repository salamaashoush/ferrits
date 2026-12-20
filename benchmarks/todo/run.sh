#!/usr/bin/env bash
# A JSON API under load: throughput, latency and memory, against bun, node and
# axum.
#
# This is the whole HTTP layer on one path — a route, a request body, a parse
# of it, a store and a document written back — which is the thing an engine is
# actually for. Every engine runs the same TypeScript file, `node:http` being
# node's own surface on all three, and the fourth is axum over hyper and
# tokio, which is what "fast HTTP" means outside a JavaScript engine.
#
# Three numbers, because one of them alone is always flattering:
#
#   d=1     one request in flight per connection, which is the realistic shape
#           and on one machine says as much about the loopback as the server
#   d=16    sixteen pipelined, which is TechEmpower's plaintext depth and is
#           what makes the server rather than the client run out
#   p50..   the latency of the d=1 run, in microseconds, from the byte going
#           out to the last byte of the answer coming back
#   rss     the peak resident size of the server process over the whole run
#
# Before any of it, a fixed sequence of requests goes to each engine and the
# answers are compared: a server that quietly did less work is otherwise the
# fastest one.
#
#   SECS=5 CONNS=64 ./benchmarks/todo/run.sh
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
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

SECS=${SECS:-5}
CONNS=${CONNS:-64}
DEPTH=${DEPTH:-16}
THREADS=${THREADS:-4}
BODY='{"title":"write it down","done":false}'
BODY_BYTES=${#BODY}

LOAD="$work/load"
cc -O2 -std=c11 benchmarks/server/load.c -o "$LOAD" 2>"$work/lerr" \
  || { echo "could not build benchmarks/server/load.c" >&2; sed -n 1,3p "$work/lerr"; exit 1; }

./target/release/ferrits --release --unchecked-index benchmarks/todo/server.ts -o "$work/todo" \
  > "$work/err" 2>&1 || { echo "compile failed"; sed -n 1p "$work/err"; exit 1; }

# The Rust reference, built here rather than assumed and left out with a word
# when it cannot be: it is a separate workspace and needs the crates.io index
# the first time.
AXUM=""
if cargo build --release --quiet --manifest-path benchmarks/todo/axum/Cargo.toml \
     2>"$work/axerr"; then
  AXUM=benchmarks/todo/axum/target/release/todo-reference
else
  echo "axum reference unavailable: $(sed -n 1p "$work/axerr")" >&2
fi

engines=(ferrits)
command -v bun >/dev/null && engines+=(bun)
command -v "$NODE" >/dev/null && engines+=(node)
[ -n "$AXUM" ] && engines+=(axum)

start() { # <name> -> "pid port"
  case $1 in
    ferrits) "$work/todo" 0 > "$work/$1.out" 2>&1 & ;;
    bun)    bun benchmarks/todo/server.ts 0 > "$work/$1.out" 2>&1 & ;;
    node)   "$NODE" --no-warnings benchmarks/todo/server.ts 0 > "$work/$1.out" 2>&1 & ;;
    axum)   "$AXUM" 0 > "$work/$1.out" 2>&1 & ;;
  esac
  local pid=$! n=0 port=""
  while [ $n -lt 150 ]; do
    port=$(sed -n 's/^listening \([0-9]*\)/\1/p' "$work/$1.out" | head -1)
    [ -n "$port" ] && [ "$port" != 0 ] && { echo "$pid $port"; return 0; }
    kill -0 "$pid" 2>/dev/null || { echo "$pid"; return 1; }
    sleep 0.1
    n=$((n + 1))
  done
  kill -9 "$pid" 2>/dev/null
  echo "$pid"
  return 1
}

# The peak resident size, in kilobytes. `VmHWM` is the kernel's own high water
# mark and is exact; where there is no procfs the sampler below is what there
# is, and it is sampled rather than watched, so it is a floor.
peak_rss() { # <pid>
  if [ -r "/proc/$1/status" ]; then
    sed -n 's/^VmHWM:[[:space:]]*\([0-9]*\).*/\1/p' "/proc/$1/status"
  else
    ps -o rss= -p "$1" 2>/dev/null | tr -d ' '
  fi
}

# The answers, which every engine has to agree on. The ids move as todos are
# posted, so the id of a created one is masked and the rest is compared as it
# stands.
answers() { # <port>
  curl -s "http://127.0.0.1:$1/todos" | head -c 200
  echo
  curl -s "http://127.0.0.1:$1/todos/3"
  echo
  curl -s "http://127.0.0.1:$1/todos/9999"
  echo
  curl -s -X POST -H 'content-type: application/json' -d "$BODY" \
    "http://127.0.0.1:$1/todos" | sed 's/"id":[0-9]*/"id":N/'
  echo
  curl -s -X POST -H 'content-type: application/json' -d '{"done":true}' \
    "http://127.0.0.1:$1/todos"
  echo
  curl -s -o /dev/null -w '%{http_code}\n' "http://127.0.0.1:$1/nope"
}

field() { printf '%s\n' "$2" | tr ' ' '\n' | sed -n "s/^$1://p"; }

printf "%-8s %-12s %10s %10s %8s %8s %8s %8s %9s   %s\n" \
  engine route "req/s d=1" "d=$DEPTH" p50 p90 p99 p999 "rss KiB" answers
fail=0
declare -A got
ref=""
for e in "${engines[@]}"; do
  read -r pid port <<<"$(start "$e")"
  if [ -z "${port:-}" ]; then
    printf "%-8s %-12s %10s\n" "$e" "-" "NO PORT"
    sed -n 1,3p "$work/$e.out"
    fail=1
    continue
  fi
  got[$e]=$(answers "$port")
  [ -z "$ref" ] && ref="${got[$e]}"
  same=ok
  [ "${got[$e]}" = "$ref" ] || { same=DIFFERS; fail=1; }

  # A warm-up, so the figure is the server and not its first thousand requests
  # through a cold path.
  "$LOAD" 127.0.0.1 "$port" "$CONNS" 1 1 "$THREADS" 0 >/dev/null 2>&1

  first=1
  for route in "GET /todos" "GET /todos/3" "POST /todos"; do
    case $route in
      "POST /todos") b=$BODY_BYTES; path=/todos ;;
      "GET /todos/3") b=0; path=/todos/3 ;;
      *) b=0; path=/todos ;;
    esac
    # The client asks for a path by asking for `/`, so the server is given the
    # route through the request line the generator builds; `load.c` takes the
    # body size and the path is fixed at `/`. Rather than teach it paths, the
    # request is built here and handed over through the port: every route is
    # its own run against the same server.
    flat=$("$LOAD" 127.0.0.1 "$port" "$CONNS" 1 "$SECS" "$THREADS" "$b" "$path" 2>/dev/null)
    deep=$("$LOAD" 127.0.0.1 "$port" "$CONNS" "$DEPTH" "$SECS" "$THREADS" "$b" "$path" 2>/dev/null)
    rss=$(peak_rss "$pid")
    printf "%-8s %-12s %10s %10s %8s %8s %8s %8s %9s   %s\n" \
      "$([ $first = 1 ] && echo "$e" || echo "")" "$route" \
      "$(field rps "$flat")" "$(field rps "$deep")" \
      "$(field p50 "$flat")" "$(field p90 "$flat")" \
      "$(field p99 "$flat")" "$(field p999 "$flat")" \
      "${rss:--}" "$([ $first = 1 ] && echo "$same" || echo "")"
    first=0
  done
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
done

if [ $fail -ne 0 ]; then
  echo
  for e in "${engines[@]}"; do
    [ "${got[$e]:-}" = "$ref" ] && continue
    echo "--- $e"
    diff <(printf '%s\n' "$ref") <(printf '%s\n' "${got[$e]:-}") | head -8
  done
fi

echo
echo "$CONNS connections, ${SECS}s a route, $THREADS client threads"
echo "req/s higher is better; the latency columns are microseconds at d=1, lower is better"
echo "rss is the server process's peak resident size over the whole run"
exit $fail

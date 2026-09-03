#!/usr/bin/env bash
# Differential test. Every example and benchmark must produce byte-identical
# stdout under tsllvm and under a real JS engine, in both representation modes.
# Every program here is built `--release`, which is `-O3` with cross-module
# inlining and is what ships. The default is `-O1` without either, because a
# development loop wants the build to be five times faster; a gate that ran
# there would leave the configuration users get unexercised, and the refcount
# dup and drop that LTO inlines is exactly the code `rc-test.sh` is about.
set -u
cd "$(dirname "$0")"
# `stdin_of`, which every gate that runs a program shares.
. ./stdin.sh
cargo build --release --quiet || exit 1
BIN="./target/release/tsllvm --release"
# The subcommands take no build flags and are matched at the first argument, so
# they are the bare binary.
TSLLVM=./target/release/tsllvm
# The node the gate compares against is pinned in `mise.toml`. A shell without
# mise activated would use whatever is on PATH instead, so which node this is
# would depend on where it was run from, and the gate would pass or fail by
# that. Resolving it here is what makes a terminal and CI agree.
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

# How this node runs a TypeScript file, which is not one answer.
#
# Before 23 it needed `--experimental-transform-types`. From 23 it strips types
# by default, and 26 removed the flag altogether, so asking for it there is an
# error rather than a no-op. Stripping is not transforming: an `enum` needs
# code generated for it and a stripping-only node refuses the file outright, so
# which of the two this is has to be known as well.
#
# The shape this replaces asked for the flag and dropped node from the engine
# list when the ask failed, so a newer node meant the whole suite quietly ran
# against bun alone and still said "all identical".

NODE_TS=""
NODE_ENUMS=0
probe_node() {
  [ -x "$NODE" ] || command -v "$NODE" >/dev/null || return 1
  if "$NODE" --experimental-transform-types -e '' >/dev/null 2>&1; then
    NODE_TS="--experimental-transform-types"
    NODE_ENUMS=1
    return 0
  fi
  local dir probe
  dir=$(mktemp -d)
  probe="$dir/probe.ts"
  printf 'const x: number = 1;\nif (x !== 1) process.exit(1);\n' > "$probe"
  if ! "$NODE" "$probe" >/dev/null 2>&1; then
    rm -rf "$dir"
    echo "node is on PATH and cannot run a TypeScript file at all" >&2
    return 1
  fi
  printf 'enum E { a }\nif (E.a !== 0) process.exit(1);\n' > "$probe"
  "$NODE" "$probe" >/dev/null 2>&1 && NODE_ENUMS=1
  rm -rf "$dir"
  return 0
}

if [ -z "${ENGINE:-}" ]; then
  probe_node || exit 1
  # `--experimental-ffi` unconditionally, and not only for the programs that
  # use it. It is what `node:ffi` needs there, `--no-warnings` is what takes
  # off the ExperimentalWarning it prints, and passing it always is what keeps
  # `isBuiltin("node:ffi")` one answer across every program rather than one
  # that depends on which flags this file happened to pass.
  ENGINE="$NODE --no-warnings --experimental-ffi $NODE_TS"
fi
OPT=$(command -v opt || echo /opt/homebrew/opt/llvm/bin/opt)

# Runs a command with a wall-clock limit; a hang is a failure, not a hang.
TIMEOUT_S=${TIMEOUT_S:-60}
with_timeout() {
  # `<&0` and not nothing: bash redirects an asynchronous command's standard
  # input from /dev/null unless there is an explicit redirection, so a program
  # the caller fed a file read an empty stream instead. Naming fd 0 is the
  # redirection, and it is the one the caller already set up.
  "$@" <&0 &
  local p=$!
  local n=0
  # A twentieth of a second, not a whole one. This polled at one second, so
  # every program that finished promptly still cost most of a second of
  # waiting, and with sixty of them that was the bulk of the run rather than
  # the work.
  while kill -0 $p 2>/dev/null; do
    sleep 0.05
    n=$((n+1))
    if [ $n -ge $((TIMEOUT_S * 20)) ]; then
      kill -9 $p 2>/dev/null
      wait $p 2>/dev/null
      return 124
    fi
  done
  wait $p
}
tmp=$(mktemp -d)
fail=0

# The runtime's C surface and the table the emitter writes `declare` lines from
# describe the same ABI, and neither reads the other. So do the struct layouts.
# A disagreement is IR that verifies and then miscompiles, so this runs first.
if ! $TSLLVM abi-check; then fail=1; fi

# Every comparison is independent of every other, so they run at once rather
# than in turn. Each writes its own line to a file under `$tmp/res` and the
# lines are printed in name order at the end, so what this says does not depend
# on which finished first.
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 4)}
mkdir -p "$tmp/res"
seq_n=0

# Wait until fewer than `$JOBS` are running.
throttle() { while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done; }

check_body() { # <slot> <file> <mode-args...>
  local slot=$1; shift
  local f=$1; shift
  local d="$tmp/w$slot"
  local res="$tmp/res/$slot"
  mkdir -p "$d"
  if ! $BIN "$@" "$f" -o "$d/exe" 2>"$d/err"; then
    { echo "FAIL  $f $* (compile)"; head -3 "$d/err"; } > "$res"; return
  fi
  local input
  input=$(stdin_of "$f" "$d")
  if ! with_timeout "$d/exe" > "$d/native" 2>&1 < "$input"; then
    [ $? -eq 124 ] && { echo "FAIL  $f $* (timed out after ${TIMEOUT_S}s)" > "$res"; return; }
  fi
  with_timeout $ENGINE "$f" > "$d/js" 2>&1 < "$input"
  if diff -q "$d/native" "$d/js" >/dev/null; then
    echo "ok    $f $*" > "$res"
  else
    { echo "FAIL  $f $*"; diff "$d/native" "$d/js" | head -6; } > "$res"
  fi
}

# `check` keeps its name and its call sites; what changed is that it starts the
# work rather than waiting for it.
check() {
  seq_n=$((seq_n+1))
  local slot
  slot=$(printf "%04d" $seq_n)
  throttle
  check_body "$slot" "$@" &
}

# Everything started above, collected in the order it was started.
drain() {
  wait
  local r
  for r in "$tmp/res"/*; do
    [ -f "$r" ] || continue
    cat "$r"
    grep -q '^FAIL' "$r" && fail=1
  done
  rm -f "$tmp/res"/*
  seq_n=0
}

for f in examples/*.ts; do
  check "$f"
  check "$f" --strict-f64
done
drain

# A program of more than one file, entered through its main. The other files
# are reached by resolving its imports, not by naming them here.
for f in examples/modules/*/main.ts; do
  [ -e "$f" ] || continue
  check "$f"
  check "$f" --strict-f64
done
drain

# Programs that print a timing on the first line: everything after it must
# still match, but the timing itself differs by construction (that is the
# point of the fixture).
for f in examples/timing/*.ts; do
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  "$tmp/exe" 2>&1 | tail -n +2 > "$tmp/native"
  with_timeout $ENGINE "$f" 2>&1 | tail -n +2 > "$tmp/js"
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then echo "ok    $f (result, timing ignored)"
  else echo "FAIL  $f"; diff "$tmp/native" "$tmp/js" | head -4; fail=1; fi
done

# `--stats` prints what the program still holds at exit. A leak shows up as a
# `live=` that grows with the turn count and moves no answer at all, so each of
# these runs at two sizes and the two have to agree. Every one of these files
# was written after a leak it now pins, and the four in `rejection_and_all.ts`
# were found exactly this way.
# Each program is run twice, at five hundred turns and a thousand, and the two
# live counts must agree. That is the slowest section of this file by a wide
# margin, and no program in it depends on any other, so they run at once.
leak_one() {
  local f=$1
  local d="$tmp/lk$(echo "$f" | tr "/." "__")"
  local res="$tmp/res/l$(echo "$f" | tr "/." "__")"
  mkdir -p "$d"
  if ! $BIN --stats "$f" -o "$d/exe" 2>"$d/err"; then
    { echo "FAIL  $f (compile)"; head -3 "$d/err"; } > "$res"; return
  fi
  # Anywhere in the output rather than on its first line. What can get above it
  # is the program saying why it stopped early, and a machine that has been
  # benchmarking says `connect EADDRNOTAVAIL` here: fifteen hundred short-lived
  # connections to one port is what running a socket example at five hundred
  # turns and then at a thousand costs, and the loopback tuples take half a
  # minute each to come back. Reading only the first line reported that as
  # missing statistics, which is what sent this looking for a leak that was not
  # there.
  "$d/exe" 500 2>"$d/leak" >/dev/null
  local small large
  small=$(sed -n 's/.*live=\([0-9]*\).*/\1/p' "$d/leak" | head -1)
  "$d/exe" 1000 2>"$d/leak2" >/dev/null
  large=$(sed -n 's/.*live=\([0-9]*\).*/\1/p' "$d/leak2" | head -1)
  if [ -z "$small" ] || [ -z "$large" ]; then
    echo "FAIL  $f (--stats printed no live=): $(sed -n 1p "$d/leak"; sed -n 1p "$d/leak2")" > "$res"
  elif [ "$small" != "$large" ]; then
    echo "FAIL  $f: live=$small at 500 turns and $large at 1000, so it leaks" > "$res"
  else
    echo "ok    $f (live=$small, flat in the turn count)" > "$res"
  fi
}

for f in examples/leaks/*.ts; do
  [ -e "$f" ] || continue
  throttle
  leak_one "$f" &
done
wait
for r in "$tmp/res"/l*; do
  [ -f "$r" ] || continue
  cat "$r"
  grep -q '^FAIL' "$r" && fail=1
done
rm -f "$tmp/res"/l*

# What a program has printed has to be on the other side before it exits.
#
# libc block-buffers anything that is not a terminal, so a server that wrote its
# port and then served for an hour showed nothing for that hour: the line sat in
# a buffer nothing was going to flush. Every other program here exits promptly,
# and exiting flushes, so no other check in this file can see it. This one reads
# the output of a program that is still running and then kills it.
cat > "$tmp/still_running.ts" <<'TS'
import { listen } from "node:net/promises";
console.log("first");
console.log("second");
const l = await listen(0);
await l.accept();
TS
if ! $BIN "$tmp/still_running.ts" -o "$tmp/running" 2>"$tmp/err"; then
  echo "FAIL  a running program's output (compile)"; head -3 "$tmp/err"; fail=1
else
  "$tmp/running" > "$tmp/running.out" 2>&1 &
  rp=$!
  # Long enough that a flushed line has certainly arrived and short enough that
  # a wedged one has not turned into a slow suite.
  sleep 2
  if ! kill -0 $rp 2>/dev/null; then
    echo "FAIL  a running program's output: it exited, so this proves nothing"; fail=1
  elif [ "$(cat "$tmp/running.out")" = "first
second" ]; then
    echo "ok    a running program's output is readable before it exits"
  else
    echo "FAIL  a running program's output: read [$(tr '\n' '|' < "$tmp/running.out")], wanted both lines"
    fail=1
  fi
  kill -9 $rp 2>/dev/null
  wait $rp 2>/dev/null
fi

# Constructs JavaScript does not have, so no engine can run the file at all.
# Each one is paired with a `.reference.ts` next to it: the same program in
# plain TypeScript, with by hand whatever the construct does for free. tsllvm
# runs the extension, the engines run the reference, and the two have to agree.
# That keeps the semantics pinned against a real engine rather than against a
# golden file this repository wrote for itself.
for f in examples/extensions/*.ts; do
  [ -e "$f" ] || continue
  case "$f" in *.reference.ts) continue;; esac
  ref="${f%.ts}.reference.ts"
  if [ ! -e "$ref" ]; then
    echo "FAIL  $f has no $ref to check it against"; fail=1; continue
  fi
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  with_timeout "$tmp/exe" > "$tmp/native" 2>&1; mine=$?
  if [ $mine -eq 124 ]; then
    echo "FAIL  $f (timed out after ${TIMEOUT_S}s)"; fail=1; continue
  fi
  with_timeout $ENGINE "$ref" > "$tmp/js" 2>&1; theirs=$?
  # The exit status as well as the output: a deadlocked scope is a program
  # whose whole observable is the status, and its reference is a plain
  # unsettled `await`, which node exits 13 on.
  if [ $mine -ne $theirs ]; then
    echo "FAIL  $f (exit $mine, the engine exits $theirs on $ref)"; fail=1; continue
  fi
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "ok    $f (exit $mine and output, vs $(basename "$ref") under the engine)"
  else
    echo "FAIL  $f vs $ref"; diff "$tmp/native" "$tmp/js" | head -6; fail=1
  fi
done

# A `.wasm` module, compiled rather than interpreted.
#
# node runs the same program: its ESM integration reaches a module through an
# `import` exactly as this does, so most of these are compared against it
# directly. A module with WASI imports is the exception, node having no way to
# hand an import object through that path, and its half is the
# `main.reference.ts` beside it.
for f in examples/wasm/*/main.ts; do
  [ -e "$f" ] || continue
  ref="${f%.ts}.reference.ts"
  [ -e "$ref" ] || ref="$f"
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  with_timeout "$tmp/exe" > "$tmp/native" 2>&1; mine=$?
  if [ $mine -eq 124 ]; then
    echo "FAIL  $f (timed out after ${TIMEOUT_S}s)"; fail=1; continue
  fi
  with_timeout $ENGINE "$ref" > "$tmp/js" 2>&1; theirs=$?
  if [ $mine -ne $theirs ]; then
    echo "FAIL  $f (exit $mine, the engine exits $theirs on $ref)"; fail=1; continue
  fi
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    if [ "$ref" = "$f" ]; then
      echo "ok    $f (vs the engine)"
    else
      echo "ok    $f (vs $(basename "$ref") under the engine)"
    fi
  else
    echo "FAIL  $f vs $ref"; diff "$tmp/native" "$tmp/js" | head -6; fail=1
  fi
done

# Programs whose observable is the exit status, the output being empty: an
# `await` that nothing can ever settle. The failure these catch is a spin, so a
# timeout here is the bug rather than a slow machine. bun hangs on the same
# programs, which is why they are checked against node alone and do not live
# under examples/conformance.
for f in examples/exit_status/*.ts; do
  [ -e "$f" ] || continue
  if ! $BIN "$f" -o "$tmp/exe" 2>"$tmp/err"; then
    echo "FAIL  $f (compile)"; head -3 "$tmp/err"; fail=1; continue
  fi
  with_timeout "$tmp/exe" > "$tmp/native" 2>&1; mine=$?
  with_timeout $ENGINE "$f" > "$tmp/js" 2>&1; theirs=$?
  if [ $mine -eq 124 ]; then
    echo "FAIL  $f (timed out: nothing can settle it and it never exited)"; fail=1
    continue
  fi
  if [ $mine -ne $theirs ]; then
    echo "FAIL  $f (exit $mine, node exits $theirs)"; fail=1; continue
  fi
  # Node's report carries a source excerpt and a stack this compiler does not
  # build. A file that says so is checked on exit status and on having printed
  # something; the text itself is not node's and does not pretend to be.
  if grep -q '^// output-diverges:' "$f"; then
    if [ -s "$tmp/native" ]; then
      echo "ok    $f (exit $mine as node, output diverges as documented)"
    else
      echo "FAIL  $f (exit $mine as node, but printed nothing)"; fail=1
    fi
  elif ! diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "FAIL  $f"; diff "$tmp/native" "$tmp/js" | head -4; fail=1
  else
    echo "ok    $f (exit $mine, as node)"
  fi
done

# Programs that are *expected* to differ, each with the reason written at the
# top of the file. Most are integer representation selection above 2^53, where
# an i64 is exact and an f64 is not, and those must still reproduce the JS
# answer under --strict-f64. One is the dense array payload, which no flag
# reconciles; it says so on its first line.
for f in examples/divergent/*.ts; do
  $BIN "$f" -o "$tmp/exe" 2>/dev/null && "$tmp/exe" > "$tmp/native" 2>&1
  with_timeout $ENGINE "$f" > "$tmp/js" 2>&1
  if diff -q "$tmp/native" "$tmp/js" >/dev/null; then
    echo "FAIL  $f (expected to diverge in default mode, but matched)"; fail=1
  else
    echo "ok    $f (diverges as documented)"
  fi
  if head -1 "$f" | grep -q '^// irreconcilable'; then
    continue
  fi
  check "$f" --strict-f64
done
drain

# `--fast-math` may reorder floating point, so only integer-exact programs are
# checked for identical output there.
for f in examples/control.ts examples/hello.ts; do
  check "$f" --fast-math
done
drain

# The IR must survive the LLVM verifier at every optimisation level.
if [ -x "$OPT" ]; then
  # Three `opt` runs an example, and neither the examples nor the levels depend
  # on each other. In turn this was three quarters of what was left of the run.
  verify_one() {
    local f=$1
    local d="$tmp/v$(echo "$f" | tr "/." "__")"
    local res="$tmp/res/v$(echo "$f" | tr "/." "__")"
    mkdir -p "$d"
    if ! $BIN "$f" --emit-llvm > "$d/m.ll" 2>/dev/null; then
      echo "FAIL  $f (emit)" > "$res"; return
    fi
    local o
    for o in -O0 -O2 -O3; do
      "$OPT" $o -S "$d/m.ll" -o /dev/null 2>"$d/err" || {
        { echo "FAIL  $f (llvm verifier $o)"; head -3 "$d/err"; } > "$res"; return; }
    done
    echo ok > "$res"
  }
  for f in examples/*.ts examples/modules/*/main.ts; do
    throttle
    verify_one "$f" &
  done
  wait
  for r in "$tmp/res"/v*; do
    [ -f "$r" ] || continue
    [ "$(cat "$r")" = ok ] || { cat "$r"; fail=1; }
  done
else
  echo "note: llvm 'opt' not found, skipping verifier pass"
fi

[ $fail -eq 0 ] && echo "all green"
rm -rf "$tmp"
exit $fail

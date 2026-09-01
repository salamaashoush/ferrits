#!/usr/bin/env bash
# Every program, compiled twice: once ordinarily and once with `--rc-check`,
# which poisons a block before it returns to the free list and traps on a count
# that has gone wrong.
#
# The two must agree and neither may trap. Emitting dup and drop from the
# compiler is the part most likely to be wrong, and without this a mistake is a
# plausible answer several seconds later rather than an abort at the mistake.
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
T="./target/release/tsllvm --release"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mkdir -p "$work/res"

# Every program is independent of every other, so they are checked at once
# rather than in turn. Each writes its own line to a file and the lines are
# printed in name order at the end, so what this says does not depend on which
# finished first. Without this the script was one core's work on a machine with
# many, and it is the slowest thing in `just ready`.
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 4)}

# Both the compiler and the program it produces can hang, and a silent hang
# gives nothing to go on.
TIMEOUT_S=${TIMEOUT_S:-30}
run() {
  local out=$1; shift
  # `<&0` and not nothing: bash redirects an asynchronous command's standard
  # input from /dev/null unless there is an explicit redirection, so a program
  # the caller fed a file read an empty stream instead.
  "$@" > "$out" 2>&1 <&0 &
  local pid=$! n=0
  # A twentieth of a second, not a whole one: a program that finishes promptly
  # should not still cost most of a second of waiting.
  while kill -0 $pid 2>/dev/null; do
    sleep 0.05
    n=$((n+1))
    if [ $n -ge $((TIMEOUT_S * 20)) ]; then kill -9 $pid 2>/dev/null; wait $pid 2>/dev/null; return 124; fi
  done
  wait $pid
}

check_one() {
  local f=$1
  local work="$work_root/$(echo "$f" | tr "/." "__")"
  mkdir -p "$work"
  local res="$work_root/res/$(echo "$f" | tr "/." "__")"
  # A file this compiler declines on purpose, which is what an extension's
  # reference is once the construct it stands in for is a syscall. There is
  # nothing of ours in it to count; `conformance.sh` runs it under the engines.
  if grep -q '^// engines-only:' "$f"; then return 0; fi
  b=$(basename "$f" .ts)
  # Every multi-file program is entered through a `main.ts`, so the directory
  # is what names it.
  case "$f" in examples/modules/*) b="modules/$(basename "$(dirname "$f")")" ;; esac
  # The vendored benchmarks are written for TypeScript's default index typing;
  # everything under examples/ is written for noUncheckedIndexedAccess.
  case "$f" in benchmarks/suite/*) IDX=--unchecked-index ;; *) IDX= ;; esac
  # An app that needs arguments is exercised by benchmarks/cli.sh instead.
  case "$f" in examples/cli/*) ARG=$0 ;; *) ARG= ;; esac
  # The leak programs default to tens of thousands of turns because that is
  # what makes a leak visible in `--stats`. A counting mistake shows on the
  # first turn, so this runs them short.
  case "$f" in examples/leaks/*) ARG=200 ;; esac

  if ! $T $IDX "$f" -o "$work/plain" 2>"$work/err"; then
    echo "FAIL  $b: $(sed -n 1p "$work/err")" > "$res"; return 1
  fi
  if ! $T $IDX --rc-check "$f" -o "$work/checked" 2>"$work/err"; then
    echo "FAIL  $b (--rc-check): $(sed -n 1p "$work/err")" > "$res"; return 1
  fi

  # A program that reads its standard input says what to feed it at the top of
  # the file; `stdin.sh` is what reads that, for every gate that runs one.
  local input
  input=$(stdin_of "$f" "$work")
  run "$work/a0" "$work/plain" $ARG < "$input"; ma=$?
  run "$work/b0" "$work/checked" $ARG < "$input"; mb=$?
  if [ $ma -eq 124 ] || [ $mb -eq 124 ]; then
    echo "FAIL  $b: timed out after ${TIMEOUT_S}s" > "$res"; return 1
  fi
  # A crash in both builds agrees with itself, so the comparison alone would
  # pass it. Anything above 128 is a signal.
  if [ $ma -ge 128 ] || [ $mb -ge 128 ]; then
    echo "FAIL  $b: died with signal $((ma > mb ? ma : mb)) - 128" > "$res"; return 1
  fi
  # A benchmark prints its own elapsed milliseconds on the first line, which
  # differs between any two runs. verify.sh drops it for the same reason.
  case "$f" in
    benchmarks/suite/*|examples/timing/*)
      tail -n +2 "$work/a0" > "$work/a"; tail -n +2 "$work/b0" > "$work/b" ;;
    *) cp "$work/a0" "$work/a"; cp "$work/b0" "$work/b" ;;
  esac
  if [ $ma -ne $mb ]; then
    echo "FAIL  $b: exit $ma unchecked, $mb under --rc-check" > "$res"; return 1
  fi
  if diff -q "$work/a" "$work/b" >/dev/null; then
    echo "ok" > "$res"; return 0
  fi
  { echo "FAIL  $b: output differs under --rc-check"; diff "$work/a" "$work/b" | head -4; } > "$res"
  return 1
}

work_root=$work
for f in examples/*.ts examples/conformance/*.ts examples/cli/*.ts examples/async/*.ts \
         examples/timing/*.ts examples/divergent/*.ts examples/leaks/*.ts \
         examples/extensions/*.ts examples/modules/*/main.ts examples/wasm/*/main.ts \
         benchmarks/suite/*.ts; do
  [ -f "$f" ] || continue
  check_one "$f" &
  while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done
done
wait

fail=0 ok=0 bad=0
for r in "$work/res"/*; do
  [ -f "$r" ] || continue
  if [ "$(cat "$r")" = "ok" ]; then
    ok=$((ok+1))
  else
    cat "$r"; fail=1; bad=$((bad+1))
  fi
done

echo "reference counting: $ok programs agree, $bad failing"
exit $fail

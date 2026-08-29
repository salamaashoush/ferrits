#!/usr/bin/env bash
# Every program, compiled twice: once ordinarily and once with `--rc-check`,
# which poisons a block before it returns to the free list and traps on a count
# that has gone wrong.
#
# The two must agree and neither may trap. Emitting dup and drop from the
# compiler is the part most likely to be wrong, and without this a mistake is a
# plausible answer several seconds later rather than an abort at the mistake.
set -u
cd "$(dirname "$0")"
cargo build --release --quiet || exit 1
T=./target/release/tsllvm
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0 ok=0 bad=0

# Both the compiler and the program it produces can hang, and a silent hang
# gives nothing to go on.
TIMEOUT_S=${TIMEOUT_S:-30}
run() {
  local out=$1; shift
  "$@" > "$out" 2>&1 &
  local pid=$! n=0
  while kill -0 $pid 2>/dev/null; do
    sleep 1
    n=$((n+1))
    if [ $n -ge $TIMEOUT_S ]; then kill -9 $pid 2>/dev/null; wait $pid 2>/dev/null; return 124; fi
  done
  wait $pid
}

for f in examples/*.ts examples/conformance/*.ts examples/cli/*.ts examples/async/*.ts \
         examples/timing/*.ts examples/divergent/*.ts examples/leaks/*.ts \
         examples/extensions/*.ts examples/modules/*/main.ts benchmarks/suite/*.ts; do
  [ -f "$f" ] || continue
  # A file this compiler declines on purpose, which is what an extension's
  # reference is once the construct it stands in for is a syscall. There is
  # nothing of ours in it to count; `conformance.sh` runs it under the engines.
  grep -q '^// engines-only:' "$f" && continue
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
    echo "FAIL  $b: $(sed -n 1p "$work/err")"; fail=1; bad=$((bad+1)); continue
  fi
  if ! $T $IDX --rc-check "$f" -o "$work/checked" 2>"$work/err"; then
    echo "FAIL  $b (--rc-check): $(sed -n 1p "$work/err")"; fail=1; bad=$((bad+1)); continue
  fi

  run "$work/a0" "$work/plain" $ARG; ma=$?
  run "$work/b0" "$work/checked" $ARG; mb=$?
  if [ $ma -eq 124 ] || [ $mb -eq 124 ]; then
    echo "FAIL  $b: timed out after ${TIMEOUT_S}s"; fail=1; bad=$((bad+1)); continue
  fi
  # A crash in both builds agrees with itself, so the comparison alone would
  # pass it. Anything above 128 is a signal.
  if [ $ma -ge 128 ] || [ $mb -ge 128 ]; then
    echo "FAIL  $b: died with signal $((ma > mb ? ma : mb)) - 128"; fail=1; bad=$((bad+1)); continue
  fi
  # A benchmark prints its own elapsed milliseconds on the first line, which
  # differs between any two runs. verify.sh drops it for the same reason.
  case "$f" in
    benchmarks/suite/*|examples/timing/*)
      tail -n +2 "$work/a0" > "$work/a"; tail -n +2 "$work/b0" > "$work/b" ;;
    *) cp "$work/a0" "$work/a"; cp "$work/b0" "$work/b" ;;
  esac
  if [ $ma -ne $mb ]; then
    echo "FAIL  $b: exit $ma unchecked, $mb under --rc-check"; fail=1; bad=$((bad+1)); continue
  fi
  if diff -q "$work/a" "$work/b" >/dev/null; then
    ok=$((ok+1))
  else
    echo "FAIL  $b: output differs under --rc-check"; diff "$work/a" "$work/b" | head -4
    fail=1; bad=$((bad+1))
  fi
done

echo "reference counting: $ok programs agree, $bad failing"
exit $fail

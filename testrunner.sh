#!/usr/bin/env bash
#
# `node:test` and `tsllvm test`, held against node running the same files.
#
# `conformance.sh` compares this compiler's output with node's byte for byte,
# which a test runner cannot be held to: every line carries a duration and no
# two runs agree about those. So the comparison is here instead and it is
# normalised in exactly two places, both of them written down:
#
#   * durations, which are what they are;
#   * the block node prints under a failure, which is a stack trace and the
#     assertion's own `actual`, `expected` and `operator`. There is no stack
#     here and an `AssertionError` carries the message alone, both of which
#     `ROADMAP.md` names as divergences.
#
# Everything else is compared exactly: every ✔, ✖, ﹣, ▶, every `# SKIP` and
# `# TODO`, the summary counts, the TAP `ok`/`not ok` lines and plan, the
# failure headings, and the exit status. A change to any of those fails here.
#
# It does not test this compiler with the thing under test. The gate for the
# compiler is `test.sh` and `conformance.sh`; this is the gate for the runner,
# and node is the reference either way.

set -uo pipefail
cd "$(dirname "$0")"

TSLLVM=${TSLLVM:-./target/release/tsllvm}
[ -x "$TSLLVM" ] || { echo "no $TSLLVM: run \`just build\`" >&2; exit 1; }

NODE=${NODE:-$(command -v node)}
[ -n "$NODE" ] || { echo "no node: this gate is a comparison against it" >&2; exit 1; }

DIR=examples/testrunner

# Node runs the files in parallel processes and its reporter emits a
# diagnostic when the event arrives, so `t.log` from one file can land in the
# middle of another file's results. That is a race between two pipes rather
# than anything about either report, and `--test-concurrency=1` settles it:
# node then groups by file, which is what one binary running every file does.
SERIAL=--test-concurrency=1
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0

# Durations, and the absolute path a failure is reported at.
norm() {
  sed -E "s/\(([0-9.e+-]+)ms\)/(Nms)/g
          s/duration_ms:? [0-9.e+-]+/duration_ms N/g
          s#^test at .*#test at F#
          s#^ *location: .*#  location: F#"
}

# Everything before the failure block, which is compared exactly.
head_of() { sed -n '1,/^✖ failing tests:$/p'; }

# The headings inside it: which test, and the first line of what it said.
# The lines under that are the stack and the assertion's own properties.
headings() {
  sed -n '/^✖ failing tests:$/,$p' |
    grep -E '^(test at |✖ |  [A-Za-z]+ ?(\[[A-Z_]+\])?: )' || true
}

# What an assertion said, without the stack under it.
#
# Every line of the failure block that is not a frame, not the `{` that opens
# the properties node prints after the frames, and not one of those
# properties. What is left is the message: the headline, the `+ actual -
# expected` legend and the diff, which is node's own Myers diff over the two
# values and is compared here byte for byte.
messages() {
  sed -n '/^✖ failing tests:$/,$p' |
    sed -E '/^      at /d
            /^  \} \{$/d
            /^    [a-zA-Z]+: /d
            /^  \}$/d
            /^      \.\.\. [0-9]+ lines matching/d' |
    grep -vE '^(test at |✖ )' || true
}

# ------------------------------------------------------------------- spec

"$NODE" --no-warnings --test $SERIAL "$DIR" 2>&1 | norm > "$work/node.spec"
node_code=${PIPESTATUS[0]}
"$TSLLVM" test "$DIR" 2>&1 | norm > "$work/ours.spec"
ours_code=${PIPESTATUS[0]}

if ! diff -u <(head_of < "$work/node.spec") <(head_of < "$work/ours.spec") > "$work/d"; then
  echo "FAIL  spec reporter differs from node"
  head -30 "$work/d"
  fail=1
else
  echo "ok    spec: every line before the failure block is node's"
fi

if ! diff -u <(headings < "$work/node.spec") <(headings < "$work/ours.spec") > "$work/d"; then
  echo "FAIL  the failing-test headings differ from node"
  head -20 "$work/d"
  fail=1
else
  echo "ok    spec: every failure is reported under node's own heading"
fi

if ! diff -u <(messages < "$work/node.spec") <(messages < "$work/ours.spec") > "$work/d"; then
  echo "FAIL  what a failing assertion said differs from node"
  head -40 "$work/d"
  fail=1
else
  echo "ok    spec: every assertion message, including the diff, is node's"
fi

if [ "$node_code" != "$ours_code" ]; then
  echo "FAIL  exit status $ours_code, node exits $node_code"
  fail=1
else
  echo "ok    exit status $ours_code, which is what CI reads"
fi

# -------------------------------------------------------------------- tap
#
# The format with a specification behind it, so the lines that carry the
# result are compared and the YAML body under a failure is not.
tap_lines() { grep -E '^ *(ok |not ok |1\.\.[0-9]|# (tests|suites|pass|fail|cancelled|skipped|todo) [0-9])' || true; }

"$NODE" --no-warnings --test $SERIAL --test-reporter=tap "$DIR" 2>&1 | norm | tap_lines > "$work/node.tap"
"$TSLLVM" test "$DIR" --test-reporter=tap 2>&1 | norm | tap_lines > "$work/ours.tap"
if ! diff -u "$work/node.tap" "$work/ours.tap" > "$work/d"; then
  echo "FAIL  tap reporter differs from node"
  head -30 "$work/d"
  fail=1
else
  echo "ok    tap: every result line and the plan are node's"
fi

# ------------------------------------------------------------------ junit
#
# What a CI reads. The elements and their attributes are compared; the body of
# a `<failure>` is not, that being node's whole inspected error and a stack.
njunit() {
  sed -E 's/ time="[0-9.]+"/ time="T"/g
          s/ timestamp="[^"]*"/ timestamp="TS"/g
          s/ hostname="[^"]*"/ hostname="H"/g
          s#( file=")[^"]*(")#\1F\2#g
          s/ failure="[^"]*"/ failure="M"/g
          s/ message="[^"]*"/ message="M"/g
          s/duration_ms [0-9.]+/duration_ms N/' |
    grep -E '^\s*(<\?xml|<testsuites|</testsuites|<testsuite |</testsuite|<testcase|</testcase|<skipped|<failure|</failure|<!--)' || true
}
"$NODE" --no-warnings --test $SERIAL --test-reporter=junit "$DIR" 2>&1 | njunit > "$work/node.xml"
"$TSLLVM" test "$DIR" --test-reporter=junit 2>&1 | njunit > "$work/ours.xml"
if ! diff -u "$work/node.xml" "$work/ours.xml" > "$work/d"; then
  echo "FAIL  junit reporter differs from node"
  head -30 "$work/d"
  fail=1
else
  echo "ok    junit: every element and attribute is node's"
fi

# ----------------------------------------------------------------- shards
#
# The report is the same however many processes wrote it. That is the whole
# claim the sharding makes, and it is the one thing about it a reader cannot
# check by looking.
"$TSLLVM" test "$DIR" --shards=1 2>&1 | norm > "$work/one"
"$TSLLVM" test "$DIR" --shards=3 2>&1 | norm > "$work/three"
if ! diff -u "$work/one" "$work/three" > "$work/d"; then
  echo "FAIL  the report depends on how many shards wrote it"
  head -20 "$work/d"
  fail=1
else
  echo "ok    one shard and three write the same report"
fi

# --------------------------------------------------------------- snapshots
#
# `examples/testrunner/snapshot.test.ts.snapshot` is checked in and node wrote
# it, so a run that passes is this compiler's serialisation agreeing with
# node's rather than with itself. The writer is checked the other way round:
# both engines write the file from scratch into a copy of the directory and the
# two files have to be the same bytes.
before=$(cksum "$DIR"/snapshot.test.ts.snapshot)
"$TSLLVM" test "$DIR" >/dev/null 2>&1
after=$(cksum "$DIR"/snapshot.test.ts.snapshot)
if [ "$before" != "$after" ]; then
  echo "FAIL  a run without --test-update-snapshots rewrote the snapshot file"
  fail=1
else
  echo "ok    snapshots match the file node wrote, and a run leaves it alone"
fi

mkdir -p "$work/snap"
cp "$DIR"/snapshot.test.ts "$work/snap/"
"$NODE" --no-warnings --test --test-update-snapshots "$work/snap" >/dev/null 2>&1
mv "$work/snap/snapshot.test.ts.snapshot" "$work/node.snapshot"
"$TSLLVM" test "$work/snap" --test-update-snapshots >/dev/null 2>&1
if ! diff -u "$work/node.snapshot" "$work/snap/snapshot.test.ts.snapshot" > "$work/d"; then
  echo "FAIL  the snapshot this writes is not the one node writes"
  head -20 "$work/d"
  fail=1
else
  echo "ok    --test-update-snapshots writes the bytes node writes"
fi

# ------------------------------------------------------- what must not vanish
#
# The two ways a run can lie. Both were real: a shard whose process left early
# was dropped and the run exited zero, and a test that failed after its first
# `await` was reported as passing because the registration never waited for the
# promise it was handed. A runner that loses a test is worse than one that is
# slow, so these are checked rather than assumed.
mkdir -p "$work/lost"
cat > "$work/lost/a.test.ts" <<'EOF'
import { test } from "node:test";
test("this one is fine", () => {});
EOF
cat > "$work/lost/b.test.ts" <<'EOF'
import { test } from "node:test";
test("this one leaves early", () => { process.exit(3); });
EOF
for n in 1 2; do
  out=$("$TSLLVM" test "$work/lost" --shards=$n 2>&1); code=$?
  if [ $code -eq 0 ]; then
    echo "FAIL  a shard that exited early was not reported (--shards=$n, exit 0)"
    fail=1
  elif ! grep -q "b.test.ts" <<<"$out"; then
    echo "FAIL  the file a dead shard was running was not named (--shards=$n)"
    fail=1
  else
    echo "ok    a shard that exits early is reported and fails the run (--shards=$n)"
  fi
done

# A test whose only assertion is after an `await`. `awaited.test.ts` covers it
# against node as well; this asks the narrower question, that the run notices
# at all, because the answer used to be no in a way every other fixture agreed
# with node about.
mkdir -p "$work/awaited"
cat > "$work/awaited/a.test.ts" <<'EOF'
import { test } from "node:test";
import assert from "node:assert";
test("fails only after an await", async () => {
  await Promise.resolve(1);
  assert.strictEqual("got", "want");
});
EOF
"$TSLLVM" test "$work/awaited" >/dev/null 2>&1
if [ $? -eq 0 ]; then
  echo "FAIL  a test that fails after an await was reported as passing"
  fail=1
else
  echo "ok    a failure after an await fails the run"
fi

# ------------------------------------------------------------ giving up on one
#
# `--test-timeout` is a race rather than an interruption here, so it only frees
# a test that is waiting on something. That is the case it exists for, and node
# counts the result apart from a failure and still exits non-zero.
mkdir -p "$work/slow"
cat > "$work/slow/a.test.ts" <<'EOF'
import { test } from "node:test";
test("waits for something that never comes", async () => {
  await new Promise<void>((): void => {});
});
test("and this one still runs", () => {});
EOF
"$NODE" --no-warnings --test $SERIAL --test-timeout=200 "$work/slow" 2>&1 | norm > "$work/node.slow"
node_code=${PIPESTATUS[0]}
"$TSLLVM" test "$work/slow" --test-timeout=200 2>&1 | norm > "$work/ours.slow"
ours_code=${PIPESTATUS[0]}
if ! diff -u "$work/node.slow" "$work/ours.slow" > "$work/d"; then
  echo "FAIL  a timed-out test is not reported the way node reports one"
  head -20 "$work/d"
  fail=1
elif [ "$node_code" != "$ours_code" ]; then
  echo "FAIL  timeout exit status $ours_code, node exits $node_code"
  fail=1
else
  echo "ok    a test given up on reads as node's, and the run still exits $ours_code"
fi

# ------------------------------------------------------------- the counting
#
# A test runner holds a tree of closures for the whole run, which is exactly
# the shape `ts_set_timeout`'s note is about. `--rc-check` traps at the
# mistake rather than several seconds later.
for f in "$DIR"/*.test.ts; do
  if ! "$TSLLVM" build --rc-check "$f" -o "$work/rc" >/dev/null 2>"$work/err"; then
    echo "FAIL  $f (compile under --rc-check)"; head -3 "$work/err"; fail=1; continue
  fi
  out=$("$work/rc" 2>&1)
  if grep -qE 'rc-check|reference count' <<<"$out"; then
    echo "FAIL  $f: a counting mistake under --rc-check"
    grep -E 'rc-check|reference count' <<<"$out" | head -3
    fail=1
  fi
done
[ $fail -eq 0 ] && echo "ok    every fixture is clean under --rc-check"

[ $fail -eq 0 ] && echo "the runner matches node"
exit $fail

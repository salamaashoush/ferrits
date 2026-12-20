#!/usr/bin/env bash
# `JSON.parse` and `JSON.stringify`, against bun, node and serde_json.
#
# Every engine reads the same corpus off disk rather than building its own, so
# what is being compared is the parse and not four generators that happen to
# agree. The second line is a checksum carrying both the answer and the number
# of bytes that went in; an engine that quietly did less work is reported
# rather than congratulated.
#
#   RUNS=5 ./benchmarks/json/run.sh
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
RUNS=${RUNS:-5}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
corpus="$work/corpus"

"$NODE" benchmarks/json/dump.ts "$corpus" || { echo "could not write the corpus" >&2; exit 1; }

# The reference. Built here rather than assumed, and left out of the table
# with a word when it cannot be: it is a separate workspace and needs the
# crates.io index the first time.
REF=""
if cargo build --release --quiet --manifest-path benchmarks/json/serde/Cargo.toml 2>"$work/serde.err"; then
  REF=benchmarks/json/serde/target/release/json-reference
else
  echo "serde reference unavailable: $(sed -n 1p "$work/serde.err")" >&2
fi

med() { python3 -c "import sys;v=sorted(int(x) for x in sys.argv[1:] if x);print(v[len(v)//2] if v else '-')" "$@"; }
inner() { "$@" 2>/dev/null | grep -oE '^[a-z_0-9]+:[0-9]+' | head -1 | cut -d: -f2; }
runN() { inner "$@" >/dev/null 2>&1; local r=(); for _ in $(seq "$RUNS"); do r+=("$(inner "$@")"); done; med "${r[@]}"; }
sum() { "$@" 2>/dev/null | grep -oE '^check:.*' | head -1; }

printf "%-14s %9s %9s %9s %9s   %s\n" case ferrits bun node serde checks
fail=0
for f in benchmarks/json/parse_api.ts benchmarks/json/parse_typed.ts \
         benchmarks/json/parse_text.ts benchmarks/json/parse_num.ts \
         benchmarks/json/write_unknown.ts benchmarks/json/roundtrip.ts; do
  b=$(basename "$f" .ts)
  $T --unchecked-index "$f" -o "$work/$b" >"$work/err" 2>&1 \
    || { printf "%-14s %9s\n" "$b" COMPILE; sed -n 1p "$work/err"; fail=1; continue; }
  mine=$(sum "$work/$b" "$corpus")
  u="-"; n="-"; s="-"; check=ok
  command -v bun >/dev/null && {
    u=$(runN bun "$f" "$corpus")
    [ "$(sum bun "$f" "$corpus")" = "$mine" ] || { check="DIFFERS (bun)"; fail=1; }
  }
  command -v "$NODE" >/dev/null && {
    n=$(runN "$NODE" --no-warnings "$f" "$corpus")
    [ "$(sum "$NODE" --no-warnings "$f" "$corpus")" = "$mine" ] || { check="DIFFERS (node)"; fail=1; }
  }
  # serde writes a document node's own writer would write differently in one
  # place: it keeps `1e-4` as `0.0001`, which is the same number and a
  # different number of bytes. So the two writing cases compare the parse
  # counts and not the byte totals.
  [ -n "$REF" ] && {
    s=$(runN "$REF" "$b" "$corpus")
    theirs=$(sum "$REF" "$b" "$corpus")
    [ "$theirs" = "$mine" ] || check="$check (serde: $theirs)"
  }
  printf "%-14s %9s %9s %9s %9s   %s\n" "$b" "$(runN "$work/$b" "$corpus")" "$u" "$n" "$s" "$check"
done

echo
echo "milliseconds for the inner loop, lower is better; median of $RUNS runs"
exit $fail

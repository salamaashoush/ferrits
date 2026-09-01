#!/usr/bin/env bash
# The gate for `tsllvm:tui`.
#
# node has no `tsllvm:tui`, so `conformance.sh` cannot check this surface at
# all. What stands in for it is the bytes: a terminal renderer that draws the
# right thing while emitting six times as many of them is a regression a screen
# cannot show you, and the diff a golden file produces is exactly the escape
# sequences that changed.
#
# Two things make the recording reproducible on a machine that is not this one.
# `TERM` is a name no terminfo database has and that ends up on termbox2's
# built-in xterm table, so nothing depends on the terminfo the machine happens
# to ship; and every scene is fixed, reading no clock, no environment and no
# size it was not given.
set -u
cd "$(dirname "$0")/../.."

COLS=${COLS:-80}
ROWS=${ROWS:-24}
# Contains "xterm", so termbox2's partial match finds the built-in table; is
# not a name any terminfo database has, so the system's own entry is never read.
TERM_NAME=xterm-tsllvm-golden

cargo build --release --quiet || exit 1
BIN=./target/release/tsllvm
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
fail=0
update=0
mode=""
case "${1:-}" in
  --update) update=1 ;;
  # The scenes are not under `examples/`, because a TUI program needs a
  # terminal and every gate that walks that directory gives it a pipe. So the
  # two gates it would have been in come here instead: `--sanitize` is the
  # address and UB sanitisers over the same frames, and `--rc-check` is the
  # poisoned-free build. Both draw the same bytes, so the golden files still
  # hold and a difference is a real one.
  --sanitize) mode="--sanitize" ;;
  --rc-check) mode="--rc-check" ;;
esac

for f in benchmarks/tui/scenes/*.ts; do
  b=$(basename "$f" .ts)
  if ! $BIN --release $mode "$f" -o "$work/$b" >/dev/null 2>"$work/err"; then
    echo "FAIL  $b (compile): $(sed -n 1p "$work/err")"; fail=1; continue
  fi
  # A scene may have a file of keystrokes beside it, which is how the input
  # path gets a gate at all: what a byte sequence decodes to is as much a
  # contract as what a frame draws, and nothing else here can see it.
  feed=benchmarks/tui/scenes/$b.keys
  export TUI_FEED=""
  [ -f "$feed" ] && TUI_FEED=$feed
  if ! python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" "$TERM_NAME" "$work/$b" \
       > "$work/$b.raw" 2>"$work/$b.err"; then
    echo "FAIL  $b (run): $(sed -n 1p "$work/$b.err")"; fail=1; continue
  fi
  # Nothing may reach stderr: a sanitiser report, a refcount trap and an
  # uncaught error all land there, and a TUI's own output never does.
  if [ -s "$work/$b.err" ]; then
    echo "FAIL  $b wrote to stderr: $(sed -n 1p "$work/$b.err")"; fail=1; continue
  fi
  # Escaped rather than raw, so a diff is readable and the file survives being
  # opened in an editor.
  python3 -c 'import sys; sys.stdout.write(repr(sys.stdin.buffer.read())[2:-1] + "\n")' \
    < "$work/$b.raw" > "$work/$b.txt"
  want=benchmarks/tui/golden/$b.txt
  if [ $update -eq 1 ]; then
    cp "$work/$b.txt" "$want"; echo "wrote $want"; continue
  fi
  if [ ! -f "$want" ]; then
    echo "FAIL  $b has no golden file; run \`benchmarks/tui/golden.sh --update\`"; fail=1; continue
  fi
  if ! diff -q "$want" "$work/$b.txt" >/dev/null; then
    echo "FAIL  $b differs from its golden file"
    diff "$want" "$work/$b.txt" | head -4
    fail=1; continue
  fi
  note=""
  # A scene that imports nothing of this compiler's own is a program node can
  # run too, and the golden file is only worth having if it is node's answer.
  # Running both on the same pty is what keeps it one: `conformance.sh` cannot,
  # because everything it runs is handed a pipe.
  if grep -q '^// node-comparable:' "$f" && [ -n "${NODE:-$(command -v node || true)}" ]; then
    n=${NODE:-node}
    if python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" "$TERM_NAME" \
         "$n" "$f" > "$work/$b.node" 2>/dev/null &&
       diff -q "$work/$b.raw" "$work/$b.node" >/dev/null; then
      note=", identical to node"
    else
      echo "FAIL  $b differs from node on the same pty"
      diff <(cat -v "$work/$b.raw") <(cat -v "$work/$b.node") | head -6
      fail=1; continue
    fi
  fi
  echo "ok    $b ($(wc -c < "$work/$b.raw") bytes$note)"
done

[ $update -eq 1 ] && exit 0

# What the whole renderer is judged on, and the one number a golden file alone
# would not catch: the marginal cost of a frame that changed one row.
#
# The two scenes share their first frame exactly, so the common prefix and the
# common suffix are the setup and the teardown, and what is left between them is
# the second `present` and nothing else. It has to be one SGR, one cursor move
# and the text.
if [ -s "$work/one_frame.raw" ] && [ -s "$work/two_frames.raw" ]; then
  python3 - "$work/one_frame.raw" "$work/two_frames.raw" <<'PY' || fail=1
import re, sys

a = open(sys.argv[1], "rb").read()
b = open(sys.argv[2], "rb").read()

head = 0
while head < len(a) and head < len(b) and a[head] == b[head]:
    head += 1
tail = 0
while tail < len(a) - head and tail < len(b) - head and a[-1 - tail] == b[-1 - tail]:
    tail += 1
delta = b[head:len(b) - tail]

sgr = len(re.findall(rb"\x1b\[[0-9;]*m", delta))
moves = len(re.findall(rb"\x1b\[[0-9]+;[0-9]+H", delta))
text = re.sub(rb"\x1b\[[0-9;]*[a-zA-Z]|\x1b\([AB0]", b"", delta)

print(f"      one changed row: {len(delta)} bytes, {sgr} SGR, {moves} cursor move(s)")
bad = 0
# One SGR to enter the highlight and one to leave it; the row before is
# repainted without it, which is the other half of a selection moving.
if not 1 <= sgr <= 4:
    print(f"FAIL  a one-row change wrote {sgr} SGR sequences, not one per style run")
    bad = 1
if not 1 <= moves <= 3:
    print(f"FAIL  a one-row change wrote {moves} cursor moves, not one per run")
    bad = 1
if len(delta) > 220:
    print(f"FAIL  a one-row change cost {len(delta)} bytes; 107 is what a single row is")
    bad = 1
if b"alpha" not in text and b"beta" not in text and b"gamma" not in text:
    print(f"FAIL  a one-row change wrote no row text: {text!r}")
    bad = 1
sys.exit(bad)
PY
fi

if [ -n "$mode" ]; then
  [ $fail -eq 0 ] && echo "tui: clean under $mode"
  exit $fail
fi

# The benchmark programs are not scenes and have no golden file, their whole
# point being numbers rather than bytes. They still have to compile, or they rot
# the first time a widget's signature changes and nobody notices until someone
# wants a measurement.
for f in benchmarks/tui/*.ts; do
  b=$(basename "$f" .ts)
  if ! $BIN --release "$f" -o "$work/b-$b" >/dev/null 2>"$work/b-err"; then
    echo "FAIL  $b (compile): $(sed -n 1p "$work/b-err")"; fail=1
  else
    echo "ok    $b compiles"
  fi
done

# The fifteen grapheme widths, against the vendored header rather than against
# the compiler: what they measure is the patch `runtime/vendor/NOTICE` describes,
# and a termbox2 upgrade that dropped it would pass every golden file above.
CC=${TSLLVM_CLANG:-${CC:-clang}}
if ! "$CC" -O2 -I runtime/vendor/termbox2 -o "$work/width" benchmarks/tui/width.c \
     2>"$work/width.err"; then
  echo "FAIL  widths (compile): $(sed -n 1p "$work/width.err")"; fail=1
elif ! python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" "$TERM_NAME" "$work/width" \
       >/dev/null 2>"$work/width.out"; then
  echo "FAIL  widths:"; grep MISMATCH "$work/width.out" | head -5; fail=1
else
  echo "ok    widths ($(tail -1 "$work/width.out"))"
fi

# The other half of the vendored patch: a `TERM` no terminfo database can
# answer for used to stop `tb_init` before the program drew anything.
for t in xterm-256color screen linux foot-extra ancient-vt52 no-such-term-xyz; do
  if ! python3 benchmarks/tui/onpty.py "$COLS" "$ROWS" "$t" "$work/one_frame" \
       >/dev/null 2>"$work/t.err" || [ -s "$work/t.err" ]; then
    echo "FAIL  TERM=$t: $(sed -n 1p "$work/t.err")"; fail=1
  fi
done
[ $fail -eq 0 ] && echo "ok    every TERM starts, resolvable or not"

[ $fail -eq 0 ] && echo "tui: every frame is the bytes it was"
exit $fail

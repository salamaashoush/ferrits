#!/usr/bin/env bash
# What a program that reads its standard input is fed, for every gate that runs
# one.
#
# A file says so at the top, as `// stdin: one\ntwo\n`, with the escapes
# `printf %b` reads. Without it such a program was untestable: it inherited
# whatever the shell had, so it was a terminal under one runner, a closed pipe
# under another and a file under a third, and the answer depended on which.
# Every half of every comparison is fed the same bytes, so the input is part of
# the program.
#
# One file rather than a copy per runner. `test.sh`, `conformance.sh` and the
# `sanitize` recipe all read the same comment, and a list repeated is a list
# that drifts: `RUNTIME_UNITS` is the one that already proved it here.

# `stdin_of <file> <scratch dir>` prints the path to feed, or /dev/null.
stdin_of() {
  local spec
  spec=$(sed -n 's|^// stdin: *||p' "$1" | head -1)
  if [ -z "$spec" ]; then echo /dev/null; return; fi
  printf '%b' "$spec" > "$2/stdin"
  echo "$2/stdin"
}

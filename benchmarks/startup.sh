#!/usr/bin/env bash
# What a hello-world costs to ship and to start, against every other way of
# turning TypeScript into something you can run.
#
# Two numbers, and they measure different things. The size is the artifact you
# hand somebody: for a compiler that is the binary, and for a runtime it is the
# runtime, because the script alone runs nowhere. The time is wall clock for
# the whole process, so `/usr/bin/true` is in the table: subtract it and what
# is left is what the program itself costs to start.
#
# The compilers here are not all doing the same job. porffor compiles the
# program and links nothing else, which is why its hello world is the smallest
# thing on the list and why it has no event loop to leave out. This one links a
# runtime, and what it does about that is leave out the half a program cannot
# reach: see `emit.rs::drains_loop`.
# Every number here is a `--release` build; `benchmarks/run.sh` says why.
set -u
cd "$(dirname "$0")/.."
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
command -v hyperfine >/dev/null || { echo "needs hyperfine" >&2; exit 1; }

FERRITS_BIN=${FERRITS_BIN:-$PWD/target/release/ferrits}
if [ -z "${FERRITS_SKIP_BUILD:-}" ] && [ ! -x "$FERRITS_BIN" ]; then
  cargo build --release --quiet || exit 1
fi
[ -x "$FERRITS_BIN" ] || { echo "missing ferrits binary: $FERRITS_BIN" >&2; exit 1; }
FERRITS_BIN=$(readlink -f "$FERRITS_BIN" 2>/dev/null || echo "$FERRITS_BIN")

file_size() { stat -c %s "$1" 2>/dev/null || stat -f %z "$1"; }

work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
echo 'console.log("Hello, World!");' > "$work/hello.ts"
cp "$work/hello.ts" "$work/hello.js"
cd "$work"

"$FERRITS_BIN" build --release hello.ts -o t_ferrits >/dev/null 2>&1 || { echo "ferrits build failed" >&2; exit 1; }

have() { command -v "$1" >/dev/null 2>&1; }
cmds=("/usr/bin/true" "./t_ferrits")
names=("(fork+exec floor)" "ferrits")
sizes=("0" "$(file_size t_ferrits)")

# The other ahead-of-time compilers, where they are installed.
if have porf; then
  porf native hello.js t_porffor >/dev/null 2>&1 &&
    { cmds+=("./t_porffor"); names+=("porffor"); sizes+=("$(file_size t_porffor)"); }
fi
if have scriptc; then
  scriptc build hello.ts -o t_scriptc >/dev/null 2>&1 &&
    { cmds+=("./t_scriptc"); names+=("scriptc"); sizes+=("$(file_size t_scriptc)"); }
fi
if have perry; then
  perry compile hello.ts -o t_perry >/dev/null 2>&1 &&
    { cmds+=("./t_perry"); names+=("perry"); sizes+=("$(file_size t_perry)"); }
fi
if [ -n "$BUN" ] && [ -x "$BUN" ]; then
  "$BUN" build --compile hello.ts --outfile t_bun >/dev/null 2>&1 &&
    { cmds+=("./t_bun"); names+=("bun --compile"); sizes+=("$(file_size t_bun)"); }
  "$BUN" build --compile --aot --trim hello.ts --outfile t_bun_aot >/dev/null 2>&1 &&
    { cmds+=("./t_bun_aot"); names+=("bun --compile --aot --trim"); sizes+=("$(file_size t_bun_aot)"); }
  cmds+=("$BUN hello.ts"); names+=("bun (script)")
  sizes+=("$(file_size "$(readlink -f "$BUN")")")
fi
if have deno; then
  deno compile --quiet -o t_deno hello.ts >/dev/null 2>&1 &&
    { cmds+=("./t_deno"); names+=("deno compile"); sizes+=("$(file_size t_deno)"); }
fi
cmds+=("$NODE hello.ts"); names+=("node (script)")
sizes+=("$(file_size "$(readlink -f "$NODE")")")

hyperfine --warmup 20 --min-runs "${RUNS:-300}" --style none --export-json out.json "${cmds[@]}" >/dev/null 2>&1

printf "%-26s %12s %12s\n" case "bytes" "ms"
python3 - "$(printf '%s\n' "${names[@]}" | tr '\n' '|')" "$(printf '%s\n' "${sizes[@]}" | tr '\n' '|')" <<'PY'
import json, sys
names = sys.argv[1].strip('|').split('|')
sizes = sys.argv[2].strip('|').split('|')
runs = json.load(open('out.json'))['results']
for n, s, r in zip(names, sizes, runs):
    sec = r['median'] if 'median' in r else r['summary']['time_wall_clock']['median']
    ms = sec * 1000
    print(f"{n:<26} {int(s) if s != '0' else '-':>12} {ms:>12.2f}")
PY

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
node_bin() {
  if command -v mise >/dev/null 2>&1; then
    local pinned
    pinned=$(mise which node 2>/dev/null) && [ -x "$pinned" ] && { echo "$pinned"; return 0; }
  fi
  command -v node
}
NODE=$(node_bin) || NODE=node
command -v hyperfine >/dev/null || { echo "needs hyperfine" >&2; exit 1; }
cargo build --release --quiet || exit 1

work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
echo 'console.log("Hello, World!");' > "$work/hello.ts"
cp "$work/hello.ts" "$work/hello.js"
cd "$work"

./../../"$OLDPWD"/target/release/ferrits >/dev/null 2>&1 || true
BIN="$OLDPWD/target/release/ferrits"
"$BIN" build --release hello.ts -o t_ferrits >/dev/null 2>&1 || { echo "ferrits build failed" >&2; exit 1; }

have() { command -v "$1" >/dev/null 2>&1; }
cmds=("/usr/bin/true" "./t_ferrits")
names=("(fork+exec floor)" "ferrits")
sizes=("0" "$(stat -f %z t_ferrits 2>/dev/null || stat -c %s t_ferrits)")

# The other ahead-of-time compilers, where they are installed.
if have porf; then
  porf native hello.js t_porffor >/dev/null 2>&1 &&
    { cmds+=("./t_porffor"); names+=("porffor"); sizes+=("$(stat -f %z t_porffor)"); }
fi
if have scriptc; then
  scriptc build hello.ts -o t_scriptc >/dev/null 2>&1 &&
    { cmds+=("./t_scriptc"); names+=("scriptc"); sizes+=("$(stat -f %z t_scriptc)"); }
fi
if have perry; then
  perry compile hello.ts -o t_perry >/dev/null 2>&1 &&
    { cmds+=("./t_perry"); names+=("perry"); sizes+=("$(stat -f %z t_perry)"); }
fi
if have bun; then
  bun build --compile hello.ts --outfile t_bun >/dev/null 2>&1 &&
    { cmds+=("./t_bun"); names+=("bun --compile"); sizes+=("$(stat -f %z t_bun)"); }
  cmds+=("bun hello.ts"); names+=("bun (script)")
  sizes+=("$(stat -f %z "$(readlink -f "$(command -v bun)")")")
fi
if have deno; then
  deno compile --quiet -o t_deno hello.ts >/dev/null 2>&1 &&
    { cmds+=("./t_deno"); names+=("deno compile"); sizes+=("$(stat -f %z t_deno)"); }
fi
cmds+=("$NODE hello.ts"); names+=("node (script)")
sizes+=("$(stat -f %z "$(readlink -f "$NODE")")")

hyperfine --warmup 20 --min-runs "${RUNS:-300}" --style none --export-json out.json "${cmds[@]}" >/dev/null 2>&1

printf "%-16s %12s %12s\n" case "bytes" "ms"
python3 - "$(printf '%s\n' "${names[@]}" | tr '\n' '|')" "$(printf '%s\n' "${sizes[@]}" | tr '\n' '|')" <<'PY'
import json, sys
names = sys.argv[1].strip('|').split('|')
sizes = sys.argv[2].strip('|').split('|')
runs = json.load(open('out.json'))['results']
for n, s, r in zip(names, sizes, runs):
    ms = r['median'] * 1000
    print(f"{n:<16} {int(s) if s != '0' else '-':>12} {ms:>12.1f}")
PY

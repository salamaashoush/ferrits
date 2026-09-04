# Every gate this project holds itself to, in one place.
#
# `just ready` is the one to run before a commit. The rest are the same checks
# on their own, for when you know which one your change can break.

_default:
    @just --list --unsorted

# `warm` used to be here and is not any more, which was measured rather than
# argued. It exists because the runtime is packed into the binary and compiled
# on first use, and it was on the critical path so that the gates, which run
# many builds at once, would not race each other for that work. Two things
# changed. The archive is now asked for before the objects it is made of, so a
# build that has one never reaches the lock at all; and the lock itself already
# turns a cold parallel start into one builder and a queue.
#
# What was left was the cost of doing it first. `warm` builds the -O1 archive
# and then the -O3 one, in that order, while twelve parallel builds asking for
# both overlap them. Twelve builds from an empty cache, six rounds: 22.4
# seconds without it against 31.9 with. So it is still a command, for a
# container layer that wants to pay in advance, and no longer a step.
[doc("Build the compiler, and the runtime it carries")]
build:
    cargo build --release

# `unsafe_code` is forbidden and every clippy lint denied, both in Cargo.toml,
# so this fails rather than warns.
[doc("Lint the compiler")]
clippy:
    cargo clippy --release --all-targets

# The runtime's C surface and the struct layouts, against the table the emitter
# writes its `declare` lines from. Neither half reads the other, so nothing
# else looks at both.
[doc("Check the runtime ABI against what declares it")]
abi: build
    ./target/release/tsllvm abi-check

# Byte-identical to node in both representation modes, and the IR through the
# LLVM verifier at -O0, -O2 and -O3.
[doc("Differential test against node")]
test:
    ./test.sh

[doc("Every example against bun, node and tsc --strict")]
conformance:
    ./conformance.sh

# One small program per type-system construct, each clean under `tsc --strict`.
# What `conformance.sh` does not ask is which constructs get that far: a gap is
# a program that never compiles, so it has no output to compare. A file that
# does not build yet declares the refusal it expects, which counts the gaps and
# fails in both directions when one moves.
[doc("Each type-system construct against tsc, and what is still refused")]
types:
    ./types.sh

# `types.sh` asks which type-system constructs this compiler accepts. This asks
# the same question of the standard library: of every member the engines have,
# which are built, which are declared and refused by name, and which the
# compiler has never heard of.
#
# It is generated rather than grepped, because `src/api/` is not the whole
# surface: `Array.prototype.map`, `Math.PI` and the global functions are each
# built with no row in the table, and a diff against it reports all three as
# missing. What cannot be wrong about this is the compiler, so every member is
# probed by compiling a program that reaches it.
[doc("The ECMAScript surface, probed member by member; writes es/LEDGER.md")]
ledger: build
    ./es/ledger.py

# `conformance.sh` compares byte for byte, which a test runner cannot be held
# to: every line it writes carries a duration and no two runs agree about
# those. So `node:test` and `tsllvm test` are compared here instead, with the
# durations and the two named divergences normalised and everything else exact.
#
# It does not test this compiler with the thing under test. The gate for the
# compiler is `test` and `conformance`; this is the gate for the runner.
[doc("`node:test` and `tsllvm test`, against node running the same files")]
testrunner: build
    ./testrunner.sh

# Nothing else here notices a pass that walks a hash map: the order it emits in
# varies, the programs behave the same, and every other gate passes. What it
# costs is comparing two builds at all, which is what a refactor needs.
[doc("The same source, compiled twice, is the same module")]
reproducible:
    ./reproducible.sh

# `--rc-check` poisons a freed block and traps at the mistake rather than
# several seconds later.
[doc("Every program compiled twice, once with --rc-check")]
rc:
    ./rc-test.sh

[doc("The C tests for the runtime's memory operations")]
runtime:
    ./runtime/tests/run.sh

# Everything here is developed on macOS, so the epoll branch and the feature
# macros glibc needs rot silently. Four bugs that exist only there have already
# been found this way, two of which stopped the runtime compiling at all.
#
# Asking for it by name runs it wherever you are, which is what `--force` is.
# The gate below asks without it, and the script then skips where the host is
# already Linux on glibc: there the epoll branch is the one being taken and the
# feature macros are the ones being used, so what is left is a second clang and
# the link line under it. Worth having, not worth four hundred BoringSSL
# objects on every run. A change to the kqueue branch or the Darwin macros
# wants a run on that platform before it is believed, and no container covers
# those either way.
[doc("The same runtime, compiled and run on linux in a container")]
linux:
    ./runtime/tests/linux/run.sh --force

# The same, as the gate asks for it: skipped where the host already is it.
_linux:
    ./runtime/tests/linux/run.sh

[doc("Every benchmark byte-identical to the reference engine")]
verify:
    ./benchmarks/verify.sh

# Timings need a quiet machine and this does not: what it asserts is that
# `a.add(b).scale(k)` asked the runtime for nothing, which is deterministic and
# is the whole of why it runs in the time raw scalars do.
[doc("Value-style code allocates nothing")]
values:
    ./benchmarks/values/run.sh

# A Node-API addon linked into a compiled program, against the same addon under
# node. Not under `examples/`, because the program needs a `.node` file that has
# to be built first and every gate that walks that directory compiles what it
# finds; this builds the addon with plain clang and then compiles the program
# that imports it.
#
# Three builds, because the gates with an opinion about this boundary are not
# `cargo build`: a handle owns a count and a scope releases a run of them.
[doc("Node-API: an addon linked while compiling, byte-identical to node")]
napi: build
    ./benchmarks/napi/verify.sh

# `tsc` cannot resolve `tsllvm:sql` and neither engine has the surface, so
# neither `types.sh` nor `conformance.sh` can hold a postgres program to
# anything. This is what does: every refusal pinned to its own message, and
# every example under `examples/sql/` still compiling. It needs no server,
# which is the whole reason it is in `ready` and `benchmarks/postgres/run.sh`
# is not.
[doc("What postgres refuses about a program, decided while compiling")]
pg: build
    ./benchmarks/postgres/check.sh

# node has no `tsllvm:tui`, so `conformance.sh` cannot see this surface at all
# and the gate has to be built. What it holds is the bytes: a renderer that
# draws the right thing while emitting six times as many of them is a
# regression a screen cannot show you.
#
# The scenes are not under `examples/`, because a TUI needs a terminal and every
# gate that walks that directory hands it a pipe. So the two it would have been
# in run here instead, over the same frames.
[doc("The terminal: golden escape streams, grapheme widths, every TERM")]
tui: build
    ./benchmarks/tui/golden.sh
    ./benchmarks/tui/golden.sh --rc-check
    ./benchmarks/tui/golden.sh --sanitize

# Three of the programs here open a window, because a GL context needs one
# whether or not anything is drawn where a person can see it. So this is asked
# for rather than run before every commit: `ready` takes `_gfx` below, which is
# everything that needs no screen, and this is the whole of it.
#
# `coexist.ts` is a second reason to keep it out of the way. It asserts wall
# clock, that a fetch answers inside a frame and a 16 ms timer keeps up, and a
# machine running the rest of the gate is not the machine that claim is about.
# `bench`, `tui-bench`, `memory` and `soak` are out of `ready` for the same
# reason.
[doc("The pixel gate for `tsllvm:gfx`; opens windows, skips with no display")]
gfx: build
    ./benchmarks/gfx/golden.sh
    ./benchmarks/gfx/golden.sh --rc-check

# What the gate takes: the allocation claim, the maths identities and every
# example type-checked. None of it needs a screen and none of it is about time.
_gfx: build
    ./benchmarks/gfx/golden.sh --no-pixels

[doc("What one frame costs; needs a quiet machine to mean anything")]
tui-bench:
    ./benchmarks/tui/bench.sh
    ./benchmarks/tui/fps.sh

# Slower than the rest put together, and the only thing here that sees
# undefined behaviour, which is about values rather than the shapes a warning
# can check.
[doc("Every example under the address and UB sanitisers")]
sanitize: build
    #!/usr/bin/env bash
    set -uo pipefail
    # A directory of its own, because a fixed path makes this recipe collide
    # with another run of itself: the second build overwrites the binary the
    # first is about to run, and what comes out is a missing file or a program
    # from the wrong source, both of which read as a regression in whatever
    # example was unlucky.
    work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
    mkdir -p "$work/res"
    # The same `stdin_of` the other gates read, so a program that reads its
    # input is sanitised against the bytes it was written for rather than
    # against whatever the shell had open.
    . ./stdin.sh
    # One example is independent of the next, so they run at once. In turn this
    # was the slowest thing in the gate; the lines are printed in name order
    # afterwards so what it says does not depend on which finished first.
    JOBS=${JOBS:-$(nproc 2>/dev/null || echo 4)}

    one() {
      local f=$1
      local d="$work/$(echo "$f" | tr "/." "__")"
      local res="$work/res/$(echo "$f" | tr "/." "__")"
      mkdir -p "$d"
      # A file this compiler declines on purpose. The engines run it, and
      # `conformance.sh` is where that is checked.
      if grep -q '^// engines-only:' "$f"; then return 0; fi
      if ! ./target/release/tsllvm build --sanitize "$f" -o "$d/san" 2>"$d/err"; then
        { echo "FAIL  $f (compile)"; head -3 "$d/err"; } > "$res"; return 1
      fi
      local out got want input
      input=$(stdin_of "$f" "$d")
      out=$("$d/san" 2>&1 < "$input"); got=$?
      # A program whose observable is a non-zero exit says so at the top of the
      # file. What is being looked for here is a sanitiser report, which is on
      # stderr either way; the status is only how the ordinary programs say
      # they were fine.
      want=$(sed -n 's|^// exits: *\([0-9]*\).*|\1|p' "$f" | head -1)
      want=${want:-0}
      if [ "$got" != "$want" ]; then
        { echo "FAIL  $f (exit $got, expected $want)"
          echo "$out" | grep -E 'runtime error|ERROR: |SUMMARY' | head -4; } > "$res"
        return 1
      fi
      if echo "$out" | grep -qE 'runtime error|ERROR: AddressSanitizer'; then
        { echo "FAIL  $f"
          echo "$out" | grep -E 'runtime error|ERROR: |SUMMARY' | head -4; } > "$res"
        return 1
      fi
      echo ok > "$res"
    }

    for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
             examples/extensions/*.ts examples/modules/*/main.ts \
             examples/wasm/*/main.ts examples/timing/*.ts; do
      [ -f "$f" ] || continue
      one "$f" &
      while [ "$(jobs -r | wc -l)" -ge "$JOBS" ]; do wait -n; done
    done
    wait

    bad=0
    for r in "$work/res"/*; do
      [ -f "$r" ] || continue
      [ "$(cat "$r")" = ok ] || { cat "$r"; bad=1; }
    done
    [ $bad -eq 0 ] && echo "sanitizers clean"
    exit $bad

# What `--rc-check` cannot see and `--sanitize` cannot either. The positive
# reference-count path is a plain increment by design, so a counted value that
# reaches two threads loses an update, and what that produces is a use after
# free rather than a wrong number. `tsllvm:parallel` and `node:worker_threads`
# both rest on the claim that no counted value ever crosses, and this is the
# only thing that can hold it.
#
# Every example that starts a thread, found by what it imports rather than by a
# list, so one added later is covered without anyone remembering. There are no
# suppressions and there should not be: a report here is a bug, and three were
# fixed by the run that introduced this recipe.
[doc("Every threaded example under the thread sanitiser")]
tsan: build
    #!/usr/bin/env bash
    set -uo pipefail
    work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
    bad=0
    files=$(grep -rl 'node:worker_threads\|tsllvm:parallel' examples --include='*.ts' \
            | grep -v '\.reference\.ts$' | sort)
    for f in $files; do
      # A worker's own file and a module a main file imports are compiled as
      # part of it rather than run on their own.
      case "$f" in */work.ts|*/echo.ts|*/main.ts) [ "${f##*/}" = main.ts ] || continue ;; esac
      d="$work/$(echo "$f" | tr '/.' '__')"
      if ! ./target/release/tsllvm build --tsan "$f" -o "$d" 2>"$d.err"; then
        # A program that names a thread surface and is refused by this compiler
        # is `conformance.sh`'s business rather than this recipe's.
        continue
      fi
      "$d" 20 >/dev/null 2>"$d.tsan"
      n=$(grep -c 'WARNING: ThreadSanitizer' "$d.tsan")
      if [ "$n" != 0 ]; then
        echo "FAIL  $f: $n data race(s)"
        grep -A 6 'WARNING: ThreadSanitizer' "$d.tsan" | head -8
        bad=1
      else
        echo "ok    $f"
      fi
    done
    [ $bad -eq 0 ] && echo "no data races"
    exit $bad

[doc("The timing table; needs a quiet machine to mean anything")]
bench runs="7":
    RUNS={{runs}} ./benchmarks/run.sh

[doc("Peak RSS and bytes live at exit, against bun and node")]
memory:
    ./benchmarks/memory.sh

# What a burst cannot see: a rate that falls off over minutes, a resident size
# whose slope is not flat, and what a request costs in processor time rather
# than in wall clock. Minutes rather than seconds, so it is not in `ready`.
[doc("The API under sustained load: drift, CPU per request and memory")]
soak minutes="2":
    MINUTES={{minutes}} ./benchmarks/todo/soak.sh

[doc("The gate: everything that must pass before a commit")]
ready: clippy abi test conformance types pg testrunner reproducible rc runtime _linux verify values napi sanitize tsan tui _gfx
    @echo "ready"

[doc("Delete build output")]
clean:
    cargo clean

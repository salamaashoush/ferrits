# gate

Every check this project holds itself to, in one runner. `just check` is the
inner loop and `just ready` is what a commit needs; `just bench` is the
benchmarks. This file is what was decided, why, and what it measured.

## What it replaced, and what that cost

The gate was eighteen `just` recipes run one after another, most of them a
shell script of its own. On a 32-thread machine with nothing else running it
took about 13 minutes; on a laptop, or beside another worktree's run, half an
hour. Timed recipe by recipe:

    tui            621s   17 scenes built --release --sanitize, one after another
    reproducible   140s   inert: hashing the same error message 4,200 times
    runtime        108s   every runtime unit compiled once per test, serially
    test            88s   extensions and wasm compared one at a time
    rc              46s
    types           32s   211 probes, serially
    conformance     30s
    verify          23s
    tsan            13s
    (the rest)      35s

Three things were wrong, and none of them was the work itself.

**Every program was built `--release` for every check.** A `--release` build
is 2.4 seconds for a 15 KB program, almost all of it the LTO link against the
runtime's bitcode; the same program at the default `-O1` builds in 0.11
seconds, and the compiler's own note in `crates/ferrits/src/main.rs` says it runs the same.
`--release --sanitize` was worse: the sanitised runtime cannot be
`--gc-sections`'d, so every such build re-optimised the whole runtime, 42
seconds a program even for hello world. That one combination was ten of the
thirty minutes.

**Nothing was shared between checks.** `test.sh`, `conformance.sh` and
`rc-test.sh` each compiled the same programs again, and each ran node again
for the same file, whose answer had not changed since the file was written.

**Gates ran one after another, and inside most of them programs did too.**
The scripts that were parallel were parallel with `jobs -r | wc -l` in a
loop, which is a fork per poll.

And one gate was not checking anything. `reproducible.sh` had put `emit`
after `--release` since the day `--release` was introduced, six hundred
commits earlier; the compiler read the word as a file name, and the script
hashed "no such file" 4,200 times a run and called it reproducible.

## The shape

Test262 is disabled in the default gate. `cargo gate ready --test262
/path/to/test262` explicitly adds it after the normal checks and writes a
separate `last.test262.json` report beside the ordinary report.
`cargo gate test262 /path/to/test262 --json target/gate/test262.json` attempts
every test in a local Test262 checkout. `-k` selects paths or variants;
`--profile ready` uses release program builds. The checkout is not modified.
Python 3 reads metadata through Test262's own packaging parser; Rust runs the
checks through the existing scheduler, compiler cache and process timeouts.
Files containing `_FIXTURE` are dependencies rather than standalone tests.
Strict, non-strict, module and raw variants follow the upstream flags. There
is no feature filter, including for staging or ECMA-402.

This command currently exits unsuccessfully because its environment is
incomplete. It preserves the upstream assertion harness and executes every
successfully compiled program, but cannot yet install Test262's global script
environment and host API. Even an exit-zero program is classified as
`executed-host-incomplete`. A compiler error is never accepted as an expected
negative result without phase and exception-type evidence. Reports retain
metadata, source revision and dirty status, selection counts, diagnostics and
the host limitations. These are execution diagnostics, not certified passes.
The ordinary `ready` profile does not implicitly download or run this external
corpus; the runner's own regression tests run in the workspace unit group.

One Rust binary, `cargo gate`, a workspace member with the compiler's lints
and two dependencies the compiler already carries. It is not the compiler's
own test runner on purpose: a gate that tests the compiler with the thing
under test can pass because of the bug it is looking for, and the old
`testrunner.sh` said so in its header.

**A check is a name in a group and a body that answers pass, fail or skip.**
`groups/` holds one module per group and each returns its checks; `main.rs`
lists the groups and says which profile runs which. The scheduler runs every
check on a pool the width of the machine, longest first by what it took last
time, so the tail of a run is short checks and nothing waits on a gate that
happened to be listed earlier.

**Everything is remembered by content.** Four kinds of thing, each under a
key that is a hash of everything the answer depends on, so there is no
invalidation because there is nothing to invalidate:

- what node, bun or tsc said about a source file: keyed on the engine's path
  and version, the file and every file it reaches, its stdin and arguments;
- the binary the compiler produced: keyed on the compiler's bytes, the
  toolchain, the source closure and the flags;
- what that binary printed: keyed on the bytes of the binary and its input,
  which is what makes a compiler change that leaves a program's binary
  identical leave its result known without running it. The `reproducible`
  group is what makes this key mean anything;
- an object of the runtime for the C tests: keyed on the source, the flags
  and every header.

Execution results also depend on the host boot, working tree, inherited
environment and available parallelism. Native, Node and Bun runs share that
context in their keys; compiler and type-checker artifacts retain their own
keys. A cached OS result must not survive a reboot with different host facts.
Without a stable boot identifier, execution results are reused only within
the current gate invocation. PTY golden checks remove inherited color
overrides before setting their fixed terminal and truecolor environment.

Entries are swept by age. `just cache` shows what is held.

**Two profiles, one difference.** `check` builds programs at `-O1` and
`ready` at `--release`; both run every group, and `ready` adds the
container gate. `--sanitize` and `--tsan` builds are `-O1` under both,
because the sanitised LTO link finds nothing the `-O1` build does not and
costs a hundred times more.

**One run of a program at a time, whichever build.** The fixtures write
files beside themselves and in the working directory, and two builds of one
fixture running together found each other's directory half made. Different
programs still run together.

**Node is asked twice before it is believed.** Node under load now and then
loses a worker's last line; a comparison that fails asks node again past the
cache, and if node's second answer differs from its first the check is
decided on the second and the cache corrected.

**The machine is shared.** A slot per core, held with a file lock while a
check runs, and the slots are shared by every gate on the box: two runs in
two worktrees each get half the cores rather than each taking all of them.
`FERRITS_GATE_SLOTS=0` turns it off.

## What a fixture may say

A `// name: value` line anywhere in the file. The names are a closed set
and a hyphenated name that is not one of them fails the file, so a
misspelling cannot become prose that holds the file to nothing.

    stdin: one\ntwo\n          what to feed a program that reads its input
    args: data.json            what to run it with, paths beside the file
    exits: 3                   the status it exits with on purpose
    engines-only: <why>        this compiler declines it; node runs it
    not-in-conformance: <why>  no engine can be compared against
    engine-lacks: node X       node has not shipped X; not compared
    tsc-diverges: TS2345       tsc reports this; the code must still fire
    ferrits-refuses: <message>  declined, and the message is pinned
    tsc-rejects: TS2322        tsc refuses it and this compiler must too
    output-diverges            exit status compared, output only non-empty
    irreconcilable             a divergent program no flag reconciles
    turns: 40 80               the two sizes the leaks group runs it at

## The groups

    abi           the runtime's C surface against the table the emitter declares from
    clippy        cargo clippy, every lint denied, the runner included
    unit          cargo test across the workspace
    tsc           every example clean under tsc --strict
    conformance   every program's output and exit status are node's
    types         each type-system construct against tsc, and what is still refused
    rc            every program agrees with itself under --rc-check
    leaks         live bytes at exit are flat in the turn count
    ir            the IR through the LLVM verifier at -O0, -O2 and -O3
    reproducible  the same source compiled twice is the same module and binary
    testrunner    node:test and ferrits test, against node running the same files
    runtime       the C tests for the runtime's memory operations
    sanitize      every example under the address and UB sanitisers
    tsan          every threaded example under the thread sanitiser
    tui           golden escape streams, grapheme widths, every TERM
    verify        every benchmark byte-identical to node
    performance   core instruction counts and native/Bun timing regression limits
    pg            what postgres refuses about a program, decided while compiling
    gfx           the pixel-free half of the graphics gate
    audio         Web Audio against Chrome's own in a page, and the pinned IDL
    media         the Web media APIs against Chrome's page, and each pinned IDL
    webgpu        the pinned WebGPU IDL against the package, and the device fixtures
    values        value-style code allocates nothing
    napi          a Node-API addon linked while compiling, byte-identical to node
    linux         the runtime compiled and run on linux in a container (ready only)

`conformance` now compares the exit status as well as the output, which the
scripts did not; the contract in `AGENTS.md` names both. The C tests get the
runtime's unit list from the compiler's own `runtime_units`, linked as a
library, rather than from `sed` over
`crates/ferrits/src/main.rs`.

## What it measures now

The same machine, the same 2,793 checks:

    check, warm cache                    28s wall
    check, after a compiler change       57s wall   (every binary rebuilt at -O1)
    ready, after a compiler change       85s wall   (every binary rebuilt --release)
    one group, warm                   0.1 to 5s

The old gate on the same machine was 13 minutes. Two thirds of the remaining
`ready` time is the `rc` group's 760 LTO links, which is the cost of the
shipping configuration and not of the runner.

## Benchmarks

`just bench` measures every case in `benchmarks/bench.toml` against node,
bun and the suite's reference where it has one. Two numbers per case: the
milliseconds the program prints for its own inner loop, the median of N rounds
interleaved across engines so a busy machine hurts every engine alike, and
for the binaries this compiler built the instructions retired in user mode
from `perf stat`. Instructions move by a tenth of a percent between runs
where wall clock moves by ten, so a one percent change is a change in the
code and not in the weather; they are what the regression signal keys on,
which is what rustc-perf does and for the same reason. The `noise` column is
how far the slowest round was above the fastest, and a wide one is a reading
to take again.

Every engine's last line is a checksum held to node's, so a case that got
faster by doing less work is reported rather than believed.

    just bench                       every measured suite
    just bench suite dispatch        two suites
    just bench fib                   every case whose name contains it
    just bench --save main           keep this table under a name
    just bench --against main        compare, and flag what moved past 1%
    just bench --with /path/ferrits   a second compiler in the same rounds
    just bench --fail                exit 1 on a regression, for a script

Baselines live under the cache as `bench/<name>.json`; `last` is written on
every run.

`just performance` runs the core language regression gate. It also runs in
the default `just ready` profile, with the worker slots reserved so other
checks do not compete with its measurements. It requires Linux `perf` counters
and Bun, plus `taskset` to pin every engine to the first two allowed CPUs.
The second CPU lets the JIT engines compile in the background. Missing
counters, missing cases, a missing baseline, changed benchmark
inputs, or a checksum disagreement fail the gate.

The core cases cover arithmetic, arrays, object fields, class dispatch,
closures, dynamic calls, generic helpers, union narrowing, default/rest
arguments, allocation, promises, and maps with typed or boxed keys and values.
Each process warms its kernel before timing it. Five rounds alternate native,
Node and Bun runs. Native instruction counts may increase by at most 1% over
the reviewed baseline; median native time divided by Bun's time may increase
by at most 10%. The `bun/ts` column reports Bun's median time divided by native
time: `2.00x` means native is twice as fast. Staying within a regression limit
does not mean the 2–3x speed target has been met.

The baseline is `benchmarks/core/baseline.<architecture>.json`. To create a
candidate, run `just bench core --runs 5 --json /tmp/core-baseline.json`.
Review the results and source changes before replacing the tracked baseline.
The gate never updates its baseline or the cached `last` table. An explicit
benchmark comparison can use the same rules with
`just bench core --gate --against benchmarks/core/baseline.x86_64.json`.

## What programs are refused for

`just refusals <entry>...` is a measurement and not a check: nothing passes
or fails. Each program named is checked by the built compiler, a process
each with its address space bounded, and what it is refused for is counted
by the line of the compiler that refused it, the rule in the way of the most
programs first. Every line goes to `target/gate/refusals.txt` under its
rule. `docs/design/checker.md` says why the unit is the line and not the
message.

## Found on the way

Three bugs the old gate could not see, found by running everything at once:

- The console's line buffer in `runtime/sys.c` was one static for the
  process. A worker's `console.log` and the main thread's shared it, and the
  main thread's line was written twice, the second time from the worker's
  flush. It is thread-local now, and the standard streams take a lock around
  a write, which `tsan` had not reported because the two accesses were
  never close enough in its history.
- The compiler hashed the absolute path of every runtime source into the
  archive key, so a cache under `FERRITS_CACHE_DIR` never matched the default
  one and rebuilt the runtime; the key is the relative path now.
- `reproducible.sh`, above.

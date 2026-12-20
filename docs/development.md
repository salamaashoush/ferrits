# Working on ferrits

`AGENTS.md` is what the compiler is and how its pieces fit. This file is how
work on it is done: the rules a session follows, the measurement traps that
have already cost hours, the external programs it is measured on and where
each push stands. All of it was learned the hard way, and most of it was
learned more than once. It applies to a person and to an agent alike.

## Rules for a session

**The goal is compiling more of what `tsc` accepts, correctly and fast.**
Progress is refusals on real programs (`just refusals`), then the program
running with node's output, then running faster than bun and as fast as the C
or Rust equivalent. Matching `tsc`'s printed types, a score on its test corpus,
or a harness beside the compiler is not progress.

- **A site `tsc` accepts is never a wall.** `docs/design/*.md` records what
  was decided at the time, and a refusal message is the current state, not the
  ceiling. Read a refusal's stated reason and check which question it answers
  before believing it: "every property key is a string" said nothing about
  what a `symbol` value is, and building `symbol` took one runtime unit and
  five table arms. A refusal that names its construct is worth writing on the
  way to removing it, never instead. Do not add refusal fixtures for programs
  `tsc` accepts.
- **Measure before refusing or recording a block.** Run `node -e` and look at
  what node answers. Repo prose has been wrong in both directions:
  `tls.getPeerCertificate` was one interned shape although a doc said
  otherwise, while `http2.getUnpackedSettings` looked buildable and is not,
  since node enumerates in payload order. A refusal carries a number or a
  measured behaviour in its message.
- **Fix a found bug in the same task.** A refusal is safe to ship and still not
  the bar. Never write the workaround into a comment, trim a repro so it
  passes, or end a turn with a reproduced bug listed as "found, not fixed".
  Library code under `lib/` is the compiler's test suite: when it fails to
  compile, read the failure as a compiler bug first. Go straight to the cause;
  running an old binary to see who introduced it is wasted time unless a
  bisect is the fastest route to the cause.
- **TypeScript first for runtime surfaces (`docs/design/runtime.md`).** Write
  new Node/Web/ECMA APIs in TypeScript under `lib/node/` (`NODE_SOURCES` or
  `NODE_OVERLAYS`) or `lib/global/` instead of adding C + `api/*.rs` +
  `rt/*.rs` + `TsRec*` boilerplate. Only raw OS syscalls, allocator/RC/loop,
  pthreads/atomics, hot SIMD kernels, and vendored C shims belong in
  `runtime/*.c`. `just abi` ratchets `MAX_RUNTIME_C_UNITS` to enforce this.
- **Never regress the real-world corpus (`just corpus`).** Before committing
  any change to `crates/checker/`, `infer/`, `build/`, or `emit.rs`, run
  `just corpus` (which runs automatically inside `just check` and `just ready`
  when `~/Workspace/vendor/` is present). `unjs/upm`, `std-env`, and `hono-app`
  must stay at 0 errors, and `zod/mini` must never exceed its ratcheted count.
- **Biggest rule first, by mechanism.** Start from the top row of
  `just refusals` over the corpus, split it by message shape, fix the largest
  cause, re-run and report the delta. Check first whether the top rule is a
  cascade from an error elsewhere. A fix is a mechanism for a rule (the check
  stage taking over a rule, a reservation generalised, a representation cell
  filled), not an `if this callee and this argument` branch in `infer/call.rs`.
  A compiler crash, hang or memory blowup on a real program is a bug of the
  first rank.
- **Compile time, not run time.** Where the type is known at the site (an
  `as T` target, an annotated destination, a tuple position), specialise the
  lowering from it. A run-time kind check, tag dispatch or walk over an
  `unknown` tree that reaches node's answer is the approximation the project
  exists to avoid. Where the information is genuinely absent while compiling,
  that choice is the maintainer's: ask.
- **Mature designs, never another engine's tricks.** When another engine is
  faster, profile our own output and find where the instructions go. Fix it
  with designs from Rust, Swift and the literature (ownership and moves,
  borrows, guaranteed parameters, retain/release motion, OSSA-style effects,
  Perceus). Another engine is a measuring stick, never a source of mechanisms:
  honouring scriptc's `ProgramLifetime` marker and a `CLONE_VM` exit helper
  won a benchmark and were reverted. Ask before adopting any outside design.
- **Pull a measuring stick before reading it.** The other compilers change
  weekly: pull each clone under `~/Workspace/vendor/` and fetch the latest
  release or canary binary before saying anything about one. A clone two
  months old said bun compiled to bytecode; bun's canary has
  `bun build --compile --aot`, and it served a `node:http` request in 18.2k
  instructions against 63k here. `benchmarks/server/instructions.sh` takes
  `SCRIPTC=` and `BUN=` for the comparison.
- **Speed first, then size, and size never costs speed.** Hot paths have no
  per-call allocation. Slow paths (printing, `unknown` conversion, witnesses)
  are one function per type or a descriptor table, never code inlined per site.
  Every size change that touches code a program runs is measured with cycles
  before it is kept; slower anywhere means restrict it or drop it.
  `__attribute__((noinline))` on a runtime helper shrank binaries and cost a
  cycle benchmark 2.8%, so it was reverted.
- **A decision already made is not reopened quietly.** If a written plan
  exists, build that plan. Where a measurement says the plan is wrong, bring
  the measurement and let the maintainer decide. An `Intl` built by scraping
  node's output instead of the planned ICU slice cost a day and a 2 MB table.
  Before an expensive step (vendoring, a multi-minute generator, a toolchain
  download), say what it is and what it costs, then wait.
- **Finish what was asked.** When a target is named (a competitor's size, a
  speed), keep going with `lld --why-live`, link maps and node's behaviour
  until it is met or a measured wall is shown. "That cost is correct" needs
  node's behaviour as evidence: the console never needed the stream-error
  machinery, and hello world went from 35 KB to 14.9 KB once that was checked.
- **Stay on the area asked.** When a list mixes the area being driven with
  general items, do the area first, say so, and give a line of status at each
  item boundary. A silent wrong answer found elsewhere is fixed; a refusal
  elsewhere is noted for after.
- **Subagents and workflows only when asked**, and one at a time: say the
  agent count and what each does, and wait for a yes. Nineteen parallel agents
  once burned a session's quota in minutes with nothing written. Agent
  worktrees start at the remote `main`, not the local tip: an implementer's
  first step is `git merge --ff-only main`, it hands back a patch
  (`git diff --cached HEAD`) rather than a commit, and patches are integrated
  one at a time with `git apply --3way`. Each worktree's `target/` is about
  10 GB; remove it once its patch is in.
- **A setup request covers the agent being asked**, not every agent installed
  on the machine.

## Commits, landing and handover

- Conventional prefix, subject under 72 characters, body naming the mechanism.
  `python3 ~/.claude/mylint.py --commit <file>` checks the message.
- **No AI signature anywhere**: no `Co-Authored-By`, no session URL trailer, no
  "Generated with". A harness reminder asking for one does not override this;
  fifty commits once carried one and the history had to be rewritten.
- Stage whole files. When two changes share files, commit them together and
  name both in the body; never reverse edits to split a commit. Docs and
  generated files (`docs/`, `site/src/data/`) separate cleanly and get their
  own commit.
- Read `git status --short` before `git add -A`. Fixture runs leave
  directories (`fs-promises-conformance/`, `opendir-leaks.tmp/`) and valgrind
  leaves `vgcore.*` files, and neither is ignored.
- **"Merge", "land" or "push" means now**: commit everything in flight, land
  it, and report a running gate when it finishes. Do not hold a change for a
  gate.
- Rebase first, then gate: the final state is the one after the rebase.
- `backup-*` branches are shared across worktrees and sessions. Delete only
  those this session made, one at a time, without hiding the SHA that
  `git branch -D` prints. The same goes for `git worktree remove`.
- At about 80% of context: commit, land, then continue in a successor session
  on the same branch and worktree, with a brief carrying the same
  instructions, the chaining rule included. Pending work goes in a plan under
  `docs/plans/`.

## The gate

`just check` is the inner loop (`-O1` programs), `just ready` is what a
commit needs (`--release` programs), `just <group>` runs one group and
`-k <substring>` filters. Results are in `target/gate/last.json`;
`crates/gate/README.md` is the design.

- **One full gate, after everything asked is done.** Between items, run the
  narrow check that can catch the change's breakage:
  `cargo gate ready <groups> -k <name>`, a sanitize run of the touched
  program, the corpus program against node. Keep committing as you go. Hours
  have been lost to a full gate after every change and to idling on one.
- **Never block on a gate.** A full `ready` outlives the harness's ten-minute
  background limit, so detach it and arm one waiter:

      setsid nohup bash -c 'just ready > ready.log 2>&1; echo "READY_EXIT=$?" >> ready.log' </dev/null >/dev/null 2>&1 &
      echo $! > gate.pid

  Read `READY_EXIT=` from the log. A backgrounded `just ready | tail` reports
  `tail`'s exit status, not the gate's. Never edit source while a gate's cargo
  build could see half-made edits; while one runs, iterate with
  `CARGO_TARGET_DIR=<elsewhere> cargo build --release`, since the gate always
  runs `target/release/ferrits`.
- **Never `pkill -f "just ready"` or `pgrep -f` with a pattern that matches
  your own command line.** Other worktrees run gates too. Kill the pid you
  recorded.
- `just clippy` and `just abi` before any `ready`. `just clippy` is
  `--release` with the project's `-D` list, and `redundant-clone` only fires
  there; a plain `cargo clippy` passes code it rejects. Use the `just` recipe,
  never a guessed cargo equivalent.
- A helper the compiler emits a call to is `ts_`-prefixed however internal it
  looks; `tsi_` is for what only the runtime calls, and the ABI check skips
  `tsi_` names.
- A new worktree needs `bun install` before its first gate, or `conformance`
  fails with "no tsc".
- **Make a timing-sensitive fixture deterministic under node first**: ten node
  runs give one output, then ten compiled runs match it. `watch_file.ts` cost
  two full gates by being flaky under node itself.
- Gate artefacts seen under load, each passing alone: `values` timing out at
  600 s, sanitize and napi compile timeouts, a runtime test failing to link
  because the archive cache evicted mid-run, `browser/combinator_order.ts`,
  the leaks `child_process` fixture. A fixture that crashed leaves its working
  directory behind, and the next run fails on `EEXIST`; remove the debris
  before reading the failure.
- Environment groups skip rather than fail without their inputs: `canvas` and
  `webgpu` need `FERRITS_DAWN_LIBRARY` and `FERRITS_SKIA_LIBRARY`
  (`docs/design/canvas.md` has the shim's build line), the threaded wasm
  checks need `FERRITS_WASMTIME_THREADS` naming a wasmtime between 37 and 44,
  and `media/decode_h264` needs a working hardware decoder.

## Build and measurement traps

- **`runtime/*.c` and `lib/**/*.ts` are packed into the compiler binary.**
  After editing either, `cargo build --release` before anything else, or you
  measure the old C or compile the stale TypeScript unpacked under
  `~/.cache/ferrits/runtime/<hash>/lib/`, with errors naming that path.
- **Measure at `--release`.** A plain `ferrits build` is `-O1`; every recorded
  number is `-O3`. An `-O1` build read against a recorded number looks like a
  lost vectorisation and a 2x regression.
- **Cycles and instructions, not wall clock**: `perf stat -e
  cycles:u,instructions:u`, minimum of at least three runs, both numbers
  quoted. Same instructions and more cycles is code placement, and it moves
  with the next unrelated change; more instructions is real work. To compare
  two builds without the alignment lottery, link both with
  `-Wl,-mllvm,-align-loops=64` (lld) and never ship the flag.
- **Interleave**: run `old; new; old; new` in one loop and take each row's
  minimum. Anything inside 5% needs a mechanism before it is believed.
- **A change meant to be free is proved by byte identity**: build every
  benchmark and example with the old and new compiler (old from a
  `git worktree add --detach <sha>` with its own `CARGO_TARGET_DIR`) and `cmp`
  the binaries.
- **The representation decides the loop.** A helper answering an integer must
  answer `Repr::Int` in `infer/repr.rs::rp_call` as well as in the builder. x86-64
  has no callee-saved xmm register, so a double accumulator is spilled around
  every call: 3.72 ns against 1.25 for the same instructions.
- **LTO inlines runtime slow paths into every generated function.** When a
  generated family is larger than its MIR suggests, disassemble one member and
  look for inlined runtime bodies; prefer generating fewer callers.
- **LLVM invariant metadata does not fit** a once-stored slot or a global:
  `!invariant.load` on a slot that holds null until its one store is UB, and
  LICM cannot see `invariant.start` on a constant address. Hoist in the MIR
  (`rc::hoist_stable_loads`).
- **A `ferrits.toml` in any parent of the entry applies.** A stray
  `cflags = ["-g"]` once made every measured binary ten times larger.
- **ETXTBSY**: a child forked by any thread inherits every open descriptor
  until it execs, so write a binary to a staging path and `rename` it in.
- **A vendored unit's defines go in two builds**: `src/main.rs` and
  `runtime/tests/run.sh`. Without them the linker blames
  `libtsruntime.a: file format not recognized` rather than the missing symbol.
- **The cache is bounded** (`crates/ferrits/src/cache.rs`: archives 8 GB,
  runtime trees 32). `ferrits clean` is the answer to a full disk, and any new
  cache directory needs a size or count bound, not only an age.
- **Editing through a heredoc**: a `\` at a line end inside a
  `python3 - <<'EOF'` string is Python's own continuation and never reaches
  the file. Read the result, not the script. One long script full of asserts
  that fails part way writes nothing, silently.
- **Revert a scratch patch surgically.** `git checkout -- <file>` on a file
  that also holds real edits throws them away; remove the patch's own lines
  and grep that they are gone.
- **The CLI is user-facing only**: `build`, `run`, `check`, `test`, `clean`.
  Anything only the gate needs goes through the library into `crates/gate`,
  never a hidden subcommand.
- **Read the primary source before designing against it.** Clone it to
  `~/Workspace/vendor` and grep it: the LLVM tree settled the invariant
  question in minutes after an hour spent guessing, and Chromium's FFmpeg
  fork differs from upstream in ways that change a page's answer. For a
  narrowing `tsc` makes and the check stage does not, diff the port against
  `typescript-go/internal` before adding a rule.

## The corpus and the reference clones

Nothing measured lives inside the repo apart from `tests/corpus/effect/`,
whose `node_modules/effect` is a symlink into the clone. Everything below is
under `~/Workspace` on the Linux machine; clone the same commits on another.

| Program | Where | Commit | Measured by |
|---|---|---|---|
| upm | `vendor/upm` (github.com/unjs/upm) | `5efd6ba` (v1.4.0) | `ferrits check src/upm.ts`, distinct `file:line` errors; then a run against node |
| Effect | `vendor/effect` | `effect@4.0.5` (`7f524e25c`) | `just refusals tests/corpus/effect/*.ts` |
| Hono | `vendor/hono`, entry `vendor/hono-app/hello.ts` beside a `tsconfig.json` of `strict` alone, Hono's own setting | `e2740d5` | `just refusals` |
| clap-ts | `clap-ts` (github.com/salamaashoush/clap-ts) | `3a779ed` | `examples/todo.ts`, output against bun |
| std-env | `vendor/std-env` | `50dc652` | `src/index.ts`, every export against node |
| itty-router | `vendor/itty-router` | `ec4264f` | `examples/custom-router-props.ts` |
| tsc-ts | `vendor/tsc-ts` (github.com/vercel-labs/tsc-ts) | `f43cb6b` | `docs/plans/tsc-ts-performance.md` |
| typescript-go | `vendor/typescript-go` | `89d5d5b2` | the rules `crates/checker` ports; its `internal/bundled/libs` feeds tsc-ts |

`just refusals <entry>...` counts what the compiler says first;
`cargo gate refusals --through` (or `FERRITS_NO_CHECKPOINT=1`) reads past a
declaration refusal into the bodies. The census sets `FERRITS_NO_INSTALL`,
because a plain `ferrits check` on a tree with an unresolved bare import runs
that tree's package manager and edits its lockfile. For upm:

    cd ~/Workspace/vendor/upm && FERRITS_NO_CHECKPOINT=1 FERRITS_MAX_ERRORS=100000 FERRITS_NO_INSTALL=1 \
      <ferrits> check src/upm.ts 2>&1 | grep -E '^[^ ].*: error:' \
      | sed -E 's/^([^:]+:[0-9]+):[0-9]+:/\1:/' | sort -u > upm-<tag>.txt

Compare two tags with `comm`. A scratch copy of upm (its sources plus a
`node_modules` symlink) checks in half a second, and appending probe functions
to it is the fastest way to find a refusal's cause. upm sizes its worker pools
from `cpus()`: confirm `UPM_PHASES=1` reports `threads=`, and after runtime
changes run a cold `nuxt` install from `vendor/upm/bench/fixtures` under
`--tsan` expecting no reports. A compiled upm that passes may simply not be
running the threaded paths.

Other reference clones under `~/Workspace/vendor`: `llvm-project` (sparse:
`llvm/lib/Analysis`, `llvm/lib/Transforms/Scalar`, `llvm/docs`),
`chromium-152`/`chromium-154` and their per-area slices,
`ffmpeg-chromium-2b68d2ba` (Chrome 152's pinned FFmpeg; it disables Matroska's
`skip_samples` and LZO), dav1d, libvpx, libaom, dawn.

## Oracles and machine setup

The Linux workstation is Arch (Omarchy, Hyprland, 4K). What it carries that a
gate or a measurement reaches for:

- **Chrome oracle**: `just chrome` fetches Chrome for Testing Stable into
  `~/.cache/ferrits-chrome/<version>/`; `FERRITS_CHROME` overrides. The harness
  runs `--headless=new --disable-gpu`, so H.264 decodes through FFmpeg, HEVC is
  unsupported and nothing decodes in hardware. A headed window with the GPU on
  is an approved oracle for hardware-only formats. Never a distribution's
  Chromium, which links system codecs. `decodeAudioData`'s resampler changes
  between versions 152, 154 and 155.
- **Firefox**: `FERRITS_BROWSER=firefox` with `FERRITS_FIREFOX` or a tarball
  under `~/.local/share/firefox-*`; Safari has no headless mode and cannot be
  run on Linux.
- **wasm**: wasi-sdk 34 (`WASI_SDK_PATH` or `~/.local/share/wasi-sdk-*`), never
  zig, whose clang breaks exnref exceptions; wasmtime under `~/.wasmtime/bin`;
  binaryen for `wasm-opt`.
- **Canvas and WebGPU**: Dawn and the Skia shim under `target/`, named by the
  two environment variables above.
- **MPEG-4 audio streams** for AAC work come from ISO's public 14496-26
  conformance set; test against Chrome's answer, not `referencesWav`.
- **Screenshots**: a raylib program's own `window.screenshot(path)` after
  flushing rlgl, or `hyprctl clients -j` for geometry and `grim -g`.
- `perf`, `strace` and `ulimit -v` are Linux tools. On macOS the instruction
  counts come from `/usr/bin/time -l` (instructions retired and cycles
  elapsed, which the `performance` group reads) or Instruments' CPU Profiler
  (`xctrace`), and the numbers recorded in these docs are Linux x86-64
  numbers: compare a macOS measurement only with another macOS measurement.
  A Mac cannot pin a process to a core, so its `performance` gate compares
  instructions against `benchmarks/core/baseline.macos.aarch64.json` and
  leaves the time against bun out of the verdict.
- **The Mac's gate needs**: SDL3 from Homebrew (the link adds Homebrew's
  `lib`), zig for every `--target` build including the cross-target unit
  tests and the IR the `linux` group hands its container, wasi-sdk 34 for arm64 macOS under `~/.local/share/wasi-sdk-34`, and
  a running colima for the `linux` group. The default colima VM of 2 CPUs and
  2 GiB is too small for the container's build; it runs at 8 and 16 GiB. Its
  own ledger is `site/src/data/ledger.macos.json`, because node's surface
  differs by OS.

## Where each push stands

Each line is as last recorded; re-measure before building on it.

- **upm** (since 2026-10-01): from 749 refused lines to a full compile on
  2026-10-14, with the builder's cost the problem (rc and verify took 414 s
  then). The worker pools run since `cpus()` was fixed on 2026-10-16; a
  binary-size push followed. Remaining work is speed against node.
- **Effect**: `Object.create`, constructor functions and `Pipeable.Class`
  are built; on 2026-10-17 `basic.ts` read 3,266 census lines, most of them the
  overloaded `pipe` dual and `expected/found`. The next prototype gap is
  objects created inside generic factories, which need a class per
  instantiation.
- **Hono**: past every declaration again on 2026-10-20 once a recursive alias
  reached through a conditional type lowered as infer's own sum; bodies read
  152 lines over 36 rules, led by `expected/found` between instances of the
  generic `Context` and by indexing a union of the router's result tuples.
- **tsc-ts**: compiles and runs with identical output; the performance work
  against its scriptc build is `docs/plans/tsc-ts-performance.md`.
- clap-ts `todo` and std-env compile and match bun and node.

Decisions taken during these pushes and already written into the design
documents: an entry file's `import.meta` answers the executable
(`modules.md`); `process.version` is the pinned node version
(`contract.md`); a slot of a document that does not match its declared type is
poisoned and stops only where it is read (`contract.md`); `globalThis` read as
a record is the whole global surface.

# tsc-ts faster than its scriptc build

vercel-labs/tsc-ts is a TypeScript checker written in TypeScript, shipped as a
native binary built by scriptc 0.3.5. The objective is that tsllvm compiles it
unchanged, with node's output, and the result runs faster than scriptc's
build. It compiles and its output is identical; it is not yet faster.

The rule for this work, set after two scriptc mechanisms were copied and
reverted: profile our own output, find where the instructions go, and fix it
with designs from mature compilers (Rust's ownership, Swift's OSSA and
side-effect analysis, Perceus). scriptc is the measuring stick and never a
source of mechanisms; any outside design is asked about first.

## Where it stands (2026-10-18)

On `tsc-ts -p . --noEmit` over tsc-ts's own source, Linux x86-64:

- tsllvm: 12.14G instructions, 111 to 123 ms.
- scriptc: 11.87G instructions, 90 to 103 ms.
- After the scriptc mechanisms were reverted the starting point was 12.77G
  and 120 to 135 ms.

By phase the two are now even: parse done at 33 to 38 ms against 35, all
checked at 95 to 103 ms against 94 to 102. The rest of the wall gap is about
19 ms between the last write and exit, which is the kernel unmapping about
500 MB: objects 244 MB, string headers 85 MB, array headers 93 MB, plus map
tables. scriptc hides that with a `CLONE_VM` child that frees after the parent
exits, and that design was rejected; the honest lever is a smaller heap.

With counting removed entirely (`tsc-ts/norc.patch`, a measurement hack and
never a change) the program runs about 8.2G instructions, so inline
retain and release cost about 3.96G. That is the biggest target.

What landed for this, in order:

- `perf: run tsc-ts faster than its scriptc build`: transparent huge page
  advice only under `[madvise]` (`defrag=madvise` stalls faults on
  `MADV_HUGEPAGE` regions), `ts_str_eq` split so its fast half inlines, ASCII
  blocks in the string-index seek, the vectorised UTF-16 write, `Map` grown at
  half load, `splice` with an unused result, array headers on bump chunks.
- `fix(rc): release a cell whose last read is a branch`, and three other
  fixes found on the way (http connection teardown, narrowings to
  `undefined`, `spawnSync` records).
- `perf(runtime): allocate collections on first use`: an empty array or map
  owns no payload; arrays grow from 4 by doubling on malloc and realloc, a
  map's first insert makes 4 entries and an 8-slot index on the bump size
  classes (`tsi_bump_grow`).
- `perf(cycle): collect young and old generations apart`: the `TS_OLD` bit
  (bit 27 of the kind word), young collections that never promote, full ones
  that promote inside `scan_black`, `tsi_followed()` on release paths.
- `perf(rc): sink increments to the path that needs them`: Swift-style
  retain code motion, `sink_dups` after `cancel_pairs`.
- `perf(rc): keep borrows across calls that cannot take them`:
  `crates/tsllvm/src/effects.rs`, a per-body summary of which array elements
  and fields a call may remove or overwrite, solved over the call graph; a
  borrow survives a call whose summary cannot take its value out of its
  container. `docs/design/refcount.md` has the design.

Tried and reverted: letting the MIR inliner take bodies with slot locals and
cell loads. It measured 12.16G against 12.14G, neutral.

## What is next, in order

1. **Borrowed returns.** Getters retain what they return and the caller
   releases it: `getMergedSymbol` alone is about 119M instructions,
   `getResolvedSymbol` and `symbolLinks` are close behind. Infer per function
   a return provenance ("answers parameter i, or a field, element or map value
   reached from it"), and at a call site treat the result as a borrow with that
   chain, valid while `effects.rs` says nothing in the caller's region can take
   it. Map writes need their own effect key first (`MapValues`).
2. **Parameters reassigned from their own fields.**
   `source = source.regularType` in `isTypeRelatedTo` turns a borrowed
   parameter into an owned local. Following every definition in
   `container_provenance`, not just one, covers it.
3. **Parent-chain walks** (`getSourceFileOfNode`): a local defined by a load
   through itself, in a loop.
4. **Perceus reuse analysis.** A release at count one followed by an
   allocation of the same size reuses the block in place. Not started.
5. **A smaller heap**, which is the exit teardown: a smaller `TsString` header
   (56 bytes now; small strings inline as Swift's are), object headers,
   32-bit map index slots.
6. **The collector**, measured on macOS with the walk on a work list: 30 to
   37 ms of CPU a run across threads, about 3%. Of 3.3 million roots buffered,
   1.7 million are values published to the checker threads after they were
   buffered, which the collection skips but each still paid a buffering and a
   header read for; a publish that took its own roots back out of the buffer
   is the next lever. Generations help little because each object lives
   through about four collections.

The functions spending the most on counting, last measured:
`isTypeRelatedTo`, `getTypeAtFlowNode`, `someTypeIsGenericWithUnionConstraint`,
`getMergedSymbol`, `narrowTypeByBinaryExpression`, `keywordKindAt`,
`Scanner.scanIdentifier`, `getSourceFileOfNode`.

## Open bugs found during this work

- `tests/conformance/nested_generic_function.ts` leaks under `--sanitize`: a
  self-recursive generic nested function captures its own binding through a
  cell, and the collector cannot trace a cell. Either generic nested functions
  join function families, or cells become traceable (a `FieldOwner` for
  cells).
- `tests/conformance/readable_from_iterator.ts` leaks about one run in twenty
  under load: a race in the file sink's close and finish path while a write is
  still on a pool thread (`runtime/nodestream.c`, `FileSink`,
  `writable_done`). A gate can cache the failure; rerun with `--no-cache`.
- A deferred downcast (`const t = x as Sub`) throws a `TypeError` where node
  does not when `t` escapes before a subclass-only read. A divergence to fix.
- A `RegExpMatchArray` passed where `string[]` is declared is refused, and
  `tsc` accepts it. Unmatched groups are `undefined`, so the view needs a
  design.
- A server's own HTTP socket refuses `s.end()` at run time, a declared
  refusal.
- `just ready` has not run on the final state of this work. Run it, with the
  machine quiet: `performance/core` is load sensitive, and
  `media/decode_h264` needs the hardware decoder.

## How to measure

tsc-ts lives at `~/Workspace/vendor/tsc-ts` (commit `f43cb6b`); the program is
`packages/tsc-ts`. It needs the bundled lib files of typescript-go:

    export TSC_TS_LIB_DIR=~/Workspace/vendor/typescript-go/internal/bundled/libs
    cd ~/Workspace/vendor/tsc-ts/packages/tsc-ts
    TSLLVM_NO_INSTALL=1 tsllvm build --release src/main.ts -o tsc
    ./tsc -p . --noEmit
    TSC_TS_TIMELINE=1 ./tsc -p . --noEmit   # phase timestamps

scriptc's build is tsc-ts's own: `scriptc` 0.3.5 is a dependency, so
`node scripts/install-native.mjs` run inside `node_modules/scriptc` fetches
its native compiler, and `npm run build:native -w packages/tsc-ts`
writes `dist/tsc`. Its symbols read `sc_bf__x25_m83_<name>`.

`tsc-ts/` beside this file holds the scripts, all Linux and `perf` based. They
work in `$TSC_TS_WORK` (default `~/.cache/tsc-ts-perf`) and find scriptc's
binary at `$TSC_SCRIPTC` (default `$TSC_TS_WORK/tsc-scriptc`):

- `quick.sh` builds a symbolised compiler into `target/prof`, builds tsc-ts
  with it, times it against scriptc, profiles it and prints each function's
  instruction excess over scriptc's through `cmp.py` and `sc.prof`, a scriptc
  profile of the same command.
- `bench.sh <args>` runs both binaries interleaved, five rounds, and compares
  their output.
- `corecmp.sh <old> <new>` builds every `benchmarks/core` program with two
  compilers and prints the minimum cycles and the instruction delta.
- `rcsweep.sh <tsllvm> <out>` runs every conformance fixture under
  `--rc-check` against node. Seven fixtures always differ because stderr is
  captured, which is not a bug: `builtin_function_values`, `child_process`,
  `console_util`, `module_keyed_read`, `readline`,
  `rest_callbacks_and_spreads`, `stdio`.
- `norc.patch` makes the emitter skip every inline retain and release when
  `TSLLVM_MEASURE_NO_RC` is set. Apply it in a scratch worktree, build tsc-ts
  twice under separate `TSLLVM_CACHE_DIR`s, record `instructions:u` for both
  and diff per symbol: that is what counting costs each function. It leaks
  everything and is never committed.

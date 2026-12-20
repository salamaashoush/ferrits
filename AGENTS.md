# ferrits

`README.md` has the pipeline, how to build and use the compiler, and the
benchmark tables. `docs/` is the rest, and `docs/README.md` indexes it:
`docs/roadmap.md` is what is built, what is declared and refused by name, and
what comes next, with counts `just ledger` generates rather than anyone
remembers; `docs/design/<area>.md` is one design document per area, carrying
the decisions already made, the measurements behind them, and what is left.
Read the one covering what you are changing before designing against it, and
`docs/design/contract.md` before changing anything, since it is the
compatibility contract, every named divergence, and the invariants that
produce a wrong answer rather than an error when broken.

`docs/development.md` is how work on this compiler is done: the rules a
session follows, the gate and how not to wait on it, the measurement traps that
have already cost hours, the external programs it is measured on with their
commits, the machine setup the oracles need, and where each push stands. Read
it before the first change of a session. Work in flight that outlives a session
is a plan under `docs/plans/`, and `docs/plans/tsc-ts-performance.md` is the
current one.

The areas, by document. `types.md`, `classes.md` and `generics.md` are the
type system and what the closed world is worth; `checker.md` is the check
stage, `tsc`'s rules running inside the compiler, and the order infer's own
typing is replaced in. `refcount.md`,
`optimisations.md` and `unwinding.md` are the MIR passes: Perceus-style
counting, what the types buy, and table-driven unwinding with the project's
own personality. `concurrency.md` is async as state machines and the loop's
ordering rules; `threads.md` is workers as pthreads, what crosses a port, and
`ferrits:parallel`, whose callbacks are lifted into thread entry points while
compiling. `modules.md` is resolution, declaration files and cycles. `io.md`,
`http.md`, `network.md` and `crypto.md` are the runtime a server needs: the
loop, files, sockets, the HTTP server and the Streams Standard; JSON, the
request body, `fetch`, HTTP/2 and HTTP/3; node's event-shaped sockets,
WebSockets, SSE and `EventTarget`; BoringSSL, TLS as a transform on a socket,
zlib-ng, nghttp2, ngtcp2 and nghttp3.
`web.md` is the Web platform surface as a surface. `extend.md` is declaration
merging, and `sqlite.md` and `postgres.md` are the two databases with SQL
checked while compiling. `ffi.md` and `napi.md` are the two foreign-code
boundaries. `test-runner.md` and `cli.md` are `ferrits test` and the command
line with `ferrits.toml`, the cache and cross-compilation. `intl.md` is `Intl`
over ICU4C sliced per program, and `temporal.md` is Temporal as a library
behind a global with the time zone database read off the machine. `raylib.md` and
`tui.md` are the two `ferrits:` surfaces that are libraries under `lib/`,
`audio.md` is Web Audio over an engine held to Chrome's own, `media.md` is
WebCodecs and the media surfaces held the same way, and `wasm.md` is
WebAssembly compiled to LLVM.

The standard-library and node-module counts are the ledger's, which is a gate
command: `just ledger` is `cargo gate ledger`, under `crates/gate/src/ledger/`,
and it probes every member node and bun have by compiling a program that
reaches it, writes `docs/ledger.md`, `site/src/data/ledger.json` and the
counts in `docs/roadmap.md`, and the `ledger` group in `just ready` fails when
the committed JSON stops being what the compiler answers. That is Linux's;
node's surface differs by OS, so any other system writes and checks
`site/src/data/ledger.<os>.json` instead. Read the ledger
rather than trusting a number in prose. A grep over `crates/ferrits/src/api/`
is not the same question and gets it wrong in both directions.

## Type checking is a stage of this compiler

**The goal is a compiler that compiles more of what `tsc` accepts.** `tsc` is
the reference for which rules hold; it is not the product, and this project
is not a type checker. Progress is measured by refusals on real programs,
`unjs/upm` first, then Hono and Effect, with `just check` green. Nothing else
counts as progress on checking. `just refusals <entry>...` counts them by the
line of the compiler that refused, across as many programs as it is given,
so the rule in the way of the most programs is the first row and a fix is a
mechanism for a rule rather than a case for a line.

**`crates/checker` is the compiler's check stage.** It holds `tsc`'s rules,
ported from typescript-go's `internal/checker` (relations, inference, call
resolution, contextual types, narrowing, declaration merging), and it runs
over the graph the loader built: the loader's units, its module resolution
(`Unit::deps`) and its program-wide node ids. It does not read files, resolve
specifiers or have an entry point of its own, and it is not a second front
end beside the compiler.

The pipeline is four stages, and each owns one question:

- **load** (`loader.rs`): which files, parsed, and what each specifier names.
- **check** (`crates/checker`): what every node, symbol and signature is, as
  `tsc` types it, narrowing included.
- **infer** (`crates/ferrits/src/infer/`): how each checked type is held. It
  lowers a checked type to `ty::Ty` and decides layouts, integer or double,
  escape, bounds checks and the surfaces only this compiler has, and it makes
  the contract's refusals: a type with no representation is a compile error
  naming it.
- **build**: code from what infer decided.

**One implementation of each rule.** Inference, narrowing, relations and
call resolution exist once, in the check stage, and nothing keeps a second
copy for compatibility. When the check stage takes over an area, infer's
version of it is deleted in the same change, and code moves or is extracted
between the crates wherever that leaves one owner. infer's own typing
(`infer/flow/`, the type answers in `call.rs`, `expr.rs`, `check.rs` and
`decl.rs`) is being replaced this way one area at a time, each step measured
on upm's refusals. `docs/design/checker.md` has the order.

**Do not expand `infer/decl.rs`'s mutable multi-pass state machine.**
`infer/decl.rs` is being retired in favour of `crates/checker`. Never add
new coupled Pass-1/Pass-2 mutation state to `infer/decl.rs` without verifying
cycle invalidation invariants, and **always run `just corpus`** (`upm`,
`std-env`, `hono-app`, `zod`) before committing any change to `crates/checker`,
`infer/`, `build/`, or `emit.rs`. Breaking `upm` while fixing another repo is
a hard failure.

## Runtime layering: TypeScript first, minimal native core

Read `docs/design/runtime.md` before adding any runtime code.

- **Default to TypeScript under `lib/`.** Any new Node, Web, or ECMAScript
  surface that is a data structure, state machine, option parser, formatter,
  iterator, or wrapper over existing primitives MUST be written in TypeScript
  under `lib/node/` (`NODE_SOURCES` or `NODE_OVERLAYS` over
  `ferrits:internal/<mod>`) or `lib/global/` (`GLOBAL_SOURCES`), **not** in C.
- **Native C (`runtime/*.c`) is strictly Tier 1**: allocator/RC, event loop,
  pthreads/atomics, unwinding, thin OS syscall wrappers, hot SIMD/byte kernels
  (`text`, `json`, `http_parser`, `bytes`, `collections`, `regexp`, `bigint`),
  and thin shims over vendored C libraries.
- **Thin-syscall + TS overlay**: when a surface needs an OS syscall, expose
  only the minimal raw primitive in C and shape JS objects, discriminated
  unions, option validation, and errors in `lib/node/<mod>.ts`.
- **Enforced by `just abi`**: `crates/ferrits/src/abi.rs` verifies every `lib/`
  entry exists, rejects orphaned `runtime/*.c` files, and ratchets
  `MAX_RUNTIME_C_UNITS` down as C units migrate to `lib/`.

**Not this work:** matching `tsc`'s printed types (`typeToString`, annotation
reuse, renamed type parameters), raising a score on `tsc`'s own test corpus,
or a harness, a hook or an environment variable that runs the checker beside
the compiler instead of as its stage. `cargo gate tscbase` stays as a
regression check on ported rules and is not a goal. Printing exists for error
messages only. When asked to put the checker in the compiler, put it in the
compiler.

## The compatibility contract

The observable result is node's. How it is produced is ours.

**Behaviour is node's.** Output, property order, promise and timer ordering,
exit status. A program that behaves differently here has **diverged**, which is
a bug however much faster it got. `just conformance` is where that is
settled, and `just ready` runs it with everything else.

**The gate is `gate/`, a Rust runner, and the fixtures are `tests/`.**
`just check` is the inner loop: every group, programs built `-O1`, under a
minute. `just ready` is the same with every program built `--release`, which
is what ships, and is what a commit needs. Every check is cached by content,
so a second run against the same compiler is seconds and a compiler change
recomputes only the programs whose binary changed. `examples/` holds the
programs that are examples, and they are checked too; a fixture that exists
to hold the compiler to something lives under `tests/<group>/`. `crates/gate/README.md`
is the design, the directives a fixture may carry, and the numbers.
`just bench` is the benchmarks, with instructions retired as the regression
signal and a baseline to compare against; a number in a brief is one of its
tables.

**The implementation is free.** Node's internal shape is not the required
design. Its threadpool, its stream machinery and its C++ builtin boundary exist
because a JIT on one thread had no other option. Where static types, whole
program compilation or an ahead-of-time layout reach the same answer by a
shorter route, take the shorter route. That is the project.

**The surface may exceed node's.** An API node does not have is allowed, and so
is a faster implementation of one it does have. Keep a name node also has
behaving the way node's does.

**An unsupported construct is a compile error naming it.** The refusal is what
makes the freedom above safe: the alternative to a divergence is stopping,
never an approximation.

## The API surface is one table

Every method, static, global and node module is declared in `crates/ferrits/src/api/`, one
file per service, and `infer/` and `build/` both read it. A member is a
line carrying its signature and how it lowers, so the two cannot disagree about
arity, which they used to and which produced IR that verified and then
miscompiled.

Instance surfaces take the name the specification gives them, `Array.prototype`
and `String.prototype`, and statics take the bare one, `Array` and `Object`. A
service with both halves declares both in its own file.

The four ways most members lower:

- **`Rt`** calls a runtime helper, naming its arguments by position so the
  table can reorder them, drop them, supply a default, pass the receiver or its
  length, or pass a constant the source never wrote. Most members are this.
- **`Intrinsic`** is an LLVM intrinsic over doubles, which folds for a constant
  argument and is one instruction otherwise. `Math` is all of these.
- **`Custom`** names the function that lowers it, in `crates/ferrits/src/build/lower/`, for
  the ones that are control flow: `push` growing a payload, `Map.set` storing
  through an interior pointer with the counting either side. The line reads
  `Custom(lower::array::method)`, so a member with nothing behind it and a
  lowering that outlived its member are both compile errors here.
- **`Todo`** is declared and not built. A program reaching one is told which
  member is missing, by name.

The rest of `api::Lower` is narrower. `Args` is control flow as `Custom` is,
written against the member's arguments rather than the call expression, so one
function lowers the call, the member held as a value and the entry a module
behind an interface answers with. `Value`, `CustomProp`, `Const`, `Config` and
`Query` are properties: a runtime value, one the compiler builds, a constant
the target settles, and two the compilation answers. `Refused` is a `Todo`
that is a decision rather than a gap, and its sentence is what the program
gets.

A member's *parameters* may need the same treatment its result does, and
`hint` is the clause that says so: `params_from` is handed the arguments typed
before this one, which is what lets `parMap`'s callback follow the array rather
than the receiver a module function does not have. It decides only what an
unannotated lambda infers from; the `from` rule still validates the call.

A member whose result the receiver cannot describe adds `from`, naming a rule
beside it: `Object.entries` answers in terms of an object's fields and
`Promise.all` in terms of an array's, neither of which is a type. Those lines
write `_` where the signature has nothing true to say. `api::Ret` is the whole
of what a rule may reach for, and keeping that list short is what stops one
growing into a second type checker.

**That last one is the working loop, and it is deliberate.** Declare the whole
surface first, including what does not exist, then reduce the errors. It means
a gap is a sentence naming it rather than a member that silently is not there,
it makes what is left countable, and it keeps the contract: the alternative to
a divergence is stopping, never an approximation.

`just abi` is what holds the ends together, which is `crates/ferrits/src/abi.rs`
run by the gate in-process: a runtime function whose name starts `ts_` must be
in `crates/ferrits/src/rt/`'s table with a matching signature, anything internal to
the runtime starts `tsi_` instead, and every member's `Rt` lowering must name
a helper that exists and pass it the number of arguments it takes.

## Adding to the API surface

Three sizes of change, and the first is nearly all of them.

**A member on a surface that exists**, which is also what turning a `Todo` into
a built member is:

1. The line in `crates/ferrits/src/api/<service>.rs`, carrying the signature and the lowering.
2. If it calls a helper the runtime does not have, the helper in `runtime/` and
   its line in `crates/ferrits/src/rt/<service>.rs`, which sits beside the api file on purpose.
3. If its lowering is control flow rather than a call, the function in
   `crates/ferrits/src/build/lower/<service>.rs`, named by the member:
   `Custom(crate::build::lower::array::method)`.

Nothing else, and in particular no dispatch: a member the table names is found
by it. `just abi` then checks the helper exists and takes the number of
arguments the member passes it.

**A whole new surface** is three files carrying its name, and nothing
else:

- `crates/ferrits/src/api/<x>.rs`, whose `members!` is its table
- `crates/ferrits/src/rt/<x>.rs`, whose `MEMBERS` is its helpers
- `crates/ferrits/src/build/lower/<x>.rs` for whatever is `Custom`

`crates/ferrits/build.rs` reads the three directories and writes the `mod`
lines and the `TABLES` each `mod.rs` includes, so a file is a surface the
moment it exists and there is no list to forget. A file with no table, the
way `api/record.rs` and `api/libs.rs` are helpers beside the surfaces, is
a module and no table; a directory with a `mod.rs`, the way `api/raylib/` is,
contributes each of its files. One surface per file, which is why `Timeout`
and `Immediate` are files rather than modules inside `globals.rs`.

A surface a program can `import` is also a line in `MODULES`, which stays a
hand-kept list because half its entries are specifiers with no file behind
them. A new `runtime/<x>.c` is a line in `RUNTIME_UNITS` in
`crates/ferrits/src/runtime/units.rs`, whose length is written out beside it.

**A surface of this project's own** goes under the `ferrits:` prefix, and the
prefix is part of its name in `MODULES`: `normalise` answers `ferrits:tui` for
`ferrits:tui` and nothing at all for `tui`. That asymmetry with `node:` is
deliberate. node resolves `fs` as well as `node:fs`, so this compiler must too;
nothing obliges the same of a namespace this project invented, and claiming the
bare name would shadow whatever a program had at `./tui.ts` or in
`node_modules`. `module.builtinModules` and `module.isBuiltin` read
`node_modules()` rather than `MODULES`, because node has never heard of one of
these and neither may claim it has.

**A cycle between two `lib/` files is allowed where neither body reads the
other.** `plain.ts` and `zoned.ts` name each other, which is what node's own
`Temporal` looks like. The loader asks whether the importing file reads the
import *as its body runs*, so a class named only inside a method is not an
ordering constraint; a `const` initialised from the other file still is.
`docs/design/modules.md` has the rule.

**A second entry point is a worker's file.** `build_main` is every module's top
level as one body, and `build_workers` is the same walk once per file a
`new Worker(...)` names, which `Body::is_worker` marks. That flag is not
`is_entry`: `is_entry` carries `main`'s signature and `main`'s prologue, and a
worker body emitted under it segfaults on the second thread's first
instruction. What the two share is that nothing in the module names them, so
both are roots of the dead-code walk.

A thread has its own instance of every module it imports, which is node's
rule. `Graph::evaluation_order(root)` is the files a thread starting at `root`
evaluates, in order, so `main` and each `worker.N` run the top level of every
module they reach, a module both import once on each thread. `per_thread` in
`loader.rs` is every file some worker reaches, and a module binding, static or constructor
in one is emitted `thread_local`. A worker's file may be handed over as a
value. `docs/design/threads.md` has the rest.

**A surface that is TypeScript rather than a table** lives under `lib/`, which
`crates/ferrits/build.rs` packs into the binary beside `runtime/`, and it is one
of two things. `lib/@ferrits/<name>/` is a **package**: an npm package with a
`package.json` whose `exports` names its entry points, and `ferrits:<name>` is
how a program spells `@ferrits/<name>`. The loader hands that to the resolver
like any bare name, with the unpacked `lib/` as one more `modules` directory
after the project's own `node_modules`, so a program that installed
`@ferrits/tui`, published or linked from a workspace, gets that copy by the
ordinary rules and one that installed nothing gets the embedded one. There is
no path through the loader only these take; an entry point is a line in the
package's `exports` and nothing in `crates/ferrits/src/api/`. A name no package
answers falls through to the table, which is what `ferrits:parallel` and
`ferrits:raylib/raw/*` are. That is the right shape wherever the surface is a data
structure and not a syscall: `@ferrits/tui` is a widget tree, which as a table
would have been a line per method and a call boundary in the middle of every
render pass.

`lib/node/` and `lib/global/` are **not packages**. They are the source behind
builtins that happen to be written in TypeScript, and `NODE_SOURCES` and
`GLOBAL_SOURCES` in `crates/ferrits/src/api/libs.rs` say which: `node:test`,
where a suite is a tree of closures and a run is a walk over it,
`node:timers/promises`, `node:stream/consumers`, and the `Temporal` global. A
`node:` name never reaches the resolver, the same as `node:fs` does not; node
has these, so they get no package name and no second spelling.

`node:test` carries the prefix because node's does: `require("test")` is
`MODULE_NOT_FOUND`, so the bare name stays a program's own. `PREFIX_ONLY` is
where that asymmetry is written down, and `module.isBuiltin` reads it.

**A namespace of surfaces is a dotted name in the table.** `Intl.NumberFormat`
is a surface, `Intl.NumberFormat.prototype` is another, and `Intl` itself is a
third holding the two statics. `namespace_of` resolves the dotted middle and
`new_target` resolves the constructor, both in the checker and in the builder;
`Temporal` has surfaces under it and nothing at it, `Math` has members and
nothing under it, and `Intl` is the first with both.

**A surface that is a global rather than a module** is a file under
`lib/global/` and a row in `GLOBAL_SOURCES`, which maps the global's name to
it. `Temporal` is one and the WebGPU names are the rest, each of them a name
the standard puts on the global object with no module to import it from. The
loader adds the module to any file whose *unresolved* references name it, and
`module_of`, `namespace_of` and `class_value` fall back to it through one
`namespace_file` helper on each of the checker's and the builder's sides.

**A global is a namespace or a value, and which one is what its file
exports.** `Temporal` is a namespace: `Temporal.Instant` is the module's
export and the name itself is not a value. A file that exports a binding of
the global's *own* name is the other shape, and the global is that binding, so
`GPUBufferUsage.STORAGE` reads a property of an object, `x instanceof
GPUValidationError` names a class and `const d: GPUDevice` names a type.
`bind_globals` in `crates/ferrits/src/infer/decl.rs` binds the export exactly
as an `import` of the name would; nothing in the program wrote one, so the
reference resolves to no symbol of its own and `Analysis::global_values` is
where the exporting file's is.

`Temporal` gets no specifier at all. It is ECMAScript's name rather than this
project's, so a `ferrits:temporal` would be claiming one of the standard's
names under a prefix that means the opposite, and it would be a second spelling
for a thing node has one of. The dependency is filed under a key no program can
write, and a program that binds the name shadows the global as it does for
every other global here. WebGPU has both: the globals are the specification's
names and `ferrits:webgpu` is this project's package under them, one
implementation with two spellings rather than two of anything.

The library is the surface and the table is what has been decided and not
built: `namespace_of` asks the module for a name first and falls through to
`crates/ferrits/src/api/` for one it does not export. `Temporal` has nothing left in the
table, all nine classes being built, so the fall-through is there for the next
global rather than for this one. It is at the namespace level and does not
reach an instance member, so a class the library exports carries its whole
surface or the rest reads as undeclared: `toLocaleString` is the one that does,
on all eight classes that have instances. Five format through
`Intl.DateTimeFormat`, two throw the `RangeError` node throws for them, and a
`Duration` goes through `Intl.DurationFormat`.

**A member of a library's surface may live on another one**, and it is not a
row here. `Date.prototype.toTemporalInstant` answers a `Temporal.Instant`,
which is an ordinary program class with no `ty::BUILTINS` row and no `t!` arm,
so no line in `crates/ferrits/src/api/` can spell its type. What can is TypeScript, and
`crates/ferrits/src/infer/extend.rs` is already the mechanism for a member declared and
defined in a program over a surface this compiler laid out: `lib/global/temporal/`
carries both halves in `extend.ts` and the two tables carry nothing.

The loader is the other half of it. A program writing
`new Date(0).toTemporalInstant()` never writes `Temporal`, so the
unresolved-reference scan finds no reason to pull the module in;
`GLOBAL_LIBRARY_MEMBERS` is the list of member names that carry it as well, and
the four `Stats` instants are on it for the same reason. What those four needed
from the table was a number rather than a type, which is `atimeNs` and its
three siblings: node has them under `bigint: true` only, and here the plain
`Stats` carries them as well as the `BigIntStats` that option answers.

**A new builtin type** that carries no type of its own, which is most of them,
is one row in `ty::BUILTINS` holding its surface, its `dup`/`drop` pair and its
element operations, plus:

- the variant in `crates/ferrits/src/ty.rs`
- an arm in the `t!` macro in `crates/ferrits/src/api/mod.rs`, so the table can spell it
- an arm in `Display` and one in `mir::rc_managed`

Those last two are exhaustive matches, so the compiler refuses to build until
both are there. That is deliberate and worth the two repeated lines: the five
readers the row replaced were each a `matches!` or an `Option`, and a type left
out of one of those is answered `false` rather than refused. What that produces
is a leak or a double free, which is why `just rc` and `just sanitize` are the
gates for this and not `cargo build`.

A type that carries another type, `Map<K, V>` or a stream of something, is not
in that table and still costs an arm in each of the five.

## There is no install step, and no package manager in here

A build that cannot resolve a bare specifier runs the project's own package
manager, once, and asks again. That is `cargo build`'s shape and it is the
whole of it: `crates/ferrits/src/loader.rs::install_once` is reached only where a resolution
has already failed, so a build with everything installed pays nothing. Which
manager is the project's own comes from its lockfile, `bun.lock` and the four
others, because that is the file that says which one made `node_modules`; with
none, the first of them on `PATH`.

**Resolution, fetching, the store, the lockfile and the `node_modules` layout
are a package manager's job.** This compiler had one embedded, `aube`, behind
`ferrits install` and `ferrits add`, and removing it took the tree from 577
crates to 121 and the binary from 41.1 MB to 20.5. Both subcommands are refused
by name now and say that a build already does it. Adding a dependency is
`bun add` or its equivalent; nothing here writes a manifest.

## What a program is told, and where

`ferrits.toml`, the first one at or above the entry, is what this compiler is
told about a program that the program's own source cannot say.
`crates/ferrits/src/config.rs` is the reader, every key it may hold is named in `KEYS` there
so a misspelling is an error naming it, and paths in it are relative to the
file that named them. There is no `extends` chain: `tsconfig.json` has one
because its ecosystem layers presets, and nothing layers this.

**It is a file of this project's own and not a key in `tsconfig.json`**, which
is the `ferrits:` rule one level up. A surface this project invented goes under
a name it owns; `tsc` does take a `"ferrits"` key beside `compilerOptions` and
exit 0, so the key was possible and was never ours. `tsconfig.json` stays
TypeScript's and is still read for `types` and `typeRoots`, which are.

It holds two sections. `[build]` is the settings a program carries rather
than one invocation: `opt`, `lto`, `linker`, `pie`, `cflags` and `ldflags`, the way
cargo's profile and `[build]` are, and a flag on the command line wins over
each; `driver::link` is where the two are resolved, under `--release`'s
defaults. `[sql]`'s two keys are the schema a program is checked against
for a database it opens rather than creates: `sqlite` and `postgres`, two
of them because a schema is written in a dialect. **Naming one makes it the
schema**, so the program's own `CREATE TABLE` becomes setup code and is read
past; the two are never merged, because a schema file usually mirrors the
setup code and merging them declares every table twice.

## The compiler forbids `unsafe`, so C it calls is a crate

`unsafe_code = "forbid"` in `Cargo.toml`, and a `forbid` cannot be lifted by an
`allow`. Anything the *compiler* has to call through C is therefore a workspace
member of its own rather than a block. `sqlcheck` holds the sqlite that
prepares a program's statements while it compiles, and `pgcheck` holds
postgres's own parser, extracted as `libpg_query`, which does the same for
postgres as far as a parser can: it resolves no name, so the binder that reads
names and types out of its tree is `crates/ferrits/src/infer/pgbind.rs`. Every pointer stays
in each crate's `.c`, so what crosses into Rust is a length, a small integer
and bytes copied into a buffer the caller owns.

That is the compiler's own boundary and not the runtime's. `runtime/` is C the
*program* links and has no Rust in it at all, and `crates/ferrits/build.rs` packs every `.c`
and `.h` under it into the binary. So what the *compiler* links lives beside
the crate that links it, `crates/pgcheck/vendor/`, and not under `runtime/vendor/`:
nine megabytes of postgres headers inside every binary would be nine megabytes
nothing reads.

## WebAssembly is compiled, not interpreted

`crates/ferrits/src/wasm/` is its own mechanism and does not go through the API table. A
`.wasm` file is a `Dep::Wasm` in the loader, its type section becomes the
signatures `infer` reads, and each function becomes an LLVM function
`crates/ferrits/src/wasm/emit.rs` writes directly, exactly as `crates/ferrits/src/regex/` writes a matcher.
Going through the MIR would carry every wasm number as this compiler's
`number`, which is an `i64` or a `double`, and pay a truncation on every
`i32.add`.

Three things there are load-bearing and easy to undo by accident.

**Linear memory is the `ArrayBuffer` that already exists.** A wasm memory is a
`TsWasmMemory` holding a `TsBuffer`, so a program reaches into it with the
views, the counting and the detach-on-`transfer` that are already built.
`memory.grow` is `ts_buffer_transfer`, which is what makes the old buffer
detach the way node's does. Writing a second path that walks the views from the
wasm side would be two mechanisms for one invariant.

**A trap is an exception.** `ts_wasm_trap` goes through `tsi_throw_named`, so a
`try` around a wasm call takes it. That only works because the wrappers are
seeded into `mir::unwinding_bodies`: a wasm body is not in the MIR, so without
the seed the caller keeps `nounwind` and LLVM deletes the landing pad along
with the releases on it.

**What is not built is refused by name and by byte offset.** `Refusal` carries
the offset because a wasm binary has no lines. A module using a proposal this
compiler declines stops the build; it never runs approximately.

## A program may add to the surface, and that is not the table

`crates/ferrits/src/infer/extend.rs` is where a member the *program* declares lives, and it is
deliberately not `crates/ferrits/src/api/`. A `Member` is `'static` data whose signature is
two bare function pointers, so a signature that exists for one compilation has
nowhere to live in it. There are two stores and one question: `api::method`
first, then `Analysis::extension`, under `api::surfaces_for`'s order, which is
the table's own. A built member therefore wins, and a program declaring one
that already exists is a redeclaration rather than a shadow.

What a program adds is a `declare global { interface X { m(): R } }` and the
`X.prototype.m = function () { ... }` beside it, both required, over four
targets: an instance surface, a static under `XConstructor`, a global under
`declare global { var x }`, and an interface merged into a class or into
another module's export. `tests/types/merge_*.ts` pins all of it and
`docs/design/extend.md` is why each is the way it is.

**A constructor is still not a member.** `new X(...)` is an arm in `tc_new`
(`crates/ferrits/src/infer/call.rs`) and in `new_expr` (`crates/ferrits/src/build/new.rs`), so those two
halves are written by hand and can disagree. What the table can say is that it
knows the name and has not built it, which `has_surface` is for. `Array.from`
is the other one left: it has no static surface at all.

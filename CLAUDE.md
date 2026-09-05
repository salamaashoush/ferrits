# tsllvm

`README.md` has the pipeline and `ROADMAP.md` what is done. The `NEXT-*.md`
files are per-area prompts carrying decisions already made and traps already
paid for: read the one covering what you are changing before designing against
it. `NEXT-NETWORK.md` is the current one: HTTP/3, `node:stream`'s own classes over
a general `EventEmitter`, and the type-system frontier Hono's source reaches.
Crypto and the protocols over it had a file and no longer need one: what it
decided is in `ROADMAP.md` under "The crypto and protocol decisions" and its
traps are in that file's trap list. `NEXT-TUI.md` introduced the `tsllvm:`
namespace below, and `NEXT-GFX.md` is raylib, rlgl and raygui bound whole,
where the binding is **generated** from the C headers rather than written and
the generator is the file to change. `NEXT-TEMPORAL.md` is the newest area and
the one that introduced a global backed by a library: what it decided about the
ISO calendar, and what the IANA database under `ZonedDateTime` cost, which was
a TZif reader rather than a dependency. `NEXT-ICU.md` is the locale half:
`Intl` is **ICU4C bound directly**, which is the library node, bun and deno all
bundle, so the answer is node's by construction rather than by a measurement
retaken every release. An option bag becomes an ICU *skeleton* while compiling
and the formatter lives in a slot built once for the program, which is what a
JIT cannot do and is worth 30x on construction. The library is **vendored**
under `runtime/vendor/icu/`, sources and the 31.6 MB data package both, so a
program's output stopped being a function of the machine that built it, and
`--icu` slices that package per program: `crates/tsllvm/src/icu.rs` reads and writes ICU's
own format rather than shelling out to `icupkg`, and a program that formats a
number in one locale carries 21 of its 4,305 items. All ten surfaces ECMA-402
has are built, sixty members with seven `Todo`s left, and 147,376 generated
cases hold them against node. The second axis, `uconfig.h`'s switches, was
measured and declined: nine of them link and save 0.17%. What is left is in
that file's "what is left, measured".

`NEXT-EXTEND.md` is two built areas that were one brief. What a program may add
to a surface this compiler laid out, which is TypeScript's four
declaration-merging forms over four targets, with `crates/tsllvm/src/infer/extend.rs` the
mechanism and `tests/types/merge_*` the gate. And SQL checked while
compiling, the way sqlx does it without the server or the cache: `crates/tsllvm/src/infer/sql.rs`
prepares every statement a program writes out against the schema the program's
own `CREATE TABLE` carries, and `crates/sqlcheck/` is the sqlite it prepares them
with. Its second schema source is built and is a `.sql` file named in
`tsllvm.toml` rather than in `tsconfig.json`; the section below on what a
program is told says why.

`NEXT-POSTGRES.md` is postgres, and the measurements are the point of it: a
client that builds nothing costs 90 nanoseconds a row where bun costs 122, so a
`SELECT` has almost no room in it, and pipelining takes a hundred thousand
inserts from 13.10 microseconds a row to 1.91. The win is round trips. `runtime/pg.c` is protocol v3
on this project's own socket rather than libpq: TLS with libpq's own
`sslmode` words, SCRAM-SHA-256, `Parse`/`Describe` at `prepare`, and a
laid-out row that reads at 101 nanoseconds against a floor of 91.
``sql`SELECT ... ${x}` `` is bun's spelling and is prepared once for the whole
program, `${sql(obj)}` and `${sql(xs)}` are bun's two fragments, `begin` is a
transaction with the rollback on a landing pad, and the three ways rows go in
are 13.1, 1.9 and 0.27 microseconds a row: one at a time, `runMany` pipelined,
and `copy`. A query in an `async` body goes to a pool thread and yields the
loop; the same query in a script blocks, which is one expression in two shapes
and no type change. `Ty::Sql` is the connections a program shares and
`Ty::SqlConn` is one of them, which is what lets `begin` pin one while the pool
hands the others out; the borrow ends in `runtime/pg.c` rather than in a
landing pad, because the release has to happen where a query throws too. And
the checking is built: `crates/pgcheck/` is postgres's own parser for the syntax and
`crates/tsllvm/src/infer/pgbind.rs` is the binder for the names and types, which takes a
`SELECT *` from node's hash table at 180 nanoseconds a row to a laid-out record
at 91.

`NEXT-NAPI.md` is no longer a brief: a `.node` addon is linked into the program
while compiling, its declaration file is the signature table, and a call is a
wrapper holding the conversions that signature decided. Read it before touching
`runtime/napi.c`, which is the value model, or `runtime/napi_async.c`, which is
the half that needs the loop and is a unit of its own because `LOOP` is a
property of a unit rather than of a helper. `runtime/napi_todo.c` is generated:
the surface declared and not built is 49 functions refusing by name, and an
addon that imports a symbol rather than resolving it does not link without one.

`NEXT-CONCURRENCY.md` is async and the threads over it, and it is the newest
thing to land. A worker here is a `pthread` running an entry point this binary
already has rather than an isolate, which is 127x on spawn; read its "A worker
is a thread" section before touching `runtime/worker.c`, the bump arena in
`runtime/core.c` or `TsLoop`, all three of which are now per thread. What it
decided about what may cross a port is the rule the rest of that area rests on,
and it is in the *type*: `Ty::Worker` and `Ty::MessagePort` carry what each end
sends and what its `message` listener is handed, because a member's signature
is a function of its receiver and of nothing else. `crates/tsllvm/src/infer/ports.rs` fills
the pair from the annotation on the listener at each end, before any body is
typed, so a `postMessage` is checked against a parameter declared in a file the
sender never reads. A `number` crosses as a word, a `string` crosses by being
*shared* rather than copied, a `SharedArrayBuffer` crosses as `workerData`, and
anything else is a compile error naming the annotation that asked for it.

`tsllvm:parallel` is the other half of that area and is a different mechanism.
A callback is **lifted into a thread entry point while compiling**, so there is
no second file, no port and no message: `crates/tsllvm/src/build/lower/parallel.rs` writes a
kernel per call site whose loop calls the lifted lambda by name, LLVM inlines
it, and the loop vectorises like one written out. That takes the parallel map
to 21 ms against rayon's 20 where the worker program is 44, and a recursive
`join` to 6 ms against rayon's 6.

Seventeen members over two halves. The data-parallel one is `parMap`, `parFor`,
`parReduce`, `parSort` and eight folds whose step this compiler supplies; the
fork-join one is `join` and `scope`, over a work-stealing deque where the
thread waiting for a stolen task steals on its behalf. `configure` settles the
pool's width, stack and name before it starts, and the four that take a body
take `{ minLen }`, the smallest slice worth making. `runtime/parallel.c` is a
unit of its own so that nothing in it carries `Flag::LOOP`.

What a parallel body may touch is **read off the bodies it reaches** rather
than annotated, which is `Builder::check_parallel` and runs once every body in
the program is built. It may not assign a module binding, write through a
captured cell, be `async`, or make a call this walk cannot follow, and each is
a compile error naming what it found. What it *may* do is read a counted module
binding, because the call site hands that binding to the threads first: the
reference count encoding's negative half is in use, and `rc::mark_env_borrows`
is what stops a capture being counted at all.

It may also **throw**. Every kernel and every thunk calls the lifted body under
a landing pad, so an exception raised on a pool thread stops there and
`ts_par_run`, `ts_par_join` and `ts_par_scope_close` raise it again on the
thread that started the call, once every slice is in. It crosses as a move and
needs no count either thread can touch, which makes it the first value here
that is not a number. Which error a call raises is the program's rather than
the schedule's: the lowest slice's, `join`'s left half's, a scope's earliest
task's.

`NEXT-ES2027.md` is the standard library rather than an area: which of the
current edition is built, which is declared and refused by name, and which the
compiler has never heard of. Its counts come from `es/LEDGER.md`, which
`just ledger` regenerates by compiling a probe per member, so read the ledger
rather than trusting a number in prose. A grep over `crates/tsllvm/src/api/` is not the same
question and gets it wrong in both directions.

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

Every method, static, global and node module is declared in `crates/tsllvm/src/api/`, one
file per service, and `infer/` and `build/` both read it. A member is a
line carrying its signature and how it lowers, so the two cannot disagree about
arity, which they used to and which produced IR that verified and then
miscompiled.

Instance surfaces take the name the specification gives them, `Array.prototype`
and `String.prototype`, and statics take the bare one, `Array` and `Object`. A
service with both halves declares both in its own file.

Four ways a member lowers:

- **`Rt`** calls a runtime helper, naming its arguments by position so the
  table can reorder them, drop them, supply a default, pass the receiver or its
  length, or pass a constant the source never wrote. Most members are this.
- **`Intrinsic`** is an LLVM intrinsic over doubles, which folds for a constant
  argument and is one instruction otherwise. `Math` is all of these.
- **`Custom`** names the function that lowers it, in `crates/tsllvm/src/build/lower/`, for
  the ones that are control flow: `push` growing a payload, `Map.set` storing
  through an interior pointer with the counting either side. The line reads
  `Custom(lower::array::method)`, so a member with nothing behind it and a
  lowering that outlived its member are both compile errors here.
- **`Todo`** is declared and not built. A program reaching one is told which
  member is missing, by name.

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

`just abi` is what holds the ends together, which is `crates/tsllvm/src/abi.rs`
run by the gate in-process: a runtime function whose name starts `ts_` must be
in `crates/tsllvm/src/rt/`'s table with a matching signature, anything internal to
the runtime starts `tsi_` instead, and every member's `Rt` lowering must name
a helper that exists and pass it the number of arguments it takes.

## Adding to the API surface

Three sizes of change, and the first is nearly all of them.

**A member on a surface that exists**, which is also what turning a `Todo` into
a built member is:

1. The line in `crates/tsllvm/src/api/<service>.rs`, carrying the signature and the lowering.
2. If it calls a helper the runtime does not have, the helper in `runtime/` and
   its line in `crates/tsllvm/src/rt/<service>.rs`, which sits beside the api file on purpose.
3. If its lowering is control flow rather than a call, the function in
   `crates/tsllvm/src/build/lower/<service>.rs`, named by the member:
   `Custom(crate::build::lower::array::method)`.

Nothing else, and in particular no dispatch: a member the table names is found
by it. `just abi` then checks the helper exists and takes the number of
arguments the member passes it.

**A whole new surface** is three files carrying its name, and nothing
else:

- `crates/tsllvm/src/api/<x>.rs`, whose `members!` is its table
- `crates/tsllvm/src/rt/<x>.rs`, whose `MEMBERS` is its helpers
- `crates/tsllvm/src/build/lower/<x>.rs` for whatever is `Custom`

`crates/tsllvm/build.rs` reads the three directories and writes the `mod`
lines and the `TABLES` each `mod.rs` includes, so a file is a surface the
moment it exists and there is no list to forget. A file with no table, the
way `api/record.rs` and `api/libs.rs` are helpers beside the surfaces, is
a module and no table; a directory with a `mod.rs`, the way `api/gfx/` is,
contributes each of its files. One surface per file, which is why `Timeout`
and `Immediate` are files rather than modules inside `globals.rs`.

A surface a program can `import` is also a line in `MODULES`, which stays a
hand-kept list because half its entries are specifiers with no file behind
them. A new `runtime/<x>.c` is a line in `RUNTIME_UNITS` in
`crates/tsllvm/src/runtime/units.rs`, whose length is written out beside it.

**A surface of this project's own** goes under the `tsllvm:` prefix, and the
prefix is part of its name in `MODULES`: `normalise` answers `tsllvm:tui` for
`tsllvm:tui` and nothing at all for `tui`. That asymmetry with `node:` is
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
`ROADMAP.md` has the rule.

**A second entry point is a worker's file.** `build_main` is every module's top
level as one body, and `build_workers` is the same walk once per file a
`new Worker(...)` names, which `Body::is_worker` marks. That flag is not
`is_entry`: `is_entry` carries `main`'s signature and `main`'s prologue, and a
worker body emitted under it segfaults on the second thread's first
instruction. What the two share is that nothing in the module names them, so
both are roots of the dead-code walk.

A file nothing but `new Worker` reaches is *worker-only*: `code_files` still
compiles its functions, `main_files` leaves its top level out of `main`, and
its module bindings are emitted `thread_local` so two workers on one file get
two of everything it binds. A file an `import` also reaches is not one, and a
worker reaching a module binding in one is a compile error naming the binding.

**A surface that is TypeScript rather than a table** lives under `lib/`, which
`crates/tsllvm/build.rs` packs into the binary beside `runtime/`, and it is one
of two things. `lib/@tsllvm/<name>/` is a **package**: an npm package with a
`package.json` whose `exports` names its entry points, and `tsllvm:<name>` is
how a program spells `@tsllvm/<name>`. The loader hands that to the resolver
like any bare name, with the unpacked `lib/` as one more `modules` directory
after the project's own `node_modules`, so a program that installed
`@tsllvm/tui`, published or linked from a workspace, gets that copy by the
ordinary rules and one that installed nothing gets the embedded one. There is
no path through the loader only these take; an entry point is a line in the
package's `exports` and nothing in `crates/tsllvm/src/api/`. A name no package
answers falls through to the table, which is what `tsllvm:parallel` and
`tsllvm:gfx/raw/*` are. That is the right shape wherever the surface is a data
structure and not a syscall: `@tsllvm/tui` is a widget tree, which as a table
would have been a line per method and a call boundary in the middle of every
render pass.

`lib/node/` and `lib/global/` are **not packages**. They are the source behind
builtins that happen to be written in TypeScript, and `NODE_SOURCES` and
`GLOBAL_SOURCES` in `crates/tsllvm/src/api/libs.rs` say which: `node:test`,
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
it. `Temporal` is the one: node has it as a global and no program imports it,
so the loader adds the module to any file whose *unresolved* references name
it, and `module_of`,
`namespace_of` and `class_value` fall back to it through one `namespace_file`
helper on each of the checker's and the builder's sides.

It gets no specifier at all. `Temporal` is ECMAScript's name rather than this
project's, so a `tsllvm:temporal` would be claiming one of the standard's
names under a prefix that means the opposite, and it would be a second spelling
for a thing node has one of. The dependency is filed under a key no program can
write, and a program that binds the name shadows the global as it does for
every other global here.

The library is the surface and the table is what has been decided and not
built: `namespace_of` asks the module for a name first and falls through to
`crates/tsllvm/src/api/` for one it does not export. `Temporal` has nothing left in the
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
so no line in `crates/tsllvm/src/api/` can spell its type. What can is TypeScript, and
`crates/tsllvm/src/infer/extend.rs` is already the mechanism for a member declared and
defined in a program over a surface this compiler laid out: `lib/global/temporal/`
carries both halves in `extend.ts` and the two tables carry nothing.

The loader is the other half of it. A program writing
`new Date(0).toTemporalInstant()` never writes `Temporal`, so the
unresolved-reference scan finds no reason to pull the module in;
`GLOBAL_LIBRARY_MEMBERS` is the list of member names that carry it as well, and
the four `Stats` instants are on it for the same reason. What those four needed
from the table was a number rather than a type, which is `atimeNs` and its
three siblings: node has them under `bigint: true` and this compiler has one
`Stats` rather than two shapes of it.

**A new builtin type** that carries no type of its own, which is most of them,
is one row in `ty::BUILTINS` holding its surface, its `dup`/`drop` pair and its
element operations, plus:

- the variant in `crates/tsllvm/src/ty.rs`
- an arm in the `t!` macro in `crates/tsllvm/src/api/mod.rs`, so the table can spell it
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
whole of it: `crates/tsllvm/src/loader.rs::install_once` is reached only where a resolution
has already failed, so a build with everything installed pays nothing. Which
manager is the project's own comes from its lockfile, `bun.lock` and the four
others, because that is the file that says which one made `node_modules`; with
none, the first of them on `PATH`.

**Resolution, fetching, the store, the lockfile and the `node_modules` layout
are a package manager's job.** This compiler had one embedded, `aube`, behind
`tsllvm install` and `tsllvm add`, and removing it took the tree from 577
crates to 121 and the binary from 41.1 MB to 20.5. Both subcommands are refused
by name now and say that a build already does it. Adding a dependency is
`bun add` or its equivalent; nothing here writes a manifest.

## What a program is told, and where

`tsllvm.toml`, the first one at or above the entry, is what this compiler is
told about a program that the program's own source cannot say.
`crates/tsllvm/src/config.rs` is the reader, every key it may hold is named in `KEYS` there
so a misspelling is an error naming it, and paths in it are relative to the
file that named them. There is no `extends` chain: `tsconfig.json` has one
because its ecosystem layers presets, and nothing layers this.

**It is a file of this project's own and not a key in `tsconfig.json`**, which
is the `tsllvm:` rule one level up. A surface this project invented goes under
a name it owns; `tsc` does take a `"tsllvm"` key beside `compilerOptions` and
exit 0, so the key was possible and was never ours. `tsconfig.json` stays
TypeScript's and is still read for `types` and `typeRoots`, which are.

It holds two sections. `[build]` is the settings a program carries rather
than one invocation: `opt`, `lto`, `linker`, `cflags` and `ldflags`, the way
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
names and types out of its tree is `crates/tsllvm/src/infer/pgbind.rs`. Every pointer stays
in each crate's `.c`, so what crosses into Rust is a length, a small integer
and bytes copied into a buffer the caller owns.

That is the compiler's own boundary and not the runtime's. `runtime/` is C the
*program* links and has no Rust in it at all, and `crates/tsllvm/build.rs` packs every `.c`
and `.h` under it into the binary. So what the *compiler* links lives beside
the crate that links it, `crates/pgcheck/vendor/`, and not under `runtime/vendor/`:
nine megabytes of postgres headers inside every binary would be nine megabytes
nothing reads.

## WebAssembly is compiled, not interpreted

`crates/tsllvm/src/wasm/` is its own mechanism and does not go through the API table. A
`.wasm` file is a `Dep::Wasm` in the loader, its type section becomes the
signatures `infer` reads, and each function becomes an LLVM function
`crates/tsllvm/src/wasm/emit.rs` writes directly, exactly as `crates/tsllvm/src/regex/` writes a matcher.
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

`crates/tsllvm/src/infer/extend.rs` is where a member the *program* declares lives, and it is
deliberately not `crates/tsllvm/src/api/`. A `Member` is `'static` data whose signature is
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
`ROADMAP.md`'s "The extension decisions" is why each is the way it is.

**A constructor is still not a member.** `new X(...)` is an arm in `tc_new`
(`crates/tsllvm/src/infer/call.rs`) and in `new_expr` (`crates/tsllvm/src/build/new.rs`), so those two
halves are written by hand and can disagree. What the table can say is that it
knows the name and has not built it, which `has_surface` is for. `Array.from`
is the other one left: it has no static surface at all.

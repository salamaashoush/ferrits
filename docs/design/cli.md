# The command line

`ferrits` has five commands over one pipeline. `crates/ferrits/src/driver.rs` is
the pipeline, in the order a build goes through it: load, check, build the
module, link it, run it. A command is a composition of those stages and nothing
more: `check` stops after the module, `build` links it, `run` runs what was
linked, and `test` is `build` pointed at a generated entry with the run at the
end replaced. `crates/ferrits/src/main.rs` is the thin binary that parses the
flags into one `Options` and hands them down, so nothing below it reads
`--release` for itself. The central decision is that the default build is the
development one, `-O1` with the runtime linked as objects, and `--release` is
what ships: the first builds 7.8x faster and runs the same on the workload
link-time optimisation exists for. Everything a build makes lives in one cache
the build owns, so there is no install step, nothing to warm and one command to
empty it.

`./target/release/ferrits --help` and each command's `--help` are the authority
for what follows; nothing here names a flag they do not print.

## The five commands

```
ferrits build app.ts -o app        # compile to a native executable
ferrits run   app.ts a b c         # compile and run; everything after the file is the program's
ferrits check app.ts               # type check only
ferrits test                       # compile every test found and run it, in shards
ferrits clean                      # remove everything the cache holds

ferrits app.ts                     # same as `build`
ferrits --release app.ts -o app    # the build's flags go before the file
```

**`build`** compiles a program to an executable. Without `-o` the binary goes
beside the source without its extension. It is the one command with `--emit`,
which stops at a stage and prints it instead of linking: `llvm-ir` is the
module as the backend sees it and `mir` the mid-level representation after
every pass, to stdout or to `-o`.

**`run`** compiles and runs. Everything after the file belongs to the program,
flags included, the way it does under node, so `ferrits run app.ts --port 80`
hands `--port 80` to `app.ts` and the build's own flags go before the file. The
binary is kept in the cache rather than beside the source, under the cache
root's `run/` directory, and that directory is swept on a day. A binary there
is one `ferrits run`, and the next run of the same file writes over it, so
nothing answers from one; unswept they were 1,282 binaries and 549 MB.

**`check`** type-checks and builds nothing. Every pass up to the backend runs,
so what it accepts is what `build` would compile and what it refuses is refused
by name. It is the command a probe uses to ask the compiler whether a member is
built, declared and not built, or unknown.

**`test`** compiles every test found into one binary and runs it in shards. It
takes the same build flags as the others and a `Running` group of its own:
`--shards`, `--watch`, and node's `--test-reporter`, `--test-name-pattern`,
`--test-only`, `--test-concurrency`, `--test-timeout` and
`--test-update-snapshots`, spelled the same and handed to every shard.
[The test runner](test-runner.md) is the whole of it.

**`config`** prints the resolved target, CPU instruction features and package
feature graph as JSON. It accepts the common build options and an entry file.
[Conditional compilation](conditional-compilation.md) defines `--features`,
`--all-features`, `--no-default-features`, `--target-cpu`, `--target-features`,
and their project configuration.

**`clean`** removes everything the cache holds and says what that was, by
directory, with entries and bytes; `--dry-run` says what would go and removes
nothing. Every build after it starts cold, which is about fifteen seconds to
compile the runtime once, and nothing else is lost.

`ferrits <file>` is `ferrits build <file>`, and so is `ferrits --release <file>`:
a first word that is not a command is `build`'s, wherever the flags sit around
it, and the rewritten line goes through the same parser. A bare word that
names no file is refused as a command this compiler does not have rather than
as a missing file. With nothing at all, the help page and exit 0, which is what
every tool this one is shaped like does. There is no install command and no
add command: a dependency is installed by the build that first fails to
resolve it, which is the last section but one.

## The flags, as `--help` groups them

Every command but `clean` takes the same four groups, resolved once into
`driver::Options` before anything is loaded.

**Optimisation** is what reaches the backend and the link. `--release` builds
for shipping, `-O3` with the runtime inlined across the link. `-O0` to `-O3`
and `-Os` set the level outright and win over `--release` whichever side of it
they are written on, so `--release -O2` means what it says. `--lto` is how the
runtime is linked. `fat` is one optimiser pass over the program and the runtime
as one module, and is what `--release` means. `thin` optimises each module
apart and caches the result, so a second build links in a tenth of the time, at
up to 19% more instructions on method-call-heavy code. `off` links the
runtime's objects as they are and is the default without `--release`. `--linker` is what
`-fuse-ld` is handed, `lld`, `gold`, `bfd`, `mold` or a path. `--cflag` adds a
flag for every C and C++ unit and the program's own object, `--ldflag` one for
the link line, each after this compiler's own and each repeatable. `--fast-math`
allows reassociation and FMA contraction on `f64` chains. `--target` builds for
another platform and is its own section below.

**Semantics** changes what the program means. `--strict-f64` keeps every number
an `f64` with no integer representation selection, which
[the optimisations](optimisations.md) describe. `--unchecked-index` types `a[i]`
as `T` rather than `T | undefined`, which is TypeScript's own default without
`noUncheckedIndexedAccess`; an out-of-range read then traps, except one a test
consumes, a condition, a `!`, the left of `&&`, `||` or `??`, or a comparison
with `undefined` or `null`, which reads `undefined` as node's does. `--icu` says which
locales `Intl` carries data for, as tags or `full`: the default is the tags the
program writes, which is what makes a formatting program 2 MB rather than 33,
and a program that reads its tag out of a request header says `full`
([Intl](intl.md) has the slicing). `--fips-module` keeps BoringSSL's module one
contiguous image for a build that goes on to BoringSSL's delocate step; it
costs the per-function sections that are worth 1,520,176 bytes on a program
that only hashes, and is not a validated build on its own.

**Instrumentation** adds checks that cost at run time. `--rc-check` traps on a
reference counting mistake instead of carrying on, and is the flag
[reference counting](refcount.md) is gated with. `--sanitize` builds under the
address and undefined behaviour sanitisers and the first thing either finds is
fatal; not with `--tsan`, because the two shadow the same address space. `--tsan`
is the thread sanitiser, which holds the claim that no counted value ever
reaches two threads, the one thing `--rc-check` cannot see. `--stats` counts
the runtime's allocations and prints the totals on exit, and is off by default
so an ordinary build's allocation path is unchanged.

**Diagnostics** prints what a pass decided. `--show-repr` prints what
representation selection decided, one line per number. `--emit` is here too,
on `build` alone.

## `--release` and the default

The default is a development build and `--release` is the shipping one. The
comment on `driver::link` carries the measurement, taken on the largest module
graph in the repository and on `examples/bench.ts`, which is call-heavy and so
the case LTO exists for, since inlining the refcount `dup` and `drop` across
the link is what LTO buys here:

```
flags                build     run     2M runtime calls
-O0 --lto off         62 ms   450 ms          -
-O1 --lto off        118 ms    77 ms       155 ms
-O3 --lto fat        915 ms    77 ms       152 ms
```

So `-O1` without LTO builds 7.8x faster than `-O3` with it and runs the same,
within noise, on the workload LTO is for. `-O0` is the one to avoid: 5.8x
slower at run time, a debug build nobody would run. `README.md`'s "Using it"
records the same comparison on the largest example there as 60 ms against 349,
and notes that the suite in `benchmarks/` measures within a few percent either
way, `-O3` and LTO buying the last of it. The gates and every benchmark script
pass `--release`, because a published number taken any other way would be a
debug number wearing a release label.

`--lto thin` is for iterating on a `--release` build. Relinking
`tests/conformance/url.ts` after an edit is 37 ms with `lld` and 91 with the
default linker, against 1,670 for fat. What it costs was measured on this
machine with `just bench --with <a second ferrits>`, which answers the same
question for any pair: 18 to 19% more instructions retired on the dispatch
benchmarks, 3 to 4% on objects and loops, and 5% fewer on allocation, which is
why fat is what `--release` ships. Thin LTO's cache is what makes it thin, a
module optimised once against one set of imports is not optimised again, and
it lives under the cache root's `thinlto/` directory with a 4 GB policy. The
option is the linker's own and the linkers spell it two ways: `lld` and Apple's
as their own flag, `bfd`, `gold` and `mold` through the plugin.

## `ferrits.toml`

`ferrits.toml` is what this compiler is told about a program that the program's
own source cannot say. `crates/ferrits/src/config.rs` reads the first one at or
above the entry and stops there; paths in it are relative to the file that
named them, which is the only reading that survives the file being moved.
There is no `extends` chain: `tsconfig.json` has one because its ecosystem
layers presets, and nothing layers this. Every key the file may hold is named
in `KEYS` there, so a misspelt key or an unknown section is an error naming it
and listing what is accepted, rather than a setting that quietly does nothing.
A config that decides whether a program's SQL is checked at all is the last
place to accept a key and ignore it.

It is a file of this project's own and not a key in `tsconfig.json`, by the
same rule that puts a surface this project invented under `ferrits:`: a name
this project owns rather than one in somebody else's namespace. `tsc` 7.0.2
does take a `"ferrits"` key beside `compilerOptions` and exits 0 with nothing to
say, so the key was possible; it was never ours. `tsconfig.json` stays
TypeScript's and is still read for `types` and `typeRoots`, which are. Two
more things the file buys: TOML has comments, and every key here is one whose
reason matters more than its value; and the keys accumulate, so a growing
object inside somebody else's file gets worse with each one. Reading it costs
the `toml` crate, six crates of 121 measured by removing it: `toml`,
`toml_parser`, `toml_datetime`, `toml_writer`, `serde_spanned` and `winnow`.
A hand-written subset would have avoided the six and is the wrong trade,
because a reader that accepts what TOML rejects is a divergence in a file
format, and a divergence is a bug here.

It holds two sections.

```toml
[build]
opt = "2"             # 0, 1, 2, 3 or s, without the -O
lto = "thin"          # off, thin or fat; --release means fat
linker = "lld"        # what -fuse-ld is handed
pie = true            # keep a position-independent executable under --release
cflags = ["-march=native"]
ldflags = ["-Wl,--icf=all"]

[sql]
sqlite = "schema.sql"             # one file, or a list, or a directory of .sql
postgres = ["up/001.sql", "up/002.sql"]
```

**`[build]`** is the settings a program carries rather than one invocation
does, the way cargo's profile and `[build]` are: `opt`, `lto`, `linker`,
`cflags` and `ldflags`. `driver::link` resolves each against the command line,
then the file, then what `--release` implies, so a flag on the command line
wins over the file and the file over the default. `cflags` and `ldflags` from
the file come before the command line's on the same line, and both come after
every flag this compiler chooses.

**A release build for Linux is not position independent.** Loading a PIE
rewrites every pointer in its tables before `main`. upm carries 21,498 of
those relocations, 517 KB of `.rela.dyn`, and applying them is 17% of the
cycles of `upm --help`, which is the whole of a no-op run. Linked at a fixed
address, upm is 582 KB smaller and starts in 439 microseconds rather than 540.
What it gives up is randomising the program's own image; the libraries it
loads are still randomised, and Go links the same way. Packed relocations
(`-z pack-relative-relocs`) were measured as the other way out: they save 508
KB and cost 15% more start-up cycles than the table they replace. `pie = true`
or `--pie` keeps a PIE, a development build has one unless `pie = false`
says otherwise, and macOS and a sanitiser build always have one.

One of the flags it chooses is the instruction set. An x86-64 build is for
`x86-64-v2`, every x86 since 2009 and what bun's own binary is built for as
`-march=nehalem`, because the first x86-64 has no `roundsd` and every
`Math.floor` there is a call into libm with the live doubles spilled around
it; the numbers are in [optimisations.md](optimisations.md). A `-march` or
`-mcpu` in `cflags` replaces it, so `-march=native` is one line here. Every
build also carries `-ffp-contract=off`: with FMA on the target clang would
fuse `a * b + c` inside a statement, and the runtime's answers have to be
node's to the last bit.

**`[sql]`** is the schema a program is checked against for a database it opens
rather than creates, and [SQL checked while compiling](sqlite.md) and
[postgres](postgres.md) are what the checking is. There are two keys because
a schema is written in a dialect: a `CREATE TABLE` in sqlite's fed to
postgres's parser is a compile error about a program that runs, which is the
one failure that area takes the most care to avoid. Each takes a path, or a
list of them in the order they are applied. A path that names a directory is
every `.sql` file directly in it, in name order and every one of them. That is
stated rather than guessed because it is the one place here that reads a
convention rather than a path. A `down` migration beside its `up` is a file
this will apply, so a project with reversible migrations names the `up`
directory or writes the list out. It does not recurse, because a directory of
directories is a layout this would be guessing at. Naming a schema makes it
the schema: the program's own `CREATE TABLE` becomes setup code and is read
past, and the two are never merged, because a schema file usually mirrors the
setup code and merging them declares every table twice.

## The cache

Everything a build makes lives under one root. `FERRITS_CACHE_DIR` names it
outright; otherwise it is `$XDG_CACHE_HOME/ferrits`, then `~/.cache/ferrits`, and
the temporary directory only when there is no home to put it in. It used to be
the temporary directory, and on a machine where `/tmp` is a tmpfs that held the
object cache in RAM, 12 GB across 5,592 entries in a day, and wiped it on every
reboot so every session paid the cold build again. A cache that cannot survive
a reboot is not a cache, so it goes where cargo and ccache put theirs.
`crates/ferrits/src/cache.rs` is the root, the bounds and the locks;
`crates/ferrits/src/runtime/objects.rs` and `pack.rs` are what fills it.

The root holds eight directories, and `ferrits clean` names each with its
count and size before removing them. `runtime/` is `runtime/` and `lib/`
unpacked from the compiler binary, one tree per pack key, where the pack key
is a hash of the packed bytes, so the directory's name stands for every file
in it. `objects/` is the runtime's translation units compiled, one directory
per distinct set of flags. `archives/` is those objects as one archive per
flag set, which is what a build links. `modules/` is the program's own object,
in pieces. `thinlto/` is the linker's thin LTO cache. `run/` and `test/` are the
binaries those two commands keep, and `build/` is the per-compile scratch that
holds the `.ll` on its way to clang.

**The runtime is compiled once per distinct set of flags and reused after
that**, the way cargo compiles a dependency. Two thirds of every build used to
be recompiling four thousand lines of C that had not changed. The key is the
whole correctness argument: it covers the compiler binary, every flag that
reaches the C, the unit names and the pack key, which stands for the bytes of
every source and header. Miss one and a build links a stale runtime against
fresh IR, which is a wrong answer rather than a slow build. Hashing the files
themselves was 18 MB read and hashed on every build, 14 of a hello world's 54
milliseconds, to learn what the directory's name already said. One builder at
a time fills a key, across processes: whoever creates the lock directory does
the work and the rest wait for what it produces, because on a cold cache every
gate process misses at once and bounding each at the core count still asks for
the core count squared. The holder keeps a heartbeat in the lock, and a waiter
treats a lock unmentioned for ten seconds as abandoned and takes it, so a
process that died mid-build cannot hold the next one forever.

**The archive is asked for before the objects it is made of.** Its name is
made of the two object-cache keys and nothing else, so it is knowable before a
single object exists, and the objects are only ever wanted to make one. It was
asked for after, and the object cache sweeps itself hourly, so an hour of quiet
cost 16 seconds recompiling 449 units to rebuild an archive that was on disk
the whole time: 16,043 ms became 50, and a build that has its archive never
reaches the lock at all.

**The program's own object is keyed on the emitted module.** This is a
whole-program compiler on purpose, so there is no per-file object to cache and
this is not one. Escape analysis, the representation fixpoint and
devirtualisation each need every call site; what the assembly depends on is
the module the emitter produced, and that is the key. Editing a comment, a type
annotation, a piece of formatting or a body nothing reaches leaves the module
identical and links what was assembled last time. It is content addressed, so
there is no lock: two builds racing on one key write the same bytes and the
rename settles which copy stays, where a lock would cost every build in every
worktree waiting out a directory some cancelled run left behind. The key is one
piece of the module rather than the whole, which the next section explains, so
an edit reaching one of eight pieces reassembles one of eight.

**Every directory is bounded**, because unbounded they were the largest thing
on the disk. The objects and the modules are swept on an hour, the age being
right for an intermediate whose product is the archive; a session compiles
hundreds of distinct modules at up to a few megabytes each. The archives are
swept on a week and bounded to 8 GB between them, oldest out first, and touched
on every hit, since a sweep by age alone would otherwise collect exactly what a
build has answered from all week. Bounded by age alone they reached 11,493
entries and 284 GB in three days of three worktrees, the gate building a dozen
flag sets for every version it saw. The unpacked runtime trees are swept on the
same week and bounded to the 32 newest, since every edit under `runtime/` or
`lib/` makes another at 26 MB and 1,049 of them was 27 GB. The `run/`
binaries go on a day. The scratch is removed when a build finishes and swept by
age on the way in for the builds that did not get there, since a failing build
exits the process and no destructor tidies up; not sweeping was worth 77,284
abandoned directories. The two directories every build walks past are swept at
most once every ten minutes, because a sweep is a `stat` per entry and a
thousand of them was a millisecond a build paid to find nothing to do.

## Where the time goes, and what was done about it

A rebuild after an edit was 452 ms on a twenty-file suite against `node:test`,
of which 1 ms was reading, 3 checking, 12 building the intermediate form and
writing 891 KB of LLVM IR, and 435 clang. Optimisation is not where that time
is: `-O0`, `-O1` and `-O2` all build within noise of each other, so what clang
spends on 891 KB is volume rather than passes. Volume is therefore what is
worth removing, and four things remove it. `README.md`'s "Running tests" holds
the tables.

**What nothing can reach is not emitted.** The builder emits every declaration
every loaded file wrote, so a program importing one member of `node:test` was
handed the runner, the four reporters and the snapshot store as well. They are
external symbols, so nothing downstream took them out and the backend had to
generate code for each one first. `mir::reachable_bodies` in
`crates/ferrits/src/mir.rs` is a fixpoint over `Body` operands, over operands
rather than over syntax because a reference is as often an argument as a
callee: a lifted lambda is a `Const::FnRef` inside a `Closure`, a coroutine
body is one inside the call its spawner makes to `ts_spawn`, and a matcher is
one handed to the runtime. It kept 112 of 219 bodies on that suite and 452 ms
became 302; on `examples/raylib/tetris.ts`, which imports a library of several
thousand lines and reaches a fraction of it, 1,118 became 311.

The roots are the whole of the argument: the symbols the module names from
outside a body, because the module is what the linker resolves. That is
`main`, every entry of every vtable, every method of every class a witness
table was made over, and the target of every closure thunk. Two of those are
deliberately wider than they need to be. The emitter writes a vtable for each
polymorphic class it keeps, so every slot of every table is a root; and a
witness table's entries are decided by reading a shape and a receiver, so every
method of a witnessed class is one rather than the subset a file would pick.
Narrowing either means a second copy of the emitter's rules to keep in step,
and being wrong in this direction costs assembly time where being wrong in the
other is a symbol the module names and does not define, which is a link error.

**A class nothing builds is not emitted.** The walk above had to keep every
vtable entry of every polymorphic class, because a vtable was written for each
one whether the program could construct it or not. So a class is live where a
reachable body has a `New` on it, which is the only place a vtable pointer is
stored: a table nothing stores is compared against nothing, answers
`instanceof` for no value, and every method under it is dead however many other
classes derive from it. `Error` and `CancellationError` are live whenever they
exist, their instances being built by the runtime rather than by any `New`.
`benchmarks/tui/scenes/one_frame.ts` draws four of thirteen widgets and carried
all thirteen: 10,223 of 25,552 lines of IR, and 31% of its build.

**The object is cached on the module it came from**, as the cache section
says: 302 ms becomes 71 for an edit that leaves the module identical, which is
the link and nothing else, and a miss costs nothing, the two clang invocations
measuring the same as the one they replaced.

```
                                          before    after
ferrits test, warm                           3 ms     3 ms
ferrits test, after an edit                452 ms   302 ms
ferrits test, edit that emits the same          -    71 ms
examples/raylib/tetris.ts                   1118 ms   311 ms
benchmarks/tui/scenes/vt.ts              1535 ms   344 ms
benchmarks/tui/scenes/one_frame.ts        927 ms   239 ms
```

**The module is assembled in pieces, at once.** clang's own `-ftime-report` on
the test module puts machine code generation at 61.4% of its time and
instruction selection alone at 19.8%, and that work is per function, so it is
the one part of a build with nothing in the way of doing it in parallel.
`crates/ferrits/src/shard.rs` splits the emitted module into pieces that are
assembled independently and linked together: 236 ms whole against 41 ms in
eight pieces, measured on the twenty-file suite's module. Every pass has run by
the time the split happens, so it is over text rather than over the program;
escape analysis, the representation fixpoint and devirtualisation have all had
the whole module already, which is what makes this different from compiling
the files separately. Nothing is ever copied into two pieces: a definition
lives in one and the others declare it, because `@vt.C` is compared by address
and two copies of one vtable would answer `instanceof` differently depending on
which piece built the object. A body lands in the piece its name hashes to
rather than by size, so a body stays where it was when something else in the
module changes and a piece whose text is what it was is a piece the object
cache already has. `shard_count` in `objects.rs` keeps a module under 256 KB
whole, since each piece re-reads the type definitions and the `declare` lines,
and divides a larger one into one piece per core up to eight: eight measured
5.7x on the suite's module where sixteen measured 7.0 and asked half again as
much of the machine.

**Two link flags say the same thing for the binary.** The program's own object
is compiled with a section per function and per constant, so `--gc-sections`
takes it apart the way it already takes the runtime archive apart; that costs
1 to 2% of the build and is what removes a class the walk had to keep. And an
ordinary link is `--strip-all`, the symbol table being a tenth to a fifth of
every binary here and nothing at run time reading it. The one thing that would
is `backtrace_symbols_fd` in `runtime/core.c`, which sits inside
`#ifdef TS_RC_CHECK`, and a sanitiser report wants symbols too, so `--rc-check`
and `--sanitize` keep them and everything else loses them. Neither flag is
used under the sanitisers, because ASan's module constructor lands in a section
of its own while `.init_array` still points at it and the link fails with
"defined in discarded section". On macOS the linker's spelling is
`-dead_strip`, and stripping is `strip -x` after the fact rather than a flag,
which nothing here can test, so the symbol table stays there.

```
                                          before      after
examples/hello.ts                         82,304     72,304
tests/conformance/url.ts               1,069,312    871,816
benchmarks/tui/scenes/one_frame.ts       234,440    172,688
benchmarks/tui/scenes/widgets.ts         284,192    250,528
examples/raylib/tetris.ts                 1,290,632  1,137,968
```

Four things were measured and declined.

Emitting bitcode rather than text is not worth an LLVM linkage. The same
`-ftime-report` puts the front end, which is the whole of parsing 891 KB of
`.ll`, at 5.8%, against 61.4% for machine code generation and 32.8% for the
optimiser. The text costs about 15 ms of 250, and what would replace it is a
dependency on LLVM's own API.

Choosing the reporter at compile time is 7% of the module for a change to the
public surface, and dropping `--gc-sections` gives back the whole reason a
program that imports `node:fs` is 80 bytes larger than one that does not.

Splitting the module in two so that `lib/` compiles once is a design change
and not a patch. The library half is 744 KB of the 891 and does not change when
a test file does, so the prize is real, and escape analysis is not the
obstacle: it already works from summaries, `Escapes::unknown` being the sound
answer for a body it did not read. Two other things are. `repr.rs` demotes for
the whole program, a signature's parameter representations being decided over
every call site including the user's, so a separately compiled library would
have to be built at the most demoted assumption and give back what
whole-program compilation is for. And `devirt.rs` resolves a call over the
whole class table, so a user subclass changes the answer inside library code
that was already compiled, which is a miscompile rather than a slow path.
Underneath both, `Ty::Shape(u32)` is an index into a vector filled by walking
the whole program, so the two halves would have to agree about numbering before
they could agree about anything else.

A step that compiled the runtime's archives in advance, so a cold gate would
not have every process compiling the same units, was on the critical path once
and is gone. The lock already stopped the duplicated work, and the archive
being asked for before its objects means a build that has one never reaches
the lock. What was left was the cost of going first: the step built the `-O1`
archive and then the `-O3` one, where parallel builds asking for both overlap
them. Twelve builds from an empty cache, six rounds: 22.4 seconds without it
against 31.9 with. The runtime is compiled by the first build that needs it,
and a container layer that would rather pay in advance builds any program once.

## `--target`, and why it selects `zig cc`

The emitted module carries no target triple and no data layout, so it
assembles for aarch64, riscv64, Mach-O and COFF without touching anything in
the compiler, and BoringSSL's 123 assembly files cross-compile too, guarding
themselves and producing empty objects where they do not apply. What clang
cannot do is link, carrying one platform's headers and libc. `zig cc` carries
every platform it knows in one download, so `--target` selects it and no
target keeps clang; `crates/ferrits/src/toolchain.rs` is the selection. It is
not the default and is not faster: measured on the same module at `-O1`,
clang 22 assembles it in 249 ms and zig's clang 21 in 330, so without
`--target` nothing changes and the gates measure the faster of the two.
The `wasm32-*` triples are the ones that do not go through zig, and
[wasm.md](wasm.md) is why.

Two drivers, because `zig cc` has no C++ standard library headers: `ada.cpp`
fails on `#include <memory>` under it, `zig c++` is the one that has them, and
a unit's suffix picks the driver. Under a target the C++ library is libc++,
which zig carries for every platform, rather than the machine's libstdc++.
A codec's kernel under zig has its instruction set spelt as zig's own
`-mcpu`, the base the rest of the program is built for with the kernel's
features added, which is what Chromium's `-march=armv8.2-a+sve` is. zig's
driver appends the target CPU's whole feature list after anything handed to
cc1, which is how clang is told a kernel's features on the machine's own
build, and takes them back off: an SVE file then fails to compile. And zig's
linker takes `-rdynamic` and nothing narrower, where the machine's linkers
take the named prefixes a Node-API addon and the canvas publish, so a cross
build publishes the whole program instead, and pulls an archive member in with
`-u`, which every linker here reads.


And `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`,
`wasm32-wasip1-threads` and `wasm32-browser`, which select neither:
wasi-sdk's clang, for the two reasons about exceptions [wasm.md](wasm.md)
gives under *The target*. The first writes a `.wasm` that runs under
wasmtime, node's `node:wasi`, a browser shim, or this compiler's own
reader; the next two write a component with the network in it, which
wasmtime runs. The fourth writes a module with a shared memory and threads,
which wasmtime 37 to 46 run. The last writes the module a page hosts, with
`ferrits.js` and a page beside it, and is the one that carries `ferrits:raylib`.
`ferrits run` under the first four runs it with wasmtime, and under the
last serves it to Chrome. Everything below this paragraph is about the
Linux triples.

What is built is `<arch>-linux-gnu` and `<arch>-linux-musl`. A musl binary is
static and runs wherever the architecture does. Pin the glibc in a GNU triple
where the machine it will run on is older, as in `aarch64-linux-gnu.2.39`;
`README.md` records that triple building `tests/conformance/url.ts` in 5.2
seconds from an x86_64 machine, C++ and all. musl cost two changes and neither
is a musl arm. `arc4random_buf` is a BSD name that macOS has, glibc has had
since 2.36 and musl does not declare, so `runtime/core.c` grew
`tsi_random_bytes` and its two callers lost their own copy: one source through
whichever name a platform has for it, which is `getrandom` on every Linux
either way. And `mallinfo2` is glibc's, so `process.memoryUsage` answers
`heapTotal` and `heapUsed` of zero there, which is what macOS has always
answered for the same reason. A GNU triple below glibc 2.33, which zig's
default for one is, has `mallinfo` instead, and the answer comes from that,
exact up to four gigabytes; zig's headers are the newest glibc's whatever the
triple and declare it deprecated, so `runtime/sys.c` names the symbol the way
that library has it rather than through the declaration. `statx` needed nothing, musl having it. Nothing
identifies musl and nothing needs to: it defines no macro of its own, which is
deliberate on its part, and what the two sites above ask is whether this is
glibc, which `__GLIBC__` answers.

Three things are refused by name, where a person asking will read it, rather
than attempted, because what a wrong sysroot produces is a link error a page
long several layers below anything the person wrote. A macOS, Darwin or iOS
triple is refused because the raylib units need the macOS SDK's frameworks,
which no compiler bundles. A Windows triple is refused because `statx`,
`arc4random_buf` and the poller are POSIX and there is no win32 arm behind
them. Any other triple is refused as one this compiler has not built for. And
`ferrits:raylib` is refused for every target, its raylib units reaching the window
system's own headers, which belong to a machine rather than to a compiler: they
leave a cross build's archive entirely, and `driver::link` stops a program that
reaches one while it is still the subject, before 449 translation units are
compiled for a link that cannot happen. A target also needs zig on the path,
and says so.

## There is no install step

A build that cannot resolve a bare specifier runs the project's own package
manager, once, and asks again. `install_once` in `crates/ferrits/src/loader.rs`
is reached only where a resolution has already failed, so a build with
everything installed pays nothing, which is every build but the first. Which
manager is the project's own comes from its lockfile, `bun.lock` and the four
others, because that is the file that says which one made `node_modules` and
mixing two is how a tree ends up half-hoisted; with no lockfile, the first of
them on `PATH`. The build says what it is running and why before it runs it,
and clears both resolvers' caches after, since each had cached the tree as it
was before the install.

It installs nothing itself, and that is the whole design. Resolution, fetching,
the store, the lockfile and the `node_modules` layout are a package manager's
job and there are good ones; a compiler that grew its own would be a second one
with a second lockfile. This compiler had one embedded once, behind two
subcommands of its own, and removing it took the dependency tree from 577
crates to 121 and the binary from 41.1 MB to 20.5. Adding a dependency is
`bun add` or its equivalent; nothing here writes a manifest.

## The `just` recipes

Every gate is a recipe in `justfile`, and `just --list` prints them in four
groups. `build` is `cargo build --release` and nothing else, `clean` is
`cargo clean`, and `clippy` lints every crate with every lint denied, so it
fails rather than warns. A change under `runtime/` or `lib/` needs `just build`
before it is measured, because both are packed into the compiler binary.

The checks are one group each in `crates/gate/`, the Rust runner behind
`cargo gate`, and `crates/gate/README.md` is its design. `abi` holds the
runtime's C surface against the table the emitter declares from.
`conformance` is every program's output and exit status against node's and
every example clean under `tsc`. `gfx` is the pixel gate for `ferrits:raylib` and
skips with no display. `ir` runs the IR through the LLVM verifier at `-O0`,
`-O2` and `-O3`. `leaks` checks live bytes at exit are flat in the turn count.
`linux` compiles and runs the same runtime in a container. `napi` links an
addon while compiling and compares against node byte for byte. `pg` is what
postgres refuses about a program, decided while compiling. `rc` compiles every
program twice, once with `--rc-check`. `reproducible` compiles the same source
twice and expects the same module and the same binary. `runtime` is the C
tests for the runtime's memory operations. `sanitize` is every example under
the address and undefined behaviour sanitisers, `tsan` every threaded example
under the thread sanitiser. `testrunner` is `node:test` and `ferrits test`
against node running the same files. `tui` is the terminal's golden escape
streams, and `tui-update` rewrites them. `types` is each type-system construct
against `tsc`. `unit` is every `#[test]` in the workspace. `values` checks that
value-style code allocates nothing, and `verify` that every benchmark is
byte-identical to node. `wasm` is every example and conformance fixture
built for `wasm32-wasip1`, run under wasmtime and again hosted by the
compiler's own WebAssembly reader, then built for `wasm32-wasip2` and
`wasm32-wasip3` and run under wasmtime with the network, held to node each
time. Every threaded program is also built for `wasm32-wasip1-threads` and
held to node under the wasmtime `FERRITS_WASMTIME_THREADS` names. The group
skips with a sentence where wasmtime or wasi-sdk is missing.

`check` is the inner loop, every check with programs built `-O1`, and `ready`
is what a commit needs, the same with programs built `--release`. Both are
cached by content, so a second run against the same compiler is seconds and a
compiler change recomputes only the programs whose binary changed; `cache`
inspects what the gate remembers and `just cache clear` forgets it. The
measurements are `bench`, the benchmarks against a baseline with instructions
retired as the regression signal; `ledger`, which probes the ECMAScript surface
member by member and writes `es/LEDGER.md`; `memory`, peak RSS and bytes live at
exit against bun and node; `soak`, the API under sustained load; and
`tui-bench`, what one frame costs.

## What is left

`--target` builds Linux and WebAssembly and nothing else. A macOS target waits on the raylib
units, which want that SDK's frameworks, and a Windows target on a win32 arm
behind the poller and behind `statx` and `arc4random_buf`; neither is planned
against this area alone. `ferrits:raylib` under any target is refused for the same
reason macOS is and stays refused until a cross build can carry the window
system's headers. Compiling `lib/` once, separately from the program that
imports it, was measured and declined for the three reasons above and is a
design change rather than a gap. Emitting bitcode was measured at 15 ms of 250
and declined for the LLVM linkage it would cost.

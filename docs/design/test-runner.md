# The test runner

`node:assert`, `node:test` and `ferrits test` are three parts of one area: the
comparisons a test makes, the tree a test file registers, and the command that
finds the files, compiles them into one binary and runs it. The central decision
is that a comparison is emitted where the call is, from the two argument types,
so `assert.strictEqual` on two numbers is one instruction and `deepStrictEqual`
on a laid-out shape is that shape's fields in order. Everything else follows
from what that leaves: the runner is TypeScript compiled into the suite that
imports it, because it is a data structure and not a comparison, and the
parallelism is one binary started once per shard, because starting a binary
that is not an engine costs under a millisecond.

The observable result is node's. The reporters print what `node --test` prints,
the exit status is node's, the snapshot file format is node's own, and
`just testrunner` holds all of it against node running the same files.

## `node:assert` is emitted where the call is

Every member of `node:assert` compares two values and throws where they
differ, and nothing about the comparison is decided at run time. The two
argument types are known at the call, so `strictEqual` on two numbers is one
`fcmp`, `deepStrictEqual` on a shape is a walk over that shape's fields written
out at the call, and a pair of types that cannot be compared is a compile error
naming both. `JSON.stringify` made the same decision first and
`crates/ferrits/src/build/lower/json.rs` is the model for the walk;
`crates/ferrits/src/build/lower/assert.rs` is the walk itself, and every member in
`crates/ferrits/src/api/assert.rs` lowers through it as a `Custom`.

What that buys beyond speed is reach. An `unknown` here holds six shapes and a
class instance, and a `Map` or a `Date` is none of them, so a comparison
written over `unknown` would have refused exactly the values a test asserts on.
Emitting from the static type reaches a class instance, a `Map`, a `Date` and
a laid-out record because each is a type the emitter can walk. The runtime
keeps one function for the pair that describes itself: two of an `unknown`'s
six shapes are themselves made of `unknown`, so the emitted switch would have
no end, and `runtime/assert.c` takes that one case.

There is one deep-equality implementation. `util.isDeepStrictEqual` is
`deepStrictEqual`'s walk answering a boolean instead of throwing, reached
through the same lowering. It is one function on purpose: the list of what
counts as equal once lived in more than one place in `crypto`, and what the
disagreement between the copies produced was a segmentation fault several
statements after the call that was wrong.

`strictEqual` compares two numbers with `Object.is`, so `NaN` is equal to
itself and `0` is not equal to `-0`. That is what node answers and not what its
documentation says; one `node -e` settled it. The same command settled that a
custom message replaces the headline of a strict comparison while keeping the
values under it, and replaces the whole message for every other member.
`ok(value)` is `assert(value)`, and node's message quotes the source of the
call, which is a compile-time constant here: the one place this can be more
exact than an engine reading its own stack. `equal` and `strictEqual` are two
lowering arms rather than one with a flag, because `==` and `===` are two
operators, and the loose one refuses a pair of types whose coercion JavaScript
would decide at run time.

A failed assertion throws through `tsi_throw_named`, so what a program catches
is an `Error` whose `name` is `AssertionError` and whose `message` is node's.
Three names on the module are refused rather than built, each because a class
is not a value here. `assert.AssertionError` cannot be constructed and carries
no `actual`, `expected` or `operator`; `e.name` and `e.message` are there.
`assert.Assert` is the constructor behind `assert.strict`. And `assert.strict`
is a namespace rather than a value, so `assert.strict.equal(a, b)` reaches the
same surface with the loose four made strict, and `namespace_of` walks the
dotted name to find it.

## `node:test` is TypeScript

A test file is a tree of closures, a run is a walk over that tree and a report
is a fold of that walk. That is a data structure, which is what `AGENTS.md`
says belongs under `lib/`, so `node:test` is `lib/node/test/` compiled into the
program that imports it. `index.ts` is the registration surface, the walk and
the flags; `tree.ts` is `Node`, `TestContext`, `SuiteContext` and `TestAssert`;
`report.ts` is the four reporters; `snapshot.ts` is the snapshot store; and
`mock.ts` is the tracker that refuses by name. As a table it would have been a
line per method and a call boundary in the middle of every assertion, and
`t.assert.strictEqual` could not have been the comparison the compiler emits
from the argument types. The assertions themselves cannot be TypeScript for the
same reason in reverse: they are emitted, not called.

**Every registration is an overload pair.** `void | Promise<void>` is one type
in TypeScript and two here, so `test(name, fn)` is declared once for a body
that answers a promise and once for one that does not, and so are `it`,
`describe`, `suite`, `skip`, `todo`, `only`, the four hooks and
`expectFailure`. The body is compiled per signature, which is also what checks
them: a signature its own implementation cannot satisfy is an error rather
than a promise nothing verifies.

**The promise-returning signature is declared first, and the order is
load-bearing.** Overload resolution takes the first candidate the arguments
fit, and an `async` arrow fits `(t) => void` too, since a function answering
something is assignable to one answering nothing. Declared the other way round,
every `async` body compiled under the `void` signature and the `await` in the
implementation had a `void` to wait for. A test whose assertions all ran before
its first `await` still passed, so every fixture agreed with node while an
assertion after one was invisible and the run exited zero. Each registration
writes its own wrapping around the body rather than sharing a helper, because a
helper taking `(t: TestContext) => void` has the same fault for the same
reason. `tests/testrunner/awaited.test.ts` is the fixture that fails without
this, and "a failure after an await fails the run" is the gate check that holds
it.

Inside a shard the order is node's. A suite's body runs at registration and
the tests in it run later, a suite's children run one at a time unless
`--test-concurrency` asks for more, and a body runs to its next `await` before
any other does. There is one `running` context for that reason, which is what
`getTestContext` answers and `expectFailure` hangs its `<anonymous>` subtest
on. A file that registers a test runs it, the way `node a.test.js` does
without `--test`, through a microtask scheduled by the first registration.
`only` means nothing without `--test-only`, which is node's rule too, and a
suite with nothing left to run runs no hooks either.

The surface is all seventeen of node's exports and all twenty-three members of
a test context, checked against `node -e` rather than against the
documentation. The exports are `test`, `it`, `describe`, `suite`, `before`,
`after`, `beforeEach`, `afterEach`, `skip`, `todo`, `only`, `expectFailure`,
`getTestContext`, `snapshot`, `assert`, `mock` and `run`. The context carries
`name`, `fullName`, `filePath`, `passed`, `error`, `tags`, `workerId`,
`attempt`, `signal`, `assert`, `mock`, `test`, `before`, `after`, `beforeEach`,
`afterEach`, `waitFor`, `log`, `diagnostic`, `runOnly`, `skip`, `todo` and
`plan`. `t.assert` carries all twenty of node's, including `snapshot` and
`fileSnapshot`. `t.signal` is a signal nothing aborts, and truthfully so: node
aborts it on a timeout or a cancellation, and neither interrupts a body here.

## Discovery is node's pattern

The files `ferrits test` finds are the ones node's own default pattern finds,
read off `lib/internal/test_runner/utils.js` rather than invented, so a project
that runs under both finds the same files: `*.test.ts`, `*-test.ts`,
`*_test.ts`, `test-*.ts`, `test.ts`, and anything under a directory called
`test`. The walk skips `node_modules`, which is node's own exclusion, and
`.git`, `target`, `dist`, `build` and `.cache`, because a compiled test found in
build output is a second copy of one that already ran. A path named outright
is run whatever it is called. `crates/ferrits/src/testrun.rs` is the discovery,
the generated entry and the run.

The JavaScript half of node's pattern is matched too and then refused by
name: this compiler builds TypeScript, and a `.js` test that silently did not
run is the one outcome a runner may not have.

## One binary, run once per shard

Node spawns a process per test file and pays for an engine in each of them.
Bun does not spawn. This does neither: every discovered file is compiled into
one binary, and that binary is run once per shard with the files divided
between the shards. The entry `ferrits test` generates imports one wrapper per
file, and each wrapper imports its test file and then calls `__file(path)`.
An `import` is hoisted, so a wrapper's own body runs after the file it imported
has finished registering, which is exactly when the names of what it
registered are known and nothing else has run. The entry directory is named for
the file list and not for the process, because the entry and its wrappers are
files in the graph the build is keyed on. A directory that moved every run put
a new path in the key and made every run a miss; naming it for the list took
the warm run from 311 ms to 3.

The parallelism is processes, not threads. Every count in the runtime is
thread-local, so a runner that ran tests on threads would have to solve that
first, and there is no reason to: what is being started is not an engine, so a
shard costs a spawn and nothing else.

**A shard is a contiguous block of files**, where node's `--test-shard` takes
every n-th. Blocks are what make the sharded report identical to the unsharded
one: concatenating them is the file order a single run would have used, so a
test's own `console.log` lands where node puts it. Round-robin exists to
balance a CI matrix across machines, and blocks balance as well for the case
this has, files of the same order of size on one machine. "One shard and three
write the same report" is the gate check that holds it, comparing the two
byte for byte after the durations are normalised.

**Where the cuts fall comes from what the last run measured.** Each shard
reports what every file it ran cost, and the parent keeps those beside the
binary as one line per file, written whole and renamed into place so a reader
sees the old file or the new one. `blocks` in `testrun.rs` then cuts the list
so the blocks cost the same rather than hold the same number of files, because
files divide evenly by count and never by work. A file nothing has measured is
assumed to cost the average of the ones that were, so a new one is not free
and the first run still fans out one shard per core. The parent hands each
shard its block's bounds as an argument the binary reads beside node's own
`--test-shard=i/n` spelling, and marks it a child so the summary is left to
the parent, which sums what every shard counted.

**A run with nothing to divide is not divided.** A process costs about what a
small suite's tests do, so twenty of them for three milliseconds of work is
twenty spawns to save nothing. `default_shards` reads the last run's total
off the same timings: below ten milliseconds the run is one process, above it
one shard per ten milliseconds up to one per core and never more than there
are files. One file is one shard, which is also what makes
`ferrits test one.test.ts` behave exactly as running it does. A single shard
also streams its lines as they are written rather than buffering them for a
stitch that has nothing to join, so a long suite shows its progress; it still
goes through the child protocol rather than being handed the terminal, because
that is what lets a shard that dies be reported. `--shards` overrides all of
this.

**The report is written per file rather than per run.** Node runs each file in
a process of its own and prints what that file said before starting the next,
so a suite whose tests print reads the same under both only if the lines go out
in that order. One process running every file groups them itself, and a
reporter builds its output into a string and writes it at the end, because
node's reporter is a stream at the far end of a pipe and a test's own
`console.log` lands before any of it.

**A shard that leaves early is a failing file, not silence.** It was silence
once: the counts line never arrived, the parent summed zeros, and a
`process.exit` inside a test read exactly like a suite that passed. Node
reports the file as a failing test called by its path and exits non-zero, and
so does this, with the shard's exit status beside it, or the fact that a
signal took it, which node has nowhere to put. The gate runs that check with
one shard and with two.

## `--test-timeout` is a race, not an interruption

Node cancels a test that runs past `--test-timeout`, and this cannot: a body
that has started keeps running, because there is no way to unwind a closure
from outside it. What runs instead is a race between the body and the clock,
and the race buys what the flag is for, which is a run that finishes. A test
waiting on a descriptor that never becomes ready stops holding everything
after it up, node's own message and `cancelled` count come out, and the exit
status is node's. What the race cannot see is a body hung in a loop that
yields to nothing; that body never reaches the race. A shard that exits or
crashes without its counts is caught by the parent as a failing file, but a
shard that hangs is not given a deadline.

## Reporters, held against node

The `spec`, `tap`, `dot` and `junit` reporters write what node writes, and
`just testrunner` (`crates/gate/src/groups/testrunner.rs`) runs `spec`, `tap`
and `junit` against `node --test` on `tests/testrunner/` and compares them
line by line. A test runner cannot be compared byte for byte, since every line
carries a duration and no two runs agree about those, so the comparison
normalises exactly two things, both written down in that file. The durations,
and the block node prints under a failure, which is a stack trace and the
assertion's own `actual`, `expected` and `operator`: there is no stack here and
an `AssertionError` carries its message alone. Everything else is exact, every
`✔`, `✖`, `﹣` and `▶`, every `# SKIP` and `# TODO`, the summary counts, the
TAP lines and the TAP plan renumbered across shards, the failure headings, the
JUnit elements and attributes, and the exit status. Node is run with
`--test-concurrency=1` because its reporter emits a diagnostic when the event
arrives, so a `t.log` from one file can otherwise land in the middle of
another file's results.

The gate also asks the two questions a runner has to answer the same way every
time, because both were once answered wrongly here: that a shard whose process
leaves early fails the run, and that a test which fails only after its first
`await` is seen. And every `.test.ts` fixture is compiled again under
`--rc-check`, because a runner holds a tree of closures for the whole run,
which is the shape a counting mistake hides in.

## Snapshots

`t.assert.snapshot` and `t.assert.fileSnapshot` write node's own file format,
read off a file node wrote rather than out of its documentation: entries sorted
by key, separated by a blank line, each ``exports[`<name> <n>`] = `<value>`;``
with the value between newlines. The serialiser is `JSON.stringify(value,
null, 2)`, which is node's default serialiser and not `util.inspect`, so a
value JSON cannot carry is refused at the call by the same rule that refuses
it to `JSON.stringify`. Node serialises those through `util.inspect` instead
and the two would then disagree about the file, so refusing is the honest half.
`tests/testrunner/snapshot.test.ts` is checked in beside the file node
generated for it, and the gate compares what this serialises against what
node wrote rather than against itself, once leaving the file alone and once
under `--test-update-snapshots`. `snapshot.setResolveSnapshotPath` is honoured.

## The binary is cached, and a watch loop pays the tests

The binary lives under the cache root's `test/` directory, keyed on every
source the loader reached and the compiler's own runtime stamp, because the
runtime the binary carries is part of what it is. A second run pays the load,
which is 0.7 ms for the forty-four files of the twenty-file suite below, and
nothing else. `--watch` re-runs whenever anything the last build read changes,
and each pass is the command run again rather than the work done in process:
the cache is keyed on the graph, so a pass that changed nothing pays the load
and stops, and a pass cannot leave the next one holding anything. The stamp
covers both the sources the build reached and what discovery answers now,
because a file that appeared is the one a stamp over the last graph cannot see,
and a suite that never notices a new test is worse than one that rebuilds too
often.

An edit pays the compile, and [the command line](cli.md) is where the compile's
cost is taken apart. For this suite it is 1.1 ms to load, 3 to check, 12 to
build the intermediate form and write 891 KB of LLVM IR, and 250 for clang to
turn it into an object. The reachability walk, the class pruning and the
object cache keyed on the emitted module described there took a rebuild from
452 ms to 302, and to 71 for an edit that leaves the module identical.

## What it costs

Twenty files and forty tests, two assertions each, measured on this machine
and recorded in `README.md`'s "Running tests":

```
node --test          111 ms
bun test              14 ms
ferrits test            3 ms      warm; the first build is 302 ms
```

Most of node's figure is the boot: `node -e ''` alone is 10 ms and node spawns
a process per test file.

Eight files that each wait 60 ms, from the same source:

```
one shard, in order   484 ms
node --test           134 ms
ferrits test            64 ms      the eight overlap, so it costs about one
```

## What is refused, and why

Four exports are declared and refuse by name rather than being built, and none
of them is effort. A refusal in a `lib/` surface is a throw rather than a
compile error, because the file is TypeScript rather than a table and has no
`Lower::Refused` to declare one with; each throws an `Error` carrying the
sentence a table entry would have carried. That is the one place this project
reports a decision at run time, and the alternative, leaving the export off,
would have said less.

**`mock` will not be built, and the reason is the compiler rather than the
effort.** Every function here is a symbol the linker resolved, and every call
to one may already have been inlined, so there is no cell holding the callee to
write a replacement into. Node can do it because a function there is a property
of an object and a call is a lookup. `MockTracker` is declared member for
member in `lib/node/test/mock.ts` and each member says this. Passing the
dependency in is the shape that works, and it works under node too.

**`test.assert.register` will not be built either**, for the same kind of
reason: `t.assert`'s members are the comparisons the compiler emits from the
argument types at each call, and a member added at run time has no call site
for one to be emitted at.

**`run()` takes files, and a file has to be compiled in before the binary
starts.** The list is chosen by `ferrits test <paths>`, at compile time. A
programmatic runner over the tree already registered would be buildable and
would not be node's, whose whole point is the file list.

**`snapshot.setDefaultSnapshotSerializers`** is refused because the walk
`JSON.stringify` uses is emitted where the call is, so there is no per-value
function to replace.

Two more are shapes the compiler does not have, and both are compile errors
naming what was written.

**The options bag `test(name, { skip, todo }, fn)` is not built**, and what
stops it is not the union. A parameter of `(() => void) | { skip: boolean }`
compiles, narrows on `typeof` and calls the function arm, which was measured
rather than assumed. Two other things stop it. An overload set compiles its
body once per signature, so what the body sees at position one is that
signature's type and never the union: in the `(name, fn)` specialisation the
parameter is `() => void`, and reading `.skip` off it is an error in a branch
nothing can reach. And `void | Promise<void>` is what forces the overload pair
in the first place, while a union of two function types is a sum that is not
callable, so the two cannot be folded into one signature either.
`{ skip: "a reason" }` wants `boolean | string` besides, which is a union this
does not express. What node also has and this does have is the top-level
`skip`, `todo` and `only`, `t.skip()` and `t.todo()` inside a body, and the
`--test-concurrency` and `--test-timeout` flags, which is every option that
bag carries.

**`test.skip` and `it.only` are not built.** Node's `test` is a function
object with properties on it, and a function is not an object here. The
top-level `skip`, `todo` and `only` are the same three registrations under the
names node also gives them.

## What is left

`--test-timeout` frees a test that is waiting on something and cannot stop one
that is not; a body hung in a loop that never yields hangs its shard, and the
parent gives a shard no deadline. `t.signal` is never aborted for the same
reason. The `dot` reporter is built and is not among the three the gate
compares against node. The options bag and `test.skip` wait on two type-system
shapes, an overload body that reads one position as two types and a function
that is also an object, and neither is planned for this surface's sake.
`assert.AssertionError` as a constructible class with `actual`, `expected` and
`operator` on it waits on a class being a value. `mock`, `test.assert.register`,
`run()` and `setDefaultSnapshotSerializers` are refused by decision and are
not going to be built.

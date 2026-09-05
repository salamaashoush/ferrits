# Prompt: a CLI that beats bun and node, and a type system that earns it

Paste this as the next task.

---

Work in `/home/sashoush/Workspace/tsllvm`, on the branch `node-surface`, which
is **twelve commits ahead of `origin/main` and not pushed**. Do not create a
worktree off `origin/HEAD`: it has none of this and you would start from
scratch without noticing. Do not push, and do not touch `main`.

The goal in one sentence: a command-line program written against
`~/Workspace/clap-ts` compiles here, answers what bun answers byte for byte,
and runs faster than both bun and node; and the type system underneath it
accepts every TypeScript program that is sound, refuses only what is genuinely
impossible, and says why in a sentence naming the types.

## Where to read first, in this order

1. **`CLAUDE.md`**. The compatibility contract and how the API surface is one
   table. Read the whole of it before writing a line. The rule that matters
   most: an unsupported construct is a compile error naming it, never an
   approximation, and a program that behaves differently from node has
   diverged however much faster it got.
2. **`NEXT-CLAP.md`**, whose first two sections were rewritten and are current:
   what the eleven remaining errors are and what each costs. Everything below
   "What was built, and what it is measured at" was written when the node
   surface was the obstacle and is history rather than instruction.
3. **`ROADMAP.md`**. Entries AT to AW are the last two sessions. "Not
   implemented" and "Divergences, named" are the two lists you must keep
   honest: anything you decline goes in the first, anything that differs from
   node in the second, with the reason. Entry AW is what the type system grew
   last session and is the shortest description of the machinery you will be
   working inside.
4. **`NEXT-PERF.md` and `OPTIMIZATIONS.md`** for the performance half.
   `OPTIMIZATIONS.md` is what exists, `NEXT-PERF.md` is what was measured and
   not yet done. Read both before inventing a pass.
5. **`crates/tsllvm/src/ty.rs`**: `Ty`, `Prim`, `Repr`, `BUILTINS`, `sum_slots`,
   `unknown_members`, `unknown_member_for`, `describable`. The representation
   of every type is here.
6. **`crates/tsllvm/src/infer/check.rs::compatible`**, the assignability rule, and
   `crates/tsllvm/src/infer/mod.rs::show`, which is what makes an error name a type rather
   than an interned index.
7. **`crates/tsllvm/src/infer/decl.rs::resolve`**, type resolution, including the
   distribution added last session.
8. **`crates/tsllvm/src/api/mod.rs`**: `t!`, `Lower`, `Arg`, `Ret`, `members!`, `thunkable`.

## The work, numbered, in value order

Items 1 to 3 are the eleven errors. 4 is the thing the whole exercise is for.
5 and 6 are what "faster" and "the whole type system" actually mean.

### 1. The described box: `unknown` holding what is not one of its shapes

**What is wrong.** Three errors, all in `runner.ts`. `catch (e)` gives an
`unknown`, `runError = error` puts an `Error` in one, and
`runError instanceof Error` asks which class it is. `unknown` holds a string, a
number, a boolean, `null`, any array and any record, and nothing else, so an
`Error` is refused by name.

**The shape of the fix**, which `NEXT-CLAP.md` calls item 1a and which is
designed rather than open. Tags 0 to 5 are handed out by `ty::sum_slots` and
must not move: that path is measured and is what `JSON.parse` produces. Tag 6
is free. Make it a described box, a pointer to `{ i64 type_id, i64 payload }`
from `ts_alloc(16)`, so its count sits behind the pointer exactly as the
`number` cell's at tag 5 does and `sum_thresholds` keeps its ordering.

The module emits a table from `type_id` to that type's `dup`/`drop` pair, the
word `typeof` answers, and the class `instanceof` compares against. Those are
all compile-time facts, so the dispatch is a `switch` in emitted code rather
than a runtime table: `emit.rs::witness_table` is the precedent for writing a
per-type constant and its entries.

**What it costs, and where it will bite.** `console.log` and `JSON.stringify`
of an `unknown` walk it; a tag they do not know is a wrong read rather than a
refusal. `runtime/json.c::ts_json_unknown` and the tagged arm of
`crates/tsllvm/src/build/lower/console.rs` are the two walkers, and the container guard
already there (`tsi_unknown_array_check`) is the pattern: ask, and stop the
program by name when the answer is not one you can read.

### 2. A layout narrowed to a subset of its fields

**What is wrong.** Two errors, `runner.ts:648` and `744`: a `RunIO` passed
where `{ stdout: OutputSink; stderr: OutputSink } | undefined` is wanted.

**Why the rule that exists does not fire.** A layout that *begins* with another
is already one of it, which is what a subclass and its base are. Layout order
is alphabetical, so `RunIO` is `[finish, stderr, stdout, styles]` and the
parameter is `[stderr, stdout]`: the shared fields are not at the shared
offsets. Writing `interface RunIO extends Io` does not help, and I checked
that rather than assuming it.

**Two answers, and the second is the one this compiler is in a position to
give.** A copy at the coercion is sound and loses identity, which is the trade
this project turned down for the witness and should turn down again.
Monomorphising the callee on the argument's layout is the whole-program answer:
`runCommand`'s `io` parameter is read and never stored, so a specialisation per
call site costs nothing at run time. `crates/tsllvm/src/infer/generic.rs` is where
monomorphisation lives.

Whichever you pick, say so in `ROADMAP.md`.

### 3. `parser.ts`'s six, which are four features

- **An array of a union assigned to an array of one member** (126, 127).
  `(PossibleValue | { name: string })[]` into `PossibleValue[]`. Sound
  TypeScript: `{ name: string }` satisfies `PossibleValue`, whose other three
  members are optional. It is representation that refuses, a payload of tagged
  cells against a payload of pointers. The fix is at the `map` callback's
  return, whose hint should reach the ternary's arms.
- **Narrowing a string set by a chain of `||` equality tests on one path**
  (264). `def.action === 'help' || def.action === 'helpShort' || ...` proves
  the union of the three on the branch that took it. `narrow` returns nothing
  for `Or` on the true branch, which is right in general and wrong when every
  arm narrows the same key: join them.
- **Calling a function-typed property after `typeof x === 'function'`** (431).
  `callable_field` finds it; the narrowing does not reach it.
- **`not all code paths return a value`** (424) is the fallout of the above and
  should go with it.
- **A sum widened past its declared set** (1061).

### 4. Run it, and hold it against bun byte for byte

This is the item the other three exist for, and it is where a compiler that
type-checks stops being the same thing as a compiler that works.

```
./target/release/tsllvm build ~/Workspace/clap-ts/src/index.ts -o /tmp/clap
```

When that produces a binary, write a CLI against clap-ts's whole surface and
run it under both. Hold **byte-identical stdout, stderr and exit status** for
the same argv: help text, error messages, `--version`, an unknown flag, a
missing required argument, a subcommand, a value that fails validation. Help
text is the hardest of these and the most likely to be wrong in a way nothing
else catches, because it is the one place column widths, wrapping and colour
all meet.

Then `~/Workspace/clap-ts/src/__tests__/`: 612 tests across 21 files, passing
under bun today. Ones that cannot run here are named with the reason.

### 5. Faster than both, which is a gate rather than a phase

`RUNS=5 ./benchmarks/micro/run.sh`. The tsllvm column must be less than or
equal to both other columns on every row, and the table below is the floor. A
row that gets slower is a failure even if every suite is green.

Then the thing this is actually for: **argument parsing**.
`~/Workspace/clap-ts/bench/parse.bench.ts` is a `mitata` benchmark of parse and
validate. Port it to a plain timing loop and compare the three. The shapes
involved are a record of definitions, a union for the value, a pattern for
kebab-to-camel and a record for the result, and that is string work over small
arrays, which is what this compiler is supposed to be good at. `scratchpad`
work last session had those shapes at 127 ms against bun's 224 and node's 228;
clap-ts itself is the real measurement and has not been taken.

**Type-based optimisation is the whole point, so name what the types buy.**
Each of these is a whole-program fact a JIT cannot have:

- **Reuse analysis (Perceus)** is the largest one not built. An allocation
  whose predecessor died in the same block can be written in place. `push` at
  39 ms is where it would show, and a parser building a result record per
  argument is the shape that benefits.
- **Escape analysis**, which `Analysis::stack_new` already has the beginning
  of: an object that does not outlive its frame needs no allocation at all.
- **Devirtualisation**, now including the witness: a call through a table whose
  concrete type is known at the coercion is a direct call, and `crates/tsllvm/src/devirt.rs`
  already does this for closures.
- **The representation fixpoint** that keeps a `number` in an `i64`. It exists;
  what to check is that the new types did not widen anything. `--show-repr`
  prints what it decided.
- `tests/timing/fold_check.ts` and the `heavy`, `chain` and `nomod` rows are
  what prove a loop still folds. Nothing on the static path may pay for the
  dynamic one.

**`math_intensive` is the one default-mode loss**, 40 ms against node's 30, and
`README.md` says why: V8 does something with the reciprocal that neither
ahead-of-time compiler matches, and the same kernel in C at `-O3` is 46 ms.
`--fast-math` takes it to 11. Whether it is winnable without the flag is open
and is a good question.

### 6. The whole type system, and errors only where a program is impossible

Two halves of one requirement, and the second is what makes the first safe.

**Accept what is sound.** `ROADMAP.md`'s "Not implemented" list, in this
order.

- Generics past monomorphisation's current reach: generic classes, generic
  methods on a generic type, inference from a return position, and a type
  parameter constrained by another. `crates/tsllvm/src/infer/generic.rs` is where this lives.
- Unions of anything. `sum_slots`' seven tags is the only ceiling now that
  `unknown` is a top type, and a union past seven members should widen to
  `unknown` rather than be refused.
- Template literal types, which `StrSet` is most of already.
- Index signatures on an interface, so `{ [k: string]: T }` is the `Dict` it
  already means, and `keyof` over one.
- Tuples with a rest element, and the spread into a call that
  `path.join(...parts)` wants.
- `satisfies` against a generic, and `const` type parameters.
- Declaration merging and module augmentation, which is how a plugin adds to a
  published type.

Each needs a program in `tests/conformance/` that is byte-identical to bun
*and* node and passes `tsc --strict --noUncheckedIndexedAccess`. That is not
optional; it is how `just conformance` knows.

**Refuse only the impossible, and say why.** Three failure modes, in order of
how much they cost a reader:

- *A sound program refused.* Every one is a bug. The eleven above are all of
  this kind. When you find another, the question is always whether the
  refusal is about representation or about the rule, because only the first
  is real.
- *An error that names an interned index.* `Analysis::show` renders a type
  against the tables that hold its members, so `sum#5` reads
  `boolean | string` and `object#8` reads `OutputSink`. It is wired into
  `check_assign`, the comparison errors, `cannot reinterpret` and
  `cannot index into`. Roughly fifty `err(` sites still interpolate a `Ty`
  directly; `grep -n 'format!("' crates/tsllvm/src/infer/*.rs | grep '{'` finds them.
- *An error that says what, not why.* The good ones in this codebase name the
  mechanism: "spreading `X` needs an object with a declared layout", "this
  array reached the `unknown` from a typed value". The bad ones say
  "not supported yet in the MIR builder", which tells a reader nothing they
  can act on. Those are worth rewriting as you meet them.

## The measurements, so you do not re-derive them

clap-ts, at `e093f85` on `node-surface`, with clap-ts on its branch
`distributive-arg-inference`:

- whole-program from `index.ts`: **11 errors**, from 68 two sessions ago.
  `parser.ts` 6, `runner.ts` 5.
- The error sink caps at **20** (`crates/tsllvm/src/infer/util.rs`), which is why a large
  module reports exactly twenty. Raise it to census and **restore it before you
  commit**; the tree must not carry that change.

`RUNS=5 ./benchmarks/micro/run.sh`, milliseconds, lower is better, measured
last session:

| case | tsllvm | bun | node |
|---|---:|---:|---:|
| nodepath | 34 | 73 | 135 |
| readline | 8 | 56 | 29 |
| nodeproc | 10 | 13 | 90 |
| nodefs | 19 | 28 | 42 |
| json | 15 | 35 | 35 |
| push | 39 | 101 | 124 |
| readfile | 28 | 77 | 124 |
| strbuild | 22 | 36 | 40 |
| await | 9 | 21 | 25 |
| chain | 3 | 29 | 147 |

`nodepath` was 264 ms before it was measured and three quarters of that was
system time; `readline` was 2,349 ms. Both are in the table because they are
where a regression shows first.

Gate sizes at `e093f85`: conformance **115** programs all identical, rc **172**
programs 0 failing, reproducible **500** compilations, ABI **866** helpers and
**1,205** members, clap-ts's own suite **612** tests passing under bun.

**This machine has a stuck process**, `/tmp/tmp.9Is48t85Bb/lk…/exe 500`, an
orphaned leak-test binary pinning a core for over a day, and the owner's own
`vite build` pinning another. Every benchmark here is measured against two
occupied cores. Check `uptime` first; the numbers above were taken that way, so
they compare, but a fresh number taken on a quiet machine will not match them.

## What was already rejected, and why

You will reach for these first. Each was measured or reasoned and turned down.

- **Boxing a `string[]` into a fresh `unknown[]` on the way in.** Sound, no
  layout change, an afternoon. Rejected because it loses identity:
  `const a = [1]; const u: unknown = a; (u as number[])[0] = 2;` then `a[0]` is
  2 in node and would be 1 here.
- **Making `Array.isArray` answer false for an array whose elements are not
  `unknown`.** Cheaper than self-describing containers, and a wrong answer
  rather than a missing feature.
- **Packing the element kind into `TsArray.kind`'s spare bits.** `kind` is what
  the poller and every `rc_fail` check read to tell one object from another.
- **A witness that is an object of the interface's own layout holding
  closures.** Built, shipped, and then replaced within the session, because it
  is a coercion and coercions lose identity: `sink === process.stdout` was
  false where node says true. The pair behind a pointer keeps the value, and
  `===` reads it back out. Do not go back to the cheap one.
- **Two words in the interface-typed slot**, which is the textbook fat pointer.
  Correct, and it needs every local, field and array element to stop being
  eight bytes. The pair is boxed instead: one word to hold, one allocation at
  the coercion, identity kept.
- **`Lower::Custom` for a property.** A property has no call expression.
  `Lower::CustomProp` exists for that reason.
- **Editing clap-ts where it fights the compiler**, which still stands. What
  does not count as fighting is a bug in the library: `InferArgValue` answered
  `string` for a value that is a `string | number | boolean | string[]`, tsc
  agreed, and fixing it deleted two false assertions. Check which one you have
  before reaching for the file.

## How it verifies

Run these. The bar is beside each.

```
cargo clippy --release --all-targets        # nothing; every lint is denied
./target/release/tsllvm abi-check           # "agree with the table"
just conformance                            # "all green"
just rc                                     # "all green"
just runtime                                # "all green"
just verify                      # "identical to the reference engine"
just reproducible                           # "reproducible over 3 runs each"
just sanitize                               # "sanitizers clean"
```

`just ready` runs all of them. **Do not run the docker `linux` recipe.**

Two more that are the actual bar:

```
RUNS=5 ./benchmarks/micro/run.sh
./target/release/tsllvm build ~/Workspace/clap-ts/src/index.ts -o /tmp/clap
```

The error count must fall and never rise; record it in the commit message of
every stage. Every benchmark row must stay at or under the floor above and
under both other engines.

## The traps

Every one of these cost an hour or a day.

1. **Do not run a gate while editing a source file.** Every recipe rebuilds, so
   a half-finished edit fails a run you were relying on and reads as a
   regression. `just sanitize` and `just runtime` each take upwards of
   twenty minutes on this machine; plan to batch a commit's worth of work
   before starting one.
2. **The error sink caps at 20** and you will raise it. Check
   `git diff --cached crates/tsllvm/src/infer/util.rs` is empty before every commit. This
   nearly landed twice.
3. **An `RValue` that keeps a value must say so in three places in `rc.rs`**:
   `produces_owned`, `aggregate_elements`, and both arms of the retained-locals
   walk. `IfaceNew` was in the first and not the others, and the witness freed
   the object it was built over: a segfault three statements later.
4. **`elem_ops_symbol` serves promises, streams and groups as well as
   containers.** A table with null `dup`/`drop` crashes those, which is why
   `Const::AnyOps` is a separate constant from `Const::ElemOps`. Do not merge
   them back.
5. **The interning key distinguishes an all-method type from a record of
   function-typed properties.** Without it clap-ts's `StylesDef`, eight
   function properties, becomes an interface and every spread of it is refused.
6. **A conditional distributes only over a naked type parameter.** An indexed
   access such as `A['type']` must not, and `[T] extends [U]` is the idiom for
   asking on purpose. tsc does exactly this and clap-ts depends on both halves.
7. **`Const::Null` is not a null pointer.** It is the `null` *value*, a
   `TsString` with `data` absent. Use `Const::Undef` for an argument that is
   absent.
8. **A new counted type is five places**, two of them exhaustive matches: the
   `Ty` variant, `ty::BUILTINS`, the `t!` arm, `Display`, and `mir::rc_managed`.
   `just rc` and `just sanitize` are the gates, not `cargo build`.
9. **A runtime helper borrows its arguments.** One that hands a value back is
   handing back a reference, so it takes one: `ts_unknown_array` and
   `ts_iface_data` both had to, and the first crashed until it did.
10. **`epoll_ctl` refuses a regular file with `EPERM`.** Anything watching a
    descriptor needs the non-pollable path, or `prog < input.txt` reads nothing.
11. **`Flag::LOOP` decides whether `ts_run_loop` is emitted at all**, and
    `Flag::UNKNOWN` whether the `unknown` encoding is handed over. Wrong the
    permissive way is a slow build; wrong the other way is a null pointer where
    the tags should be.
12. **A record's C struct is in alphabetical field order** and
    `crates/tsllvm/src/api/record.rs` writes node's enumeration order. Two different lists.
13. **`RUNTIME_UNITS` in `crates/tsllvm/src/main.rs` carries its length beside it**, and the
    object cache keys on the cflags and every runtime source. A new unit that is
    not in the list reuses the previous object set and fails at the link.
14. **`sum_slots` has seven tags** and returns `None` past that. Tag 6 is the
    only one free.
15. **bash redirects an asynchronous command's standard input from
    `/dev/null`** unless there is an explicit redirection. the `// stdin:` directive and the
    `<&0` in each runner are what handle it.
16. **Measure before optimising, and decompose before concluding.** A print
    benchmark that looked 12% slower took four wrong explanations before the
    decomposition settled it.

## The rules that bound this

Commit in logical units, whole files rather than hunks. If two changes cannot
separate at file level, say so in one sentence in the message and commit them
together. Do not push. Do not touch `main`, in either repo; the clap-ts fix
lives on `distributive-arg-inference` and its `main` does not have it.

No AI signature anywhere: no `Co-Authored-By`, no "Generated with", no emoji,
in commits or in code.

Comments earn their place by carrying the why the code cannot: a hidden
constraint, a subtle invariant, a workaround for a named bug. Anything a reader
infers from the names goes. No phase labels, no ticket keys.

When you decline something it goes in `ROADMAP.md`'s "Not implemented" with the
reason. When something differs from node it goes in "Divergences, named". A
difference nobody wrote down is the failure mode the whole contract exists to
prevent.

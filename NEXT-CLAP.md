# Prompt: compile a real library, and let it pick the work

Paste this as the next task.

---

Work in `/home/sashoush/Workspace/tsllvm`. The goal is one sentence:
`~/Workspace/clap-ts` compiles with this compiler, runs, and answers what bun
answers. It is 3,967 lines of TypeScript across seven modules, it has zero
dependencies, and it is somebody else's code rather than an example written to
fit. That is the point: it chooses the work instead of being chosen to suit
what already exists.

## Why this target and not another

An argument parser is the smallest real program that needs the whole of stage 3.
Its central value is `string | number | boolean | string[]`, because that is
what a command-line argument *is*, and its public surface is a mapped type over
a generic, because that is how it gives a caller back the arguments they
declared. Neither can be avoided by writing the library differently. So the
features fall out of the program rather than being picked off a list.

It also finishes: nine test files and a `mitata` benchmark already exist, so
"done" is checkable and "faster" is measurable.

## Where this stands, measured rather than guessed

**The four `as` errors are gone, and they were the library's.**
`parseResult.args as ParsedArgs<ArgsDef>` asserted something false rather than
unproven: `InferArgValue` tested `A['action']` and `A['type']`, which are
indexed accesses rather than naked type parameters, so the conditional never
distributed and `ParsedArgs<ArgsDef>` came out `Record<string, string>` for a
value that is a `string | number | boolean | string[]`. tsc agrees, which is
what makes it clap-ts's bug and not this compiler's reading of it.

Splitting it into `ArgValueOf<Act, Ty>` puts each union behind a naked
parameter and both assertions delete. That is committed in clap-ts on the
branch `distributive-arg-inference`, with every literal's answer checked both
directions and its 612 tests passing; `main` there does not have it. This
compiler grew distribution in the same commit, because without it the base case
still answered `string` and the cast error only became an assignment error.

So the premise held after all: the library chose the work, and what it asked
for was a bug fix rather than a change to suit the compiler.

**Eleven errors left**, from 68. What is above this line was written when the
node surface was the thing in the way and the type system was next; the type
system is most of the way through now, and what is left is a short list rather
than a shape. In order of what each costs:

- **`unknown` holding what is not one of its six shapes** (3). `catch (e)`
  gives an `unknown` and `runError = error` puts an `Error` in one, which is
  the described box `NEXT-CLAP.md` called item 1a: tag six, a pointer to
  `{ type id, payload }`, and a table from the id to that type's counting pair,
  the word `typeof` answers and the class `instanceof` compares against.
  `instanceof` on an `unknown` is the same three lines.
  This is the only one of the four that is a feature rather than a line.
- **A layout narrowed to a subset of its fields** (2). `RunIO` into
  `{ stdout, stderr }`. Layout order is alphabetical, so the shared fields are
  not at the shared offsets and the prefix rule cannot fire. Monomorphising the
  callee on the argument's layout is the answer a whole-program compiler has
  and a per-call one; a copy is the answer that loses identity.
- **`parser.ts`'s six**, which are four features: an array of a union assigned
  to an array of one member, narrowing a string set by a chain of `||` tests on
  one path, calling a function-typed property after `typeof x === "function"`,
  and the `not all code paths return a value` those leave behind.



`clap-ts` is 7,945 lines across nineteen modules now, not the 3,967 across seven
this file was written against.

`types.ts` compiles clean, and so does everything it exports. What is left is
**81 distinct errors** across the library, and four modules are one error away:

```
0   types.ts
1   config.ts       narrowing through an optional chain
1   output.ts       narrowing an optional number by a comparison
1   spec.ts         an intersection type
3   progress.ts     `Parameters<typeof f>`
4   prompt.ts       the same, and an intersection
8   parser.ts
9   man.ts
11  argfile.ts
13  markdown.ts, plugins.ts
17  log.ts
18  completions.ts
20  help.ts, index.ts, install.ts, runner.ts, testing.ts, validation.ts
```

The 81, by what they are:

```
28  expected X, found Y     mostly a literal against an interface with
                            optional members, where the hint does not reach
                            through `.map`
 8  cannot reinterpret      `as` through a type this compiler cannot relate
 6  not all code paths return a value
 4  may be null             narrowing that does not reach through a chain
 4  outside the subset      intersection types, all four
 3  is not callable         a function declared with `const f = ...` and used
                            before the declaration is read
 3  is not a set of property names
 3  cannot take a           `Array.from` over an array-like
 2  has no method           a member on a union the checker has not narrowed
 2  unknown type            `Parameters`
 2  a numeric literal type
 2  missing property
 2  cannot compare
 9  one each
```

Two things about that list are worth saying. Nothing in it is a union, a
record, a generic, a mapped type, a conditional type, an `unknown`, a weak
table, a regular expression, an `interface extends` or a node module: those are
built. And nothing in it is a divergence. Every one is a refusal naming what it
refused, which is the contract.

**Four modules were unblocked and then went up rather than down**, which is the
shape to expect: `install.ts` and `plugins.ts` were one error each because the
checker stopped at their first import, and reading past it found what was
behind. `os.homedir` was that import for one and `node:module` for the other.

**The node surface is no longer what is in the way.** `os`, `path`, `process`,
`fs`'s synchronous half, `readline`, `readline/promises` and `module` are built,
in full rather than in the pieces a first example needed. Each is measured
against both engines rather than assumed. `benchmarks/micro/` carries
`nodepath` at 34 ms against bun's 72 and node's 133, `readline` at 8 against 55
and 28, `nodeproc` at 10 against 14 and 90, and `nodefs` at 19 against 28 and
42. What is left is the type system.

## What was built, and what it is measured at

- **Unions with no layout in common.** `Ty::Sum` is a pointer to eight bytes
  whose `kind` carries which member is inside, which is the word `ts_alloc`
  already writes and a discriminated union already reads. The tag is a global
  type id, so assigning a `string | number` to a `string | number | boolean`
  moves nothing. `typeof x === "string"` fuses to one compare against the tag,
  which took 45,000 lines of union-heavy TypeScript from 780 ms to 540 ms and
  removed a string build and a call from every test at run time.
- **Records.** `Record<string, T>` is the runtime's hash table under a second
  type, indexed, enumerated, deleted from, spread, printed and written as JSON
  the way an object is. It is not a `Map`: `Object.entries` over one answers
  its pairs where over a map it answers nothing, and a record whose keys
  include `get` would have answered the method.
- **`unknown` is six shapes**, not a dynamic tier: string, number, boolean,
  null, an array of them, a record of them. That is what `JSON.parse` answers
  and what a configuration file holds. Anything else in one is a compile error
  naming the type. `NEXT-CLAP.md` asked for a decision between stage 5 and
  changing clap-ts; this is neither and it cost nothing new.
- **Generics by monomorphisation**, with `keyof`, `T[K]`, conditional types and
  mapped types. A call site works out its own type arguments, including `G<T>`
  matched field by field against an object literal, which is what lets
  `defineCommand({ args: { ... } })` know its arguments without the literal
  having a type first.
- **Regular expressions, compiled where they are written.** `crates/tsllvm/src/api/regexp.rs`
  carries the measurement that settled vendoring nothing. `examples/regex.ts`
  is byte-identical to bun and node.
- **Flow analysis.** A store narrows, an `if` joins what its branches proved,
  `continue` ends a branch, and `??`, `&&` and `?:` answer both operands.

Argument parsing, which is what this library is, over two hundred thousand
parses of an eleven-token argv against five definitions:

```
tsllvm  127 ms
bun     224 ms
node    228 ms
```

That is `scratchpad/cli/parse.ts` in the shapes clap-ts uses: a record of
definitions, a union for the value, a pattern for kebab-to-camel, a record for
the result. It is not clap-ts, because clap-ts does not compile yet.

## The one decision that is not mechanical

**Answered, and neither way this file offered.** `unknown` is the closed set of
shapes a value that crossed a boundary can have, and it costs nothing new: the
cell, the tag, the release and `typeof` are the ones a union already had. So
there is no stage 5 for this target and no change to clap-ts's public surface.
`ValueParserFn` stays `(value: string) => unknown` and works.

What a program cannot do is put a `Date` or a class instance in one. That is a
compile error naming the type, which is the contract, and it is the line to
revisit if a real program needs to cross it.

## Non-negotiable, in priority order

1. `just conformance`, `just conformance`, `just verify`,
   `just runtime` and `just rc` stay green. `just ready` runs
   them with everything else. Do not run the docker `linux` recipe unless asked.
2. A construct that is not supported stays a compile error naming it. The
   alternative to a divergence is stopping, never an approximation.
3. Every counted type stays counted. `--rc-check` poisons a freed block and
   traps at the mistake rather than several seconds later.
4. Measure. `RUNS=7 ./benchmarks/run.sh` before and after each stage. The
   current numbers are the floor.

## How "done" is checked

- `tsllvm build ~/Workspace/clap-ts/src/index.ts` produces a binary. It does
  not yet: seventy errors remain and the list above says which.
- The files under `src/__tests__/` pass, or the ones that cannot are named
  with the reason.
- A CLI built on it answers what the same CLI answers under bun, byte for byte,
  for the same argv: help text, error messages, exit status.
- `bench/parse.bench.ts` is a `mitata` benchmark of parse and validate. Port it
  to a plain timing loop and compare the three. Parsing arguments is string
  work over small arrays, which is what this compiler is supposed to be good
  at; if it is not faster than bun here, find out why before calling it done.

## Traps, all of which cost a session already

**A union's members may be counted differently from each other.** A
`string | number` is a pointer and a double sharing a payload, and the release
has to switch on the tag. Getting that wrong is a leak nobody finds later, or a
double free that `--rc-check` catches and nothing else does.

**A helper that keeps a pointer is not borrowing it.** The convention here is
that a runtime helper borrows its arguments, and one that stores what it was
given has to take a reference. `ts_console_bind` did not, and because a method
call is very often the *last* use of its receiver, the release landed between
the bind and the work: the walk then wrote through a freed object. It only
showed when the call was the final statement.

**A variadic member's arguments past its declared parameters must still be
typed.** `crates/tsllvm/build.rs` reads the type of each to decide how to write it, and one
nobody typed is a literal with no layout. That bit twice, at the module half
and again at the instance half.

**`Sig` has to carry everything an arity check needs.** `is_variadic` lived on
`Member` and not on `Sig`, so every check that read a `Sig` lost it and
`util.format("%s", x)` was "takes 0..0 argument(s)".

**A list repeated is a list that drifts.** `RUNTIME_UNITS` had a hand-written
copy in `just runtime` under a comment asking that the two be kept
together; `math.c` was added to one and not the other. Both halves read
`crates/tsllvm/src/main.rs` now. The object cache had the same shape of bug: it hashed every
source file's contents but not the unit list, so adding a unit reused the
previous object set and failed at the link.

**Measure before optimising, and decompose before concluding.** A print
benchmark that looked 12% slower took four wrong explanations before the
decomposition settled it: 400k `write` syscalls are 17 ms on their own, the
line machinery is 1 ms over that, and the rest is value formatting. Three of
the four guesses were plausible and all were wrong.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that a helper handing back its
argument is handing back a reference, and that `emit.rs::coerce` asserts rather
than falling through.

## What to do first

The node surface, `interface extends` and the typed array statics are done, so
what is left is the checker. In order of how many modules each unblocks:

1. **A literal against an interface with optional members, through a callback.**
   Twenty-eight of the eighty-one, and the only one of these that is a design
   question rather than a line: the hint has to reach a callback's return from
   the enclosing function's declared return type.
2. **Intersection types**, `A & B`. Four errors and two modules, and the same
   merge `interface extends` already does: one layout holding both sets of
   fields, with a name in both required to agree.
3. **`Parameters<typeof f>`**, which is the parameter list of a function type
   as a tuple. Two modules, and it needs the numeric literal index with it.
4. **Narrowing through an optional chain**, so that
   `opts?.x === undefined ? a : opts.x` sees what the test proved.
   `typeof x === "number"` over a `number | undefined` is the same shape and is
   done; this is the chained one.
5. **`Array.from({ length: n })`**, an array-like rather than an iterable.
6. The rest, each of which is a compiler error naming what it wants.
7. Then the tests under `src/__tests__/`, then `bench/parse.bench.ts` ported to
   a plain timing loop, then `just ready`.

Two traps this file did not have. **A container of a new type needs its element
operations**, and the list the emitter writes them from is a `match` that falls
through to `null` rather than an exhaustive one: a record of unions released
nothing it held, and that was 36% of the parse benchmark. **A string built a
piece at a time has to come out of the allocator its release gives it back to,
at exactly the size that release names.** Growing through `realloc` and handing
the bytes over is two heaps disagreeing about a block; growing in powers of two
and declaring the length loses the difference every time.

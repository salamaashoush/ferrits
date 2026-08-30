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

`tsllvm check src/index.ts` reports **20 errors**. They are not twenty problems:

```
14   a union with no single representation
 3   `any`/`unknown` have no static layout
 1   unknown type `T`
 1   unknown type `Partial`
 1   this type is outside the supported subset
```

The node surface it needs is **already built** and is not part of this task:
`process.exit` (11 uses), `process.stdout` and `process.stderr` (9),
`process.argv` (4), `process.env` (2), `console.log` (1). It imports no
`node:` module at all. `class`, `async`/`await`, `Map` and `Set` are built too.

## The work, in the order that unblocks the most

### 1. Unions that are not already special

Fourteen of the twenty errors, and the reason is one type:

```ts
readonly default?: string | number | boolean | readonly string[];
```

`NEXT-ES2026.md` stage 3 has the design and it still holds. Two cases, and only
the second costs anything: members that are all pointer-shaped with distinct
`kind` tags need no discriminant, because the object header already carries
one. Everything else is `{ i8 tag, [N x i8] payload }` with N the widest member.
`Ty` gains `Union(Vec<Ty>)`, and narrowing through `typeof`, `instanceof` and a
literal discriminant is what makes it usable.

`void | Promise<void>` is three of the fourteen and is the easy case: it is the
return type of the three lifecycle hooks, and a `void` is the absence of a
value rather than one of two shapes.

### 2. Generics, by monomorphisation

`ParsedArgs<T extends ArgsDef>` and fourteen uses of `extends`. One body per
distinct instantiation, keyed on the substituted types *and* their `Repr`,
cached in `Analysis`. Zero cost by construction. Cap the recursion depth and
say so rather than looping.

### 3. Index signatures and mapped types

`Record<string, X>` appears **twenty** times. It is a `Map<string, X>` with
property syntax, and deciding that here rather than later is what keeps object
literals monomorphic.

There is exactly one mapped type, and it is the library's whole reason for
existing:

```ts
type ParsedArgs<T extends ArgsDef> = {
  [K in keyof T]: InferArgOptional<T[K], InferArgValue<T[K]>>;
};
```

Plus `Partial<StylesDef>`. Both are checker work with no representation, so
they cost nothing at run time and unblock a surprising amount.

### 4. RegExp

Not in the error list, because type checking stops before it. It is there:

```ts
text.split(/\s+/)
/^-\d/
invoked.replace(/\.[cm]?[jt]s$/, '')
s.replaceAll(/-([a-z])/g, (_, c: string) => c.toUpperCase())
s.replaceAll(/[^a-zA-Z0-9_]/g, '_')
```

Every pattern here is a literal, which is the case `NEXT-ES2026.md` stage 4
says to build first: compile it *to MIR*, a DFA where the pattern is regular
and a backtracking program where it is not, emitted as a specialised matcher
per literal. `re.test(s)` then allocates nothing.

Note the fourth line: `replaceAll` with a **function** replacer and a capture
group. That is a callback in the replace path, not only a matcher.

## The one decision that is not mechanical

`unknown` appears eighteen times, and fifteen of those are the identifier
`state.unknown`, which is the list of flags the parser did not recognise.
Harmless. Three are the type, and only one matters:

```ts
export type ValueParserFn = (value: string) => unknown;
```

That is clap-ts's public extension point: a caller supplies a parser and gets
back whatever it produces. `let runError: unknown` is an `Error` and
`data: Record<string, unknown>` is a context bag; both can be narrowed by hand.
This one cannot, because narrowing it would change the library's API.

So decide, before writing either:

- **build stage 5 for it**, and this value is the first thing in the dynamic
  tier, reached from `any` and paying what V8 pays; or
- **type it generically**, `ValueParserFn<T> = (value: string) => T`, which is
  a change to clap-ts rather than to this compiler and is arguably what the
  library should have said. Then stage 5 is not needed for this target at all.

The second is not a cheat if it is upstreamed. Say which was chosen and why.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green. `just ready` runs
   them with everything else. Do not run the docker `linux` recipe unless asked.
2. A construct that is not supported stays a compile error naming it. The
   alternative to a divergence is stopping, never an approximation.
3. Every counted type stays counted. `--rc-check` poisons a freed block and
   traps at the mistake rather than several seconds later.
4. Measure. `RUNS=7 ./benchmarks/run.sh` before and after each stage. The
   current numbers are the floor.

## How "done" is checked

- `tsllvm build ~/Workspace/clap-ts/src/index.ts` produces a binary.
- The nine files under `src/__tests__/` pass, or the ones that cannot are named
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
typed.** `build.rs` reads the type of each to decide how to write it, and one
nobody typed is a literal with no layout. That bit twice, at the module half
and again at the instance half.

**`Sig` has to carry everything an arity check needs.** `is_variadic` lived on
`Member` and not on `Sig`, so every check that read a `Sig` lost it and
`util.format("%s", x)` was "takes 0..0 argument(s)".

**A list repeated is a list that drifts.** `RUNTIME_UNITS` had a hand-written
copy in `runtime/tests/run.sh` under a comment asking that the two be kept
together; `math.c` was added to one and not the other. Both halves read
`src/main.rs` now. The object cache had the same shape of bug: it hashed every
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

1. Unions, because fourteen of the twenty errors are one type and every other
   file in clap-ts passes that type around.
2. Index signatures, because `Record` is twenty of the remaining uses and the
   decision affects how object literals are laid out.
3. Generics and mapped types together: the mapped type is over a generic and
   neither is useful alone here.
4. Decide `ValueParserFn`, and say which way.
5. RegExp, literal patterns first.
6. Then the tests, then the benchmark, then `just ready`.

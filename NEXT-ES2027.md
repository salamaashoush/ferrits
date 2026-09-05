# Prompt: ECMAScript 2027, and a ledger that counts it

This file is a conformance ledger, not a plan. What it holds is which of the
current edition this compiler has, measured rather than remembered, and what is
left. `es/LEDGER.md` is the measurement and `just ledger` regenerates it; the
numbers below are copied from it and go stale the moment the compiler moves.

The file this replaces claimed to measure ECMAScript 2026 and counted
statements against a grammar from the project's first weeks. It listed `delete`,
regexp literals, bigint literals, generics, `any`, unions and index signatures
as missing, all of which have since been built, and several of which have area
files of their own now. A ledger nobody regenerates is worse than none: it is
believed. That is why the generator is committed beside what it generates.

## What the edition is

ES2027 is cumulative, so the seven proposals ES2026 added are part of it. The
source is `finished-proposals.md` in the tc39/proposals repository, whose last
column is the expected publication year, fetched 2026-09-03. Re-fetch it before
trusting the split below; the file moves as proposals reach stage 4.

**ES2026 added seven.**

1. **Upsert**: `Map.prototype.getOrInsert` and `getOrInsertComputed`, and the
   same pair on `WeakMap.prototype`.
2. **JSON.parse source text access**: `JSON.rawJSON`, `JSON.isRawJSON`, the
   reviver's third `context` argument carrying `source`, and `stringify`
   honouring a raw JSON object.
3. **Iterator Sequencing**: `Iterator.concat`.
4. **Uint8Array to/from Base64**: `toBase64`, `fromBase64`, `toHex`, `fromHex`,
   `setFromBase64`, `setFromHex`.
5. **`Math.sumPrecise`**.
6. **`Error.isError`**.
7. **`Array.fromAsync`**.

**ES2027 adds four more.**

8. **Explicit Resource Management**: `using`, `await using`, `Symbol.dispose`,
   `Symbol.asyncDispose`, `DisposableStack`, `AsyncDisposableStack`,
   `SuppressedError`. The only language feature among the eleven, and the one
   this compiler is most exposed to: disposal at scope exit in reverse
   declaration order, including on the throwing path, sits directly on top of
   the reference counting. `just rc` and `just sanitize` are its gates, not
   `cargo build`.
9. **`Atomics.pause`**. One member.
10. **Joint Iteration**: `Iterator.zip` and `Iterator.zipKeyed`.
11. **Temporal**: 243 members across `Now`, `Instant`, `Duration`, `PlainDate`,
    `PlainTime`, `PlainDateTime`, `PlainYearMonth`, `PlainMonthDay` and
    `ZonedDateTime`, with a calendar and a time zone database under them.

## Where this compiler stands

From `es/LEDGER.md`, over the surface enumerated from node 26.8.1 and bun
1.4.0. `just ledger` regenerates the ledger and writes these numbers here, so
they are the compiler's rather than someone's memory of them. 243 of ES2027's
members are Temporal.

<!-- ledger:counts -->

```
 602  built
 104  declared and refused by name
  13  refused, and not in the API table at all
 110  on a type that does not exist here
  61  known to the checker, no probe could call them
 890  members in all

ES2026    16 of 16 built
ES2027   215 of 258 built
```

**All seven ES2026 proposals are finished**: `Math.sumPrecise`,
`Error.isError`, all six base64 and hex members, both upsert pairs,
`Iterator.concat`, JSON source text access, and `Array.fromAsync`.

**All four ES2027 proposals are built**: `Atomics.pause`, which is the only
member of that surface needing no threads, Explicit Resource Management, Joint
Iteration, and Temporal. `ZonedDateTime` is built and so is `toLocaleString` on
all eight classes that have instances: five format through
`Intl.DateTimeFormat`, a `PlainYearMonth` and a `PlainMonthDay` throw the
`RangeError` node throws for them, their calendar being `iso8601` where every
locale's is its own, and a `Duration` goes through `Intl.DurationFormat`.

`Date.prototype.toTemporalInstant` is built and is the one member of that
surface living on another one: a row in `crates/tsllvm/src/api/` cannot spell a `lib/`
class's type, so `lib/global/temporal/extend.ts` declares and defines it through the
declaration merging `crates/tsllvm/src/infer/extend.rs` already had, and a member name is
what carries the module into a program that never writes `Temporal`. The four
`Stats` instants are the same mechanism. `NEXT-TEMPORAL.md` is the area file
and `NEXT-ICU.md` the other one.

Temporal is a `lib/` module reached by the global rather than nine builtin
types: `GLOBAL_LIBRARIES` in `crates/tsllvm/src/api/mod.rs` lets a global resolve to a
library module, and a library class is an ordinary program class with no
`ty::BUILTINS` row and no `t!`, `Display` or `mir::rc_managed` arm.

`using` used to be worse than missing. It parsed as an ordinary binding and
compiled as one, so the declaration succeeded and the disposal never ran; it
was then refused by name, and it is built now.
`tests/conformance/using_disposal.ts` holds the scope exit against node and
`tests/leaks/using_disposal.ts` holds what it gives back.

## How the ledger is built, and why not by grep

The API table is not the whole surface, so a diff against `crates/tsllvm/src/api/` reports
gaps that are not there. Three examples, each verified: `Array.prototype.map`,
`reduce`, `find`, `flat` and `flatMap` are implemented with no table row,
because their result type comes from a callback; `Math.PI` and its seven
siblings are constants in `crates/tsllvm/src/build/mod.rs` and `crates/tsllvm/src/infer/expr.rs`; the global
functions live under the `""` surface in `crates/tsllvm/src/api/globals.rs`. A grep-built list
says all of those are missing.

The oracle that cannot be wrong here is the compiler, so the ledger asks it.

- `es/surface.mjs` enumerates every own property of the intrinsics out of
  whichever engine runs it. It is run under both node and bun and the results
  unioned, because neither engine is the standard: node 26.8.1 has neither
  `Math.sumPrecise` nor `Iterator.zip` and both are finished proposals.
- `es/probes.py` writes one small program per member and rewrites it from the
  compiler's own error where the first guess was the wrong argument. The message
  names the type it wanted, so two rounds settle almost everything.
- Each surface is asked before its members are. `Temporal.PlainDate.prototype`
  has 28 members and one reason, and counting that reason 28 times would bury
  the members that really are missing. A static surface cannot be asked by
  naming it, reading `Math` alone being a first-class builtin this compiler
  refuses on purpose, so it is asked by calling a member it certainly lacks:
  a surface that exists answers about the member and one that does not answers
  about itself.
- `es/verdicts.py` is what the answers mean and `es/report.py` is the document.

**Every bucket but `built` is a compile error naming the member**, so the
contract holds across the whole surface: nothing measured here is silently
absent. What separates `declared` from `undeclared` is not whether a program is
told, it is whether anyone decided. A `Todo` carries a promise and a line in
`crates/tsllvm/src/api/`; `is not supported` is the compiler answering from the absence of
one. Reducing `undeclared` is the working loop, and `declared` is where a member
goes on the way to `built`.

What no probe here can see is a member this compiler accepts and gets wrong.
That is `just conformance`, which is why a member built for the
first time needs an example beside it.

## The work, in value order

Declare before building. Every gap named above should be a `Lower::Todo` in
`crates/tsllvm/src/api/` before it is a built member, so a program reaching one is told which
member is missing by name rather than being told the surface has no such method.
That is the working loop `CLAUDE.md` describes and it is what makes the order
below safe to interrupt.

**1. Explicit Resource Management, which is built.** `using` disposes at the
end of the scope holding it, in reverse declaration order, on the normal path
and on the throwing path alike. Each `using` opens a scope over what follows
it rather than the whole block sharing one, and that is what makes the order
and the `SuppressedError` fall out of the nesting instead of being arranged:
the inner scope disposes the later resource, and an error from that disposal is
already in flight when the outer one runs, which is what the pair is made out
of. It also settles which resources are live where a scope is left by throwing,
one per scope meaning the answer is always this one.

`SuppressedError` is the program's own `Error` with its `name` set, which is
the choice `JSON.parse` makes for a `SyntaxError`: `name`, `message` and what
an uncaught one prints are node's, and `error` and `suppressed` are own
properties of the instance that this class has no slots for, so both are
declared in `crates/tsllvm/src/api/dispose.rs` and refused by name.

Three things are still refused by name, and each is a sentence naming what to
write instead. `await using` suspends where its scope exits, so every path out
of one becomes a state the coroutine has to carry. `using` at the top level of
a module is not a statement list the builder walks as one, and a block is.
`for (using x of xs)` binds outside the turn the disposal belongs to.
`DisposableStack` and `AsyncDisposableStack` are still `Todo`.

**2. `Array.fromAsync`, which is built.** A promise of an array drained from a
source that hands its values over one at a time. It answers that promise from
synchronous code, so the drain cannot be a loop where the call is written: that
would run every wait in the caller's turn and settle before the caller had the
promise back. It is a coroutine of its own instead, built the way `taskGroup`
is, with the source and the mapper in a frame and `coro::split` spilling what
is live across a wait.

What it drains is the five sources `for await` already walks and an array
besides. Those five are one list in `Builder::async_steps` now rather than the
five `if`s `for_of` held, so a stream, a readline interface, a `Readable` and a
directory collect through the same pair of helpers an async generator does.
Every step is waited on, which is what makes `Promise<T>[]` answer `T[]` and an
`async` mapper answer `U[]` rather than `Promise<U>[]`.

**3. Joint Iteration, which is built.** `Iterator.zip([xs, ys])` and
`Iterator.zipKeyed({ a: xs, b: ys })`. A step is one value taken from each
source at the same index, so what comes out is a position per source: a tuple
for the first and a record of the same keys for the second. Neither is
something a table line can say, a line declaring one parameter type and one
result, so both are read off the argument as it is written by `tc_zip` in
`crates/tsllvm/src/infer/call.rs`, the way `Array.of` and `Object.is` are. A `from` rule
would have seen the tuple where the argument is annotated as one and nothing
where it is the array literal nearly every call writes; TypeScript does not
infer a tuple from `[numbers, strings]` either, it gets one because its
signature asks for it, and asking is what that arm does instead.

The walk stops at the shortest source, which is the specification's default
mode. `longest` and `strict` change what a step holds rather than how many
there are, so the options bag is refused by name. Neither node 26.8.1 nor
tsc 7.0.2 has the member, so `tests/conformance/iterator_zip.ts` compares
against bun alone and declares `TS2339`, which is the shape `sum_precise.ts`
already has.

**4. JSON source text access, which is built.** `JSON.rawJSON` answers text
`stringify` writes out as it stands, which is how a program round-trips a
number too large for a double without losing digits, and `JSON.isRawJSON`
tests for one.

The brand turned out to cost nothing at run time. The specification puts a
hidden slot on an object so that `stringify` can tell one from an ordinary
object with a `rawJSON` property; here `Ty::RawJson` says it, so the value is
the string it was given and the distinction is the type's. `isRawJSON` then
folds for everything the checker can name, and an `unknown` is the one shape
that cannot be, where the described box carries the id instead. What the member
does do at run time is check its text: an object, an array, whitespace or a
number the grammar does not admit is a `SyntaxError` naming itself.

The reviver's third argument, which carries `source`, is the other half of the
same proposal and waits on the reviver, which `crates/tsllvm/src/api/json.rs` refuses by name.

**5. Temporal, which is built.** All 243 members, and not nine builtin types:
that was one route stated as the only one. A plain
TypeScript class carries the whole shape here, statics that construct, getters,
methods answering new instances and `BigInt` nanoseconds, so `lib/global/temporal/` is
five files and the surface costs no row and no arm at all.

What was in the way was one mechanism. `LIBRARIES` is reached only from an
`import` specifier and node's `Temporal` is a global, so `GLOBAL_LIBRARIES`
maps the name to the file: the loader adds the module to any file whose
unresolved references name it, and three name walks fall back to it through one
`namespace_file` helper on each side. There is no importable spelling, because
`Temporal` is ECMAScript's name and not this project's.

`ZonedDateTime` was the last of it, and it was the time zone database rather
than the type: an instant, a calendar and a **time zone**, where a time zone is
the offset at a moment, the transitions either side and the two readings a
repeated hour has. `NEXT-TEMPORAL.md` carries what that took, the four calendar
rules that were measured rather than guessed, and the epoch limits every class
is held to.

**6. `Float16Array`, which is built and was the last ES2025 straggler.** Not a
type after all: every typed array here is `Ty::TypedArray(Prim)` and a width is
a row in `Prim` with its arms, so what this cost was the variant, its size, its
LLVM type and its runtime tag rather than the five a builtin type takes.
`DataView.prototype.getFloat16` and `setFloat16` are the same helper every
other width goes through with the same tag.

What is its own is that no scalar type in the language is that narrow: a load
widens and a store rounds, both to nearest even, which is what `Math.f16round`
already answered for the same value. `runtime/rt.h` carries the conversion
pair, using `_Float16` where the compiler has it and the bit arithmetic where
it does not, which is the shape `Math.f16round` was already written in.

**7. Then whatever the ledger counts.** Order that from `es/LEDGER.md` rather
than from this file, and read the buckets rather than the total. What is left
undeclared is a short tail now, and most of what is not built is `no-type`:
309 members waiting on a type rather than on themselves, of which Temporal is
most. That is the shape of the remaining work and it says types before members.

## How it verifies

```
just ledger       # regenerate es/LEDGER.md; the counts above come from it
just abi          # every member's helper exists with the arity it is passed
just test         # ./test.sh, byte-identical against node
just conformance  # ./conformance.sh, examples against bun, node and tsc --strict
just types        # one program per construct, and the refusals it expects
just rc           # ./rc-test.sh
just ready        # everything, once, on the final state
```

The bar. Every member of the edition is either built and byte-identical against
a runtime that has it, or a declared `Todo` that refuses by name. Nothing in
that set may be silently absent. Every new member gets an example that runs
under bun, node and `tsc --strict`, which is what `just conformance` already
requires.

## The traps

**No engine has all of it, and neither does `tsc`.** Check every member against
all three before writing its test, because `just conformance` runs all three legs.

```
                        node 26.8.1   bun 1.4.0   tsc 7.0.2 --lib esnext
Math.sumPrecise              no          yes       no, not in any lib
Iterator.concat              yes         yes       no, not in any lib
Iterator.zip                 no          yes       no, not in any lib
Error.isError, setFrom*      yes         yes       yes
using, Symbol.dispose        yes         yes       yes
Atomics.pause                yes         yes       yes
Temporal                     yes         yes       yes
```

`just conformance` and `just types` now ask `tsc` for `--lib esnext` rather than
`--lib es2025`, which the comment beside the flags always said they should: the
library is meant to be the newest one, and a year stops being newest. Under
`es2025` every ES2026 member read as missing rather than as used wrongly. What
`esnext` still does not have is `Math.sumPrecise`, `Iterator.concat` and
`Iterator.zip`, so each declares `tsc-diverges: TS2339`, and `Iterator.concat`
declares `TS7006` beside it because a callback whose parameter tsc cannot type
is an implicit `any`. Both codes are checked in both directions, so one that
stops firing fails the gate too, which is what keeps a declaration from rotting
into a blanket suppression. `TS2339` is a common code, so a file declaring it
should exercise one member rather than a whole surface: that is why
`iterator_concat.ts` is separate from `iterators.ts`.

**A member one engine lacks needs `engine-lacks`, and a file of its own.** The
line reads `// engine-lacks: node Math.sumPrecise`, and it drops that one engine
for that one file while the others still run it. Before it there was only
`not-in-conformance:`, which drops every engine at once and so tests nothing.
The skip is per file, so a member one engine is behind on cannot share a file
with members every engine has: `sum_precise.ts` is separate from `es2026.ts`
for exactly that reason, and `iterator_zip.ts` from `es2027.ts`. With node
dropped, bun is the only engine left comparing such a file, so nothing in one
may print through bun's own inspector: it quotes a string with `"` where node
uses `'`, and declaring that divergence would leave the file comparing against
nothing at all.

**The API table is not the whole surface.** Believing a grep here is the single
easiest way to waste a session. The ledger exists for this.

**A class the compiler synthesises can also be a surface, and used to hide it.**
`Error` is both, and a static call on it stopped at the class half: it found no
static method and answered "declared but not implemented yet" for whatever the
table held, built or not. So `crates/tsllvm/src/api/error.rs` was unreachable and its members
would have gone on reading as unbuilt however they were lowered. Both halves
fall through to the table now, `infer` to `tc_surface_call` and `build` to
`static_table_call`, and the same shape will come up for every future surface
whose name is also a class.

**A global namespace is not a builtin module.** `namespace_of` bottoms out on
one, which is how `crypto.subtle` resolves, and `Temporal` is a global. Until
`namespace_root` gave it a base case, `Temporal.Now.instant()` answered that
`Temporal` is a type used as a value and never consulted the table it was
declared in. The checker and the builder each have their own copy of that walk
and they have to agree, because a chain one accepts has to be a chain the other
finds.

**A regexp literal is one of two things, and the flags decide which.** A
pattern with no annotation is compiled where it is written and there is no
object at run time; that is what makes `test` a direct call to the emitted
matcher, measured at about half the object's cost. What it cannot do is keep
`lastIndex`, and `g` and `y` are the two flags that need it, so a name bound to
a pattern carrying either is the object instead. Before that split,
`const e = /x/g; e.exec(s)` answered the first match forever and a `while` loop
over the matches did not stop. The two also print apart now, `pattern` against
`RegExp`: they used to print the same, so `const r = /a/; r.source` said the
member does not exist while `const r: RegExp = /a/` read it, and eleven built
members counted as missing because the ledger's probe wrote the first form. A
compiled pattern's accessors fold, `crates/tsllvm/src/regex/mod.rs`'s `accessor` being the
one list the checker types them from and the builder folds them with.

**A sum is compared by what its slot holds, in three places and not one.**
Two of the five slots allocate per widening, so `const a: unknown = 5` and
`const b: unknown = 5` were two cells and every comparison of the words asked
where each value had been put. `ts_sum_eq` reads the slot instead, taking each
side's own `ty::sum_kinds` table so two differently-typed sums still compare by
the member; `TsElemOps.sum` carries the same table to a map, whose keys are
hashed by the slot too. The three places are `===`, a collection's key, and a
scan by `includes` or `indexOf`. A fourth would be silently wrong, because
nothing else in the compiler knows a sum's word is not its value.

**A `catch` binding is an `unknown`, and the tag is built where it is caught.**
An exception travels as the value and its counting operations and carries no
tag, so the binding used to be typed `Error` whatever arrived and
`throw "a string"` could not be observed as a string.
`ts_current_exc_unknown` reads `TsElemOps.any` for the six shapes and
`TsElemOps.desc` for the seventh, so nothing about the throw changed: a throw
nobody catches pays nothing, and the runtime raising an error of its own needs
no boxing at every site that does. Three things fell out of it and each was a
bug already: `(e as Error).message` read the box as the box rather than as what
it holds, `"a" in v` narrowed a record out of a sum and left `never`, and a
class the runtime raises rather than a `throw` names had no described id, so
`e instanceof AggregateError` was false.

**`Todo` is a feature, not a failure.** Declare the whole surface first,
including what will not be built this session. A member that refuses by name is
the contract working; a member nobody declared is the contract broken.

**A new builtin type costs five arms, and may not be a builtin type at all.**
Two things in a row here were called blocked when they were a design choice
stated as the only route. `Float16Array` looked like a type and was a row in
`Prim`, every typed array being `Ty::TypedArray(Prim)`. Temporal looked like
nine types and is a `lib/` module, a library class being an ordinary program
class with no row and no arms. Ask whether `lib/` answers it, then whether an
existing type carries it, and only then count the five. `DisposableStack` is
the one left that really is a type.

**Measure before recording a block.** The two above were each written down as
impossible and each cost a session's worth of caution. Write the two-line
program and read what the compiler says. Two of the five are
exhaustive matches, which is deliberate: the compiler refuses to build until
both are there, and `just rc` and `just sanitize` are the gates for it rather
than `cargo build`.

**node no longer takes `--experimental-transform-types`.** 26 removed it and
strips types by default, which cannot run an `enum`. `just conformance` and
`just conformance` both probe for this already and pick the flag or drop node for
that one file; a new gate that hardcodes the flag will fail on this node.

**`finished-proposals.md` moves.** The copy these counts were taken from was
fetched 2026-09-03. Re-fetch before writing the edition split into any document.

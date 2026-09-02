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
 272  built
 125  declared and refused by name
 157  refused, and not in the API table at all
 199  on a type that does not exist here
  55  known to the checker, no probe could call them
 808  members in all

ES2026    13 of 16 built
ES2027     0 of 258 built
```

The ES2026 delta is small and countable. `Math.sumPrecise` is built and four of
the six base64 and hex members are; `Error.isError` is declared and not built;
`Array.fromAsync`, both upsert pairs, `Iterator.concat`, the two JSON raw
members and the two `setFrom` members are not declared at all. That is one
proposal finished, one half done, one waiting on a lowering and four untouched.

Of the ES2027 four, none is started. `Atomics`, `DisposableStack`,
`AsyncDisposableStack`, `SuppressedError` and `Symbol` are absent as types, so
their members answer for the type rather than for themselves. `Temporal.Now` and
`Temporal.Instant` have six members declared as `Todo` in `src/api/temporal.rs`
and the other seven classes are not declared at all.

## How the ledger is built, and why not by grep

The API table is not the whole surface, so a diff against `src/api/` reports
gaps that are not there. Three examples, each verified: `Array.prototype.map`,
`reduce`, `find`, `flat` and `flatMap` are implemented with no table row,
because their result type comes from a callback; `Math.PI` and its seven
siblings are constants in `src/build/mod.rs` and `src/infer/expr.rs`; the global
functions live under the `""` surface in `src/api/globals.rs`. A grep-built list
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
`src/api/`; `is not supported` is the compiler answering from the absence of
one. Reducing `undeclared` is the working loop, and `declared` is where a member
goes on the way to `built`.

What no probe here can see is a member this compiler accepts and gets wrong.
That is `./test.sh` and `./conformance.sh`, which is why a member built for the
first time needs an example beside it.

## The work, in value order

Declare before building. Every gap named above should be a `Lower::Todo` in
`src/api/` before it is a built member, so a program reaching one is told which
member is missing by name rather than being told the surface has no such method.
That is the working loop `CLAUDE.md` describes and it is what makes the order
below safe to interrupt.

**1. The ES2026 seven, easiest first.** `Error.isError` is a `Todo` waiting for
a lowering. `setFromBase64` and `setFromHex` go beside the four base64 and hex
members that already exist. Then `Iterator.concat`, the `Map` and `WeakMap`
upsert pairs, and `Array.fromAsync`. JSON source text access goes last: it is
the only one of the seven that touches the JSON path rather than adding a
member, and the reviver it needs is already refused by name in `src/api/json.rs`.

**2. Explicit Resource Management.** Highest value of the four and the one with
real design in it. `using` is a declaration whose scope exit disposes, in
reverse declaration order, on the normal path and on the throwing path alike.
The throwing path is the whole of the risk: this compiler releases through
landing pads already, and a disposal is another thing that has to happen there
in a fixed order relative to the releases. `SuppressedError` is what a `dispose`
that throws while an exception is already in flight produces. Note that
`error` and `suppressed` are own properties of the instance rather than of the
prototype, so an engine dump walks past them and the ledger asks for them by
writing the program instead.

The first thing in the way is smaller than the feature: `class R { [Symbol.dispose]() {} }`
is refused today, computed method names being supported only for
`[Symbol.iterator]` and `[Symbol.asyncIterator]`. `Symbol` is not a type here at
all, which `ROADMAP.md` lists under "Not implemented", so the well-known symbol
half has to be decided before the syntax half is worth writing.

**3. `Atomics.pause`.** One member, and `Atomics` is not a type here, so it is a
surface as well as a member. `ROADMAP.md` puts `Atomics` and `SharedArrayBuffer`
under a threading model rather than a member list, and `pause` is the one member
of it that needs no threads: it is a hint to the processor inside a spin loop.

**4. Joint Iteration.** `Iterator.zip` and `Iterator.zipKeyed`, beside the
iterator helpers `src/api/iterator.rs` already has. The helpers are lazy and
fuse, which is what `src/build/fuse.rs` is, and a zip is the first of them that
reads two sources rather than one.

**5. Temporal.** 243 members. Declare the whole surface as `Todo` first, which
is the working loop, then build in the order real programs reach for it:
`Temporal.Now`, `Instant`, `PlainDate`, `Duration`, then the rest. Do not let it
swallow a session. If it wants an area file of its own, say so rather than
starting one.

**6. The ES2025 stragglers the ledger names.** `Promise.try` is a `Todo` in
`src/api/promise.rs` and one lowering away. `Iterator.from` is worth doing early
because the iterator helpers exist and it is their entry point; it is one of
four undeclared members on the `Iterator` surface. `Float16Array` does not exist
here, which takes `DataView.prototype.getFloat16` and `setFloat16` with it, and
`CLAUDE.md` is explicit that a new builtin type costs five arms rather than one
row: `ty::BUILTINS`, the `src/ty.rs` variant, the `t!` arm, `Display` and
`mir::rc_managed`, two of which are exhaustive matches on purpose.

**7. Then whatever the ledger counts.** Order that from `es/LEDGER.md` rather
than from this file. `Date.prototype` has 26 undeclared members, `String.prototype`
18, `RegExp.prototype` 12 and `Object.prototype` 11, and those numbers move.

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
under bun, node and `tsc --strict`, which is what `conformance.sh` already
requires.

## The traps

**No engine has all of it, and neither does `tsc`.** Check every member against
all three before writing its test, because `conformance.sh` runs all three legs.

```
                      node 26.8.1   bun 1.4.0   tsc 7.0.2
Math.sumPrecise            no          yes        yes
Iterator.zip               no          yes        no, not in any lib
using, Symbol.dispose      yes         yes        yes, from lib es2025
Atomics.pause              yes         yes        lib esnext only
Temporal                   yes         yes        lib esnext only
```

`conformance.sh` runs `tsc` with `--lib es2025`, not `esnext`. So `Atomics.pause`
and `Temporal` type-check under `esnext` and not under the flags the gate
actually uses, and `Iterator.zip` type-checks under neither: it is not in tsc
7.0.2's lib at all. `tsc-diverges: TS####` is the escape hatch and it is checked
in both directions, so a declared code that stops firing is a failure too.
`Iterator.zip` and `Atomics.pause` are `TS2339` and `Temporal` is `TS2304`.

**`conformance.sh` has no per-engine skip for a member an engine lacks.** It has
`not-in-conformance:` for a whole file and a special case for node and `enum`,
and nothing between them. `Math.sumPrecise` is built here and has no example at
all, which is why this has not bitten yet. Adding one needs the skip to exist
first, shaped like the `enum` case that is already there.

**The API table is not the whole surface.** Believing a grep here is the single
easiest way to waste a session. The ledger exists for this.

**`Todo` is a feature, not a failure.** Declare the whole surface first,
including what will not be built this session. A member that refuses by name is
the contract working; a member nobody declared is the contract broken.

**A new builtin type costs five arms, not one row.** `Float16Array`,
`DisposableStack` and every Temporal class are types. Two of the five are
exhaustive matches, which is deliberate: the compiler refuses to build until
both are there, and `just rc` and `just sanitize` are the gates for it rather
than `cargo build`.

**node no longer takes `--experimental-transform-types`.** 26 removed it and
strips types by default, which cannot run an `enum`. `test.sh` and
`conformance.sh` both probe for this already and pick the flag or drop node for
that one file; a new gate that hardcodes the flag will fail on this node.

**`finished-proposals.md` moves.** The copy these counts were taken from was
fetched 2026-09-03. Re-fetch before writing the edition split into any document.

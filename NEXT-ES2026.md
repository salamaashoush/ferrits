# Prompt: run unmodified JavaScript, and pay nothing for the parts you do not use

Paste this as the next task.

---

Work in `/Users/sashoush/Workspace/tsllvm`. The compiler runs a typed subset
well: 46 programs byte-identical to bun and node, reference counting on every
heap value, and benchmarks that match the old numbers. What it cannot do is run
a file someone else wrote. Close that, without giving up what makes the typed
path fast.

## The contradiction, resolved before anything is written

"Run any JavaScript unchanged" and "zero cost" cannot both be unconditional. A
program that adds a property after construction, or reads one off a value whose
type nothing pins down, needs a hash lookup and a shape check that a static
layout does not. Any compiler that claims otherwise is either not running the
program or not measuring it.

So zero cost means what it means in Rust: **you do not pay for what you do not
use**. Concretely, two tiers, and the boundary between them is a type:

- A value the checker gives a concrete type compiles exactly as it does today.
  Unboxed, monomorphic, one load per field, no tag, no cache, no branch.
- A value the checker cannot type becomes a tagged dynamic value, and every
  operation on it goes through shapes and inline caches, which is what V8 does
  and costs what V8 costs.

The rule that keeps this honest, and the one to build the gate around: **a value
with a static type never crosses into the dynamic tier**. `--strict-static`
turns any crossing into a compile error naming the expression, so a file that
has to be fast can prove it is paying nothing rather than hoping.

Everything below is ordered so that the static tier grows first. The dynamic
tier is stage 5 and it is the last thing, not the first.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green, and every new
   construct gets an example that runs under all three of bun, node and
   `tsc --strict --noUncheckedIndexedAccess`. The contract is unchanged: a
   program behaves here as it does in a JavaScript engine, or it does not
   compile.
2. A construct that is not supported is a compile error naming it. There are
   about thirty of those today and they are the reason this compiler is worth
   extending; the day one of them becomes a silent divergence instead, the
   project is a different and worse project.
3. Every counted type stays counted. `--rc-check` poisons a freed block and
   traps at the mistake rather than several seconds later, and `rc-test.sh` runs
   every program both ways. A new heap kind that skips `rc::runtime_counts` is
   a leak nobody will find later.
4. Measure. `RUNS=7 ./benchmarks/run.sh` and `./benchmarks/memory.sh` before and
   after each stage. The current numbers are the floor, not the target.

## Where this stands

Stages 1 and 2 are done, in commits `f512516` and `c8bf75b`. What follows
records where that leaves things; the stages themselves are left as written, so
that what was asked for and what arrived can be compared.

One path: `loader.rs` to `build.rs` to `mir.rs` to `rc.rs` to `emit.rs`, with
`infer.rs` doing the type check, the `Int`/`F64` representation fixpoint,
bounds-check removal and escape analysis. `runtime/runtime.c` holds strings as ropes,
arrays, maps, iterators, promises driving a task queue of state machines,
exceptions over `_Unwind_RaiseException`, and a bump allocator with segregated
free lists.

Measured against ECMAScript 2026:

```
statements       16 of 18      no with, debugger
expressions      31 of 36      no regexp or bigint literal, yield, new.target
modules          8 of 8        every import and export form, node_modules and
                               package.json, require and await import() of a
                               literal, import.meta
globals          ~10 of ~48    partial inside every one of those
String.prototype 24 of 36
Array.prototype  21 of 36
node surface     4 modules, 17 members
```

Operators missing: `delete`, which cannot remove a property a fixed layout
gave an offset to. Type system missing: `any`, generics, unions other than
`T | null | undefined`, index signatures, namespaces.

Three things are compile errors on purpose rather than gaps to fill. `delete`
removes nothing when every property has an offset, and storing `undefined`
instead would leave the property in `Object.keys` where JavaScript dropped it.
Spreading an array into a call has no length known ahead of time, and a
variadic ABI would cost every call something; spreading a tuple compiles to the
fixed-arity call it was. `new.target` is the class as a value, and a class is
not a value here.

One silent divergence was found and closed on the way: `Object.keys` answered
in layout order, which is alphabetical, where JavaScript answers in the order
the keys were written. A shape carries both orders now. One crash went with it,
described in `NEXT.md`.

The references are 35 programs under `conformance.sh` against bun, node and
`tsc --strict`, and 55 under `rc-test.sh` both ways. `node` runs them with
`--experimental-transform-types`, because an enum needs code generated for it
and strip-only refuses the file outright.

## Stage 1: the primitives that need no new machinery

**Done**, except the three named above. `for-in` follows the property order
JavaScript uses rather than layout order, and a layout with no single such
order is an error naming the property. `instanceof` folds where the hierarchy
settles it and is an identity test against the vtables of the class and its
descendants where it does not, which is cheaper than the chain walk this asked
for and exact because the whole program is in hand.

All of these are `infer.rs` and `build.rs` only. None needs a runtime change,
none costs anything at run time, and together they remove most of the "outside
the supported subset" errors a real file hits. Do them first because they are
cheap and because each one is a test.

**`typeof`** folds to a constant string wherever the operand has a static type,
which is everywhere in the static tier. That is strictly better than an engine,
which has to look. Only a dynamic value reads a tag.

**`instanceof`** is a walk up the vtable chain. Give the vtable a header slot
holding the base class's vtable, next to the release already at slot zero, and
the walk is a pointer loop rather than a name comparison. Where the static type
already decides the answer, fold it.

**`in`** over a `Shape` is a compile-time constant, over a `Map` it is
`ts_map_slot() != null`.

**`delete`** on a declared field is an error unless the field's type admits
`undefined`, in which case it stores undefined. On a `Map` it is
`ts_map_delete`.

**`for-in`** over a `Shape` is the field names in layout order, which
`build.rs::object_static` already computes for `Object.keys`; over a `Map` it is
`ts_map_keys`. Watch the ordering rule: integer-like keys ascending first, then
string keys in insertion order. Getting that wrong is a silent divergence.

**`&&=`, `||=`, `??=`** evaluate the target reference once and do not store when
the test fails. `a[f()] ??= b` must call `f` once, and must not write through a
setter that the shortcut skipped. The compound assignment path in
`build.rs::assign` already reads the target before the right-hand side, which is
where this belongs.

**Rest parameters and spread arguments.** A rest parameter is an array built at
entry from a known count. A spread of a tuple has a fixed arity and stays
monomorphic. A spread of an array into a fixed-arity function does not, and
should be a compile error naming it rather than a vararg ABI nobody needs yet.

**Static and private class members.** A static field is a module global named
`@C.field`; a `#private` field is an ordinary field with a mangled name, and
`#x in o` is the `instanceof`-shaped check.

**Class expressions, tagged templates, `enum`, `new.target`.** A tagged template
passes a frozen strings array that is a compile-time constant, so the call is
ordinary. `enum` is a set of constants plus a reverse-lookup array.

## Stage 2: modules, because nothing real is one file

**Done.** Node ids are renumbered into one space at load and symbol ids are
offset at the two accessors that read them, which is what lets one `Analysis`
key everything across files. A `.d.ts` gives types only: importing a value from
one is an error naming it, there being no code behind the declaration to call.

Without `export` this compiler cannot run a program someone wrote. This is the
highest-value stage and it has a constraint the others do not.

Whole-program compilation is load-bearing here. The cycle checker that stage 6
of `NEXT.md` describes, the escape analysis, the monomorphisation in stage 3
below, and the devirtualisation that makes method calls free all need to see
every class and every call site. So multi-file means **parsing every reachable
file into one MIR module**, not linking objects.

- `export` in all its forms, `import` of relative paths, then `node_modules`,
  then `node:`. Read `package.json` for `exports`, `main` and `types`.
- CommonJS `require`, whose argument must be a literal. A computed `require`
  cannot be resolved ahead of time and is a compile error naming it.
- `import()` returns a promise of an already-linked module, so it is a
  formality rather than a loader. `import.meta.url` is a constant.
- **A `.d.ts` beside a `.js` is an assertion, not a proof.** This is problem one
  in the README and it is where a real program will segfault first. The rule:
  a declaration file is trusted for *calling*, and every value crossing that
  boundary enters the dynamic tier unless the implementation was compiled too.
  Under `--strict-static` that boundary is an error.

## Stage 3: the type system real code is written in

**Generics by monomorphisation.** One body per distinct instantiation, keyed on
the substituted types *and* their `Repr`, cached in `Analysis`. Zero cost by
construction. A recursive instantiation has to terminate: cap the depth and say
so rather than looping.

**Unions.** Two cases and only the second costs anything. A union whose members
are all pointer-shaped with distinct `kind` tags needs no discriminant at all,
because the object header already carries one; that covers `string | Foo` and
most of what real code writes, and it is free. Anything else is
`{ i8 tag, [N x i8] payload }` with N the widest member. `Ty` gains
`Union(Vec<Ty>)`, and narrowing through `typeof`, `instanceof` and a literal
discriminant field is what makes it usable.

**Literal types and discriminated unions**, which is how every real TypeScript
program models a sum. `Ty::Lit`, plus narrowing on `switch (x.kind)`.

**Index signatures** (`{ [k: string]: T }`) are a `Map<string, T>` with property
syntax, not a `Shape`. Deciding that here rather than later keeps object
literals monomorphic.

`readonly`, `satisfies`, `as const`, `keyof` and mapped types are checker work
with no representation, so they cost nothing and unblock a surprising amount.

## Stage 4: the standard library, written in the subset

This is the answer to "zero cost std", and it is a mechanism rather than a list.

**A standard library method that can be written in this subset is written in it**,
shipped as source under `runtime/std/`, parsed and built into the same MIR
module as the user's program, and left to LLVM to inline. Only what needs a
syscall, raw memory, or instruction selection the subset cannot express stays in
C in `runtime.c`.

That is what makes it free. `arr.at(-1)` becomes a compare and a load rather
than a call into C that cannot be inlined, cannot be specialised per element
type, and that the escape analysis and the reference counting both have to treat
as opaque. It also means every method gets counting and bounds-check removal for
nothing, and that a bug in `Array.prototype.flat` is a bug in TypeScript rather
than in C.

The mechanism first, then the surface on top of it:

- The rest of `Array.prototype` (15 methods) and `String.prototype` (12),
  including the ES2023 `toSorted`, `toReversed`, `with`, `toSpliced`.
- ES2025 `Set` operations, and the iterator helpers, which are lazy and want the
  `Iter` type that already exists.
- `Date` and `Temporal` as arithmetic over an `i64` epoch, with the timezone
  database as data. Pure computation, so it belongs in the subset entirely.
- `TypedArray`, `ArrayBuffer`, `DataView`, and node's `Buffer` on top of
  `Uint8Array`. These map straight onto `TsArray`'s `elem_size` and a buffer
  that owns the memory. This is the part of the JavaScript library that is
  already zero cost by design and it is worth having early: `fs` needs it.
- `BigInt` with a small-value fast path in a machine word and an overflow check,
  spilling to a heap limb array. `10n + 20n` should be an `add` and a branch.
- `Symbol` as an interned nominal id, with the well-known symbols resolved at
  compile time so `[Symbol.iterator]` is a static slot.
- `JSON`. `JSON.parse<T>()` against a known layout parses straight into the
  struct with no intermediate object at all, which is faster than any engine
  can be. Untyped `JSON.parse` produces a dynamic value and waits for stage 5.
- The `Error` hierarchy, `cause`, `AggregateError`.

**`RegExp` deserves its own decision.** A literal pattern is known at compile
time, so compile it *to MIR*: a DFA where the pattern is regular, a backtracking
program where it is not, emitted as a specialised matcher function per literal.
`re.test(s)` then allocates nothing and beats every engine on the common case.
`new RegExp(s)` with a computed pattern builds the same program at run time and
runs it through the same interpreter. Do the literal path first; it covers
almost every use.

## Stage 5: the dynamic tier, which is what "unchanged" actually means

Only now, and only reachable from `any`, from an untyped import, or from an
explicit annotation.

- `Value` as a NaN-boxed `u64`: a double is itself, everything else is a payload
  in the quiet-NaN space behind a three-bit tag. Note the interaction with the
  existing `Repr::Int`: an `i64` that does not fit the payload has to box, so
  the demotion fixpoint and the boxing rule have to agree or a large integer
  silently truncates.
- Reference counting a `Value` switches on the tag before touching a header.
  Every heap kind already carries `{rc, kind}`, so the release is a jump table
  rather than new machinery.
- Hidden classes for objects reached dynamically. `infer.rs` already interns
  `Shape(u32)` for structural types; make that table the one the runtime extends
  when a property is added, so a static shape and a dynamic one are the same
  thing and a value can move between tiers without copying.
- Inline caches: one patched word per property site.
- Prototype chains, which the class vtable already gives a place to hang.
- `arguments`, getters and setters on plain objects, `Proxy`, `Reflect`.
- `eval` stays a compile error. It needs a parser at run time, and a program
  that calls it is not a program this compiler is for.

## Stage 6: the node surface

Four modules and seventeen members today, all in `modules.rs`, one line each
carrying both the signature and the lowering. What a real program needs, in the
order it needs it: the rest of `fs` including streams, `path`, `os`, `url`,
`buffer`, `events`, `util`, `stream`, `child_process`, `crypto`, `http`,
`worker_threads`. `events` and `stream` are ordinary TypeScript and belong in
`runtime/std/` under stage 4's rule, not in C.

## How "zero cost" gets measured rather than asserted

- `--strict-static` makes any crossing into the dynamic tier a compile error
  naming the expression. **Every example in `examples/` and every benchmark must
  compile under it**, forever. That is the gate: the day one of them stops, the
  static tier has a hole.
- A test that reads the emitted IR for `benchmarks/suite/` and fails if a
  dynamic-tier symbol appears in it.
- `RUNS=7 ./benchmarks/run.sh` against the numbers recorded before the stage.
  The standard library moving from C into the subset should make several of them
  faster; if `08_string_concat` or `04_array_read` gets slower, the inlining did
  not happen and something is opaque that should not be.
- `./benchmarks/memory.sh`. Anything new that allocates gets counted, or `live`
  at exit stops meaning what it means today.

## Traps

**A `.d.ts` is an assertion.** Laying out memory according to one is how this
segfaults on someone else's package. Trust it for calling, not for layout.

**Property order is observable.** `for-in`, `Object.keys`, `JSON.stringify` and
spread all agree on it: integer-like keys ascending, then string keys in
insertion order. A `Shape` in layout order is not that order.

**`-0`, `NaN` and `Object.is`.** Map and Set keys use SameValueZero, so `NaN` is
a key that equals itself and `-0` and `0` are the same key. `ts_map_slot`
already handles both; anything new has to.

**Monomorphisation and the dynamic tier pull opposite ways.** A generic
instantiated at a dynamic type has one body, not many. Decide which side wins
before writing either.

**The standard library in the subset is compiled with the program, so it is in
the cycle graph, the escape analysis and the counting.** A method that captures
its argument changes what escapes in the caller. That is the point, and it is
also how a regression will arrive.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that `boxed` does not mean "a cell",
that a helper handing back its argument is handing back a reference, and that
`emit.rs::coerce` asserts rather than falling through.

## What to do first

1. ~~Stage 2.~~ Done in `f512516`.
2. ~~Stage 1.~~ Done in `f512516` and `c8bf75b`.
3. The stage 4 mechanism, before any of the surface it carries: get one method
   moved out of `runtime.c` into `runtime/std/array.ts`, prove it inlines and
   that `04_array_read` does not move, and everything after it is cheap.
   `loader.rs` already parses more than one file into one MIR module, so the
   prelude is a synthetic import rather than new machinery.
4. Stage 3, because generics and unions are what a real `.ts` file is made of.
5. `RegExp`, `JSON`, `Date`. Between them they appear in almost every program.
6. Stage 5, last, and behind `--strict-static` so the typed path never learns
   about it.

`--strict-static` is not implemented. With no dynamic tier there is nothing for
it to forbid, so it would be vacuously true everywhere; it belongs with stage 5,
which is what gives it something to catch.

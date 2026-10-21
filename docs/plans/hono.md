# Hono compiled unchanged

The objective is `vendor/hono-app/hello.ts`, a Hono app of one route, compiled
against Hono's own source with no modification, behaving as node does, and
serving faster than node. The rule for every gap is the static path first:
the closed world, monomorphised generics and per-member switches. A boxed or
dynamic path is taken only where Hono's own types are not what its values are,
which `tsc` accepts only through an `any`, and then for that slot alone.

## How to measure

```
cargo gate refusals ~/Workspace/vendor/hono-app/hello.ts
```

writes `target/gate/refusals.txt`, every refused line under the rule that
refused it. The app's `tsconfig.json` is `strict` alone, Hono's own setting,
so `noUncheckedIndexedAccess` is off. Effect is the regression check on every
change to infer: its `basic.ts` error census must not grow
(`TSLLVM_NO_CHECKPOINT=1 TSLLVM_MAX_ERRORS=100000 tsllvm check
tests/corpus/effect/basic.ts`). A census line that moves to a later line of
the same function, because the call before it now types, is the census
shrinking.

## What landed (2026-10-21)

152 lines over 36 rules went to 56 over 21.

- A method called through a key that is a union of names, `raw[key]()`:
  typed once per name, the builder comparing the key. A generic method under
  one of the names keeps its own instance per call.
- A layout written through a key `tsc` types as `any` holds what is stored in
  each field so written. The pass that finds such a store is refused and the
  next reads the field wider, keyed by the layout's declared key. A type that
  names a pass's own tables is not carried, so a mismatch is a refusal.
- A method called on an `unknown` is a switch over the types the program
  boxes. A holder the arguments do not fit stops the call as a disagreeing
  argument does, and a callback typed differently per holder is refused.
- A promise read out of an `unknown` at a wider promise type converts what it
  settles with from the type that wrote it.
- A callback method on `A[] | B[]` types its one callback against `A | B`, and
  each member's loop converts the element into it. An array literal under such
  a union takes the one member its nested literals fit.
- A generic overload signature is a call shape, not a body.

## What is left, largest first

**Assignability of nearly equal types**, `check.rs:1535`'s 26 lines. They
split into two instances of one generic that differ only in an argument the
monomorphised class does not hold, a `ReadableStream<Uint8Array>` into a
`ReadableStream<any>`, a `number` into Hono's `StatusCode` union, and flow
answers infer gives where the check stage has already narrowed. Each is
triaged against `tsc`'s rule; none is closed by widening the relation.

**A branded string**, `utils/html.ts`, ten lines. `HtmlEscapedString` is
`string & { isEscaped: true; callbacks?: ... }`, made by `new String(str)`
with the two fields set on it, and read through `as` off values that are
often primitives. The design: a `String` object is a `TS_STR_VIEW` string
over its primitive, `pad_` carrying an object flag and `right` its property
record, so every string operation keeps working on it. `string & L` stays a
`string`. A property `L` declares is read off the record, `undefined` on a
primitive, and a write to a primitive is node's `TypeError`. `typeof`,
`instanceof String`, `===` identity and the printer ask the flag, and only in
a program a scan finds `new String` in.

**Narrowing a union of tuples by its length**, `args.length === 1`, which
Effect's `fromIterator` and Hono's router results both want.

**Handler interfaces**, `hono-base.ts` 131 to 158, lambdas assigned to fields
typed as Hono's overloaded handler interfaces. The lambda is typed against the
implementation signature, and each overload is a view of it.

**The rest, one or two lines each.** A generic class declared inside a
function body. `new Request(input, init)` with the init held in a `Request`.
`match` with a pattern built at run time. `addEventListener` behind a
`typeof` test. Spread arguments, `JSON.stringify` of a recursive sum, and an
array with a property of its own (`StringBuffer & { callbacks }`).

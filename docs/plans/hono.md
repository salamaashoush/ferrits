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

152 lines over 36 rules went to 35 over 17.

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
- A `String` object is a string with a flag and a property record, which is
  what Hono's `HtmlEscapedString` is; `types.md` has the design.
- `Promise.resolve` answers a promise as itself, a stream held at a wider
  chunk type converts each read from the type that wrote it, a `Response` or
  `Request` is the init of another, `TextDecoder.decode` takes any buffer
  source, `Object.create(null)` is an empty layout without a prototype, and
  `globalThis.X` in a type names the global past a module's own `X`.

## What is left, largest first

**Assignability of nearly equal types**, `check.rs:1535`'s 26 lines. They
split into two instances of one generic that differ only in an argument the
monomorphised class does not hold, a `ReadableStream<Uint8Array>` into a
`ReadableStream<any>`, a `number` into Hono's `StatusCode` union, and flow
answers infer gives where the check stage has already narrowed. Each is
triaged against `tsc`'s rule; none is closed by widening the relation.

**Narrowing a union of tuples by its length**, `args.length === 1`, which
Effect's `fromIterator` and Hono's router results both want.

**Handler interfaces**, `hono-base.ts` 131 to 158, lambdas assigned to fields
typed as Hono's overloaded handler interfaces. The lambda is typed against the
implementation signature, and each overload is a view of it.

**A record written through `any` with a value its type does not admit**,
`body.ts` 173 and 254: `Record<string, string | File>` handed a nested
null-prototype object. A record type is structural, so there is no
declaration to key the widening a layout's field gets, and the design is
open.

**A union holding `object` beside arrays or records of its own**, a miscompile
found on the way and older than this work. `{ [k: string]: P | A | O | object
}` is a sum with two arrays, the alias's `A` and `object`'s `unknown[]`, and
two records the same way, so a store of `[1, "x"]` reads back as `undefined`:

```ts
type P = string | boolean | number | null;
type A = (P | O | A)[];
type O = { [key: string]: P | A | O | object };
const a: O | A | P = { a: [1, "x"] };
console.log(a); // node: { a: [ 1, 'x' ] }, here: { a: undefined }
```

Hono's `JSONObject` is that type, and `JSON.stringify` of one is refused by
name until a union with `object` in it holds every other object member as an
`object` does, under one tag and the box. The same family refuses
`const x: string[] | object = ["a"]` with an internal error about the element
representation fixpoint, which is the louder half of the one design.

**The rest, one or two lines each.** A generic class declared inside a
function body. `new Request(input, init)` with the init held in a `Request`.
`match` with a pattern built at run time. `addEventListener` behind a
`typeof` test. Spread arguments, `JSON.stringify` of a recursive sum, and an
array with a property of its own (`StringBuffer & { callbacks }`), which
takes the record a `String` object has, keyed by the array.

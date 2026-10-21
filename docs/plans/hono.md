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

Then 35 lines went to 8 over 3 rules, and Effect's census from 5551 lines to
5506.

- `match` over a pattern built at run time asks the object's `g` flag; the
  result is a `RegExpMatchArray` that is a `string[]` to assignment and to
  every array member, and whose `index` and `input` read `undefined` on the
  plain array of matches.
- A store at a position of a union of tuples switches on the member; `[]` is
  built per member at its own element, and a member too short stops.
- A generic class expression in a body that reads nothing of the body, sits
  in a `const` and is only constructed is a module's generic class.
- A program generic alias the check stage instantiated lowers through
  `instantiate`, so `Handler`'s `= any` defaults read as their constraints
  whichever path typed them.
- A rest argument of a generic overload is held to the rest's element. A
  class instance named while a callable interface's signatures are read is
  laid out once the interface has its function type, and an instance is
  found by the arguments its body is typed under.
- `a = b = undefined` is worth `undefined`. A `reduce` seed and a `then`
  callback the check stage types `any` take the call's hint. A union with a
  boxed member reads out of an `unknown`, and a promise read out of an `any`
  records the views it settles through. `FormData`'s entry union is interned
  first in every reading, so a layout holding one widens like any other.

## What is left

**Covariance into a representation that differs**, four lines. A
`Result<[H, RouterRoute]>` handed to `HonoRequest`'s
`Result<[unknown, RouterRoute]>` (`context.ts:367`), the same results handed
to `compose`'s `[[Function, unknown], unknown][]` (`hono-base.ts:451`), a
`MatcherMap<string>` returned as `MatcherMap<unknown>`
(`prepared-router.ts:153`), and a `string[]` handed to `escapeToBuffer`'s
`(string | Promise<string>)[]` (`html.ts:82`). `tsc` takes each by
covariance; here each pair is two representations of one value, so a copy
breaks identity (`escapeToBuffer` writes `buffer[0]` and the caller reads it
back) and a reinterpretation reads a handler as a cell. The static answer is
specialisation: a function or constructor whose parameter is wider than what
every call hands it is, in the closed world, one body per argument type, as
a generic one is, with a field assigned only from such a parameter taking its
type. The fallback, for a value that genuinely crosses at both types, is a
view that converts each element as it is read, which is what a promise's
value view already is.

**A record written wider than it is declared**, `body.ts` 173 and 254. A
`BodyData` record is created as `Record<string, string | File>` and handed to
helpers declaring `BodyData<{ all: true }>` and `BodyData<{ dot: true }>`,
which store arrays and nested null-prototype records into it. A record type
is structural, so there is no declaration to key the widening a layout's
field gets: the binding that allocates it has to be held as the union of what
is stored through every alias, which is a flow question across calls.

**A union holding `object` beside arrays or records of its own**,
`crypto.ts:40`, a miscompile older than this work.
`{ [k: string]: P | A | O | object }` is a sum with two arrays, the alias's
`A` and `object`'s `unknown[]`, and two records the same way, so a store of
`[1, "x"]` reads back as `undefined`:

```ts
type P = string | boolean | number | null;
type A = (P | O | A)[];
type O = { [key: string]: P | A | O | object };
const a: O | A | P = { a: [1, "x"] };
console.log(a); // node: { a: [ 1, 'x' ] }, here: { a: undefined }
```

Hono's `JSONObject` is that type, and `JSON.stringify` of one is refused by
name until a union with `object` in it holds every other object member as an
`object` does, under one tag and the box.

**An array with a property of its own**, `html.ts:38`:
`StringBuffer & { callbacks }`, which takes the record a `String` object has,
keyed by the array.

**Known stops.** `cloneRawRequest` after `c.req.json()` instantiates
`json<BodyInit>`, whose parsed object is not a `BodyInit`, so the read stops
where node carries the object on to `JSON.stringify`. Only the cache
middleware calls it. Holding `body` as what it is stored rather than as its
annotation is the fix, and it is the same flow question as `BodyData`.

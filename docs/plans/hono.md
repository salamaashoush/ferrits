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
(`FERRITS_NO_CHECKPOINT=1 FERRITS_MAX_ERRORS=100000 ferrits check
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

## What landed after

The last 8 lines went, and `hello.ts` builds and prints what bun prints for
all four requests, through `SmartRouter` settling on `RegExpRouter`, and
through `TrieRouter` when the app names it. Effect's census stayed at 3014
locations.

- A method the class's own body writes over on `this` is a slot of the
  instance, out of reach of every lookup by the method's name. A lookup, a
  call written out or one through an interface's table, goes through an
  entry that asks the slot first; a read as a value takes the slot where it
  is set; the body itself is the prototype's, so `this.m =
  this.m.bind(this)` does not ask itself again.
- A method read off an interface and bound, called or applied takes the
  object behind the view as its receiver, which is what a call written out
  hands it.
- `digest({ name })` takes a name computed at run time, in any case.
- A union beside `object` with more members than a cell has tags holds the
  function and the symbol in the box `object` is. `JSON.stringify` leaves out
  a record entry whose value has no document: `undefined`, a function, a
  symbol, or a box holding either.
- Under unchecked indexing, a read stored into a binding the program tests
  is held as possibly absent, and so is a binding declared present that is
  handed such a read; a union of arrays read under a test keeps its
  `undefined` past the check stage's own reading.
- A record of `never`, `Object.create(null)` where nothing said what it
  holds, takes the operations of the first record type it goes to.
- `new Node()` inside a generic `Node<T>` is that class, not another file's
  `Node`. A generic instance a types-only file asked for is not built. A
  tuple returned as written is made at the declared result's types. A
  private field is a link of an optional chain.

## Against bun (2026-10-22)

Four routes through `app.request`, a text answer, a json answer read from a
route parameter, an echo of a posted json body and a 404, each timed over
200,000 requests in one process and taken as the fastest of seven runs,
against `bun` over the same file. The compiled app is ahead on all four:
0.79 of bun's time for text, 0.93 for json, 0.90 for echo and 0.92 for the
404, at 14,300 retired instructions a json request against bun's 20,700.
A json request makes 41 allocations, down from 63.

What closed it, each a mechanism rather than a case:

- An arrow field that reads only `this` takes the instance as its receiver,
  private names included, so `Context` and `HonoRequest` are no longer each
  a cycle per request. One with type parameters of its own is typed again at
  each call's type arguments, which keeps `c.json`'s literal a layout written
  by the compiled JSON writer.
- Frame placement runs under every scope a body was typed in, so methods of
  a generic class and private methods place their options objects.
- `for...in` walks a record in place, header rows and the request line
  point at bytes that last, a table of one or two keys and a small array
  payload come from no block of their own, and `name in view` with a name
  the source wrote is answered from the layout.
- `new Request` parses its URL as node does, with a check for one already in
  canonical form; that was a divergence before it was a cost.

Releases are still the largest share of a request, then the arena and the
dynamic regexp interpreter, which takes three times what bun's JIT does for
`RegExpRouter`'s matcher.

## What is left

**An instance's own method is not enumerated.** The slot is hidden, so
`Object.keys`, a spread and `console.log` of an instance whose method was
written over leave out the property node lists. Nothing in Hono's path
enumerates a router. The slot needs its name back in the walks that list
fields without giving it back to the lookups that find methods. A method
written over in a class hierarchy, or one that is `async` or a generator, is
refused by name.

**Known stops.** `cloneRawRequest` after `c.req.json()` instantiates
`json<BodyInit>`, whose parsed object is not a `BodyInit`, so the read stops
where node carries the object on to `JSON.stringify`. Only the cache
middleware calls it.

# Hono, and what a real framework's types ask for

Hono is 188 source files and 25,852 lines built on the web surface rather than
on node's: 177 `Response`, 92 `Request`, 68 `fetch`, 47 `Headers`, 40 `URL`.
Every one of those is already in `src/api/`. It imports five things from node
in the whole package. On paper it is the closest thing to a fair target this
compiler has, and the reason to want it is `benchmarks/todo/run.sh`, where the
same routes written against `node:http` are 469,034 requests a second here
against bun's 248,347.

It does not compile. This file is what was measured on the way to finding out
why, so that nobody measures it twice.

## What `new Hono()` reaches

31 files and 7,474 lines, which is the transitive closure of `src/hono.ts`.
`src/index.ts` is 38 files and 8,678, the difference being re-exports a program
that only routes never touches. Everything below is against the 31.

The probe, which takes two seconds:

```
cat > /tmp/app.ts <<'EOF'
import { Hono } from "<hono>/src/index.ts";
const app = new Hono();
app.get("/", (c) => c.text("hello"));
console.log(typeof app.fetch);
EOF
./target/release/tsllvm check /tmp/app.ts
```

That reports 20 errors, and has reported 20 for every state this file
describes. The number is useless on its own: an error at the front of the type
graph hides everything behind it, so removing one uncovers the next and the
total sits still. What moves is the whole reachable set, checked a file at a
time and counted by distinct source site:

| | sites |
|---|---:|
| when this file was written | 240 |
| after `object`, the JSON cell and the lambda rest | 229 |
| after `as const`, the record conversion and `Ty::Error` absorbing | 205 |
| after indexing a union, the plain overload sets and three named refusals | 180 |

```
for f in $(closure of src/hono.ts); do
  TSLLVM_MAX_ERRORS=100000 tsllvm check --unchecked-index "$f" 2>&1 | grep error:
done | sort -u | wc -l
```

**`TSLLVM_MAX_ERRORS` or the number means nothing.** The reader's cap is twenty
and a file that reaches it hides everything behind it, so the total sits still
while the work moves: this read 95 for a day and is 240. `utils/url.ts` alone
reports 47 of them and `utils/buffer.ts` had never appeared at all. There is no
before-and-after row here because every earlier reading was taken at the cap.

`--unchecked-index` because `tsconfig.base.json` sets `strict` and not
`noUncheckedIndexedAccess`, so that is the flag Hono is written against.
It is worth one site out of 98, which is the surprise: what looked like a
column of index-access errors is `String.prototype.match`, whose elements are
optional here whatever the index analysis proved. That one is deliberate and
`tsc` is the unsound side of it: a group that did not take part really is
`undefined` at run time.

## `any` is not the wall

405 occurrences across the package, 181 in the reachable 31, and README's wall
\#1 says why boxing it is not on the table. It turned out not to be the
question.

Of the 58 `= any` generic defaults `new Hono()` reaches, 57 carry a constraint,
and `E extends Env = any` is a declaration declining to repeat itself. That is
now read as `Env`, which is what `instantiate` already did for `Foo<any>`
written at a use; the unconstrained one is `unknown`. `NEXT-GENERICS.md`
carries the reasoning and why neither direction can accept a program `tsc`
rejects.

The measurement that settled it was cheaper than the change. A throwaway copy
of Hono with `any` replaced mechanically, `= any` by its constraint and the
rest by `unknown`, still reported 20 errors, and not one of them was about
`any`: they were recursive aliases, `object`, `string & {}` and the web types.
So the `any` behind Hono is type-level plumbing rather than values, nothing in
the reachable set needs a tag at run time, and the bounded-`any` design that
was held in reserve for this is neither built nor needed here.

## The walls, in the order they cost

Counts are against the 180, and most of the eight have moved since the first
reading. Recount rather than trusting the number beside a wall: removing one
uncovers what it hid, and one of these changes put the total *up* by five
before the rest of it went in.

Three files hold two thirds of what is left: `utils/url.ts` and `context.ts`
have 44 each and `utils/html.ts` 41. The third of those is one root, and it is
a wall rather than a gap: `type HtmlEscapedString = string & HtmlEscaped` is a
primitive with properties hung on it, built by `new String(value) as
HtmlEscapedString` and then assigned to, which is README's problem 3 written
out. Its 41 sites are one refusal and its consequences.

**1. A generic interface of call signatures. 20 sites, and all of them
generic.** The plain sets are built: an interface of several non-generic call
signatures is the widest of them, which is the one entry a closure has, with
the set beside it and the call checked against that in declaration order.
`SetHeaders` and `NewResponse` compile; `TimingSafeEqual` is the one plain set
left and it names `Function`. `HandlerInterface` is
`app.get`, and it is 67 call signatures across `types.ts`, each generic and
each extracting the path parameters from a template literal by conditional
type. `call_signature` answers an interface that is exactly one call signature
and not generic; everything else is `this member is outside the supported
subset`. This is the largest single feature between here and Hono, and it is
Hono's entire public API rather than a corner of it.

Seven of the 25 are **plain overload sets**, not generic: `NewResponse` twice,
`SetHeaders` three times and `TimingSafeEqual` twice.

The decision for those, written before building it because the ABI is where
this can go wrong rather than the checking. A closure is one value with one
entry, so an interface of several call signatures has to settle on one:

- **The type is the widest signature.** Per position the union of the parameter
  types, the arity the longest, the minimum the shortest, the return the union
  of the returns. Every call any signature accepts fits it, which is the whole
  of what makes one entry possible.
- **The check is the declared signatures, in declaration order, first match
  wins**, which is `tsc`'s own rule and is what stops the widest from accepting
  what no signature does: `newResponse(data, init, headers)` fits the widest and
  matches neither of the two.
- **A lambda assigned to one sees the widest.** `tsc` types such a lambda
  against the implementation signature, which an interface does not have. The
  parameters here are the slots the entry has, so a body wanting one of the
  specific shapes narrows, and one that will not is refused. That is the
  direction the contract allows.

The set travels beside the type rather than inside it. `FnTy` is a key in
`tuple_shape` and `shape_intern`, so a field taking part in equality splits
every layout the type keys; `min_args` is already outside them for that reason
and the set goes the same way, as an index into a table on `Analysis`.

What this does not reach is the other eighteen, which are generic: `app.get`
extracts its path parameters from a template literal by conditional type, and
the signature a call picks depends on the string written at it.

**2. The cascades. 48 sites of `expected X, found Y`.** Not a wall of their
own. `Ty::Error` is the recovery type now, assignable in both directions the
way `tsc`'s `errorType` is, so a declaration that does not resolve no longer
reports a `number` at every read of it. What is left is real: an argument that
does not fit, a return that does not, a narrowing that answers something the
position will not take.

**3. `: any` on a value. 11 sites.** `props: any`, `json: any`,
`Record<PropertyKey, any>`, `#getParamValue(paramKey: any)`. This is the
category the rules above deliberately do not touch: the generic defaults and
the type arguments are answered, and what is left is `any` where a value really
is one. README's wall \#1 is about these and nothing else, and the rule below
says the refusal is a judgement about diagnostics rather than about soundness.

**4. The web types. 12 sites, of which four are surfaces.** `FormData` three
times and `File` once, which `NEXT-WEB.md`'s item 1 is and which want the
multipart encoder and parser behind them.

The other eight are decisions rather than surfaces, and each now says which
where "unknown type" used to say the opposite. `Function` is callable with any
arguments and answers `any`. `PropertyKey` is `string | number | symbol`, and a
symbol has no representation here while a record's key is a string.
`ArrayBufferView` is every typed array and `DataView`, thirteen shapes and more
tags than a cell has. None of the three is a gap.

**5. Indexing a union. 3 sites, and only one of the three is this.** Built,
both shapes: a union of arrays is an untag, an array and a `RegExpMatchArray`
being one `TsArray`, and a union of records is a tag switch, each member being
a map whose values come back at a different type. The two left in `utils/url.ts`
are *writes*, `results[name] = []`, which `tsc` takes by checking the write
against the union rather than against what the cell turns out to hold. There is
no store to emit for the half where the value does not fit, and a `string[]`
into the map of strings is a wrong store rather than a wrong type, which is the
one direction this cannot follow it.

**6. `symbol`. 2 sites.** `export const PATH_ERROR = Symbol()` in the router.
It was 8, and the six were the four `throw`s of it and their consequences: a
callee already refused answered `never` rather than answering itself, so the
refusal became `cannot throw a never` one line later. A symbol has no
representation here on purpose: `src/api/symbol.rs` says every property key is
a string. Nothing to fix, something to decide, and the rule below is that there
is no answer to give rather than one nobody has written.

**7. A type that expands into itself. 3 sites, and they are `symbol`'s.**
Built: an alias whose expansion holds the shapes the tagged cell holds settles
on that cell, so a JSON document compiles. Hono's own does not, and not because
of the recursion: its `JSONObject` value union names `object`, `symbol` and a
function type, so the cycle is wider than the six shapes and the refusal is
right. What blocks these three is wall 6.

**8. Regex backtracking. 4 sites.** A count over a group and a lookahead, both
already refused by name in `src/regex/`, both in the router. Nothing new.

## What a sound answer is

Walls 3, 6 and 7 are one question in three sets of clothes, and `object` was a
fourth before it was built: what type does this compiler answer for a construct
whose values it cannot lay out? Three answers were in the code, `unknown`, a
refusal, and `Ty::Num`, and nothing said which was right where, so each fix
picked one by accident. This is the rule they should have been picked by, and
everything below the test has now been built under it.

**The test.** An answer `A` stands in for a written type `T` when no type a
program can write can tell the two apart. That is two conditions, and both are
load-bearing:

- **In.** For every writable `S`, if `S` is assignable to `A` then `S` is
  assignable to `T`. This is the direction the contract forbids losing: an `A`
  wider than `T` compiles a program `tsc` rejects, and the layout the compiler
  chose for it is then a lie. `unknown` for `object` fails here and
  `const x: object = 5` is the witness.
- **Out.** For every writable `S`, if `A` is assignable to `S` then `T` is
  assignable to `S`. An `A` narrower than `T` lets a value into a slot too
  small for what the annotation admits. `never` fails this for every `T`, which
  is why `never` is a recovery and never an answer: it is assignable to
  everything, so `const s: string = o` would compile for an `o` the program
  declared `object`.

What is left is an `A` differing from `T` only where no writable type is
looking, which is a narrower licence than it sounds and is exactly the one
already taken. `E extends Env = any` reads as `Env` and passes both, but only
because `any` sits at the top and the bottom of `tsc`'s lattice at once, so
narrowing it can refuse and never accept. That argument is `any`'s alone.
`NEXT-GENERICS.md` is not saying anything more general than that, and reading
it as licence to narrow some other type is the mistake this section exists to
stop.

**The third condition is the one that costs hours.** The builder has to hold
every value of `A` and emit every operation `A` affords. A checker that reaches
past the builder does not refuse a program, it miscompiles one, which is worse
than the refusal it replaced: this session's predecessor paid three separate
hours for it, in a literal member of a sum stored untagged, a lambda given its
real minimum arity, and a record index typed as present. Each answered wrongly
where it used to stop. So the builder goes first and
`diff <(tsllvm run f.ts) <(node --experimental-strip-types f.ts)` is the test,
not `check`.

**Then the three answers stop competing, because they answer three questions.**

1. *What is answered for a construct that compiles?* The widest `A` passing In,
   Out and the builder. Widest, because a narrower one refuses programs for no
   reason a reader can see.
2. *When is it a refusal instead?* When there is no such `A`, or when the widest
   one affords so little that nearly every use of the value is an error anyway.
   That second half is a judgement about diagnostics and not about soundness:
   `: any` answers `unknown`, which passes the test, and is refused regardless,
   because a program that wrote `any` means to write `x.foo` with no narrowing
   and would otherwise collect one error per use instead of one at the
   annotation. Refuse where the construct has a name, which is its declaration.
3. *What is answered after a refusal?* A recovery type, which no program ever
   observes, since it is refused either way. Its only job is to not manufacture
   a second error naming a type nobody wrote. `Ty::Num` failed that and wall
   2's 58 sites were the bill. `Ty::Error` is the answer, assignable in both
   directions and every operation on it answering itself, which is what
   `tsc`'s `c.errorType = c.newIntrinsicType(TypeFlagsAny, "error")` is.
   `Ty::Never` is not a substitute: it is a type a program writes, and it
   absorbs only the direction a value flows out of, so `cannot throw a never`
   and `never is not usable as a condition` are the cascade under another
   name.

**What the test gives for each wall, and what was built from it.**

`object` is the tagged cell `unknown` already is with its four primitive
members removed, so arrays, records and the described box and nothing else. Not
a new `Ty`: those members are tags in the space `unknown` hands out, so `object`
crossing into `unknown` moves nothing, and the box in a member list is what
identifies the type, nothing a program can write putting one there.
`examples/conformance/object_type.ts` runs it and
`examples/types/object_primitive.ts` is the refusal `tsc` agrees with.

A recursive alias may take a cell of the same kind when the shapes its
expansion holds, each occurrence in the cycle standing for the shape its own
body has, are the ones the cell tags. `JSONValue` is exactly the six, so it is
answered; the rule is that coincidence and not a resemblance to JSON, and
`type Loop = Loop[]` and `type Weird = string | Weird[]` are refused as they
were. The answer is its own sum rather than `Ty::Unknown`, because `unknown` is
those six plus the described box: answering `unknown` compiles
`const j: JSONValue = new Date()`, which `tsc` rejects.
`examples/conformance/recursive_json.ts` and `examples/types/json_value_date.ts`
are the pair.

`: any` on a value stays refused, by question 2 rather than by the test. It
would pass the test as `unknown`, and the annotation is where the construct has
a name; the alternative is one error per use of a value the program meant to
use without narrowing.

`symbol` has no answer at all: every property key here is a string, so there is
no `A` whose values are symbols, and the refusal is the answer rather than a
gap in it. That is the decision wall 6 asked for, and it should stop being
counted as work.

## Where `tsc` accepts and this does not, measured

Everything here was run against the vendored `tsc` rather than recalled. The
acceptance direction is the one that matters and `types.sh` now tests both
halves of it: a `tsc-rejects:` line says the probe is a program `tsc` refuses
and that this compiler has to refuse it too, which nothing in that file could
ask before, every other probe in it being a program `tsc` is clean on.

| written | `tsc` | here |
|---|---|---|
| `type Nested = string \| Nested[]` | accepts | refuses |
| `type Loop = Loop[]` | accepts | refuses |
| `type A = {next: B\|null}` / `type B = {back: A\|null}` | accepts | accepts, and did not |
| `type Bad = string \| Bad` | TS2456 | refuses |
| `const b: object = new Uint8Array(3)` | accepts | accepts, and did not |

The mechanism behind the first four is `getDeclaredTypeOfTypeAlias` in
`internal/checker/checker.go`: it pushes a resolution marker, resolves the body
and errors only where `popTypeResolution` fails. An array type or a reference
to an object type builds a node whose members are computed on demand, so a
cycle through one of those never re-enters eagerly; `type Bad = string | Bad`
has no such node between the two occurrences, which is why it is the one `tsc`
refuses. That laziness costs `tsc` nothing because a `Type` is a graph node it
never lays out. Here the same question is how many bytes and which tag, so a
rewrite naming itself has nothing to settle on, and the cell above is the one
shape that answers it.

Rows three and five were gaps rather than that limit, and both are closed.
`declare_types` reserved a layout only where a body `mentions_name` *itself*,
so a cycle of two never got one and the two `interface`s spelling the same
thing worked; it now reserves for any of a file's object-literal aliases that
reach themselves, of which naming itself is the one-element case.

`boxable` excluded a typed array beside an array and a record. The reason for
excluding those two is that each has a tag of its own, so a `Date[]` under the
box would answer `Array.isArray` false where node answers true. Of a typed
array node answers false already, which is exactly what the box answers, so the
exclusion was reasoning about the wrong thing.

What is left of the table is rows one, two and four, and they are one limit
said three ways.

Four more gaps were found by asking the same question of the rest of Hono, and
each is closed:

- **`as const` on an object literal.** Its properties widen without the
  assertion, here and in `tsc` alike, and were widening with it too. A table of
  mime types read through `(typeof _t)[keyof typeof _t]` is `string` that way
  and a union of 49 in `tsc`.
- **A `typeof` naming a `const` declared below it.** The declaration pass
  answered nothing for an object literal, so the alias, every annotation naming
  it and every read of the table came out as the `number` an unknown symbol
  answers.
- **A record of a narrower value type read as one of a wider**, and `===`
  asking whether two types are comparable rather than assignable. Both are what
  reading a table of literals as `Record<string, string>` needs.
- **A rest parameter on a lambda**, which the parameter walk never saw because
  it is a field of its own on the list rather than the last of the items.

Three more went in after that, each `tsc` accepts and each measured against it:
an interface of several plain call signatures, indexing a union, and which
member of a union of records a literal is going to be. The first two have their
own entries above; the third is `member_hint` reading the property values,
because a record has no field list for the rule beside it to compare.

And one segfault, which the checker had allowed for as long as the rule
existed: a laid-out object where a record is wanted. The layout is thrown away
by that conversion, which is what the checker's own comment says, and nothing
built the conversion, so the shape pointer went to `ts_map_slot`. A literal
written straight into the annotation never came through there, `object_lit`
seeing the record hint, which is why it went unseen.

## What was built getting here

Each of these is a compiler gap Hono happened to find first, and each is pinned
by a probe in `examples/types/` or `examples/modules/`.

- `Exclude` and `Extract` over a set of numeric literals, which read every
  63-member union of status codes as not a union.
- A cycle closing through `import type`. `order` already allowed one, having no
  choice, but the declaration passes ran in that order and bound an import
  against a file nothing had read. Declaring is local, so it now runs over the
  whole graph first.
- `= any` on a constrained parameter, and on an unconstrained one.
- An alias that names itself, where the body is a layout.
- `{}` in an intersection, which is `string & {}`, which is how a library keeps
  a union of literals suggesting itself while accepting any string.
- `RegExp` as a type name. Two types share it and only one is a value:
  `Ty::Regex` is a note that the literal is in sight, so reading one out of an
  array is already "this pattern is not one written down". The annotation can
  only have meant the object `new RegExp` builds.
- A sum holding a member that is a literal type, which stored the value
  untagged and read it back as the tag reserved for what is not there.
- A default a lambda declared, and a fraction any default held.
- `new Set` over a string, which is how the router builds its metacharacter set.
- The check behind `x!`, which erased and let the null through.
- The self-reference walk, which existed twice and missed a method signature
  and a function-typed property in the copy that was reached first.
- The bound on a recursive alias, now a cycle detector rather than a counter.
  It used to fire 64 rewrites in and blame whichever type was standing there,
  which for Hono meant `JSONPrimitive`, a union of four primitives, reported
  four times for the recursion in `JSONArray` beside it. 18 sites became 4.
- `decodeURI` read as a value, which answered "`decodeURI` is not defined. Did
  you mean `decodeURI`?": the near-miss search runs over the table the name is
  already in.
- `object`, as the cell `unknown` is without its primitives, and the three
  places the described box was reached by naming `Ty::Unknown` rather than by
  asking whether the type carries one.
- A recursive alias that settles on a cell of the same kind, and the rule for
  which may: the shapes it holds are the ones the cell tags, each occurrence in
  the cycle standing for the shape its own body has.
- `Ty::Error`, so a construct already refused answers nothing further.
- A rest parameter on a lambda, which the parameter walk never saw because it
  is a field of its own, and the packing at a call through a function type
  that had to follow it.
- Two divergences in `unknown` that `object` reached first: the box's tag being
  per-sum, and a comparison re-boxing the other side.
- A use after free in `throw`, where the local was read again after the catch.

## A divergence found on the way, and fixed

Not Hono's and not about `any`. `utils/url.ts` declares
`type Pattern = readonly [string, string, RegExp | true] | '*'`, and chasing why
`return '*'` read as `found string` ended somewhere else entirely: a sum could
not hold a member that was a literal type at all.

```ts
type P = readonly [string, number] | "x";
const lit: "x" = "x";
const t: P = lit;
console.log(typeof t);   // node: string.  was: object
```

A sum keeps its member's tag in the low three bits of the word. The two
spellings at the IR:

```
type Q = ... | string      %t6 = or i64 %t5, 1      the tag is applied
type P = ... | "x"         (nothing)                the pointer is stored bare
```

An untagged pointer reads back as tag zero, which is the tag reserved for the
values that are not there.

Four things were in the way and each hid the next. `sum_slots` gave a set of
numeric literals no slot, so `| 204` had no tags at all. `tagged_member_for`
matched by equality or assignability, and the value arrives widened: a `Str`
for the `"x"` the annotation kept. The builder had no arm for a literal
*receiver*, so `p.length` and `console.log(p)` were both wrong after the
narrowing that now works. And the hint did not reach through a union, so a
literal written against one widened first, an array literal never found the
tuple member, and the second arm of a ternary was typed against the first.

**The order matters and cost an hour to learn.** The checker half alone turns
the refusal into a wrong answer for the string case and `ret ptr 204` for the
numeric one. The builder is what has to be able to hold the value first.

`examples/conformance/sum_literal_member.ts` pins both halves against node and
bun.

## Traps

**Measure with the cap lifted.** `TSLLVM_MAX_ERRORS=100000`, or a file at the
reader's cap of twenty reports twenty however much is behind it, and the number
stops answering the question. Every count in this file was wrong until it was.

**The count does not go down.** Removing a refusal at the front of the type
graph uncovers what it was hiding, so the entry point reports 20 before and
after. Count distinct sites over the whole reachable set, or count kinds.

**A per-file sweep re-checks dependencies.** Each of the 31 files pulls its own
imports, so an error deep in `types.ts` is counted once per file that reaches
it. `sort -u` on `file:line: message` is the number that means something.

**A fix can lose a file that used to pass.** `resolve` answers a type literal
three ways and only one of them is fields, so reserving a layout for
`type JSONObject = { [key: string]: ... }` turned a record into an error. Check
the whole set before and after, not the entry point.

**`examples/modules/*/` is swept file by file, not through its `main.ts`.** A
fixture whose second file does not check on its own is a sweep failure even
when the program runs. A cycle with a value edge has no order at all when the
entry is inside it, which is the case `NEXT-MODULES.md` still lists as not
designed.

**A tagged type's box tag is its own, not the program's.** `sum_slots` numbers
members by what a reference to each costs and in the order they are given, so
`unknown` numbers its described box 6 and the `object` beside it numbers the
same box 3. The test `instanceof` compiles was one function per question with
one of those baked in, and it answered false for every value of the other,
which is a divergence rather than a refusal. `DescIs` carries the tag now.

**A comparison against a tagged value re-boxed the other side.** For a member
that is a pointer that is free, the sum's word being the pointer; for the
described box it is a second allocation and two addresses that are never the
same. `const u: unknown = e; u === e` answered false for the `e` on the line
above, which is the opposite of what `Ty::Described` says the box is for. The
comparison reads the box now, under the tag test.

**A `throw` hands its reference to whoever catches it.** So a local read again
after the throw was reading freed memory: `const e = new Error(""); try { throw
e } catch {} e.message` is the two-line shape, and `--rc-check` calls it a drop
of an object whose count is already negative. The dup goes before the
terminator, which is the mirror of the `term_last` rule beside it.

**The checker outran the builder once and the symptom was a plausible answer.**
Binding a lambda's rest parameter made `join("-", "a", "b")` type, and nothing
packed, so the closure was handed a string where the array goes. Three
arguments segfaulted and two printed the right answer by reading a string's
length word. Run the program.

**The stale binary.** Every number here needs `cargo build --release` first.

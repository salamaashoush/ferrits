# Hono, and what a real framework's types ask for

Hono is 188 source files and 25,852 lines built on the web surface rather than
on node's: 177 `Response`, 92 `Request`, 68 `fetch`, 47 `Headers`, 40 `URL`.
Every one of those is already in `crates/tsllvm/src/api/`. It imports five things from node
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
| after the recovery type absorbing, arrow fields and two intersections | 134 |

```
for f in $(closure of src/hono.ts); do
  TSLLVM_MAX_ERRORS=100000 tsllvm check --unchecked-index "$f" 2>&1 | grep error:
done | sort -u | wc -l
```

The same loop over `~/Workspace/vendor/itty-router/src/*.ts` and over thirty
files of `~/Workspace/vendor/zod/packages/zod/src/v4/core` is what the section
on other packages below was measured with, and it is the whole method.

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

Counts are against the 134, and every one of the eight has moved since the
first reading. Recount rather than trusting the number beside a wall: removing
one uncovers what it hid, and one of these changes put the total *up* by five
before the rest of it went in.

Three files still hold most of what is left: `context.ts` has 27, `utils/url.ts`
25 and `utils/html.ts` 22. The third of those is one root, and it is a wall
rather than a gap: `type HtmlEscapedString = string & HtmlEscaped` is a
primitive with properties hung on it, built by `new String(value) as
HtmlEscapedString` and then assigned to, which is README's problem 3 written
out. Its sites are one refusal and its consequences.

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

**2. The cascades. 25 sites of `expected X, found Y`, and they were 48.** Not a
wall of their own, and mostly finished. `Ty::Error` was the recovery type in
name only: thirty-eight paths still answered `Ty::Num` after reporting, and the
six operations that inspect a type before working on it, `keyof`, `++`,
`+=`, `??=`, `JSON.stringify` and a key set, each had something to say about
the recovery too. It absorbs now, and through whatever carries it: a lambda
whose parameters nothing could type is a function type of refusals and an
`async` body answering one answers a promise of one, so `Ty::refused` is
recursive and `assignable_to` reads it rather than the top alone.

`specialise_overload` needed the opposite guard and is the trap worth
remembering. Assignable in both directions means a refused argument matches the
*first* signature every time, so a hintless quiet pass over an unannotated
lambda picked an overload and compiled the body against a promise the call
never made. Which signature a call means is a question an argument already
refused cannot answer.

What is left is real: an argument that does not fit, a return that does not, a
narrowing that answers something the position will not take.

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
representation here on purpose: `crates/tsllvm/src/api/symbol.rs` says every property key is
a string. Nothing to fix, something to decide, and the rule below is that there
is no answer to give rather than one nobody has written.

**7. A type that expands into itself. 3 sites, and they are `symbol`'s.**
Built: an alias whose expansion holds the shapes the tagged cell holds settles
on that cell, so a JSON document compiles. Hono's own does not, and not because
of the recursion: its `JSONObject` value union names `object`, `symbol` and a
function type, so the cycle is wider than the six shapes and the refusal is
right. What blocks these three is wall 6.

**8. Regex backtracking. 5 sites.** A count over a group and a lookahead, both
already refused by name in `crates/tsllvm/src/regex/`, both in the router. Nothing new.

**9. Four small ones that are next, and are not walls.** Each is `tsc`-clean
and each is measured.

- **`return p` inside an `async` function**, 2 sites, where `p` is a promise of
  what the function answers. TypeScript awaits it implicitly; here the body
  returns the value and the caller is handed the promise, so it is refused by
  name with `write \`return await ...\``. The same question one level over is
  `then` whose callback answers a promise: `p.then(async (s) => s.length)` is
  `Promise<Promise<number>>` here and `Promise<number>` there, and
  `utils/html.ts:180` is the site. Both want the reaction body to await what
  the callback handed back, which is a second `Term::Await` in a coroutine that
  already has one.
- **The third parameter of an array callback**, 4 sites of `cannot infer this
  parameter's type`. `filter((v, i, a) => a.indexOf(v) === i)` is the shape.
  The table declares `(Elem, Num)` and the builder passes exactly two
  arguments, so this is a checker change and a builder change together, and it
  costs an argument per element on every `map`, `filter` and `forEach`.
- **A global read as a value**, 3 sites: `decodeURI`, `decodeURIComponent` and
  `Boolean`, each refused with "lowered where it is called rather than being a
  function value". A generated thunk closing over nothing would answer all
  three.
- **A rest parameter on a class field segfaults**, which is not Hono's and is
  not a refusal. `class B { all: (...xs: number[]) => number = ... }` and then
  `b.all()` builds and dies; the call through a field does not pack the rest.
  Found by reading a field's arrow signature, and the reason that reading
  declines a rest.

## The same question of two other packages

Hono is one sample and its remaining sites are concentrated in walls. Two more
were measured, and the roots are different ones. Neither package is a target;
the point of them is that a root Hono does not have is still a root.

**`itty-router`, 39 files and 611 lines, 13 sites.** Small and typed hard, and
its whole distribution fits on a screen: `ResponseInit` as a type name and
`new Response(null, init)` are a missing surface rather than a decision, an
index signature beside named properties is README's problem 2, and a type-only
`import` cycle between two files is `NEXT-MODULES.md`'s. Nothing here is a
wall, and the surface half is a morning's work.

**zod, thirty files of `packages/zod/src/v4/core`, 815 sites at the start.**
Two roots held a third of it and both are closed.

- **A qualified type name into a user module, 220 sites.**
  `import type * as errors from "./errors"` and then `errors.$ZodIssue`. It
  reached three tables out of the eight a bare name is looked up in, so an
  alias, a generic alias, a call interface and a generic class each read as
  "qualified type names are not supported here". The lookup is one function
  now, with the file as a parameter, and the file cannot be `self.file` for the
  duration: the name on the right belongs to the imported file and the type
  arguments belong to this one, so switching for the whole resolution indexes
  the imported file's symbol table with this file's node ids and panics.
- **`extends` with a generic base, 263 sites across three messages.** The pass
  that reads a plain `extends` runs before there is a use, and a base carrying
  arguments has no fields until the arguments are bound. Both halves are built
  where the arguments are. A derived interface may also narrow a name the base
  has, which is `check: "less_than"` over `check: string`: one slot holds it as
  long as the two are held the same way.

What is under those is the wall the whole exercise keeps arriving at, and it is
README's problem 2 rather than anything in the list above. 833 of what is left
is `X is Y here and Z in W, and one layout has one slot for a name`, and almost
every one is `object#298[] | undefined` against `object#215[] | undefined`:
two instantiations of one generic interface, structurally identical and
interned separately, so a layout compared by index is two layouts. Nothing
short of structural identity for interned shapes moves that number, and that is
a design decision rather than a fix.

## What the prior art does instead

Four projects have answered the same question and all four answer it the same
way, which is worth writing down because it is the answer this project has
ruled out.

**Perry** (`~/Workspace/vendor/perry`, `TYPE_LOWERING.md`) NaN-boxes every
value into an `f64` with the tag in the top sixteen bits, collects with a GC,
and recovers speed with *region-local proofs*: an `i32` alloca beside a local
proven integral, bounds elimination where a loop's index and array are a known
pair, scalar replacement where an object provably does not escape. Its guidance
file asks for a second layer of *type facts* over the HIR types, nullability,
representation, range, packedness, aliasing, effects, so that the optimizer
"carries a proof" rather than inferring a type once. And it says in as many
words: do not rely on TypeScript annotations as runtime truth.

**Porffor** (`~/Workspace/vendor/porffor`) carries a value as a *pair*, the
value and a type tag in a second local, so a union annotation is a set of tags
a slot may hold and the codegen switches on it. An annotated local is an
assertion: `setLocalWithType` rewrites an assignment to an annotated local as
`value as T`.

**scriptc** (`~/Workspace/vendor/scriptc`) hands the checking to the real
TypeScript compiler and reports **static coverage** as a first-class number:
`statements analyzed`, `compile statically`, a percentage, and a coded
diagnostic per dynamic site. The number is the shape worth stealing. What this
project counts by hand with `sort -u` over a file list, it prints.

**AssemblyScript** is the fourth and is not on disk; its answer is a language
that looks like TypeScript and is not one, with a GC underneath.

The common thread is the useful part. Every one of them accepts more source
than this compiler does, and every one of them does it by having a universal
box to fall back to. Perry's NaN-box, Porffor's tag word, scriptc's embedded
JavaScript, AssemblyScript's managed heap. None of the four solves structural
typing without a canonical layout; each avoids needing to, by never committing
to one. This project's contract forbids the fallback, so the only lever it has
is making the *static* answer wider, which is the work above and is why the
measurement is a count of refusal sites rather than a percentage of programs
that run.

What is worth taking is scriptc's number and Perry's second layer. A
`tsllvm check --coverage` printing statements analysed, statements compiled and
a code per refusal would replace the shell pipeline every count in this file
was taken with, and would make the two directions the traps warn about, a cap
that lies and a root that hides its consequences, visible rather than
remembered.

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
`tests/conformance/object_type.ts` runs it and
`tests/types/object_primitive.ts` is the refusal `tsc` agrees with.

A recursive alias may take a cell of the same kind when the shapes its
expansion holds, each occurrence in the cycle standing for the shape its own
body has, are the ones the cell tags. `JSONValue` is exactly the six, so it is
answered; the rule is that coincidence and not a resemblance to JSON, and
`type Loop = Loop[]` and `type Weird = string | Weird[]` are refused as they
were. The answer is its own sum rather than `Ty::Unknown`, because `unknown` is
those six plus the described box: answering `unknown` compiles
`const j: JSONValue = new Date()`, which `tsc` rejects.
`tests/conformance/recursive_json.ts` and `tests/types/json_value_date.ts`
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
acceptance direction is the one that matters and `just types` now tests both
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
by a probe in `tests/types/` or `tests/modules/`.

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
- `x instanceof Promise`. `Promise` carries the type it settles on so it has no
  row in `ty::BUILTINS`; a promise is a promise at run time whatever it settles
  on, so the stand-in is `Promise<unknown>` and any two promises match. The
  builder built its test's symbol out of `Display`, which put angle brackets in
  a name clang rejects.
- `Boolean(x)`, which is the truthiness test `if (x)` already lowers, written
  as a call. The parameter is `_`, which the table writes where there is no
  type it could name that would be true.
- `then` answering what its callback answers. The contextual hint declared the
  result `void` and `tc_lambda` takes a hint's result literally unless it is
  `Never`, so every `p.then(f)` was a `Promise<void>` and every `await` of one
  a value that was not there.
- A class field holding an arrow that annotates itself, which is how TypeScript
  writes a method that keeps its receiver and is half of `Context`.
- The two parts of an intersection that join nothing: `unknown`, which is the
  top of the lattice, and an empty layout beside a part that is not a layout,
  which is `ContextVariableMap & Record<string, unknown>`.
- `"x" + "y"`, where both sides are literal string types and neither is
  `Ty::Str`, so the pair went to the arithmetic arm.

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

`tests/conformance/sum_literal_member.ts` pins both halves against node and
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

**`tests/modules/*/` is swept file by file, not through its `main.ts`.** A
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

**A recovery type that absorbs decides an overload.** `Ty::Error` is assignable
in both directions, which is the whole point of it, and `specialise_overload`
runs a quiet hintless pass to ask which signature the arguments fit. An
unannotated lambda parameter has nothing to be in that pass, so it is the
recovery, so the first signature matches every time and a body is compiled
against a promise the call never made. `Ty::Num` never matched anything and hid
this. Anything that *chooses* on a type has to ask whether the type is one the
program wrote.

**A file switch carries the nodes with it.** Resolving `errors.$ZodIssue` by
setting `self.file` to the imported file and resolving the reference there
resolves the *type arguments* there too, and those were written here: the
lookup then indexes the imported file's symbol table with this file's node ids
and panics with `index out of bounds`. `bind_type_args` already draws the line
the right way, a default in the declaring file and what was written at the use
wherever it was written, and it is the line to copy.

**A relaxation in the checker's acceptance is a decision in the builder too,
even when the type looks the same.** `"x" + "y"` types as a concatenation now,
and the builder decides to concatenate by asking `ty == Ty::Str`. Answering the
literal `tsc` answers, `"xy"`, sent the pair to the arithmetic arm and emitted
`add i64 ptr`. A literal is also a member a sum tags, which is the second
reason the answer stays `string`.

**A class field of function type is not the annotation's twin.** A parameter
with a default is absent-able in the ABI, because that is what the caller pads
and what the body tests, and `tc_lambda` writes exactly that. Reading a field's
type off the arrow without it made `add(1)` over `(a: number, b: number = 10)`
answer `1` where node answers `11`: `check` was clean and the program ran.

**A message naming `<refused>` is the cascade under a new name.** Ten of them
were still in the reading after `Ty::Error` went in, and each was an operation
that inspects a type before working on it. The rule is that every operation on
the recovery answers the recovery; a message that mentions it is a place that
does not.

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

| | sites | kinds |
|---|---:|---:|
| after | 240 | 50 |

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

## The five walls, in the order they cost

**1. A generic interface of call signatures. 23 sites.** `HandlerInterface` is
`app.get`, and it is 67 call signatures across `types.ts`, each generic and
each extracting the path parameters from a template literal by conditional
type. `call_signature` answers an interface that is exactly one call signature
and not generic; everything else is `this member is outside the supported
subset`. This is the largest single feature between here and Hono, and it is
Hono's entire public API rather than a corner of it.

**2. The cascades. 58 sites of `expected X, found Y`.** Not a wall of their
own: `Ty::Num` is the recovery type after a failed resolution, so a
declaration that does not resolve makes every read of it report a `number`
that is not one. They answer themselves as the roots above them go, and they
are why the total is a poor progress metric.

**3. `: any` on a value. 11 sites.** `props: any`, `json: any`,
`Record<PropertyKey, any>`, `#getParamValue(paramKey: any)`. This is the
category the rules above deliberately do not touch, and it is 4.6% of the
total: the 58 generic defaults and the type arguments are answered, and what
is left is `any` where a value really is one. README's wall \#1 is about these
and nothing else.

**4. The web types. 11 sites.** `FormData` three times, `ArrayBufferView`,
`PropertyKey` and `Function` twice each, `File` once. `NEXT-WEB.md` is the
area.

**5. `symbol`. 8 sites.** `export const PATH_ERROR = Symbol()` in the router,
thrown four times, and `InvalidJSONValue` names the type. A symbol has no
representation here on purpose: `src/api/symbol.rs` says every property key is
a string. Nothing to fix, something to decide.

**6. `object`. 5 sites.** `type Bindings = object` and `type Variables =
object` are the two halves of `Env`, and they are phantoms: nothing reads a
field off either. Mapping it to `unknown` would accept `const x: object = 5`,
which `tsc` rejects, so a correct answer needs a type that is non-primitive and
says nothing else.

**7. A type that expands into itself and is not a layout. 4 sites.** The
literal case is built: `type Tree = { v: number; kids: Tree[] }` reserves a
shape the way the interface beside it always did. What is left is
`JSONArray = (JSONPrimitive | JSONObject | JSONArray)[]`, a union of a
primitive set, a record and an array of itself, which is a JSON document and
has no layout by construction. `JSON.parse` already answers `unknown` for the
same reason, so the shape of the answer exists; what does not exist is a rule
saying when an alias may take it.

**8. Regex backtracking. 4 sites.** A count over a group and a lookahead, both
already refused by name in `src/regex/`, both in the router. Nothing new.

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

**The stale binary.** Every number here needs `cargo build --release` first.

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
| before this work | 138 | 35 |
| after | 112 | 30 |

```
for f in $(closure of src/hono.ts); do tsllvm check "$f" 2>&1 | grep error:; done \
  | sort -u | wc -l
```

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

**1. A generic interface of call signatures. 17 sites.** `HandlerInterface` is
`app.get`, and it is 67 call signatures across `types.ts`, each generic and
each extracting the path parameters from a template literal by conditional
type. `call_signature` answers an interface that is exactly one call signature
and not generic; everything else is `this member is outside the supported
subset`. This is the largest single feature between here and Hono, and it is
Hono's entire public API rather than a corner of it.

**2. A type that expands into itself and is not a layout. 18 sites.** The
literal case is built: `type Tree = { v: number; kids: Tree[] }` reserves a
shape the way the interface beside it always did. What is left is
`JSONArray = (JSONPrimitive | JSONObject | JSONArray)[]`, a union of a
primitive set, a record and an array of itself, which is a JSON document and
has no layout by construction. `JSON.parse` already answers `unknown` for the
same reason, so the shape of the answer exists; what does not exist is a rule
saying when an alias may take it.

**3. The web types. 4 sites, wider behind them.** `File` and `FormData` are
named by `request.ts` and `types.ts`. `NEXT-WEB.md` is the area.

**4. `object`. 4 sites.** `type Bindings = object` and `type Variables =
object` are the two halves of `Env`, and they are phantoms: nothing reads a
field off either. The refusal is right in general and wrong here, and telling
the two apart is a design question rather than a fix.

**5. Regex backtracking. 3 sites.** A count over a group and a lookahead, both
already refused by name in `src/regex/`, both in the router. Nothing new.

After those come 7 sites of `expected X, found Y`, which are cascades and will
mostly answer themselves, and a long tail of one and two.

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

## Traps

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

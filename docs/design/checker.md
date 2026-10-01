# The checker

`crates/tsllvm/src/infer/` is this compiler's own type checker, and it is
meant to answer what TypeScript answers. It is not `tsc` and is not going to
be replaced by it. This document is why, how far apart the two are, measured,
and how that distance is closed: by porting what `tsc` does, one subsystem
at a time, rather than rediscovering it one program at a time.
[types.md](types.md) is what the types *are* here; this is how the checker
that produces them is built.

## Why it is this project's own

The alternative was measured before it was declined. TypeScript 7's checker
ships as a Go binary with an API over a pipe (`typescript/unstable/sync`), and
it answers every question this checker does: the type at a node, the resolved
signature, the contextual type, whether one type is assignable to another.
Four things decided against making it the source of types.

- **A layout is decided from the types, in the same process.** A slot here
  holds one representation, and a value that cannot be held in it is a
  compile error at the line that wrote it. `tsc`'s types are unsound by
  design (`any`, method bivariance, casts), so the lowering has to see every
  node the checker typed, which a pipe to another process makes a second
  syntax tree and a mapping between the two.
- **The surface says more than TypeScript can.** A statement's row is read
  from the schema, a member's result can depend on a literal argument
  (`readdirSync(p, { withFileTypes: true })`, `process.on("exit", ...)`), a
  port's message type is read from both ends, and `tsllvm:parallel` lifts
  callbacks. Behind `tsc` each would be a declaration and an override of its
  answer: two sources of truth for one node.
- **One binary.** No second process, no second parse, no mapping offsets
  between two syntax trees, and nothing to install.
- **The semantics are this repository's.** An inference change in a `tsc`
  release cannot change what compiles here without a commit saying so.

What that costs is that every rule `tsc` has is a rule this checker has to
have too, and the long tail of them is where programs that `tsc` accepts get
refused. That cost is paid by porting rather than guessing:
`internal/binder/` and `internal/checker/` in the TypeScript Go source are
readable, and their structure is the reference for the structure here.

## Measured against `tsc`

`just tsdiff` (`cargo gate tsdiff`, `crates/gate/src/tsdiff/`) asks both
checkers the type of every identifier read and every `a.b`, through
`tsc`'s API on one side and `infer::probe` on the other, and compares them.
Not as types: `Shape(3)` is a layout and `{ a: string }` in `tsc` is a graph
node, and no printing makes those equal. What both can answer is which kinds
of value the site may hold (`string`, `number`, `object`, `null`,
`undefined` and the rest), and that is the question narrowing, inference and
contextual typing answer first.

A site is then one of four. The two **agree**. This checker's answer is
**wider**: a narrowing `tsc` makes that this one missed, which surfaces as a
refusal (`may be null; use ?.`) of a program `tsc` accepts. It is
**narrower**: either a fact this checker proves and `tsc` does not, an index
proved in range, or a wrong answer waiting for the value it ruled out. Or
the two are **different**. A site `tsc` types as a type parameter or `any` is skipped,
and so is an object this checker resolves rather than holds, a callee or a
namespace like `JSON`.

`infer::probe` types the program the way `analyze` does and stops before
anything is laid out, reading past the checkpoint between declarations and
bodies, so a program with errors is still measured throughout.

| Corpus | Sites compared | Agree | Wider | Narrower | Different |
|---|---|---|---|---|---|
| `tests/conformance` and `tests/types` | 34,924 | 98.6% | 190 | 148 | 160 |
| `unjs/upm` | 13,635 | 98.3% | 93 | 34 | 104 |

`target/gate/tsdiff.txt` lists every site with both answers.

## Narrowing is a flow graph in `tsc` and a map here

The largest structural difference, and the source of most of the wider
sites, is how a test's proof reaches the reads after it.

Here it is a map from an access path (`v12.body.kind`) to a type, which the
statement walk writes as it goes: a test inserts what it proved, an
assignment clears what it overwrote, and every construct that branches saves
the map, walks each arm and joins what the arms left. The map is named on
about 160 lines across `infer/`, each knowing which facts survive the
construct it handles, and a construct none of them handles keeps whatever the
map held. A loop body sees what was true
before the loop, a closure starts from nothing, and an access path the key
function does not spell (an element of a record) is never narrowed at all.

`tsc` does it once. The binder gives every function a graph of flow nodes
while it walks the syntax: a branch label where paths join, a loop label
where a back edge arrives, an assignment, a condition true or false, a switch
clause, a call that may assert. Every reference is tagged with the node
current where it is read. The checker then answers "what is `x.kind` here" by
walking that graph backwards from the read, narrowing by each condition it
passes, stopping at the assignment that wrote it, joining at labels and
iterating a loop label to a fixed point. Nothing is saved or restored, and a
construct is handled by the shape of the graph it builds rather than by code
remembering to put the map back.

That is what replaces the map: `binder.go`'s flow construction ported over
oxc's syntax, and `getFlowTypeOfReference` over this checker's types, with the
narrowing rules that already exist moved from writing the map to answering
for one type at one condition.

## The port

Ported rules on top of a type model `tsc` does not have converge slowly: the
same question ("what does position `i` hold", "is this a string") was being
answered in five places, one per syntax, because `Ty` is a layout and the
answers differ by layout. So the checker is being ported whole, as two
stages with a boundary between them.

**`crates/checker` is `tsc`'s checker**, over oxc's syntax and nothing of
this compiler's: types are `tsc`'s (`TypeFlags`, `ObjectFlags`, unions kept
sorted and interned, references to generic targets, type parameters,
indexed access, conditional and mapped types), symbols are `tsc`'s with
declaration merging, and every answer is computed on demand as `tsc`'s is
(`getTypeOfSymbol`, `getTypeFromTypeNode`, `checkExpression` under a
contextual type, `inferTypes`, `isTypeRelatedTo`, `getFlowTypeOfReference`).
Each file follows its Go counterpart in `internal/checker/` closely enough
that a rule can be found in both by name. It has no `unsafe`, no layouts and
no runtime: it answers what TypeScript answers and nothing else, which is
what makes "same as `tsc`" a property of one crate that can be tested.

**The builtins are `tsc`'s too.** A program is checked against the lib
declaration files `tsc` uses (`lib.es*.d.ts`, `lib.dom.d.ts` where the
program uses the DOM, and `@types/node`), so `Array.prototype.map`'s type
is the one in `lib.es5.d.ts` and not a line here that says the same thing
differently. They are bundled from the Go source's `internal/bundled/libs`
and parsed once per cache; types in them are resolved only where a program
reaches them, as `tsc` resolves them.

**Layout is the second stage.** `crates/tsllvm` lowers each checked type to
the representation it is held in (`ty::Ty`, as now), and a type with no
representation is the compile error naming it, so the contract's refusals
stay where they are. The API table keeps saying how a member *lowers*,
keyed by the lib declaration it implements, and stops saying what its type
is. A table entry and a lib declaration that disagree about arity cannot
both exist, because the table no longer has a signature to disagree with.

**How it lands.** The new crate grows beside `infer/`, which stays what the
builder reads until the switch. Progress is `tsdiff` with the comparison
tightened from kinds of value to `typeToString` equality, against `tsc` on
`tests/` and `unjs/upm`, and `tsc`'s own diagnostics: a program `tsc`
accepts has to check clean. The order follows what everything else stands
on: types and symbols; declared types and type nodes; relations; expression
checking with contextual types and signature resolution; inference; flow
narrowing moved onto the new types; then lowering, and `infer/` removed.

# The checker

The checker is the compiler's check stage, `crates/checker`: `tsc`'s rules
running over the program the loader built, so the compiler compiles what
`tsc` accepts. It is not `tsc` and is not going to be replaced by it. This
document is why, how the stage sits between the loader and infer, and the
order in which infer's own typing is replaced by it.
[types.md](types.md) is what the types are held as here.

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

## The check stage

The checker is a stage of the compiler, and its purpose is that the compiler
compiles more of what `tsc` accepts. The measure is refusals on real programs,
`unjs/upm` first, then Hono and Effect, with `just check` green. Agreement
with `tsc`'s printed types is not a measure of anything this compiler does.

**`crates/checker` is the check stage.** It holds `tsc`'s rules ported from
`internal/checker` in the TypeScript Go source, and each file follows its Go
counterpart closely enough that a rule can be found in both by name. The
rules are types and symbols with declaration merging, declared types from
type nodes, relations, `checkExpression` under a contextual type, call
resolution and `inferTypes`, and `getFlowTypeOfReference` over the flow graph
its binder builds. It runs over the loader's graph. The units are the loader's, a
specifier means what `Unit::deps` resolved it to, and a node id is the
loader's program-wide one, so a node infer asks about is the node the checker
typed.

**The standard library is `tsc`'s declarations.** `lib.es*.d.ts`, bundled in
`crates/checker/libs/` from the Go source, is the type of `Array`, `Promise`
and the rest, and `@types/node` is the type of a `node:` module. Both are read
for types only: `crates/tsllvm/src/api/` still says how each member lowers,
and where the two disagree the table decides what is compiled and the
declaration only what is checked.

**infer is how a checked type is held.** It lowers each checked type to
`ty::Ty`: a primitive to its `Ty`, an object type to a `Shape`, a union to a
`Union`, a signature to `Fn`, a reference to `Array` or another builtin to
that builtin. A type with no representation is a compile error naming it,
which keeps the contract's refusals where they are. infer also decides what
only a compiler decides: layouts and field order, integer or double
(`repr.rs`), escape, bounds checks, monomorphisation (`generic.rs`), and the
surfaces this compiler has and `tsc` does not.

**What is replaced, in order.** Each step switches infer to the check stage
for one area, deletes what it replaced, and is measured on upm's refusals.

1. The check stage reads the loader's graph: units, resolution, node ids,
   and the lib declarations. No behaviour changes.
2. `lower`, from a checked type to `ty::Ty`, with its refusals.
3. Narrowing: infer reads what a reference holds from the check stage, and
   `infer/flow/` is deleted.
4. Calls: overloads, generic inference and contextual callbacks from the
   check stage, and `call.rs` keeps only the answers a literal argument
   decides that `tsc` cannot express.
5. Declarations and the remaining expressions: `decl.rs` keeps classes as
   layouts, `expr.rs` keeps the contract's refusals.

infer is done when it is the walk, `lower`, layouts and the passes listed
above, and none of its own typing is left.

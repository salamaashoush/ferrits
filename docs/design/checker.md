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

- **Types and layouts are decided together.** A slot here holds one
  representation, and a value that cannot be held in it is a compile error at
  the line that wrote it. `tsc`'s types are unsound by design (`any`, method
  bivariance, casts), so every place its answer and a layout disagreed would
  need a check or a dynamic fallback, and that boundary would be everywhere.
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

## What is left

- The flow graph above, and the map and its save-and-restore code removed.
- The type a program writes and the layout it is held in are one `Ty` today,
  so a rule about representation is enforced as if it were a rule about
  types: two `Map`s whose value types merely relate are refused as invariant
  before any question of layout arises. Separating the two is the larger
  change, and the measurement above is what shows whether it is worth it.
- Inference and assignability ported the same way, against `inference.go` and
  `relater.go`, where the measurement points at them.

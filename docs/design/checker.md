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
  port's message type is read from both ends, and `ferrits:parallel` lifts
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

## Measured by what programs are refused for

`just refusals <entry>...` (`cargo gate refusals`,
`crates/gate/src/refusals.rs`) checks every program named and counts what
each is refused for by the line of this compiler that refused it. A message
is no unit to count in: `expected A, found B` is one rule however many types
it is said about, and two programs never write the same types. The line that
raised it is the rule. `infer::Error::origin` carries it,
`FERRITS_TRACK_DIAGNOSTICS` prints it under each error the way `rustc`'s
`-Z track-diagnostics` does, and the report ranks the rules by how many
programs each is in the way of. That order is the order of the work: a rule
in the way of three programs wants a mechanism, and a rule that refuses one
line of one program is the tail, which is where a week goes when the lines
are read one program at a time.

Each program is checked by the built compiler in a process of its own, with
its address space bounded and nothing installed into it
(`FERRITS_NO_INSTALL`), so a program the compiler dies on or allocates
without end on is a row of the report. Both happen: the first run found an
alias that holds itself through an intersection, itty-router's
`IttyRouterType`, read as its own body once per member per level until the
memory ran out. It is a reference to a layout reserved where the alias is
met again now, and `tests/conformance/alias_holds_itself.ts` holds it.

Every stage says everything it refuses. The builder used to stop at its
first refusal, so what the build stage would refuse came out one build at a
time, behind whatever infer refused first. It writes a refused statement or
body down now and goes on to the next: bodies are independent of each other,
and a statement that was refused leaves only the builder's own depth to put
back. A declaration is the exception, because what it would have bound is
bound to nothing and every later statement in its list would be refused for
reading a name that is not there; its refusal ends the list it is in, and
the statement holding that list is one the walk steps over.
`crates/ferrits/tests/every_refusal.rs` pins seven refusals out of one run.

What is counted is what the compiler says first. A program whose
declarations are refused is not read past them, a body typed over a refused
declaration reporting on the recovery as often as on the program; `--through`
reads on, which is the count to watch once a program's declarations are
nearly clean. The difference is the size of the mistake it avoids: nine of
Effect's ten programs are eleven lines of one rule at one construct, the
list of error classes in `SqlError.ts`, and six thousand lines of a hundred
rules read through.

The first run, 2026-10-11, over upm, a Hono application, clap-ts's `todo`,
std-env, Effect's ten programs and an itty-router example: one program of
fifteen compiles. Read through, `expected A, found B` in `infer/check.rs`
is the first rule for upm, Hono and clap-ts alike. Read by what was found
and what was expected, most of its lines are a type infer worked out for
itself and `tsc` works out differently: a `T | undefined` that `tsc` had
narrowed to `T`, a `string` where a literal union was inferred, a promise of
a promise. Those are the rows the replacement order under
[The check stage](#the-check-stage) removes a class at a time, and none of
them is a representation this compiler lacks. A check of the Hono
application takes 34 seconds and one of an Effect program 84 seconds and
nine gigabytes, which are findings of their own.

What the first rows turned out to be, a day later. upm's two were one
signature read before a `const` it names had a type: the reading stood the
name at a guess and reported on the guess, and a signature read again later
takes back what its first reading said. clap-ts's nineteen were all in
declaration files it never reaches, `bun-types` and `undici-types` under a
`types` entry. An `import` inside a declaration file was reported where
every other declaration there is held until a program asks for it. An error
in a declaration file is held against the declaration it is written in now,
found from where it is written, so no walk has to remember to say.
upm's declarations are clean and its count is its bodies', 62 lines.
clap-ts's `todo` checks and builds, and nine of twenty-eight invocations
then stop on a checked read: `runCommand<T>` is built once at the widest
`T`, and the handler it calls was compiled against the layout of one
command's arguments. That wants a view of the context it is handed, and is
the next row.

That row took an entry in a table and not a view. A view read where a
layout is wanted crossed as an `unknown` and was read back by a search, as
the program ran, over the types the program boxes for one holding the
fields. The search had no arm for the value it was handed most: a literal
written at a layout that became a view is built at that layout, and a
witness's receiver is boxed where a value is turned into one, which a
layout that became a view after the program was typed never is. Boxing it
was the first fix and the wrong one. Every walk over an `unknown` then
carries it, `JSON.stringify` of a caught error among them, and a program
that had compiled was refused for a stream it never writes. What stands
behind a view is known to its table while compiling, so the table carries
an entry a layout, `PropertyAccess::Layout`: the layout itself is handed
over as it is, the view's own layout is read a field at a time, and nothing
is boxed. A record and an array that reached the `unknown` from a typed
value are read back through the container's own word for its slots, where
they stopped the program. `todo`'s twenty-eight invocations answer as bun's
do, which makes it the first program of the corpus to go from refused to
correct, and `tests/conformance/handler_reads_wide_context.ts` holds the
shape. Writing that fixture found a rule of its own: a conditional type
distributes over `boolean` as `true | false`.

The itty-router entry was not a program. `examples/cors-types.ts` imports a
name the library stopped exporting and `tsc` refuses it nineteen times; the
one example `tsc` takes clean is `custom-router-props.ts`, and it stops on
one declaration, a class with an index signature.

Three rules after it were each a rule that existed and stopped one case
short. A primitive joined to an object type was already the primitive,
which is how a brand is written; a value the runtime lays out is the same,
no program being able to hang a property on one here, and `Response &
TypedResponse<T>` is seven of Hono's fourteen lines. `typeof` of a name
nothing binds is `"undefined"` in JavaScript and was a refusal for the name
not being there, which is the one thing the test is written to find out.
`globalThis.process || { env }` was folded to the constant its left decides
where the left is the answer and is a module. std-env is down to one line,
a spread of an `any` into a literal built at a declared layout, and Hono to
seven: two aliases that hold themselves through an index signature, a
`this` parameter on a function a class holds in a field, and an `infer`
inside an object pattern. Read through, Hono is 371 lines behind those
seven, 154 of them `expected A, found B`.

std-env's last line was a spread of an `any` into a literal whose position
declares a layout. `tsc` types such a literal `any` and takes it as the
position's type; here it is built at that layout, each property the layout
names asked of the value as the program runs
(`Builder::dynamic_spread`, `ts_spread_source`), and a record carrying a
property the layout has no slot for stops the program, which
[the contract](contract.md) names. std-env compiled then, and answered
wrongly in one flag of thirty: `isLinux`. A program that compiles has only
begun to be measured, and what it found was in the emitter and older than
any of this. A call is typed by the local its answer lands in, and
`export const isLinux = /^linux/i.test(platform)` lands in a module
binding, so the call was written `call void` and the binding kept its zero.
Only a pattern's matcher showed it, every other call being inlined or a
runtime helper whose signature the table has. The emitter types such a call
by the place it is stored into now, and
`tests/conformance/call_into_binding.ts` holds a binding, a static and a
field to it. std-env's exports answer as node's do under ten environments,
which is the second program of the corpus to run correctly; three of the
seven counted compile.

upm's largest rule after that was `x as T` between overlapping types, ten
lines. Each was a pattern the assertion had no arm for: an array of
optionals as an array, an array of a union as an array of one member, an
optional record of `unknown`s as an optional record of strings, a promise
of an optional as a promise. The assertion had eight arms, each written
for one pattern, and the checker and the builder each kept their own list.
It is one rule now, `TypeRelation::asserted`, which answers a reading: what an assignment
does, an absence tested away or kept, the member a tag names, the members
the asserted type takes each read from where it is, each element of an
array or value of a record, what a promise settles with. The checker asks
whether there is one and the builder asks again and makes it
(`build/assert.rs`). A container whose slots hold the same word under both
types stays the container it was and each slot is tested in place, so a
`push` through either name reaches the other as it does in node; one whose
slots hold something else, a tagged word read as a string, is read into a
new one. A number array asserted from an array of optionals keeps its
slots, which are doubles, so the assertion demotes the program's number
elements with it. A promise has nothing to test until it settles, so the
pair is a value view and the test is made where it is awaited, without the
box an `unknown` crossing costs. [The contract](contract.md) names what
differs from node: the test is where the assertion is written.

A class read as one under it is a reading of the same rule, the one
`instanceof` tests, and the adapter a function value crosses a signature on
asks the rule too. It used to convert each argument as an assignment
would, which is unchecked in the one direction `tsc` allows and an
assignment does not: a method's parameter is bivariant, so a handler for a
subclass was handed its base and read a field past the end of it.

Three lines of the ten were not assertions. A `DecompressionStream`
asserted to the pair of its two halves is a value the runtime lays out
where a layout is wanted, and nothing took one: `{ length: number }`
refused a string and an array. Such a value has the members the table
declares for it and no offsets, so the layout is a view over it, as it is
over a class; `length` is read by the one function a member read uses.
`pipeThrough` takes any pair of a readable and a writable, which is all
the Streams Standard asks. The fixture for it found that a `Response` over
a stream still being filled refused its body with a `TypeError`; the read
waits for the stream to end now, as it does for a body off the network.
The two left stand for something else: `RootManifest as Manifest` and a
manifest read as `Record<string, unknown>` both ask an object for
properties its type does not declare, which a layout read out of a
document has dropped. upm writes `package.json` back from such an object,
so that is the next thing to build and not a refusal to take away.

`get` and `set` in an object literal were typed as methods, so a literal
with a getter was refused for holding a function where its type holds a
value. Such a literal is two layouts now. The one the program sees has the
property; the one the value is built at has the functions behind it, under
names no property can have, and the first is a view over the second
(`Infer::accessor_literal`, `Analysis::accessor_layouts`). A read is the
view's entry, which calls the getter with the object, and a write its
setter or the `TypeError` a module's strict mode raises for a getter
alone. `JSON.stringify` calls the getter, `Object.keys` names the property
once, and `console.log` writes `[Getter]`, `[Setter]` or `[Getter/Setter]`
as node does. `Object.values` and `Object.entries` of one are refused by
name. `tests/conformance/object_literal_accessors.ts`.

upm's getter then stopped one line lower, on `whole ??= read() ??
raise(); return whole`, where `tsc` leaves `whole` what the right side
answers. That was the port and not a rule to add. The flow binder took a
logical assignment for a logical parent, so the `??` on its right was bound
as a continuation of the assignment's test and one of its paths went round
the store; typescript-go's `IsLogicalExpression` is `||`, `&&` and `??`
and nothing else. `tests/conformance/nullish_assign_narrows.ts`.

Hono stopped on seven declarations, and six of them were types that hold
themselves. An alias that is itself the container, `type Tree = { [k:
string]: string | Tree }`, reserves a sum for what it holds as a union
alias already reserved one for itself (`recursive_container_alias`). That
let the library's `JSONParsed<T>` be read, a conditional type applied to
such a type. It comes to a record of itself applied to what the record
holds. A generic alias met again under the same arguments, inside
something its answer holds, is the tagged type that answer will be,
reserved and filled when the reading that began it ends
(`instances_held`). `tsc` reports TS2589 for the same application where it
is forced. A conditional type's test is a question about types. There an
array of numbers is a `readonly unknown[]`, `object` is one member and not
the shapes that hold one, and a `bigint` is no `object`. An object type as
a pattern is matched a member at a time, which is what
`T extends { toJSON(): infer J }` asks.
Recursive sums other than the JSON document still have no
`JSON.stringify` writer and no checked read out of an `unknown`, both
refused by name.

The seventh was a function declared with a `this` parameter and held in a
class field, the reg-exp router's `match`. Four rules stood behind the one
refusal. A function declaration with a `this` parameter is a function
whose entry takes a receiver (`FnSig::receiver`), as a function expression
written with one already was, and a function type that declares one is a
slot that passes it. `typeof f<A, B>` is the declaration read under the
arguments written, off the declaration itself so that a member written
above the function can name it. A generic function named as a value is
the instantiation its position declares: `tsc` infers from the position's
parameters and result to the declaration's, and `generic_as_value` does
the same where it answered the widest instantiation before. And
`(this as any).buildAllMatchers()` reaches a member the receiver's type
does not declare. The program is closed, so the classes a value of that
type can be are all in hand: the one that has the member is found while
compiling, and the assertion is the downcast to it, checked as every
downcast is. A view read as the class behind it is that downcast too,
`router as RegExpRouter<T>` over a `Router<T>`. Two classes with the
member, or one instantiated after the call was read, is refused by name.

The check stage still read such an alias wrongly where an array held it.
`type Nest = (number | Nest)[]` was resolved while `Nest` itself was
resolving, so the name inside it came to the error type and a `for...of`
over one bound an `any` nothing narrowed: `sum(item)` was refused for
passing `number | Nest` where a `Nest` was wanted. `tsc` does not read the
element then. An array, a tuple or a reference to a generic class or
interface written as the whole of an alias, or anywhere in one where its
arguments may resolve an alias, is a deferred reference. It keeps its
node, and its arguments are read from the node the first time something
asks, through the mapper where the reference is an instantiation
(`createDeferredTypeReference`, `getTypeArguments`). `ObjectKind::Reference`
holds the node and the mapper, and its arguments are absent until
`type_arguments` reads them, so every reader either goes through it or
says what it does with a reference nothing has read yet. Arguments that
need themselves are the error type, and are reported as TS4109 and TS4110
where something asks for them.
`isTypeParameterPossiblyReferenced` had to become the whole rule for it:
an alias in a generic function's body is instantiated over the function's
type parameters whether or not it names one, since what it names may.

`tests/conformance/recursive_array_alias.ts`. On `tsc`'s own baselines the
cases that agree throughout went from 4132 to 4150 of 5869 and the types
from 314,668 to 314,862 of 324,952; thirty-three cases lost lines that
disagreed and none gained one. Two shapes the check stage types now are
still refused by infer, which has no layout for them: a tuple alias that
names itself, and two aliases that name each other where one does not also
name itself.

A store through a key that names several properties, `entry[field] = map`
with `field` one of two names, took one type across the set. It takes the
one of their types every other accepts now, `tsc`'s intersection among
types that are held, and each branch converts it to its own property.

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

A property read by a binding pattern is a reference too.
`cli.command ??= "install"` above `const { command } = cli` leaves a
`string`, because `tsc` reads the binding as `cli["command"]` at the
pattern (`getFlowTypeOfDestructuring`). It builds a synthetic element
access for that. Here the binding property's own node is the reference and
the declaration's initializer is its object, and infer asks for the
member's type through it where it binds the name. On `tsc`'s baselines
that is 4151 cases clean of 5869 and 314,878 types of 324,952, sixteen
more types and none fewer. `tests/conformance/destructure_narrowed_property.ts`.

**Where `tsc`'s narrowing is wrong, the value is read.** `tsc` assumes a call
does not write the caller's locals, so `let s: T | undefined = undefined;
run(() => { s = new T() }); const early: T | undefined = s` types `s`, and
then `early`, as `undefined`, and the branch on `early === undefined` that
reads `early.n` as `never`. Node runs that branch. A checked type is a fact
about which operations are allowed and not about which value is there, so a
read narrowed to `undefined` or `null`, where the position does not itself
want one and the declared type fits it, keeps the binding's declared type and
loads it. Where only the narrowed type fits, as in `if (data === undefined)
make(data)` with a parameter wider than `make` takes, the narrowing stands,
since it is what the program compiles by. A binding a closure
assigns does the same for any type with one value. A `never` stays one, since
it may go anywhere, and a member read or called off a binding narrowed to it
reads the binding at its declared type. A method read off a value only ever
`undefined` is node's `TypeError` at the read rather than a refusal. `tests/conformance/closure_assigned_narrowing.ts`; it was a compiled
checker starting a second parse session because the first one's handle read
as the constant `undefined`.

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
for types only: `crates/ferrits/src/api/` still says how each member lowers,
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

Step 5 has begun with the type syntax infer evaluated for itself. Measured
first: infer's `resolve` against the check stage's type of the same node,
lowered, agreed on 97% of 150,000 type nodes in the fixtures and upm, and the
disagreement was concentrated by construct. Template literal types agreed
everywhere and conditional types wherever infer's bindings reached the check
stage, so both are read there now (`Infer::checked_type_node`) and infer's
evaluators for them are deleted. Indexed access and `typeof` agreed least,
47% and 49%, and both for one reason: the compiler's own surfaces
(`crates/ferrits/src/api/`) have no declarations the check stage can read, so
a type derived from one, `Parameters<typeof raw.createRenderPipeline>[1]`, is
`unknown` there. Declaring the table to the check stage comes before infer's
evaluator for those can go.

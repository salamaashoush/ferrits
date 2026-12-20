# The type system

TypeScript's types are erased and unsound by design, and this compiler lays
memory out according to them anyway. What makes that safe is that it accepts a
subset: every type it accepts has one representation, every value it holds has
a type the builder can hold, and a type it cannot lay out is a compile error
naming it rather than a box with a tag. This document is what that subset is
today, how the pieces are represented, and the measurements against five real
libraries (clap-ts, Hono, zod, itty-router, Effect) that decided most of it.
Generics have their own document ([generics.md](generics.md)); classes theirs
([classes.md](classes.md)).

The one rule under all of it is the one `README.md` calls the second wall:
structural typing has no canonical layout. `{ x: number, y: number }` and
`{ y: number, x: number }` are one type to `tsc`, so a field offset is not
well defined without the whole program in hand. This compiler has the whole
program, so it interns every object shape once and gives each field an offset;
what it cannot do is let two shapes that merely overlap share one slot.

## Layouts, and what relates two of them

A class is a nominal layout and an object literal or interface is a
structural one, and both are a `Shape` interned once per program with its
fields in alphabetical order, so `{x, y}` and `{y, x}` share one set of
offsets. The interning key carries everything that changes the bytes or their
meaning: the field names and types, whether the object has a prototype
(`null_proto`, so a `SELECT`'s row and a literal with the same fields are two
layouts), and for a statement's row which reader each field takes.

Two layouts are related where one begins with the other, which is what a
subclass and its base already are: the shared fields are at the shared offsets
and a pointer to the longer is a pointer to the shorter. Layout order being
alphabetical, `{ finish, stderr, stdout, styles }` does not begin with
`{ stderr, stdout }`, so a function declared over the smaller shape cannot
take the larger by the prefix rule. What happens instead is that the callee is
specialised on the layout it was handed, which is the answer a whole-program
compiler has where a per-call one has to copy; a copy is the answer that
loses identity, and a layout that begins with another is one of it. The
pointer is reused only where the two are the same thing at run time and never
where they are merely assignable: a slot declared `Record<string, ArgDef>`
once held a run of fields, and `ts_map_drop` freed something that was never a
map.

A pointer reused that way is released through the slot's type, which is the
narrower one. So the relation records every pair it licenses by the prefix
rule, and the emitter reads the record twice. A layout on either side writes
its number into the header's `kind` word at allocation, where a union member
already keeps one. The narrower layout's release reads it back and runs the
wider one's. [contract.md](contract.md) carries what that closed.

The walks that list a value's properties read the same number. The wider
value's properties past the prefix are still its own, and node prints them,
writes them as JSON, enumerates them and copies them into a record, so
`each_widened` switches on the header over the layouts the record says may be
in the slot and walks the one the value was made at. Two copies cannot be
made that way and are refused by name: a spread, rest or `Object.assign`
whose copy is laid out while compiling has no place for the wider value's
other properties, and `Object.values` or a record typed by the narrower
layout's fields cannot hold one of another type.
`tests/conformance/widened_layout_walks.ts` has the walks,
`tests/types/x_spread_widened.ts` and `x_values_widened.ts` the two refusals.

A spread into a literal whose position declares the property takes the
declared type for it, as a property written out does, and asks the relation
whether the source's value goes there. That question is what records the
pair: without it `{ ...(c ? { inner: { f } } : {}) }` put a value of the
literal's own layout in a slot of the declared one that was never told it
might hold one, and released it at the wrong size.
`tests/conformance/spread_declared_field.ts` holds it, with a number made in
the spread's own argument, which representation selection now walks.

A layout may carry a brand. `new (_: never): T` is a construct signature
nothing can invoke, no value of `never` existing, and TypeScript uses the
form to make a structural type nominal: a plain object is refused where one
is wanted, `provides no match for the signature`, and `as` is the one way to
make one. Here the `T` such a signature answers is `Shape::brands`, part of
the interning key the way `iface` and `null_proto` are, so a branded layout
and the plain one with the same fields are two layouts holding the same
bytes. The relation reads it in the prefix rule, a layout without the brand
refused where one with it is wanted and a branded one going where its fields
go; a literal written against a branded hint takes the plain layout in the
branded one's order, so `{ ... } as T` is the rebranding `tsc` takes and the
assignment is the refusal it makes; and a class extending a branded value is
made of what the brand answers, `constructed_base` writing the signature back
out with its one parameter of `never`. The value pays nothing: the signature
has no entry, so at run time the value is its fields.

Assignability is decided coinductively, so a layout that holds itself has an
answer, and a two-alias cycle (`type A = { next: B | null }`, `type B = { back:
A | null }`) reserves layouts for both. A union of layouts is a layout too, so
an alias that is one reserves the discriminated union before its members are
known and an arm that names the alias back finds the reservation. `Tree =
Leaf | Wrap` where `Wrap<A extends Tree = Tree>` needs that, the arm reaching
the alias through its own default; the reservation is a second pass, after the
cell below, because an occurrence cannot stand for both at once. A type that resolves into itself with
no layout between the two occurrences (`type Loop = Loop[]`, `type Nested =
string | Nested[]`) is refused; `tsc` accepts those because a `Type` there is a
graph node it never lays out, and here the question is how many bytes and
which tag. The detection is a cycle detector rather than a rewrite counter,
which is what stopped `JSONPrimitive` being blamed for a recursion in the
`JSONArray` beside it.

`this` in a type position is the layout being declared, in an interface as
well as in a class, and monomorphic in both: an interface another one extends
answers itself, so `readonly self: this | null` on a base is the base and
never the extender. Refusing a program TypeScript accepts and never answering
a wrong one is the trade the contract asks for.

A qualified type name is as deep as the declaration wrote it. `A.B.C` where
`A` is a namespace import is the name `B.C` in the file `A` stands for, which
is the one-level case with the depth left to the declaration; a namespace
holding a namespace inside one file was already flattened whole.

An `extends` clause takes a witness as well as a layout. An interface every
member of which is methods is the first, and it is still a set of members a
derived interface inherits, which reading only the layout made `interface
Some<A> extends Pipeable` refuse for a base that was not an interface.

Where the base is neither and the interface has nothing of its own, the
interface is a name for that base. `interface JsonArray extends
ReadonlyArray<Json> {}` is how a library gives a name to an array or a record
it means to be one type: no member for a layout to hold means nothing to
reconcile, and the answer is what the base resolved to. Two bases stays the
refusal it was, a record and an array having no one representation between
them.

A generic interface is laid out once per set of arguments and the answer is
kept, so one built before its bases have their members would keep a layout
missing every inherited one. `declare_consts` reads an annotation ahead of
everything and undoes the instantiations it made for exactly that reason; the
walk builds them again where the bases are filled. Only those, an
instantiation whose bases were filled being the same layout whenever it is
made.

Named types recover their lexical namespace from the semantic AST, cached per
source node, so lazy generic resolution and renamed imports keep their original
scope. Bare type names search outward, after type parameters; qualified names
resolve their namespace head first, including empty namespaces that shadow outer
ones. Types, classes, and nested namespace identities use one declaration walk.
Heritage uses this resolver too; inheritance ordering and cycle checks use the
resolved shape identity for bare and qualified names alike.

A structural type every member of which is a method is satisfied by any value
that has those methods: the value travels as a witness carrying the pointer
and the table of those methods bound to it, which is what `process.stdout`
reaching an `OutputSink` is, and `sink === process.stdout` still answers true
through it. A structural type with a data member in it is refused for a value
of another layout, there being no offset in the value to read it from. And
`{ write(c: string): void }` and `{ write: (c: string) => void }` are one type
in TypeScript and two here: the first is a set of methods a value satisfies,
the second a record of function-typed properties a program spreads, indexes
and writes out, and the interning key carries the difference.

Callable values can satisfy method interfaces through their declared function
properties. The witness loads the current property on every call, so later
replacement remains visible. Its table carries a canonical-identity operation
alongside the receiver release, preserving equality across function adapters.
Data-property views and dynamically optional function-property views still need
separate support; this does not turn those interfaces into concrete layouts.

A view is printed, written as JSON and listed by `Object.keys` and `for...in`
as the value it holds, with every property that value has: node has no view,
only the object. Each of the three is an entry the view's tables carry beside
the member rows, built the way a dynamic property's is, so a table made after
the walk was asked for still gets one, and the entry is the held type's own
walk. `tests/conformance/view_walks.ts`.

Optional payload conversion uses one nullish split for tagged values, callable
adapters, and interface views. It preserves null and undefined separately and
converts only the present payload. Unknown-to-optional casts keep their checked
tag test before unboxing. Optional numbers retain the specific null/undefined
NaN sentinel, and canonical identity operations preserve both absent pointers.
`t_optional_payload_conversion.ts` covers these conversions and identities.

Witness entries are MIR bodies built with the function adapter's argument and
return conversions. Fixed/rest repacking, omitted optional parameters, boxed
results, nested callable conversions, and discarded owned results therefore use
one lowering. Virtual calls use the normal class dispatch lookup. Reachability
roots the table entries and follows their calls instead of retaining every method
on a witnessed class. `t_interface_signature_adapters.ts` checks these boundaries,
including exception propagation, against Node with ASAN and reference counting.

An index signature beside named properties is refused: a type is either a
layout or a record, and one with both has no single representation. A record,
`Record<string, T>`, is the runtime's hash table under a second type, indexed,
enumerated, deleted from, spread, printed and written as JSON the way an
object is. It is not a `Map`: `Object.entries` over one answers its pairs
where over a map it answers nothing, and a record whose keys include `get`
would have answered the method. A record whose keys are known per key, the
mapped type over a record of definitions that wants a precise type for the
reader and a table for the code that walks it, answers the union a record
read answers rather than the per-key type; nothing is wrong at run time, what
is missing is the precision.

`Record<K, V>` whose `K` is a union of string or number literals is not a
record at all but the object `tsc` expands it to, one field per key, so a
read under one of those keys answers `V` and not `V | undefined`, and a
literal missing a key is refused as it is for any other object. A key that
is a variable of that union reads and writes through a switch over the
names, `+=`, `++` and `??=` included, each arm the field it names, and a key
outside the union is unreachable because the checker refused the program
that could reach it. `tests/types/record_literal_keys.ts` holds reads,
writes, enumeration and the numeric keys against node.

A value enumerates in the order its properties were defined, and for most
layouts that is decided while compiling: every value is made whole by a
literal, the literal's order is the value's, and the walks that enumerate
are straight-line code over it. Four things make the order the run's. A
property that may be absent is written after the literal and goes to the end;
`delete` takes one out and it goes to the end when it comes back; a spread's
source may or may not have a property a later entry writes, which decides
where that entry lands; and an object read out of a record or a JSON document
has the document's order. A layout any of those reaches is `ordered`: its
values carry the order as a list after the presence words, a byte a property
naming its field, which the literal writes as constants where it can, a store
appends to the first time it makes a property present, and a presence word
stored whole prunes. `infer/keylog.rs` decides which layouts, from the syntax
and the types checking recorded, and a copy of an ordered layout's value is
ordered too, as is every layout with the same fields, a value moving between
two of those as one pointer; without that, a value made at the unordered one
and read through the other enumerated in declaration order
(`tests/conformance/twin_layout_order.ts`). The walks read the list a word at a time into locals and shift
it down a byte a turn, so an entry is the low byte of the first and a
property is a switch arm; `console.table` hands each cell to the runtime by
name for the same reason, the columns being the names in the order the rows
first give them. What it costs is a word per four properties on the layouts
that need it and a loop where the others have straight-line code.
`tests/conformance/defined_property_order.ts` holds each of the four against
node.

An object read out of a document may hold properties its type does not
declare, and node keeps them: a program that reads a file as an interface,
changes a member and writes the file back writes back everything. A layout
the program reads an `unknown`, a record or a document at is therefore `open`,
with one pointer after its list, `shape_rest_slot`. It is null for a value a
literal made, which then behaves as any `ordered` value does, and a layout
nothing reads has no such slot at all, so a program of literals compiles to
the bytes it did before. A value that came in with more than its type holds a
record there: every name it has in the order it has them, an undeclared one
with its value and a declared one with nothing, there to say where it stands.
One record is both the other properties and the order, which is what lets a
list of field indices stay a byte a property. `infer/keylog.rs` decides which
layouts, from what the checker recorded reading (`order_reads`), from a value
of no declared properties spread into a declared layout, and from an
assertion of one layout to another, and a copy of an open layout is open, as
a twin is and as a narrower layout a wider open one may sit in. A layout the
runtime builds in C keeps none, having no room for the pointer.

Everything that lists a value's properties goes through `each_key_order`,
whose visit is an `Entry`: properties the layout declares, or one the value
has past them with its name and its value as the `unknown` it is. A caller
therefore cannot walk an open layout without saying what it does with the
second kind, which is what stopped the properties being dropped by whichever
walk forgot them: `JSON.stringify` and its replacer, `Object.keys`, `values`
and `entries`, `for...in`, `console.log` and `console.table`, a copy into a
record, `in` and `Object.hasOwn`, and a deep comparison. The record is a
counted field in `emit.rs::layout_fields`, so release, the collector's trace,
`structuredClone` and a port's copy reach it as they reach any field. A store
that makes a declared property present appends its name to the record, and a
`delete` takes it out, in `mark_present` and `forget_absent` beside the list.
Those two, and every read of a value's presence words or its record, are at
the offsets of the layout the value was made at and not of the slot it is
read through, a wider layout keeping them elsewhere; `rest_of` and
`each_widened` are how the builder asks and a switch on the header is how the
emitter does. A copy, by a spread, a rest pattern or `Object.assign`, takes
its fields as it always did and then, where anything it was made from kept a
record, makes its own by walking what it was made from in order
(`build/open.rs`). The three walks written from a layout's declared names
alone, `querystring.stringify`, a postgres object fragment and
`getPackedSettings`, refuse an open layout by name.

`doc as Manifest`, a layout asserted to one it does not go into, is the same
object read through a view of the asserted type, which is node's answer: a
write through either name reaches the other. `tsc` takes the assertion where
the asserted type goes into the value's, and the value's layout becomes open,
a member only the asserted type names being one the object may hold past its
own. Such a member read at its declared type is checked there, read where an
`unknown` is wanted it is what the object holds, and written it goes into the
record. `Record<string, unknown> & { pnpm?: ... }` is the other spelling a
program uses to ask an object what else it holds, and is a layout with an
index signature over it, which was already a view.
`tests/conformance/document_keeps_undeclared.ts`,
`record_into_declared_layout.ts` and `layout_asserted_to_layout.ts` hold the
three halves against node, and `tests/leaks/document_rest.ts` the counting.

## Unions, sums and the tag in the pointer

Five kinds of union exist: `T | null`, `T | undefined`, unions of string
literals, sets of whole-number literals, and discriminated unions of object
layouts tagged by one literal field. A class is one of those layouts: what the
tag needs is a field list and a literal in it, which a class has, so `type
Node = Leaf | Pair` over two classes is the same pointer with the same word in
front of it that two shapes would be. `Analysis::layout_id` is the one
numbering both halves read, a shape being its own index and a class taking one
past every shape, because the builder writes the constant a tag is compared
against and the collector writes the table that number indexes, in two
different passes. One discriminated union goes into another told apart by the
same field where each member goes into the one its literal names, as itself
or by the prefix rule: `{ kind: "num"; value: 1 | 2 }` into `{ kind: "num";
value: number }` is the same object, so the wider union's switch takes the
narrower layout's number as an arm of the member it widened into, which
`Analysis::union_arms` reads out of `widened`. A member whose field changes
representation, `v: undefined` into `v: unknown`, would have to be copied to
go in, and node hands over the same object, so that one is refused by name.
Anything else that is a union of types
with no layout in common is a **sum**, `Ty::Sum`: a word whose low three bits
carry which member is inside, over a pointer or an inline value. `typeof x ===
"string"` on one fuses to a compare against the tag, which took 45,000 lines
of union-heavy TypeScript from 780 ms to 540 and removed a string build and a
call from every test. A `string | number` assigned to a `string | number |
boolean` moves nothing, the tags being renumbered rather than the value
walked. A set of numeric literals, `100 | 101 | 102`, is held exactly as a
`number` is, and what the set buys is which values a program may write: `999`
there is the error `tsc` reports. Boolean literal types retain `true` or `false`
for checking while sharing the boolean representation. Both literals together,
or either beside `boolean`, normalize to `boolean` through the same rule used
when assembling and interning unions. A fractional numeric literal in a set is
refused where it is written, membership being an equality between doubles.

A sum is compared by what its slot holds, in the three places a comparison
happens and no fourth: `===`, a collection's key, and a scan by `includes` or
`indexOf`. Two of the five slot kinds allocate per widening, so `const a:
unknown = 5` and `const b: unknown = 5` are two cells, and a comparison of the
words would ask where each value had been put. `ts_sum_eq` reads the slot,
taking each side's own `ty::sum_kinds` table so two differently typed sums
still compare by member. A member that is a literal type is tagged like any
other member: `type P = readonly [string, number] | "x"` used to store the
`"x"` bare, and an untagged pointer reads back as tag zero, which is the tag
for what is not there.

`true` and `false` are types, so `a && b` contributes the half of `a` that
decided it and `(!short && long) || plain` reads `string | undefined`. A
store narrows, an `if` joins what its branches proved, `continue` ends a
branch, `??`, `&&` and `?:` answer both operands, `a === "x" || a === "y"`
proves the union on the branch that took it, and a `switch` that names every
value its discriminant can take needs no `default`. What one class member
proved about `this` is not believed by the next, and an assignment clears
what it proved after its own right side is typed, so `while (c !== null) {
c = c.next }` does not report the null it had just ruled out.

Mutation also invalidates facts about paths beneath the changed value. Deleting
an optional field clears its earlier assignment narrowing, so the next read
uses the optional representation and preserves `undefined` when crossing into
`unknown`. `class_presence_static.ts` and `delete_narrowing.ts` check that boundary.

## `unknown` is six shapes and a box

`unknown` is not a dynamic tier. It is the closed set of shapes a value that
crossed a boundary can have: string, number, boolean, `null`, an array of
them, a record of them. That is what `JSON.parse` answers and what a
configuration file holds, it is held as the same tagged word a sum is, and it
is narrowed by `typeof`, `Array.isArray` or a comparison with `null`. The
container carries the word that says what its slots hold, so a `string[]`
crosses into an `unknown` for the cost of an `or` and keeps its identity; a
container that came from a typed value has its slots read only after that
word is asked, in the three places a payload is walked (narrowing, the
printer, `JSON.stringify`). An array of objects the compiler laid out says
it by another word, `TSI_ANY_DESC`, beside the id a described box of that
element carries. Those are a layout's, a class's and a discriminated union's.
The operations already held the id for a caught exception, so a slot is read
as a box of that id built around the object itself. `JSON.stringify`, the
copy and a read back at the array's own type all go through it
(`tests/conformance/object_arrays_under_unknown.ts`). An array of objects the
runtime lays out, a `Date[]` or a `Uint8Array[]`, has the runtime's
operations, which carry no id, and is still refused where it is widened.

A record of one value type is a `Record<string, unknown>` where one is
declared, as the same table: `Record<string, number>` handed to a function
that logs whatever fields it is given. The table's operations say what its
slots hold, so a read through the wider name asks the table
(`ts_map_slot_unknown`), a listing of its values is read out as `unknown`s
(`ts_record_values_unknown`), a spread into another record boxes each value
(`ts_map_extend`), and a store hands the table a value it holds or stops
(`ts_map_set_str_unknown`, named in [contract.md](contract.md)). Only in a
program that holds a typed record under the wider name, or in an `unknown`
that is narrowed back to a record: `Analysis::records_widened` is what the
relation sets when it takes either, and without it every one of those is
the load, the listing and the store it was
(`tests/conformance/record_under_wider_name.ts`,
`tests/conformance/typed_record_read_as_unknown.ts`).

The seventh shape is the **described box**, `Ty::Described`: a pointer to a
type id and a payload, with a table from the id to that type's counting pair,
the word `typeof` answers and the class `instanceof` compares against. It is
what `catch (e)` hands a program and what `runError = error` puts an `Error`
into. A value in the box prints as the type it went in as. The printer is
emitted from types rather than discovered from values, so it switches on the
box's id over every type a program boxes that it has a walk for (a class,
layout, tuple, function or container of those) and writes the one it holds.
The ids are `Analysis::described_ids`: the checker's types, then every class
deriving from one, because a box made of a base-typed value carries its own
class's id. A class
then dispatches again on the object's own class, since what node prints is
the class the value is. The box's tag is per sum rather than the program's:
`unknown` numbers it 6 and the `object` beside it numbers the same box 3, and
`DescIs` carries the tag so `instanceof` compiles to one function per question
with the right one.

`JSON.stringify` of an `unknown` is the runtime's walk over an explicit stack,
which has no arm for a box: it hands one back to a writer the builder emits
once, a switch over every type the program boxes that `JSON.stringify`
writes, and the writer is the same code a value of that type is written by.
`tests/conformance/json_unknown_boxed.ts` has a box at the top and inside a
record and an array of `unknown`s.

An `ArrayBuffer`, a `SharedArrayBuffer`, a `DataView`, a `Blob` and a `File`
keep their state in internal slots, with no own enumerable property and no
`toJSON`, so `JSON.stringify` writes each as `{}`, which is node's answer; a
typed array writes its indices. `tests/conformance/json_buffers.ts`.

An `unknown` read at a layout, `u as { x: number }`, is built by one reader
per layout in `build/lit.rs`: a record's keys and a boxed class or wider
layout's fields are read into it one at a time, each narrowed into its field,
and the layout itself is handed back where that is what went in. `"k" in u`
asks the value: a record its keys, a described box whether the type it holds
declares `k`, and the narrowing it leaves keeps both, so the read after it has
a record or a box to read from. `u.k` there reads a box by the id it carries,
off whichever class or layout the program boxes declares `k`, as the `unknown`
`tsc` types it, and `undefined` off any other.

Changing a sum's tag is sufficient only when its source and destination slots
use the same storage. A function or BigInt held directly in a narrow union needs
a descriptor when widened to `unknown`. The conversion dispatches on the existing
tag and uses the ordinary member conversion to build that descriptor.
`object_same_value.ts` and `sum_unknown_identity.ts` verify equality and map keys
across this boundary. Comparisons of optional values register the descriptors
their generated `unknown` conversions require during type inference.

`object` is the cell `unknown` is with its four primitive members removed:
arrays, records and the box and nothing else. It is not a new `Ty`, because
those members are tags in the space `unknown` hands out, so `object` crossing
into `unknown` moves nothing. A recursive alias whose expansion holds the
shapes the cell tags settles on a cell of the same kind, each occurrence in
the cycle standing for the shape its own body has, which is how `type
JSONValue = string | number | boolean | null | JSONValue[] | { [k: string]:
JSONValue }` compiles. The answer is its own sum rather than `Ty::Unknown`,
because `unknown` is those six plus the box and answering it would compile
`const j: JSONValue = new Date()`, which `tsc` rejects.

`any` is `unknown`, which is the same set of values and affords less: every
operation on one has to be tested for first, so this only ever refuses a
program `tsc` accepts. It was refused at the annotation for a long time, on a
judgement about diagnostics rather than about soundness: a program that writes
`any` means to write `x.foo` with no narrowing and collects one error per use
instead of one where it said so.

The measurement decided the other way. A library's public surface writes `any`
where its own types cannot describe a value, a program builds only where the
whole reachable set is clean, and Effect's `pipe` is
`(a: unknown, ...args: Array<any>)`: one `any` in somebody else's function
refused every program that imported it. Forty-six sites, and the errors behind
them were not about `any` at all. A generic default of `= any` is a different
case again and is read as the constraint ([generics.md](generics.md)).

`+` is the one operation `tsc` allows on an `any` without a test first, so it
is built rather than refused: where a side is an `unknown` or a sum, both go in
as `unknown`s and `Builder::dynamic_add` decides at run time what the
specification decides. A string, or an object whose primitive is its string
form, on either side joins the two strings; two `bigint`s add; a `bigint`
beside anything else and a symbol are node's `TypeError`s; and the rest add as
numbers. The answer is an `unknown`, and `x += y` reads it back as `x`'s type,
checked. An object whose class says how it converts, `valueOf` or
`Symbol.toPrimitive`, stops there as a tagged value's conversion to a number
does. A `Generator<T>` is where most programs meet this: its return type
defaults to `any`, so `g.next().value` is a `T | any` (`tests/conformance/add_any.ts`).

`Function` and `PropertyKey` go with it, each answered rather than refused.
`PropertyKey` is `string`: a number key is its own decimal string wherever one
is a key at all, `o[1]` and `o["1"]` being one property in JavaScript, so the
number half is not lost but spelled. What it costs is that a `PropertyKey`
reads as a `string`, a narrower diagnostic rather than a wider layout.

### `Function` is every function

`Function` was the narrowest signature that admits a call through one,
`(...args: Array<unknown>) => unknown`, and a program handing it a typed
function was refused at the call. That is not what the name means. What is
dynamic about JavaScript here is `new Function("...")`, which compiles a string
at run time and is refused; the *type* is TypeScript's way of saying "some
function", and every function has to go into one or the surface is lost.

So it is a type of its own. `FnTy::any` marks it, any `Ty::Fn` is assignable to
it, and a call through one is checked against nothing. The flag sits outside
`FnTy`'s comparisons, where `rest` sits inside them, for the reason `overloads`
does: it decides what may be written *into* the type and never what a value of
it is, and a `Function` and the `(...unknown[]) => unknown` it is spelled as
have to intern as one or every layout they key splits in two. A hand-spelled
`(...args: unknown[]) => unknown` is therefore still not `Function` and still
matches exactly, which is `tsc`'s own rule: it refuses
`const f: (...args: unknown[]) => unknown = (a: number) => a` and takes the
same function written into a `Function`.

What makes it sound is that the value is **adapted rather than
reinterpreted**, and that turned out to be the general rule rather than this
type's own. A slot of this type holds one closure with one entry, taking the
arguments packed into an array and answering a tagged word. A body compiled
for `(a: number, b: number) => number` takes two doubles and answers one, so
handing its closure through unchanged would read the array pointer as a double
and the first multiply would be arithmetic on an address.

### An adapter is what a function value crosses a signature on

`Builder::convert` wraps it instead. `fn_adapter` writes one thunk per pair of
signatures, with the destination's ABI, converting each argument into the shape
the body was compiled for and converting what comes back. The same rule closes
three assignments the checker had always taken and the builder had always got
wrong. `const f: () => unknown = n` on an `n(): number` answered `null` for
the 42 the body returned. An overload set widened `(number) => string` and
`(string) => string` into one entry over a cell, while each body was compiled
for a raw word. And a callback written against `unknown` in a `(x: number)`
position read the double as a pointer.

The trigger is the ABI and not the type, which is what keeps a function the
same function. `ty::fn_abi_same` asks whether the two are one entry: the arity
and the rest have to agree, and every parameter and the return have to be the
same word, where two cells numbering their members differently are not one
word and a `number` and an `unknown` are not one width. Three things are
deliberately *not* a difference. A body may declare fewer parameters than the
slot passes, the extra ones staying in registers nobody reads, which is what a
JavaScript callback does and what `t.addEventListener("z", () => ...)` is. A
slot that reads nothing takes a body that answers something, which is every
callback written as an expression. And a parameter list differing in name
alone is the same word in the same place. Each of those wrapped a value in the
first draft, and each cost it the identity `removeEventListener` and
`unwatchFile` compare: a second closure over the first is not the first.

One thing the adapter cannot do node's way, and it is loud rather than silent.
An argument whose tag disagrees with the parameter's type stops the program, on
the same terms `x as T` on an `unknown` does and through the same
`ts_unknown_cast`: `tsc` checks neither, and reading a string as a double is a
wrong load rather than a wrong answer. A call that leaves a parameter off is
not that: one whose type admits `undefined` takes its absent form, one with a
default is filled in by the body, and the count the closure ABI now carries is
what tells it to ([optimisations.md](optimisations.md)). What is left is a
parameter that is neither, which `ts_fn_missing_arg` stops, node handing the
body `undefined` and letting it coerce where a body compiled for `string` has
no representation for one.

A reaction is one more slot a function value crosses. `then(show)` with `show`
taking an `unknown` was handed the value bare and read it as a tagged word, so
a number printed as `false`, and `catch(report)` stopped on an assertion over
the error it was passed as a class. The callback goes through the adapter like
any other value whose word differs from the slot's.

An assertion is adapted by the same rule. `x as T` that no arm recognised used
to hand the value on as it was under `T`'s node type, and whatever read it next
read a class's memory as a layout's. It converts now, and one with no
conversion is handed on as before. `x as unknown as T` over an object is that
object read at `T`, which makes `T` a view: the members the object has are read
off it and the ones it lacks are absent, which is what a probe for a member a
value may not have expects. `null as unknown as T` is a null of `T`, and an
optional pointer asserted to its own payload is the payload, the way `!` reads it. An `unknown` a program only ever boxed a class into, read at
an object type no class was ever assigned to, still stops through
`ts_unknown_cast`. An `unknown` read at a union told apart by a discriminant
has one reader a union, `ts.unknown.union.N`, a function for the reason a
layout's reader is one: a union may hold itself. The union, a narrower one and
each member are the value that went in. A record or an object of another type
names its member by the discriminant it carries and is built into that member
field by field (`tests/conformance/unknown_as_discriminated_union.ts`).

An object literal under `as` may write properties the asserted type has not
got, which is `tsc`'s comparability rather than its excess property check:
the literal is built at a layout of its own, each property still typed by the
asserted type's where it has one, and read at `T` by the prefix rule or as a
view. `tests/conformance/asserted_literal.ts`.

The two arms of a conditional that are object literals writing different
properties are one layout with every property either writes, a property only
one arm writes being optional, so `c ? { b } : {}` is `{ b?: number }` and a
spread of it hands `b` over where it was written. Arms writing one property at
two types stay the union of their layouts, that being a discriminant as often
as not. `tests/conformance/conditional_literal_arms.ts`.

A union that may also be `undefined`, `A | B | undefined` asserted to `B`,
narrows by the tag as the union without the `undefined` does, which is how an
overloaded constructor's implementation reads the options either overload
passed it. An `undefined` there fails the tag test and stops through the same
`ts_unknown_cast`, where node hands it on and fails at the first read of it.

Adapters now carry a non-owning pointer to the original function's identity,
kept alive by the captured closure. Equality and listener registration compare
that identity, including through multiple adapters. This adds one pointer to
the closure payload; it adds no allocation. Named function values and named
constructors use persistent closures, so reading them allocates nothing.
Tuple rests are read through tuple fields, and numeric array rests use the
array's inferred representation. An adapter repacks only the arguments after
the source's fixed parameters and excludes omitted optional arguments from an
array rest. Identical rest containers pass through without copying.

Named calls, closure calls, and constructors share `ArgumentPack`. It consumes
arguments in source order, reads tuple elements at the spread, and appends an
array spread before evaluating the next argument. Calls without array spreads
still build their rest container in one allocation. The closure argument count
counts spread elements, preserving the distinction between an omitted argument
and an explicitly supplied `undefined`.

### Constructor values

A construct signature uses the closure calling convention and records that it
requires `new`. Named classes provide persistent constructor objects with one
entry per class. The entry allocates an instance, converts arguments to the
constructor's representation, and calls its body with the original argument
count. Exceptions use the usual unwind cleanup. Reading a named constructor
allocates nothing and preserves identity.

`typeof C`, `InstanceType`, `ConstructorParameters`, and conditional constructor
patterns read this signature. Stored constructors, constructor parameters,
returned constructors, and constructor-valued properties can be invoked.
Constructor-only interfaces and object types resolve to the same signature.
Abstract constructors are distinguished from concrete ones.

Local class declarations and expressions create a constructor closure each
time they execute. Instances retain that closure in a private field, and
methods and initializers read its environment through the same capture binding
used by lambdas. Mutable captures share their existing cells. The environment's
back-reference to its constructor does not own it, avoiding a reference cycle.
Heritage expressions are evaluated once per class definition. Each
instance retains the resulting base constructors so inherited bodies read the
captures belonging to those evaluations, including through multiple levels.
Module-level classes keep their evaluated constructor in a module slot; a
directly named subclass inherits that value through the same environment path.
Factory returns are inferred before deferred heritage expressions are resolved
and inherited layouts are fixed. Generic function instantiations share that
return inference. A constructor return annotation keeps its public interface;
the separately tracked returned class supplies the physical base layout. Base
evaluation retains the original constructor through any signature adapter, and
member checking enforces the annotated interface. The public constructor arity
stays separate from the implementation's parameters; constructor entries use
the same argument adapter as function values to supply omitted slots and keep
the original argument count for defaults. Generic local classes and
factories whose concrete constructor cannot yet be traced remain unfinished.

Immutable module bindings keep constructor origins through aliases and
immediately invoked functions. Their initializers are typed in the declaring
module's type scope, even when a generic factory first needs them. A known
constructor keeps its entry through an `as any` assertion; a public constructor
annotation still determines the interface exposed by a derived class. The
initializer record retains that annotation so on-demand resolution can retry it
after its referenced interfaces are defined. Missing immutable value types are
also resolved from their initializers when heritage or return inference needs
them, after module declarations are bound. Both identifier and namespace-member
reads use this path. Constructor values and factory closures share its scope
restoration and recursion guard; caller-specific `this`, class, and narrowing
state do not leak into module initializers.
Immutable closure factories, including aliases and re-exports, retain the
concrete class found in their checked body. Named functions and lambdas share
that return-origin walk. It tracks returned functions as well as constructors,
so curried factories retain their final class through nested calls. The same
origin facts cover immutable aliases, calls, named bodies, and lambdas; runtime
factory calls still execute once per class definition. A factory annotated to return a base constructor can
therefore return a larger subclass without losing its fields or overrides;
`closure_constructor_factory` checks this along with captured parameters and
once-per-definition evaluation.

Inherited numeric fields share one representation across the hierarchy. The
representation fixpoint joins writes toward the roots and propagates the result
to descendants in two ordered sweeps, linear in the classes and inherited slots.
This includes writes through a base reference and fields initialized from a
factory's captures; subclasses cannot read a double slot as integer bits.

An immutable alias of a generic function retains the declaration used to
instantiate each call. Public alias annotations still check arguments and
results; the result is converted from the implementation's representation.
The call reads the alias and checks initialization before evaluating arguments,
so a static call target does not bypass a binding's temporal dead zone.

### Qualified type queries

Qualified `typeof` queries follow imported and nested module namespaces and use
the API table's declared signatures. A record result computed by a return rule
is interned through the same rule as a call, so `ReturnType<typeof os.cpus>[number]`
names the actual element layout. Rules that need call arguments, options or a
receiver cannot supply a standalone signature and are refused by name rather
than guessed from omitted options. Actual rest parameters are distinct from
permissive JavaScript call arity; `Math.pow` still reflects two fixed parameters.
`typeof_namespace_members.ts` and `type_queries.rs` cover these boundaries.

`typeof` over a generic function is the type its declaration spells, the way
`<T>(x: T) => T` written as a type is read, whether the function is declared
in the file or is a global a library exports, which is what a worklet's
`registerProcessor` is (`typeof_generic_function.ts`).

### Every alias is checked where it is declared

An alias is resolved where it is used, which is what lets one name a type
declared further down or in a file not yet read. It is also resolved once more
after the bodies are typed, whether or not anything names it, so `type T =
X["missing"]` with nothing after it is TS2339 here as under `tsc`: it had
compiled for as long as nothing wrote the alias down again, and the
pinned-IDL probes, which are nothing but such aliases, held no attribute to
anything (`e_unused_alias_checked.ts`). After the bodies, because `typeof` a
`const` in an alias needs the `const` typed. A generic alias has no answer
without arguments and is still read only where it is instantiated.

### `IArguments` is a type of its own

`arguments` is a `TsArray` of `unknown` here, built from the parameter locals
and cut to the count the call passed, so `length`, an index and a spread are
the array's own. `IArguments` is still not that array. `tsc` takes neither for
the other, an `unknown[]` having no `callee` and an `IArguments` no `map`, so
answering `Array<unknown>` would take both `const a: IArguments = [1, 2]` and
`const xs: unknown[] = arguments`, and the second is a *wider* diagnostic
rather than the narrower one `PropertyKey` costs. So it is a row in
`ty::BUILTINS` over the array layout, with `length` and the index arm beside
the array's and nothing else: the two operations a program has for one.

### `arguments` is the parameters and a count

What a call passed is two things the compiler already has. The parameters are
the ones the signature declares, sitting in locals the prologue bound. The
count is the word every closure entry now takes last
([optimisations.md](optimisations.md)), which is what a call site knows and a
callee cannot work out. So `arguments` is an array built from those locals on
entry, cut to that count, and `IArguments` is the type of it.

It is built only where the body's own source names the word, which is a
syntactic question asked once where the signature is collected. A body that
does not name it pays nothing; one that does pays one array and one branch per
parameter, on entry, and no object model at all. `Function.ts:111` is what
wanted it: `dual` returns a `function(a, b) { if (arguments.length >= 2) ... }`
and its callers write one argument or two.

Two things it is not. A call that passed more arguments than the signature
declares loses the extra values, the ABI having nowhere to put them; the count
still reports them, which is what `arguments.length >= 2` reads and is the half
`dual` needs. And an arrow has no `arguments` of its own: reading the enclosing
function's is a capture with no slot for it, `this` riding in one after the
captures because it is a value the lambda records where this is built on entry
by the body that owns it. An arrow that names it is refused where it is
written.

## A `String` object is a string with a flag

`new String(v)` is an object everywhere `typeof`, `===`, `instanceof` and
the printer look, and the string it wraps everywhere else. Hono builds every
escaped fragment that way, `string & { isEscaped: true; callbacks?: ... }`,
and hangs the two properties on it. A box would have cost every string
operation a test for one, so the object is a `TS_STR_VIEW` of the primitive
with `TS_STR_OBJECT` in the header's spare `pad_`. Every string operation
reads it unchanged; the five that must tell it apart ask the flag, and only in
a program a scan of its source finds `new String(` in
(`Analysis::string_objects`). `ts_str_eq` asks it once the lengths agree, so
`===` is identity for an object, and `==` takes `ts_str_loose_eq`, which
compares contents unless both sides are objects. A conversion, `toString`,
`String(o)`, a one-part template or a concatenation that would hand an operand
back whole, answers the primitive.

The properties live in one layout for the whole program, every field any
`string & L` declares, each optional, collected where the intersection is
lowered and fixed at the first read or write
(`Analysis::string_props`). A `String` object's record is found through a
thread-local table keyed by its header, made at the first write, released
with the string, and printed through the layout's own inspector after
`[String: '...']`. It keeps its insertion order as a layout written after its
literal does. A read off a primitive is `undefined`, and a write to one is
node's `TypeError`, `Cannot create property 'k' on string 'v'`. The check
stage is told the same thing: with `string_objects` set, the `typeof` facts
of a `string & L` with a non-empty `L` are a string's and an object's, where
`tsc` drops the object half as a tag (`tests/conformance/string_object.ts`).

## What a sound answer is

The three answers a checker can give for a construct it cannot lay out are a
stand-in type, a refusal, and a recovery type, and each answers a different
question. A stand-in `A` for a written type `T` has to pass two tests. Every writable
type assignable to `A` must be assignable to `T`, or a program `tsc` rejects
compiles against a layout the annotation does not license. And every writable
type `A` is assignable to must be one `T` is assignable to, or a value gets
into a slot too small for what the annotation admits. `never` fails the
second for every `T`, which is why `never` is never an answer. `unknown` for
`object` fails the first, `const x: object = 5` being the witness, which is
why `object` is the narrower cell above. The third condition is that the
builder can hold every value of `A` and emit every operation it affords. A
checker that reaches past the builder does not refuse a program, it miscompiles
one. Three hours of this area's history were paid for that, in a literal sum
member stored untagged, a lambda given its real minimum arity, and a record
index typed as present. The builder goes first, and running the
program against node is the test rather than `check`.

A construct with no such `A` is refused, and after a refusal the checker
answers `Ty::Error`, a recovery type assignable in both directions on which
every operation answers itself, which is what `tsc`'s own `errorType` is. It
used to be `Ty::Num`, and thirty-eight paths reporting one error then
manufacturing a second about a `number` nobody wrote were the bill. Sixty-three
more were left behind by that conversion and are gone now, which is worth 1,408
sites in Effect's bodies and takes the receivers reading `number` there from 220
to 29. Seven of the sixty-three were worth 881 of that between them, being the
`else { return Ty::Num }` and `=> return Ty::Num,` a sweep for the statement
form does not match: a generic call whose type arguments no argument settles
answered `number` and every read of the result asked about that.
`Ty::Error` is recursive: a lambda whose parameters nothing could type is a
function type of refusals and an `async` body answering one answers a promise
of one.

**Answering itself is a claim the operators have to honour**, and three did
not. A binary operator refused the pair, so one mistake reported twice and the
second message named a type nobody wrote; `??` took a refused left for one
that cannot be nullish and answered it, so `a ?? 0` over a refusal was the
refusal rather than the `0`; and an empty container settled on whatever its
writes agreed, a refusal included. The three compound: `tests/modules/filled_js`
is `counts.set(w, (counts.get(w) ?? 0) + 1)` over a `new Map()`, whose value
type is read out of that write, and the receiver is unsettled while the round
that settles it runs. A false `number` there had been carrying it, so
converting the recovery paths broke it and the operators absorbing is what
holds it. A refused operand contributes nothing: a comparison still answers
`boolean`, arithmetic answers what the side that was written says, and a
container filled only with refusals keeps the diagnostic it had rather than
holding one.

For `[[], [1n]]`, the populated row supplies the empty row's element type and
the result is `bigint[][]`. Inference defers only nested array trees containing
no expressions; calls and assignments are still checked in source order.
`array_empty_siblings.ts` exercises nested rows, spreads and evaluation order.

Anything that chooses on a type has to ask whether the type is one the program
wrote, because a recovery that is assignable in both directions matches the
first overload every time: a hintless quiet pass over an unannotated lambda
once picked a signature and compiled the body against a promise the call
never made.

**A member every member of a union declares is callable without narrowing.**
Reading one as a value was already the rule, the members being laid out
separately so the read is a switch over the tag the object carries with one
load per arm and the same type out of every one. Calling it was not, so
`const g = x.go; g()` compiled and `x.go()` did not, which is one mechanism
reached by two spellings. A method in an interface is a field holding a
function here, so the call is through what the switch answered and
`union_field` is the one place that writes it.

It is worth a single site in Effect, whose unions carry classes rather than
interfaces and reach their methods through a vtable slot that has no such
read. What it is worth is the two spellings agreeing, which is the kind of gap
that turns into a refusal a reader cannot act on.

**`symbol` is a type**, and the entry that said it had no answer at all was
wrong about which question it was answering. Every property key here is a
string, which settles what a symbol may *name* and says nothing about what a
symbol *is*: a value whose whole content is that it is not any other value.
That is a counted object holding its description, identity being the pointer,
so `Symbol("a")` twice is two symbols the way the standard says. `Symbol.for`
is the one place two are the same one, and its registry holds them
persistently: a value it can hand out again has to outlive every reference a
program drops.

`unique symbol` is unchanged and is the other half of the pair. It stays the
name a computed key gives a property, that being the question about keys, and
it was always answered. What the type buys is 7 of Effect's declaration sites
and 56 of its bodies, `isSymbol(u): u is symbol` and
`readonly symbol: symbol` being what a library writes.

Two halves of it were nearly missed and are worth naming. `typeof x ===
"symbol"` over an `unknown` is a test on the box's word rather than on a tag,
and `interned_word` is the list of words a box may answer; without `symbol` on
it the test compiled to `false`. And narrowing by that word cannot filter the
member list, a described box being one member however many types it holds, so
the branch that keeps the word narrows to the described types answering it.

A computed key is a name whenever the program wrote one, which is `tsc`'s
late-bound name read off the key's type: a string literal, a number literal or
a unique symbol names a property and anything else has none until the program
runs. `[TypeId]` where `TypeId` is `"~effect/Cause"` is the property
`~effect/Cause`, a name no identifier can collide with, which is the whole of
what a brand written that way is. Reading rather than typing it is what `[Symbol.iterator]`
already does: a string expression widens to `string` and a
`const` bound to one widens with it, so what the key needs is the text. The
answer is recorded in `Analysis::key_names`, `index_key` being the same
arrangement for the reading side, so the builder cannot spell a slot the
layout reserved under another name.

A unique symbol is the third thing `tsc` reads a name off, and it *is* that
reserved spelling: `@@unique:<file>:<offset>`, one per declaration, which no
identifier and no string a program writes can collide with and which is what
`#private` and `@@iterator` already are. `declare const TypeId: unique symbol`
with `readonly [TypeId]: X` beside it is a brand, and a brand needs identity in
the checker and no representation of its own, so the spelling is the whole of
it: `key_literal` reads it off the binding's type and the layout has a slot at
that name.

Symbol values have a counted identity in `runtime/symbol.c`, including
`Symbol()`, `Symbol.for`, descriptions and the well-known symbols. `typeof`
answers `"symbol"`; `tests/types/y_symbol.ts` covers values and narrowing,
and `tests/conformance/well_known_symbols.ts` covers the shared identities.
The reserved spellings above are compiler property metadata, not the runtime
value. Separate string and Symbol property enumeration remains incomplete;
value support does not establish property-key compatibility.

A template literal is the fourth. `const identifier = ${TypeId}/identifier as
const` is how a library builds a brand out of the one it already has, and every
hole this can read a name off makes the whole of it one, which is the empty
template `written_string` already answered with one step of substitution in
front.

A **method** takes the same name, and until this only four did: the well-known
symbols a loop and a `using` read. `[Equal.symbol](that) { ... }` is what a
class writes to join a library's protocol, and Effect writes five. Six passes
read such a name and all six read it from `key_names`, which is the one place
the answer is recorded: the checker files the member, `signature_fields` gives
it a slot, the builder emits the body, the fixpoint decides how a number comes
back from it, and the spawner finds it for an `async` one. Missing the builder
is a member declared and never defined, which the linker reports about the
call; missing the fixpoint is worse, the callee settling on an integer return
while the call site reads a double. `symbolic` escapes what an unquoted LLVM
name may not hold, by code point rather than by substitution, because `a/b` and
`a.b` are two members and would otherwise be one symbol.

`super[k](...)` is the one spelling left, and it is refused.

## Interfaces of call signatures

Callable and constructor types now retain a separate shape for their named members. Assignment
checking requires those members, including inherited properties, and indexed
types and `keyof` read the same member shape. Member views compare names and
types, allow extra source members, and allow absent optional members; their
shape order is not an offset into a closure. Intersections merge the same named
member shapes while combining call headers into an overload set. Function and
constructor intersections therefore retain required properties; constructor
headers retain their construction flag after overload merging. The callable-property rejection tests cover missing and
incompatible members, and `t_callable_indexed_types.ts` checks generic inherited
members against TypeScript and native execution. Provisional generic callable
instantiations are invalidated alongside ordinary interface instantiations when
an early declaration pass encounters an unfilled base.
Interfaces adding members also retain inherited call or construct signatures,
including generic bases and function type aliases. Generic interfaces reserve
their member shape before examining heritage, so recursive base arguments can
refer back to the in-progress instantiation.
Plain interface headers are now discovered before their recursive named
members. The reserved member shape records the original declaration, so type
imports resolve that same callable even before exports are fully defined.
Header discovery uses the ordinary signature and heritage resolvers and drops
provisional generic bases before they can preserve an object-only self reference.
Generic interfaces publish their own or inherited call or construct signature
before resolving named members, rebuilding provisional bases against that
published signature. `t_recursive_callable_properties.ts` and the
`recursive_callable_properties` module test cover recursive calls, generic
members, inherited constructors, and imports. The generic inherited constructor regression covers the same recursive
`Bottom<T, Model<T>>` pattern used by Schema's `Rebuild` member.

Function objects carry a fifth pointer for lazily allocated own properties.
`Object.assign` from a structural source writes into this table on the
canonical function identity; calling-convention adapters therefore see the
same properties. Ordinary reads, writes, arithmetic updates and calls through
function-valued properties use this storage. Static function values are local
to a thread, and their tables are released when the thread finishes.
`t_function_properties.ts` checks calls, mutation, optional properties and
identity against Node. `t_function_property_adapter.ts` also checks a callback
read through a different call signature and held after its property is replaced.

A property assigned to a function where it is declared is part of its type, as
`tsc` reads it: `function g() {}` and then `g.label = "x"` in the same body,
or the same beside an unannotated `const` bound to a function written there.
`infer/expando.rs` collects those assignments from the semantic's references,
keeps only the ones in the declaration's own body, and types each right-hand
side with nothing reported, joining the ones that write one name. A binding in
a body takes the members where it is declared; a top-level `function` takes
them on its `FnSig`, so every place its value is read carries them, and they
are typed again before the bodies are, once every return type they can call
has settled. A `let`, a `var`, an annotated `const` and an assignment inside
another function add nothing, which is `tsc`'s rule and `e_function_expando_*`
holds it. The store is the table above, so a function's members cross a
module boundary with it (`tests/modules/function_properties`).

A function written as a `const`'s initialiser that names its own binding is
typed twice: once against a signature read off its annotated parameters with
nothing reported, then for real against what that first pass answered. That
is what lets `const tick = () => ++tick.n` and a listener that removes itself
be written without a return annotation. A body whose return type depends on
its own call is refused unless the two passes agree, where `tsc` refuses it
outright; one they agree about has the type it was checked against.

A body with no return annotation answers what every `return` in it answers,
joined as `tsc` joins them: `if (c) return 1; return "s"` is `number | string`.
The body is typed once with nothing reported, as the full pass types it, so a
`return` reads under the test that narrowed around it and with a loop's or a
case's bindings in scope, and a bare `return` or a path off the end adds
`undefined`. A `return` whose value is `void` says nothing about the rest,
being a call to something that answers nothing or to the body itself while its
answer is still being read. A bare `return` from a body that answers something
answers `undefined` as that answer's type; it used to answer nothing, and the
caller read a value no path had written. `tests/conformance/inferred_returns.ts`.

Compatibility lives in `relation.rs`, shared by inference and boxed-function
adapters. Reading a boxed function tests its recorded type where adaptation is
needed; matching call ABIs retain the direct unboxing path. Optional unboxing
checks for absence before reading a payload, including the distinct numeric
encodings of null and undefined.

This is not complete support for function objects. Enumeration, deletion and
accessors still need work. Function-property cycles now traverse the property
map, the described callback box, the callback and its environment as distinct
owned allocations. Described boxes reuse the existing element-operation tables
for traversal and release. `function_property_cycles.ts` checks a retained
callback outside the collected cycles; its 20,000-iteration sanitizer and
reference-count run finishes at 424 live bytes. Cycles through promises or
captured mutable cells still need support.

An interface of several call signatures is one closure with one entry, so it
settles on the widest signature: per position the union of the parameter
types, the arity the longest, the minimum the shortest, the return the union
of the returns. The check is the declared signatures in declaration order,
first match wins, which is `tsc`'s own rule and what stops the widest
accepting a call no signature does. A lambda assigned to one sees the widest,
so a body wanting one of the specific shapes narrows and one that will not is
refused. The set travels beside the type rather than inside it, because `FnTy`
is a key in the shape interning and a field taking part in equality would
split every layout the type keys.

Type parameters a call signature declares for itself are bound the way
[generics.md](generics.md) binds them, so a generic signature joins the set
like any other. That used to be refused as outside the supported subset, and
Hono measured it: the 67 call signatures of `HandlerInterface`, which is
`app.get`, resolve now. Which of the 67 a call picks is still beyond the
widest, each extracting the path parameters from a template literal by
conditional type, so the signature depends on the string written at it.

## Measured against five libraries

The method is the same for each: check every file in the reachable set with
the error cap lifted (`FERRITS_MAX_ERRORS=100000`) and count distinct
`file:line: message` sites over the whole set. The entry point reports twenty
before and after any fix, an error at the front of the type graph hiding
everything behind it, and a per-file sweep counts a deep error once per file
that reaches it.

**clap-ts**, an argument parser with no dependencies, chose the first year of
this work because its central value is `string | number | boolean | string[]`
and its public surface is a mapped type over a generic, neither of which the
library could be written without. Its 3,967 lines went from 68 errors to
none, and `examples/todo.ts` there, a todo list with nested subcommands, typed
options with defaults, an enum, a repeated option and a conflict pair, agrees
with bun on stdout, stderr, exit status and the JSON file it writes across
thirty-six invocations. `todo list` runs in 785 microseconds against bun's 12
milliseconds and node's 25, half a millisecond over the cost of starting
`/bin/true`. Argument parsing in the library's shapes, two hundred thousand
parses of an eleven-token argv, is 127 ms against bun's 224 and node's 228.
The library has since grown to 7,945 lines across nineteen modules, and the
sweep over that reads 81 sites, none of them a union, a record, a generic, a
mapped or conditional type, an `unknown` or a node module, and none a
divergence.

Four of clap-ts's refusals were bugs in the library rather than the compiler,
and `tsc` agrees: its `as ParsedArgs<ArgsDef>` asserted something false, a
conditional type over an indexed access that never distributed.

**Hono** is 188 files and 25,852 lines built on the web surface rather than
node's, and `new Hono()` reaches 31 files and 7,474 lines. Distinct sites over
that set, as the work went:

| | sites |
|---|---:|
| first reading with the cap lifted | 240 |
| after `object`, the JSON cell and the lambda rest parameter | 229 |
| after `as const`, the record conversion and `Ty::Error` absorbing | 205 |
| after indexing a union, plain overload sets and three named refusals | 180 |
| after the recovery type absorbing everywhere, arrow fields and two intersections | 134 |

`any` was not the wall. Of 181 occurrences in the reachable set, a throwaway
copy with `any` replaced mechanically still reported twenty errors and none
was about `any`: they were recursive aliases, `object`, `string & {}` and the
web types. What is left is concentrated: `context.ts` 27, `utils/url.ts` 25,
`utils/html.ts` 22, the last being one root, `type HtmlEscapedString = string
& HtmlEscaped`, a primitive with properties hung on it and assigned to, which
is the third wall written out. The generic call signatures above are twenty
sites and Hono's whole public API.

A layout a value may sit in is decided by what the fields are, not by which
index they were interned under. `instantiate` reserves a layout rather than
interning one, so two sets of arguments that produce the same fields produce
two indices, and `same_slot` refused them for each other: a release walks
fields, and equal field lists walk the same ones. The walk is coinductive
because each layout may hold itself, which
`interface X extends decodeTo<A, B> { readonly "Rebuild": X }` does and
Effect's `Schema.ts` writes seventy-one times. Whether a value satisfies a
layout or has it is read off the members there too, the way a plain interface
reads it. The reservation says witness so that a cycle through one is not a
layout no class is. Leaving that guess in place made an instantiation and a
plain interface with the same fields two types no value was both of.

**zod**, thirty files of `packages/zod/src/v4/core`, read 815 sites at the
start, and two roots held a third of them, both closed since. A qualified type
name into a user module (`import type * as errors` then `errors.$ZodIssue`)
reached three of the eight tables a bare name is looked up in. And `extends`
with a generic base had no fields until the arguments were bound. What is
under those is the second wall again: 833 of what is left is `X is Y here and
Z in W, and one layout has one slot for a name`, almost every one being two
instantiations of one generic interface with one field list between them.
`same_slot` relates two indices over one field list now, so that number is
worth taking again.

**itty-router**, 39 files and 611 lines, read 13 sites: `ResponseInit` as a
type name, an index signature beside named properties, and a type-only
import cycle, none of them a wall.

**Effect** is the level past all four. `packages/effect/src` at `9bbe1a5`, which is `effect@4.0.0-rc.112`, is 468
files and 351,631 lines, and `import { Effect } from "effect"` reaches most of
it. Site counts over that set, as the work went:

| | sites |
|---|---:|
| first reading with the cap lifted | 1,909 |
| a signature binding the type parameters it declares | 897 |
| a member's overloads widening to one entry | 697 |
| a computed key being the name the program wrote | 640 |
| a qualified name as deep as the declaration wrote it | 599 |
| `this` in an interface | 540 |
| a qualified base | 530 |
| a class as a union member, and `readonly x = "lit"` | 414 |
| `globalThis.X`, a witness base, a provisional layout undone | 394 |
| `typeof` a `const` string, `PromiseLike` | 382 |
| a narrowed member decided once the layout is whole | 368 |
| two indices for one field list, and the witness flag read off the members | 311 |
| a name the file imported exported by it | 306 |
| what a class member answers, read off its body | 293 |
| a class indexed by a key | 292 |
| `typeof` a member of a surface the table has | 280 |
| a base its namespace writes unqualified, a forward type parameter | 275 |
| a generic arrow monomorphised, and three reads a call site missed | 274 |
| a namespace of types a file exports, and a bare name inside one | 265 |
| a rest after an optional, an interface that is its own base | 261 |
| `any` as `unknown`, `Function` and `PropertyKey` answered | 155 |
| a `unique symbol` and a template literal as the names they are | 144 |
| a method taking the name a computed key gave it | 140 |
| `Exclude` over a non-set, and `keyof` of `unknown` | 138 |
| an ambient module declared in more than one file | 122 |
| `@types/node` describing a surface this compiler is | 107 |
| an interface that is one index signature, and a base that is a call | 75 |
| an index signature joined with a layout, and a non-empty array | 58 |
| a brand as a mark on the layout, and a derived layout beginning with its base's | 60 |
| `typeof` a `const` below the type that names it | 59 |
| a nested function, a keyed store, a truthy chain, `...args: any` | 55 |
| a module's own `Error` shadowing the builtin, and what that reaches | 71 |
| `Iterable<A>` and an index signature as bases | 67 |
| a generic signature on a value bound at each call, and a curried factory compiled for its inner call | 60 |
| a const typed once its file's interfaces are filled | 49 |
| an arrow through an identity, a generic arrow under a generic annotation | 44 |
| `&` over a union in a union, a const's class, `typeof ns.x` | 43 |
| a class base written as an expression, read where a signature needs it | 39 |
| `Pick` and `Omit` over `string` and `never` | 37 |
| an overload set with a rest signature widened | 35 |
| a primitive beside a brand, and `unknown` yielding in a join | 32 |
| a class's statics from its base signature, a `const` list as a tuple | 30 |

Over half of the first reading is one shape: a method in an interface, a call
signature and a `(a: A) => B` written as a type each resolved with their own
type parameters unbound, which is `Function.ts` and `Pipeable.ts` entire, 1,043
sites.

**Every number in that table is the declaration passes alone**, and knowing
that is what makes the rest of it readable. The walk stops before a body is
typed where anything earlier reported, so a reachable set with 138 sites in it
has had no expression checked at all. Effect is the first library big enough
for the difference to matter: with the checkpoint lifted, the same set read
26,833 sites when this branch began.

**The rows from 107 to 58 are what this branch did after that.** An
interface whose one member is an index signature is the record its `type`
spelling already was. A base that is a call names what its construct signature
makes, and a signature answering a layout gets a class standing for it. An
index signature joined with a layout is the layout. And `[A, ...Array<A>]` is a
non-empty array rather than a refusal. The five rows after 58 are the brand
and what it uncovered, below. All nine corpus programs read the same set at
every row.

**Two rows before them are not Effect's code.** The reading was 414 sites in 103
files, and 307 of them were in `@types/node` and the `undici-types` it pulls:
declarations of node's surface, in files no program imports from, describing
what `crates/ferrits/src/api/` already describes. `dep` has always answered a
`node:` specifier from that table before looking at any declaration, so the
package was a second description of a surface this compiler is, and every
refusal it produced was about a member held under another name or not built.
Not reading it took the count to 107 and left no name unresolved. What remains
is Effect's own, in 36 files, and all nine corpus programs read the same 107:
each imports `effect`, whose index reaches most of the library.

Fourteen of the 107 mention `<refused>` and are cascades of the rest.

**A conditional type is the check stage's.** infer matched patterns itself
until 2026-10-17, with a shallow walk of its own (`has_infer`, `infer_match`,
800 lines) that refused a pattern shape it had no arm for. `Effectify`, an
object type of ten call signatures, was 125 of Effect's 152 sites under it.
The check stage has `tsc`'s `getConditionalType` and `inferTypes` ported.
A conditional type and a template literal type are read there now, at the
type arguments infer has bound in scope. `Checker::type_of_type_node_under`
instantiates the written type by name before it is lowered, so `T extends
[infer A, infer B]` is decided at what `T` is. A union pattern takes the
member `tsc` takes, and an object pattern is matched against an overload set
as `tsc` matches it. infer's matcher is deleted. What infer adds is the
handover: a tuple, a constructor type and a program's own class are raised
to the check stage's types, the class through its declaration
(`Analysis::class_declarations`), so an instantiation infer made is the one
the conditional tests.

**Two instantiations of one interface are two layouts**, `instantiate`
reserving one per set of arguments rather than interning it, and the pair has
to be read field by field the way two object types already are. An interface
reached the witness coercion instead, which asks whether a value has the
*methods* the type names and answers no at the first data field it meets. So
`EffectIterator<A>` and `EffectIterator<B>` never compared, and every `Effect`
carrying one disagreed with every other about its `@@iterator`: 235 sites, the
largest single field disagreement in the library and 1,221 of the field pairs
behind them.

The test is the layout rule's own, so what it licenses is what a slot already
licenses: the fields line up by name and each pair shares a slot, and the
pointer is reused rather than converted. Two instantiations at types that do
not share a slot stay refused, which is `Holder<string>` into `Holder<number>`.

**`never` shares every slot**, because nothing is ever in one to release. The
release a slot performs is on the value it holds and a field typed as the
bottom holds none a program produced, so `Holder<never>` goes wherever the
position admits. `Promise<never>` into `Promise<number>` was already that, one
arm down, where the pair falls through to `counting_ops` and agrees; what was
missing was the shape and the `unknown`, where the blanket arm said no. Only
that direction: a value in a slot declared `never` is refused by assignability
before it reaches here.

Neither moved the total. The 235 became 197 about the brand field one level
further in, which is the shape of this whole count: a root that stops
reporting is a root whose next question is asked.

**A computed key is a name read off the key's own type, so every const in the
program is typed before any layout is built.** The passes that collect a file's
declarations run a file at a time, and have to. `collect_imports` reads what
`collect_exports` wrote, so the file being imported has to have finished its
whole list first; splitting them by phase over the graph unbinds every import
in the program. That order settles `TypeId` for the file declaring both it and
the layout that uses it, and for nothing else. `Effect`'s layout was
built while `Layer.ts` was being read, so `[TypeId]` named nothing and the
brand was silently not a member; every other instantiation then had eight
fields against that one's seven, which was the 197 above and 1,111 of the field
pairs behind them.

One more walk of the graph ahead of the rest is what answers it. It reports
nothing, because binding an import there finds nothing exported: no pass has
reached `collect_exports`, and that is the walk's own position rather than
anything the program did. It binds them anyway, an annotation naming an
imported type being unable to resolve without them, and leaving the call out
settles 396 fewer bodies.

**What a call answers is read from the position it sits in**, where the
arguments left a type parameter unsettled. `Option.none()` takes nothing at
all, so nothing but the result's own type can say what its parameter is, and
the declared `A = never` stood instead: the `Option<never>` that made is a
second union with a layout of its own, and joining it with the `Option<number>`
beside it in a ternary answered `None | Some | None | Some`. Read after every
argument and before the default, which is the order TypeScript infers in, it
making the same inference at a priority below all the others.

A generic alias has no layout to remember what it was made with, so `Option<A>`
against a value has no origin to read the argument back out of the way
`Tree<T>` and `Box<A>` do. What it has is the body it rewrites to, and unifying
that under the alias's own parameter names says what each was; the syntax the
use wrote carries the answer back out. Last of the routes rather than first,
because an alias to an object type is interned as a layout and remembers its
arguments, and expanding the body instead walks a recursive alias with nothing
to stop it.

It is worth 165 of the 919 sites reading "cannot tell what `A` is", and the
total went up 64 while that happened: a call that stopped refusing is a call
whose result is checked, and `has no property` and `expected _, found _` took
99 of those between them.

**What it does not answer is two instantiations meeting in a slot.** A
`Ty::Union` is a pointer to one of its member layouts with that layout's number
in the word before it. So `Option<never>` into `Option<number>` is a question
about the layout rather than about the types. The number in the cell names a
member of the union the value was built for, and a reader through the other one
looks for it among layouts it does not have. `Box<never>` into `Box<number>` is
already taken, a shape being one layout either way, and the union is the one
that is not. Inference is what keeps that case rare, there being one
instantiation where there were two.

The first count reads 119, having read 138 when this branch began and 142
after the recovery paths were converted. The four are not new failures. A getter and a field whose type is
read out of a body are held until the rounds that type one have run, and what
is still the recovery type after them is refused; a body answering the false
`number` said it had settled. Their spans were being reported against whatever
file the last walk left behind, which put all four in
`internal/schema/fromJsonSchemaDocument.ts` at lines that hold no getter at
all, so the file travels with the span now.

**`dual` is what the second count is behind**, and most of that is now built.
`Function.ts` checked on its own read 55 sites and reads 23. `Function` is
every function and `arguments` is the parameters and a count, with
`IArguments` a type of its own beside it. `call` and `apply` are written out
at the call. `A & B` over function types is the overload set an interface of
two call signatures already was, and `Parameters<F>["length"]` is the arity
`dual` switches on.

`dual` itself types now, its body reporting nothing. What is left in the file
is the higher-kinded encoding above it and `pipeArguments` calling `args[0]`,
which is an `unknown` here because `IArguments`'s element is `any` to `tsc` and
`any` is `unknown` in this compiler.

Two rules about `any` came out of reading what was still behind it, and
together they were worth 1,139 sites. A generic interface whose members are
all call signatures is a function type at every instantiation, which the
declaration pass could not say for want of arguments to resolve the signature
in: `interface Predicate<in A> { (a: A): boolean }` reserved an empty layout
that nothing could call. And `(...args: any[]) => any` is `Function` by
another name, `any` being bivariant in a parameter position there, so the flag
above is set for it at either end of an assignment. `dual` is declared over
that type and Effect writes its answer into an overload set every time.

**A call through an overload-set value answers the signature it matched**,
which was refused here for a reason the measurement outlived. A closure is one
value with one entry, so what the value declares is the widest of the set, and
answering a member of that used to mean reading an untagged word as a narrower
type. It does not now: the widest *is* what the entry declares, so the value it
built is a member of that sum and the read is the tag test `checked_narrow`
makes, which stops on a value that is not the member. `dual` compiling was
supposed to close the 198 sites this shape had and closed two of them; saying
so directly closed 602. `Analysis::narrow_call` is where the two halves agree
about which member, a call through a local and one through a field each
reaching it by a path of its own.

The two counts move independently, and the second is where the work of this
branch landed. A generic arrow bound to a `const` cost one site in the first
and 6,799 in the second, because the files that write one fail earlier for
other reasons: `Channel.ts`, `Stream.ts` and `internal/effect.ts` are two
thirds of that. Read the first count as what stands between Effect and a build
and the second as how much of it is typed once that is gone.

**The body count is taken under `--unchecked-index`**, and taking it any other
way holds the library to a setting it was not written against. Effect's own
`tsconfig.base.json` sets `strict` and not `noUncheckedIndexedAccess`, so
`hexCharCodes[i]` is a `number` to the compiler that checked it and a
`number | undefined` here; the difference is 486 sites, and every one of them
is this compiler being stricter rather than the program being wrong. The flag
types the read as `T` and leaves the check in place, so an out-of-range read
traps rather than answering `undefined`.

What was refused by decision was 106 of 261, and 95 of those are now answered:
`any` is `unknown`, `Function` is every function and `PropertyKey` is
`string`. The eleven left are `symbol` itself, which `Symbol()` and
`typeof Symbol.for(...)` reach and which has no representation at all. That is the reading this measurement was
for. A program builds where the reachable set has no errors at all, so the
three refusals above are between this compiler and Effect as much as anything
unbuilt is. `pipe`'s own implementation was two of them,
`export function pipe(a: unknown, ...args: Array<any>)` and `ab: Function`
beside it, and both are answered now; what `any` still costs there is that
`pipeArguments` calls an `args[0]` `tsc` types as `any`, which is a refusal
this compiler makes rather than a wrong answer it gives.

Four roots held most of what was left, and two of them are closed. Twenty-one
were a `unique symbol` as a key, which is the reserved spelling above, and
twenty-one more were a computed key built from a template literal. The rest are
walls rather than gaps, and the 107 that remain are three of them and a tail.

**A phantom brand** was most of what was left: 25 of the 58 mentioned
`(new (_: never) => T) & X`. TypeScript's `new (_: never)` is uninstantiable,
no value of type `never` existing, and libraries use it as a nominal brand.
Effect's whole schema surface is branded that way, so `Schema.Defect()` was
typed as a callable value carrying properties where every signature taking one
wants the interface those properties are. A callable value keeps its
properties in the closure's own map rather than at a layout's offsets, so
relating the two is a conversion and not a comparison, and reading one as the
other is a wrong load. That was the nineteen this document already counted as
an interface that is callable and has properties, arriving from the other end.

Answering the properties instead is what landed, and it is four things that
had to move together. The brand stops making the interface callable, in one
place: `call_signature_header` skips a construct signature with a parameter of
`never`, and `brands_of` reads what it answers into `Shape::brands`, on a
plain interface, a generic one and a type literal alike. A join every name of
which came from one layout answers *that* layout rather than an interned copy,
or, where the join's brands differ from the layout's, a copy in the layout's
own order; interning a fresh one gave the members back in the canonical order
rather than the one the base laid them out in. A derived interface's layout
begins with its base's, which is the rule `inherit_class` already kept and
`inherit` did not: whether `interface B extends A` was assignable to `A` came
down to whether `A`'s names sort before `B`'s. And the brand stays in the
relation without being the value's representation, which is the mark on the
layout the section above describes and the piece the earlier attempt lacked;
`tests/types/t_brand.ts` and its two `_reject` siblings pin all three
directions against `tsc`.

With those the phantom is gone from Effect's whole reading, `Defect` is a
`Constraint`, and three sites close. Five open, because the phantom was hiding
them, and the reading is 60 rather than 58. `Config.ts` has `~type.parameters`
as `any` in the base and an array in the derived, which is one slot holding a
tagged value and a pointer, and a refusal this compiler has to make. `typeof
Json` is five thousand lines above `const Json`, which the row after it
closes. And `pipe` is missing from a branded `Union` where `Constraint` wants
it, twice, which is the frontier below arriving from another end.

The third piece widened how reachable the release invariant in
[contract.md](contract.md) was, a wider layout in a narrower slot freeing the
wrong size, and the two landed together: the same commit records every
widening the relation licenses and has the narrower layout's release dispatch
on the header's layout number.

**The count went up once on purpose.** A module's own `export const Error`
was read as the builtin class through a namespace import, so
`Schema.Error<Self>(id)` was a constructor missing `new` and the walk stopped
there. Resolved correctly, a class extending that call reads the factory's
body for the class it returns, and the body is `internal/core.ts`'s `Error`:
an IIFE that builds a class, deletes `toString` off a prototype, assigns onto
`YieldableError.prototype` and defines a property through `as any`. Sixteen
sites, every one a refusal this compiler makes by decision, and they were
always there.

**A generic signature on a value** binds its parameters at each call now,
in three spellings. A signature's own type parameters were bound to their
constraints where the value's type was read, because a closure is one entry
and the entry has to be typed at something. So `<const Fields extends
Struct.Fields>(tag, fields)` checked the literal against a `Record<string,
Constraint>` slot and answered the return at the bound, where `tsc` answers
the fields the literal wrote.

A `const` whose annotation is one generic signature over an arrow is a
generic function: the annotation is the signature and the arrow the body,
which is the split a `.d.ts` over a plain body already was, and a call
compiles the body against what it was handed. That is what takes a literal
of layouts wider than the bound, and an array of numbers unboxed.
`GenericSyntax::Sig` and `FnType` are the annotation as syntax and the loader
lifts the declaration out of the statement walk beside a generic arrow.

A curried factory, `TaggedError<Self>(id)(tag, fields)`, is how Effect writes
every one, and the closure the outer call answers is one body compiled once
at the inner signature's bounds. So the inner call compiles the outer
function again with the inner parameters bound beside its own.
`GenericFn::inner` keeps them bound through the outer's declared return,
which then resolves to the concrete inner signature. The closure the body
returns is typed against that: an annotated parameter takes the narrower
type the instance was made for, and a `: any` return takes the position's,
checked rather than trusted. The outer call is retargeted to the new
instance and the inner call is an ordinary call through the concrete
signature. `curried_call` is the whole of it.

An annotation of several signatures stays a value with one entry, compiled
at the bounds. A call through it keeps each member's syntax beside the
erased one, `GenericMember`, binds the member it matches with
`read_type_args`, types the arguments against what that settled, and answers
the instantiated result, recorded in `narrow_call` for the builder; a
parameter nothing settles is `unknown`, which is what the entry holds and
what `tsc` infers. The arguments still have to fit the entry, and a literal
is built at the entry's slot, because that body was compiled once.
`tests/types/t_generic_value_call.ts` is all three.

Beneath those, four rules moved. `satisfies_bound` reads a record bound over
every entry a layout brings, a union bound as met by any member and a union
as meeting one where every member does, and a method against a method's
bound bivariantly, which is how two instantiations of `SchemaAST.Union`
relate. `same_slot` widens literal types before asking `counting_ops`, which
named no pair for one. And an indexed read off an interface reserved and not
yet filled marks the instantiation provisional the way an unfilled base
does; an annotation read ahead of the walk instantiated `W<Plain>` with
`S["ast"]` read as `undefined` and kept it, `t_generic_indexed_ahead.ts`.

Three more spellings of the same declaration followed. Effect writes every
lambda `Struct_.lambda<optionalLambda>((self) => ...)`, where `lambda` is
`<L>(f): L => f as any`. A callee whose whole body is its one parameter is an
identity, and a call to one is its argument in the checker and the builder,
`Analysis::identity_calls`. The arrow it hands over is then the const's body
under the annotation's one generic call signature, on a type literal or an
interface. A generic arrow under such an annotation, `Schema.Error`'s
spelling, takes the annotation's signature where the two name their
parameters alike. A call through a `const` standing for a generic function
is not an identity call, the binding's initialisation being what such a call
is checked against.

The ordering behind it cost more than the binding did. Every const in the
program was typed before any layout was built, for the string a computed key
reads across files, and that typed every annotation too: `Str["ast"]` was read
while `Str` had no fields, the instantiation kept its `undefined`, and
`UndefinedOr<Str>["ast"]["types"]` stayed that way for the whole program.
`declare_consts` is two stages now, the names early and the types after the
file's `define_types`, and the reading went from over a minute to seven
seconds with it. What propagating provisionality through the reads would have
cost was measured instead: every enclosing instantiation rebuilt, and the
same reading did not finish in four minutes.

A class whose base is an expression is read in two more places. A signature
naming its member while the file is walked, `Transaction["Service"]`, is
deferred and read again once every base is resolved. And `extends
factory("tag")<{ reason }>` writes the construct signature's own arguments on
the heritage clause. A generic construct signature is filed like a generic
function type and `constructed_base` reads it under those arguments. What it
declares beyond the class the factory returns is the derived class's own
field, data only, since a method it declares is one the factory's class has.


An overload set with a rest signature among its members widens to one
entry, where before it widened to nothing and every value of that type was
refused by name. The fixed positions are the union per position, reading a
rest's element past its own fixed ones, and the rest is the union of the
rests' elements; `Overload` carries the rest beside its minimum, so
`sql(strings, ...args)` beside `sql(value)` takes both calls,
`t_overload_rest_widened.ts`. A tuple rest still widens to nothing.

A primitive beside layouts in an `&` is the primitive. `bigint & Brand<"Size">`
is how Effect brands one, and the field the brand declares is never in the
value; a property hung on a primitive is then refused where it is read, by
name, rather than the type it was read through. And a name on both sides of
an `&` where one side is `unknown` is the other side, `T & unknown` being
`T`: that is a rule about the two types rather than about a value of one in
a slot of the other, which `compatible` had been asked and had refused for
an array of layouts against an `unknown` cell. `Constraint` declares
`"~type.parameters": any` under every schema that says which parameters it
has, `t_join_unknown_field.ts`.

A class whose base is an expression carries the base signature's members as
its statics. `Class<Self, S>` declares `Type`, `identifier` and `fields`
beside its `new`, and `(typeof ConnectionError)["Type"]` is how
`Schema.Union` reads what a member decodes to; `class_value_type` answers
the class as a value and under `typeof` alike, reading `class_base_signatures`
the moment the base resolves, ahead of the hierarchy pass, and marking an
instantiation provisional where the base has not resolved at all. Under a
`const` parameter a list whose elements are of different types is the tuple
of them, which is what `tsc` reads for every list there and what
`Schema.Union([ConnectionError, AuthenticationError])` hands a `const
Members`; a list of one type stays the array it was, and a call to an
identity with a `const` parameter is the instantiation rather than its
argument. A class declared inside a function settles an unannotated field
from its initialiser the way a top-level one does, the pass having run
before it existed, `t_local_class_field_init.ts`.

**An index signature beside named properties**, 1 site left. `Headers` is
`readonly [TypeId]: TypeId` and `readonly [key: string]: string` in one type,
which is a layout and a dictionary at once. The join of the two is the layout
now, and so is a base that is one; what stays is a type declaring both
itself.

The tail is a wall each. `Context.Service`'s implementation is a function
with its prototype swapped and its members written through `as any`, which
is the five left in `Context.ts`, and `internal/core.ts`'s `YieldableError`
is the same surgery over `globalThis.Error`, fifteen sites in one body and
the `toString` `ConfigError`'s getter cannot find below it. `FormData` is a
global this compiler has not built. `[NodeInspectSymbol]()` is a computed
method name over a symbol. A class standing for a schema, `Schema.Class`'s
design, was the fifth: a constructor whose statics are read through
`Constraint` as a layout. That one is built, a class going into a layout as a
view of its statics, and [classes.md](classes.md) has how.

What Perry, Porffor, scriptc and AssemblyScript do instead is the same thing
four ways: each accepts more source by having a universal box to fall back to
(a NaN-boxed `f64`, a tag word, an embedded JavaScript engine, a managed heap),
and none solves structural typing without a canonical layout; each arranges
never to need one. This compiler's contract forbids the fallback, so its only
lever is making the static answer wider, which is why its measure is a count
of refusal sites rather than a share of programs that run. What is worth
taking from scriptc is the number: it prints static coverage per program where
this project counts with a shell loop.

## What is refused, and what is left

Currently refused by name: an index signature beside named properties.
A structural type with a data member
satisfied by another layout. A stored property added to a builtin. A write
through an index into a union of records, where a `string[]` into the map of
strings is a wrong store rather than a wrong type. A method read as a value is
the function JavaScript hands back, looked up on the object and called with
the receiver the call names, off a class, an interface or a view alike. One
whose body reads `this` takes that receiver as its first argument, from
`call`, `apply` or `bind`, and with none runs a `.detached` copy of the body in
which each read or write through `this` throws node's `TypeError` where node's
does; the copy is emitted only for methods a program reads as values, and an
ordinary method call is the call it was. The thunk behind the value asks for
the copy and `build_detached` builds what was asked after every other body,
because a witness entry is lowered on demand long after the class bodies are.
An arrow over `this` in the copy is a copy of its own under the same rule, an
`async` method or a generator is a coroutine copy with a spawner of its own,
and `super.m()` there calls the base's copy. A body that uses `this` itself,
or `super` over a runtime value, is refused in that copy by name. Called through what the
types erase, `(c.m)()`, `(c.m as F)()`, `(c.m satisfies F)()` or `c.m!()`, a
method is the method call JavaScript makes of it, and a function that `!` or
`as` says is there and is not throws node's `f is not a function` at the call.
`ArrayBufferView` still has an explicit refusal.
`IteratorResult<T, R>` is the ordinary union of `{ done?: false; value: T }`
and `{ done: true; value: R }`, and it is what a generator's, an iterator's and
an async generator's `next()` answer, with `R` the `unknown` a generator here
carries no return value in; a reader's `read()` answers the same union as
`ReadableStreamReadResult<T>` with `undefined` in the finished variant.
Contextual object selection checks literal property values, and boolean
property tests and strict comparisons narrow through the existing sum
representation; a truth test on a `boolean` narrows it to the literal. Names a
`const` destructures out of one union of layouts narrow together, which is
TypeScript's destructured discriminated union: `const { done, value } = r; if
(done) break;` leaves `value` the yielded one. Missing `done` still reads as
`undefined`. Native generator return and send types remain unfinished. `ArrayBufferLike` now resolves to `ArrayBuffer | SharedArrayBuffer`;
the existing tagged representation handles both members, including narrowing
and reads of their shared `byteLength` property. A default beside a rest
parameter, the body deciding whether to run a default from the count the call
appends and a call packing a rest appending none; write the parameter `?` and
read the absence, which is `console.timeLog`'s own signature and which
compiles.

Not built, each `tsc`-clean and measured. `return p` inside an `async`
function where `p` is a promise, which TypeScript awaits implicitly and this
compiler hands back unflattened; write `return await`. `then` whose callback
answers a promise, the same question one level over. A global function read as a value
(`decodeURI`, `Boolean`), which a generated thunk closing over nothing would
answer. Indexing a union of arrays whose element types differ. A record with a
type per known key. `super[k](...)`, where `k` is a computed name. And a rest parameter on a class field's arrow, which the
parameter walk declines. Interning a layout by its fields, which would make
two instantiations that produce one field list one index rather than two that
`same_slot` has to relate, is a design decision rather than a fix; what
zod's remaining sites asked for is the relation, and that is built.

Tuple indexed-access types now use the resolved index type for literal syntax,
index aliases, and unions alike. Numeric and canonical string positions select
the corresponding elements with bounds diagnostics; `T[number]` still joins all
elements. The separate AST literal shortcut has been removed. Regression coverage
is in `t_tuple_indexed_positions.ts` and its position/bounds rejection cases.

Homomorphic mapped types over array type parameters preserve their array
representation and evaluate the body with a numeric key. Mapped fields,
dictionaries, and arrays share value evaluation and optional modifiers. Removing
optionality preserves null; index signatures also preserve explicitly allowed
undefined. `t_mapped_arrays.ts` covers projection, nested values, numeric keys,
and modifiers. Tuple maps still need explicit optional-position metadata, and
readonly enforcement and general mapped key remapping remain incomplete.

Fixed tuples now carry `TupleTy`: element types plus a required-prefix count.
Optional positions are distinct from required values permitting undefined. The
metadata is boxed to avoid enlarging the type enum; the count replaces repeated
scans and normalizes required elements after optional spreads. Tuple slices,
parameter extraction, array literal arity, tuple-rest calls, and type-level length
preserve this distinction. Physical layout lookup still uses element types only.
Both type printers use the same tuple formatter.

Homomorphic tuple maps now share mapped-value evaluation with arrays and fields,
using string position keys and preserving optional positions. Removing optionality
retains explicit undefined in required positions. `t_mapped_tuples.ts` and four
rejection cases cover projection, modifiers, inferred tails, normalized spreads,
and required-versus-optional assignment. Effect's four schema tuple-map refusals
are gone: 130 remaining checker sites at this checkpoint.

A tuple is an array wherever node treats it as one. Where an array is
wanted, `Promise.all` into a `Promise<number[]>` being the shape that asked,
the relation admits a tuple whose positions each go into the element, and
the builder copies the positions into a fresh array through `tuple_array`,
so no view aliases the two. Into an `unknown` a tuple is an array of
unknowns rather than a described box, which is what makes `Array.isArray`
answer what node does; the way back, `u as [number, string]`, reads the
array position by position with each element narrowed and the program
stopped where the array is too short for a required position, through
`array_tuple`. A computed index, `t[i]`, is the union of every position,
absent past the tuple's own length under a checked read and a trap under
an unchecked one; the builder tests each position in turn in `tuple_at`.
`tests/conformance/tuple_as_array.ts` holds all three against node.

A tuple's methods are an array's, called on the same copy: the checker reads
the receiver as an array of the union of its positions and records the call
in `Analysis::tuple_receivers`, and the builder converts the receiver through
`tuple_array` before the array's own lowering takes it. Two things cannot go
through a copy and are refused by name. The methods that write the receiver,
`push`, `sort`, `fill` and the six others, would write the copy, and a
tuple's positions are laid out at their own types rather than as a payload
those methods could write in place. A callback that declares the array
parameter would be handed the copy, so `arr === t` would be false and a
write through it lost. `tests/conformance/tuple_methods.ts` holds the rest
against node.

Tuples store actual length in an i64 after their positional fields. Allocation
and release include this slot; it is not a traced child. Full construction uses
`RValue::tuple`, while partial literals, rest packing/adaptation, and destructuring
supply explicit length. Tuple stores extend it through aliases. `walk_tuple`
shares length-aware traversal across iteration, array spreading, JSON, inspection,
and deep equality. Array insertion shares `push_array` with call adapters.
Optional-value deep equality uses the common nullish checks rather than assuming
absence has pointer representation.

`tuple_runtime_length.ts` and `deep_optional_values.ts` in Node conformance cover
omitted versus explicit undefined, aliases, destructuring, output, equality,
rest calls, writes, and repeated allocation. Both also pass strict tsc and native
ASAN/reference-count checks. Remaining tuple work includes the methods that
write a tuple in place, a callback reading the tuple as its array, sparse holes,
length assignment/truncation, and open variadic tuples.

Argument packing returns `PackedArguments { values, count }`. Named functions,
closures, constructor values, class constructors, and method call/apply adapters
consume that result, replacing the AST argument-count scan and separate named
call padding. Tuple spreads use stored length; array rests append only present
tuple elements. Slot reads share `guarded_argument` with function adapters, so
omitted values are not converted. `typeof` function queries use `FnSig::as_value`
to retain defaults' minimum arity and rest status.

`tuple_argument_counts.ts` covers full/empty spreads, single evaluation, defaults
on named/closure/method/constructor calls, array-rest interleaving, and method
call/apply. Explicit undefined for defaulted parameters and partial apply lists
remain blocked by default-parameter type/ABI limitations.

After a tuple with optional positions, `ArgumentPack` uses a runtime cursor and
materialised destination slots. Only present elements advance the cursor; later
arguments therefore fill the next actual position. Inclusive position bounds
limit conversions to reachable slots, including mixed-type parameters. Array
spreads use the shared `walk_array_source` traversal, also used by ordinary
array append, so an array can fill a missing fixed prefix before entering a rest.
Fixed calls retain direct operand packing. `variable_tuple_arguments.ts` covers
multiple optional spreads, subsequent values, array rests, mixed types, constructors,
closures, interface methods, single evaluation, and 1,000 owned-string iterations.


Finite string sets now share `Ty::string_literals`: a literal, a set of literals,
and `never` expose borrowed slices of one, several, and zero names. Mapped types,
`Pick`/`Omit`, and string `Exclude`/`Extract` use this rule. `Pick<T, never>` is an
empty property shape. Projecting callable types retains their properties without
retaining their call or construct signatures.

`Pick`, `Omit`, and class `keyof` share borrowed property metadata. Only retained
properties materialize their types; enumerating keys does not clone method
signatures. Class properties include methods and accessors. Declared visibility
is stored separately from runtime fields and follows inheritance, so private and
protected members are omitted while a public override remains visible. This does
not claim complete access checking or complete utility types: broad/numeric key
sets, union projection, and structural views across different runtime layouts
still need further work.


Class methods on object unions now reuse the dispatch used for sum property
reads. A sum selects by its tag, while a discriminated object union selects by
layout id. The receiver is evaluated once and only the selected branch evaluates
arguments. Each method keeps its own parameter and return representation; the
branch result is then converted to the common result type. Void calls need no
result slot. `FnSig::call_result` supplies the same async/generator result rule to
checking and lowering.

Currently these union calls require matching parameter types and rest layout.
Required argument counts use the largest member minimum, and existing overload
checks run for each member. Differing parameter types, generic union methods,
and inherited builtin methods remain unfinished.

# Extending a surface

What a program may add to a surface this compiler laid out, and when it is
checked. TypeScript has four ways of declaring a name twice and meaning one
thing with the members of both: two interfaces, a module augmentation, a class
beside an interface, and two namespaces. A program that uses one is a program
`tsc` accepts, so this compiler has to answer all four. The central decision is
that an extension is **a declaration and an assignment together, both
required and neither on its own**: `declare global { interface Array<T> {
last(): T } }` gives the member its signature, `Array.prototype.last =
function () { ... }` gives it a body, and a call is a direct call to a function
whose first parameter is the receiver. There is no prototype object here to
hang a body on, so the assignment emits nothing. `crates/ferrits/src/infer/extend.rs`
is the mechanism and `tests/types/merge_*.ts` is what pins it.

## The four forms, and what each engine does with them

```
interface merging      declare global { interface Array<T> { last(): T } }
module augmentation    declare module "node:path" { export function x(): void }
class + interface      class C {} + interface C { extra: number }
namespace merging      namespace N {} + namespace N {}
```

Nine programs, one per shape a program writes, each run under `tsc` 7.0.2 with
`just conformance`'s flags, node 26.8.1 and bun 1.4.0. The last column is what
this compiler does:

```
interface + interface        11               11
declare global + the write   3                3
declare global, no write     TypeError        refused, by name
declare global on a static   0                0
declare global var + write   demo demo        demo demo
class + interface            1 5 undefined    1 5 undefined
declare module, an export    SyntaxError      refused, by name
declare module, types only   / sashoush       / sashoush
namespace + namespace        ERR_UNSUPPORTED  refused
```

Six of the nine build and print what node prints. The three that do not are
the three node does not run either, which is what makes refusing them the
compatible answer rather than the convenient one. `tsc` is half of that gate
and it is the half that cannot tell a program which works from one which
throws: four of the nine are clean under `tsc --strict` and refused here, and
two more are clean under `tsc` and throw under both engines. Where `tsc` and
the engines disagree, the engines won, and the fixture says so.

## Both halves are required

Measured: `declare global { interface Array<T> { last(): T } }` with no
assignment is clean under `tsc --strict`, and node and bun both throw
`TypeError: [1,2,3].last is not a function`. `tsc` neither requires the write
nor looks for it. So the declaration alone is refused, naming the assignment
that is missing, which is stricter than `tsc` and is the program node throws
on. A declared global with nothing writing it is refused the same way and for
the same measurement: node answers `undefined` for `globalThis.x` and throws a
`ReferenceError` for the bare name.

The other dangling half keeps the message it always had. An assignment to
`X.prototype.m` with no declaration anywhere is refused where it is written by
`extension_write` in `crates/ferrits/src/infer/expr.rs`, which names the file
under `crates/ferrits/src/api/` a built member would go in.

`this` inside the function expression is the receiver, contextually typed from
the interface member. `tsc --strict` accepts
`function () { return this[this.length - 1] }` with no `this` parameter even
with `noImplicitThis` on, so this compiler does not require one either. The
body is built like a method, with `this` as its first parameter; the static
half has none, because a static has no receiver.

## How a call is lowered, and why speed is not the reason

`[1, 2, 3].last()` is a direct call to a function whose first parameter is the
receiver. The layout is fixed, there is no prototype object, and the assignment
that gave the member its body emits nothing at all.

The speed argument does not survive being measured. Fifty million calls of
`last()` on a three-element array, ns per call:

```
             through the prototype    as a free function
node 26.8.1                  0.243                 0.246
bun 1.4.0                    0.201                 0.222
```

A monomorphic prototype call is inlined by both engines and bun's is the faster
of its two. What a direct call buys here is not speed over a JIT, it is being
able to compile the program at all: a member is resolved while compiling, and
a prototype object at run time would put a hash lookup in front of every
method call in every program.

## One body per receiver, which is what a generic already is

`interface Array<T> { last(): T | undefined }` says `T` and the receiver says
what `T` is, so `[1,2,3].last()` and `["a","b"].last()` are two instantiations
with two signatures and two bodies, exactly as two calls to a generic function
are. `recv_args` reads the type arguments off the receiver, `instantiate_ext`
files one body per `(surface, name, receiver, member arguments)`, and each gets
a scope of its own from `fresh_scope`. It is never zero: the ordinary walks
reach a body through a `function` declaration and an extension's is an
assignment, so no pass finds one by accident and there is no first
instantiation that could use the program's own node maps. Getting that wrong
is a build failure rather than a wrong answer: two receivers typing into one
map produced `store double %t26` on a pointer.

An extension body is reached by no ordinary walk, for the same reason.
`repr_pass`, `build_functions` and the checker's own file walk each have a
companion that walks `Analysis::ext_bodies` instead. The representation pass
not walking the bodies produced `1.5e-323` where the program printed 3, which
is the integer read as a double.

**A number crosses this boundary as a double, both ways.** Everywhere else the
representation fixpoint settles a signature, and here it has no place to put
the receiver: `this` is not a parameter of the declaration, so there is nothing
in the signature for a receiver's representation to be recorded on. `(21).twice()`
arrived as an `i64` read as a `double` and printed `2.08e-322`, which is 42's
bits. The closure ABI makes the same trade for the same reason, and it costs a
conversion either side of a numeric extension. `merge_global_number.ts` pins
it.

**A default in the body narrows an optional in the declaration.**
`tag(prefix?: string)` declared and `function (prefix = "#")` written is a
`string` inside the body, which is what an overload signature and its
implementation already do; the two lists living in different files is the only
new part, and the join is one loop in `instantiate_ext`. What the caller may
pass is unchanged. `merge_global_default.ts` pins it.

**A member's own type parameters are read from the call.** `mapTo<U>(f: (x: T)
=> U): U[]` is one instantiation per element type and per `U`, exactly as a
generic method on a class is. Two sets of parameters meet from two places, the
interface's read off the receiver and the member's off the call, and both are
in scope while the signature resolves. `read_type_args` does the inference,
the same function a generic method's call uses, and `ext_targets` records
which instantiation a call reached, because a member with type parameters has
no one signature under its name. `merge_global_targs.ts` pins it.

## The table wins a tie, and a tie is an error

`api::method` is asked first everywhere the extension store is, so a member the
table has beats a program's. A `declare global` naming one the table has built
is a redeclaration of it and is ignored, which is what merging an interface
means and what every shipped polyfill's own `.d.ts` does for the members it
patches; the assignment beside it is refused where it is written unless its
guard folded it away. Kotlin and C# both let a member beat an extension, which
is the right precedence.

The table also wins where its member is declared and not built. A program that
declares `Array.prototype.toString` and writes a body for it is told at the
call that the member is declared and not built yet, because the lookup reaches
the table's `Todo` before it reaches the program's body.

Whole-program compilation goes one step further than Kotlin and C#: every
extension is visible at once, so two files declaring the same *new* member is
a compile error naming both files, and so is one member with two bodies. That
is what Rust's orphan rule buys through coherence, without forbidding the
useful case.

`api::Member` cannot hold an extension. It is `'static` data whose signature is
two bare function pointers, `params: fn(&Ty) -> Vec<Ty>` and
`ret: fn(&Ty) -> Ty`, and a bare `fn` captures nothing, so a signature that
exists for one compilation has nowhere to live in it. There are two stores and
one question: `Analysis::extension` and `Analysis::static_extension` are asked
wherever `api::method` is, under `api::surfaces_for`'s order, which is the
table's own, a member on `Uint8Array.prototype` before one on
`TypedArray.prototype`.

A `declare global` interface naming a builtin is not a type. Registered as a
shape it put a second `Array` in the table, and `type_ref` reads shapes before
builtins, so every `Array<number>` in the program became an empty interface.
`api::extended_surface` is what decides: `interface Array<T>` inside a
`declare global` block is the instance surface, `interface ArrayConstructor`
is the static one, which is `lib.d.ts`'s own spelling, and a name matching
neither is an ordinary global interface the program is declaring for itself. A
top-level `interface Array<T>` outside the block is a type of the program's
own and shadows, which is TypeScript's rule as well.

## Where an extension is in effect

**Everywhere, if the file carrying it is in the graph.** That is what `tsc`
means by `declare global` and what node means by a module that has run its
patch, so this agrees with both, and a program that imports a shim for its side
effect gets the member everywhere. Without that property the mechanism types
one file and no package written against node works.

This is where Kotlin and C# are deliberately not followed. Both make an
extension invisible outside the file that imported it, and in the abstract that
is the better rule: it stops one file's `last` from changing what every other
file means. It is not the rule `declare global` has, and the collision rule
above covers the case the import rule was protecting against.

**The two halves are paired over the whole graph, not within a file.**
`collect_extensions` runs two passes before any body is typed, declarations
then bodies, so which file each half is in does not matter and neither does
the order they are imported in. Run and byte-identical to node:

- declaration, implementation and use in three files
- a `.d.ts` declaring what the `.js` beside it implements
- a `node_modules` package declaring and implementing both a member and a global
- `@types/acme` declaring what `acme` implements, which is DefinitelyTyped's split
- the implementation imported first, with neither file importing the other

Both dangling directions refuse. A declaration nothing implements is
`Array.prototype.promised is declared and nothing gives it a body`, reported
against the `.d.ts` line inside `node_modules` that wrote it, and node throws
`[1].promised is not a function` on the same program. An implementation in a
file nothing imports is not in the graph, so the call is `number[] has no
method orphan`. `tests/modules/extension/` is the package shape under
`just conformance` and `tests/types/merge_split_*.ts` is the three-file one
under `just types`, where the declaration half compiled alone is a refusal
that names itself.

A file reached only by `import type` is where the two sources could disagree,
`tsc` counting its `declare global` and node never running its assignment. The
pair rule settles it with no special case: a declaration with no assignment is
not an extension, so a `.d.ts` on its own registers nothing, and an assignment
lives in a file that runs, a file the value graph does not reach not being
compiled into the program at all.

**A `lib/` module may contribute to the surface, and that is the useful
case.** `Date.prototype.toTemporalInstant` answers a `Temporal.Instant`, which
is an ordinary program class with no `ty::BUILTINS` row and no `t!` arm, so no
line in `crates/ferrits/src/api/` can spell its type. TypeScript can, so
`lib/global/temporal/extend.ts` carries the `declare global` and the write for
it and for the four `Stats` instants, and the tables carry nothing. Naming
`Temporal` is what puts that file in a program's graph, and a program writing
`new Date(0).toTemporalInstant()` never writes `Temporal`, so
`GLOBAL_LIBRARY_MEMBERS` in `crates/ferrits/src/api/mod.rs` lists the five
member names that carry the library as well. The mechanism was first tried with
a `firstOrNull` on `Array` inside the `Temporal` library: a program naming
`Temporal` had the member and one that did not was told `number[]` has no
method `firstOrNull`. The other direction works the same way round: a program
augmenting a `lib/` module's exported interface, `ferrits:raylib/gui`'s
`TextResult` with a field of its own, compiles and prints.
[temporal.md](temporal.md) has why those members are in a library at all.

## Four targets, one mechanism

An instance surface, a static, the global object, and a class or a module's
interface. Before this was one mechanism the first three were each refused by a
different message, which is what said they were one thing nobody had written.

**An instance surface** is the case above. **A static** is `interface
DateConstructor { epoch(): number }` with `Date.epoch = function () { ... }`
beside it: no receiver, so the body takes none and `this` inside it is what
`this` in any other function here is, which is nothing. `merge_global_static.ts`
pins it.

**A global** is `declare global { var appName: string }`, and it is a binding
rather than a member: one module global, written where the program writes it,
read by name and through `globalThis` alike, so `typeof appName` and
`"appName" in globalThis` are answered at compile time the way every other
global's already are. The write that registers it has to name `globalThis`,
and every use after that is the bare name: `registry.push(m)`, `conf.level =
9`, `greet("world")`, `hits = hits + 1`, from a function, an arrow, a class
method or another file. The asymmetry is the engines' rather than this
compiler's. `declare global` appears nowhere but a module, TS2669 being what
`tsc` answers anywhere else, and a bare write to an undeclared name in a
module is `ReferenceError: appName is not defined` under node and bun both.
`merge_global_var.ts` and `merge_global_bare.ts` pin the two spellings and
`merge_global_bare_write.ts` pins the refusal.

A global the program declared has no symbol in any file's scope, so six places
answer from `Analysis::ext_globals` by name instead: `undefined`, `ident`,
`ident_place`, `member_place`, `global_name` and the builder's namespace
dispatch. The last of those was what made `registry.push` read as a member of
a *surface* called `registry` rather than a method on a value. A global needs
its type written, a slot having to know what it holds, and a name that is
already a global here cannot be declared again.

**A class beside an interface** of the same name is one thing with the members
of both. The interface's properties are laid out where the class's own are,
promising nothing about who writes them, which is what `x!: T` already means
here; a method it declares and the class has no body for is refused, there
being nowhere else for one to come from. The interface is kept out of the
shape table while this happens, for the reason the `declare global` one is:
registering it put a second `C` there, and `type_ref` reads that before it
reads the class, so every `C` in the program became the empty interface.
`merge_class_interface.ts` pins it.

**A module augmentation is two things.** `declare module "./lib.ts" {
interface Request { user?: string } }` adds only types, and is the same merge
pointed at another file's shape: the members go into the shape the named module
registered, add nothing at run time, and are the program node runs, so
`apply_augmentations` performs it. It is the shape middleware in node is typed
with. It runs after every file's own types are defined, because the layout
being added to has to exist and hold its own fields first, and the members are
resolved in the augmenting file's scope, which is where their names are
written. An augmentation naming a module with no source here (`node:path`),
an interface that module does not declare, or an interface with type
parameters (two sets of arguments are two layouts and neither is the one this
adds to) is refused naming which. `merge_augment_types.ts` and
`merge_augment_lib.ts` pin it.

The other half, an augmentation that **adds an export**, is refused, and the
refusal lives in the declaration pass rather than beside every other statement
refusal. `refuse_augmentations` in `crates/ferrits/src/infer/decl.rs` runs
there because imports are bound in the pass above the typecheck and that pass
returns on its first error, so a refusal in `tc_stmt` never fires for a file
whose import also failed. That ordering is what made `declare module` look as
though it were read and ignored for as long as it did: a program that also
imported the augmented name was told only that `twice` is not exported. A
declaration file is left alone in both cases, `declare module "x"` there being
how a package with no types of its own is described.

## The guard, and what a polyfill does

A shipped polyfill guards its own writes, so `ext_writes` finds one wherever it
is written: inside `"m" in X.prototype || (X.prototype.m = f)`, inside the `if`
a minifier turned into that, inside a `?:` or a sequence. What the guard
decides is whether the assignment *runs*, and it emits nothing either way: the
body is a function of its own, and the member it defines is the program's from
the moment it is written.

`"m" in X.prototype` and `"x" in globalThis` are answered from the resolved
surface rather than from the table alone, so a member the program declared two
lines up reads as present. Neither side of that is a value here, so it is read
before either is typed. `tests/modules/polyfill/` keeps a real bundle's shape
working, and `"push" in Array.prototype` answers `true`, which it did not
before: that arm reached `Array` as a value and refused.

The builder asks `ext_members`, which is the declarations, and not
`ext_instances`, which is the calls, so a write emits nothing whether or not
anything calls the member. Asking the second compiled a shim on its own into a
store through a prototype object that is not there.

## A property is computed, never stored

`count: number` on a builtin surface, or the `get count(): number` that
declares the same thing, is backed by
`Object.defineProperty(Array.prototype, "count", { get() { ... } })`. That is
the one shape JavaScript has for giving a prototype an accessor, so it is the
one a program writes; the read is a call to the getter with the receiver as its
only argument and the write a call to the setter with the value beside it. A
getter with no setter beside it refuses the write, which is what a module in
strict mode throws on. A member declared as a method and written with a
descriptor, or declared as a property and written with an assignment, is
refused naming both spellings. `merge_global_property.ts` pins the read and
the write and `merge_global_property_ro.ts` the refusal.

A *stored* property is impossible: the layout is fixed, so there is no slot to
add. `Array.prototype.count = 5` under a `count: number` declaration is told
that a computed property is read through a getter and that a layout here has
no slot. Swift's rule for its own extensions is a computed property and never
a stored one, and that is exactly the line here.

`p?: T` on a computed property is `T | undefined` and nothing else. A stored
property's `?` is a presence bit in a layout, which is why this was once
refused; a computed one has no slot, so the question never reaches a layout
and `?` means what `tsc` means by it everywhere. `merge_global_optional.ts`
reads `xs.last` as a `number | undefined` and `empty.last` as `undefined`.

## A coroutine body

`async function`, `function*` and `async function*` all work as a member's
body. A coroutine's arguments travel in a frame that a spawner packs, and the
receiver takes slot zero, which is all a class method's spawner ever needed
from it: `build_coroutine` and `spawner_for` take the receiver's *type* rather
than a class name, and an extension's is a `number[]` where a method's is a
`Ty::Class`. One parameter each, not a third spawner. The declaration says
`Promise<T>` and the body answers a `T`, so the return is unwrapped the way a
`function`'s is. `merge_global_async.ts` pins it.

A getter may be a coroutine too. Reading the property *is* the call that makes
the promise, and `await x.p` is how a program waits for one; the declaration
says `Promise<T>`, the body answers a `T`, and it is the same `unwrap_async` a
method's body goes through. What the read of one is worth is not what the
signature says, an `async` getter's body answering a `T` where the read gives a
`Promise<T>`, so `extend::accessor_result` is the one function that says which,
and both the checker and the builder read it. Two answers there would be a
value read at the wrong type. `merge_global_async_prop.ts` pins it.

A setter may not. `x.p = v` is a statement and answers nothing, so a promise a
setter made would have nowhere to go and nothing could wait for it.
`merge_global_async_setter.ts` pins the refusal.

## What is refused, and one laxness

Each refusal below was probed against the compiler and names itself.

- **A declaration with no body**, on an instance surface, a static or a
  global, for the measurement above: `tsc` accepts it and both engines throw.
- **A module augmentation adding an export.** `declare module "node:path" {
  export function twice(p: string): string }` is clean under `tsc --strict`
  and then `SyntaxError: The requested module 'node:path' does not provide an
  export named 'twice'` under node and `Export named 'twice' not found in
  module 'node:path'` under bun. There is no behaviour to match.
- **A namespace carrying a value.** node cannot run one either:
  `SyntaxError [ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX]: TypeScript namespace
  declaration is not supported in strip-only mode`. bun runs it. It is refused
  as a statement outside the supported subset rather than by name, and
  `merge_namespace.ts` pins that.
- **A stored property**, for the layout, and **a coroutine setter**, for the
  assignment, both above.
- **An unguarded assignment to a member the table has built**, and **two
  declarations or two bodies for one new member**, both above.
- **An augmentation of a module with no source here, of an interface the
  module does not declare, or of one with type parameters**, above.

One laxness goes the other way. `tsc` types `this` on `Number` as the wrapper
object and this compiler has no wrapper type, so `this * 2` inside a
`Number.prototype` extension compiles here and is TS2362 there.
`merge_global_number.ts` writes `this.valueOf() * 2`, which both accept.
Closing it means a wrapper type nothing else wants, so it is written down
rather than fixed.

## The gate

`tests/types/merge_*.ts` under `just types`, one program per shape, where a
refusal is a `// ferrits-refuses:` line the fixture carries and a program that
builds is checked against `tsc`. `just types` fails in both directions: a
refusal that stops firing is a line to delete rather than a silent pass.
`tests/modules/extension/` and `tests/modules/polyfill/` are the package shapes
under `just conformance`, byte-identical against node. `@types/node` is pinned
in `package.json` and is sometimes behind node itself; where it is, the
fixture says so rather than working around it.

## What is left

The `this`-on-`Number` laxness above, written down rather than fixed.

A program cannot supply a body for a member the table declares and has not
built: the table's `Todo` wins the lookup, so a polyfill for one is told the
member is not built yet rather than getting its own body. `surface_has` treats
an unbuilt member as absent, which is why the declaration is accepted, and
`api::method` treats it as present, which is why the call never reaches it.
Closing that would make a `Todo` the one place a program's body beats the
table.

A `namespace` is refused whatever it holds, one carrying only types
included, so namespace merging has nothing to merge. The value-carrying form
stays refused for as long as node refuses it; the types-only form node strips
and this compiler does not read.

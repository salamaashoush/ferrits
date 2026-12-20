# Classes and the closed world

A class here is a nominal layout: its fields have fixed offsets, its methods
are direct calls unless the whole program shows that more than one
implementation could answer, and `instanceof` is a comparison against a
constant. All of that rests on one assumption, that the set of classes is
closed when the program is compiled. A dependency writing to a prototype or to
the global object asks that assumption to be given up, and this document is
about what the assumption is worth and why it is kept. The answer, measured on
`benchmarks/dispatch/`, is that giving it up would make a method call about
7.6 times slower for every program, to support a construct no reachable file
in a tree of 518 packages uses.

## What a class is at the machine level

**A class is a name and a row.** `Ty::Class` carries the name; `ClassInfo` in
`crates/ferrits/src/infer/mod.rs` carries everything else: the base, the fields
in alphabetical order, the methods, the `vslots` list, and one boolean called
`polymorphic`.

**`polymorphic` is set by inheritance and by nothing else.** `define_classes`
in `crates/ferrits/src/infer/decl.rs` walks the classes the program declares,
and for each one carrying `extends` marks both ends. A class nobody extends
and which extends nobody stays false. That boolean is the whole of the
closed-world assumption, and everything below is downstream of it.

**A false `polymorphic` is a layout with nothing in front of it.** The emitter
pushes a `ptr` into the struct only when the flag is set, and `field_bias`
shifts every field index by one to match. `benchmarks/dispatch/field_mono.ts`
and `field_poly.ts` differ by one empty subclass that is never instantiated,
and `ferrits build --emit llvm-ir` shows the difference:

```
%C.Point = type { i64, i64 }         field_mono.ts
%C.Point = type { ptr, i64, i64 }    field_poly.ts
```

Sixteen bytes to twenty-four, from a class the program never makes. A
subclass's layout begins with its base's and fields are alphabetical, and
both are load-bearing: anything that adds a word to a class has to preserve
"a derived pointer is a base pointer", or `instanceof`, the release and every
inherited field read are wrong at once. A layout change is gated by `just rc`
and `just sanitize` rather than by `cargo build`, because two of the three
places that agree about a class's size (`finish_layouts`, the emitter's
struct, `field_bias`) is a build that compiles and frees the wrong bytes.

Class families whose potentially absent enumerable fields are observed by key
enumeration or property copying also reserve presence words after the vtable and before data fields. Every member of an affected
family reserves the same number of words, including space for the largest
layout. Base and derived accesses therefore retain constant offsets. The
emitter, size calculation, copy path and alias metadata use that shared
layout. Families without such fields retain their existing representation.
An uninitialized optional field is created by its constructor; a TypeScript
`declare` field is not. Assignment sets its bit and deletion clears it.
Runtime reinsertion order and deletion of fields whose types exclude undefined
remain outside this representation's current coverage.

**The vtable is release-first.** The emitter writes
`@vt.C = [ptr @ts.drop.C.C, ptr @ts.fin.C.C, ...methods]`. Slot zero is the
exact release and slot one the same work with the count already spent,
because a base-typed pointer has to run the derived class's release either way
or it frees the wrong fields and hands the allocator the wrong size. There are
two entries rather than one because the count is the same instruction for
every class in the hierarchy and the fields are not: `emit_release`
decrements inline and reaches the vtable only on the release that takes the
count to zero. The first two words are the layout Rust gives a `dyn Trait`
(`drop_in_place`, size, align, then the methods) minus the two a class already
knows. A getter and a setter are vtable slots too, `VSlot` being what the
table holds; a `#private` member never is, a subclass being unable to reach
it.

**`instanceof` is an identity test against a constant.** The emitter loads
field zero and compares it against `@vt.C` for every descendant of the named
class, because every class that can answer yes is known. Rust cannot write
that test: its own documentation says comparing vtable pointers is
unreliable, vtables being duplicated across codegen units. One module for the
whole program is what buys it. A value already typed as a `Circle` is one and
a value of an unrelated class can never become one, so both fold to a
constant; what is left is a value typed as a base that might be a subclass.
Taking the branch narrows the value. `null` is not an instance of anything,
so a type that admits it keeps a test where a type that does not pays
nothing.

**A method call is direct unless more than one implementation could answer
it.** `virtual_slot` in `crates/ferrits/src/build/call.rs` is the load-bearing
function:

```rust
if !ci.polymorphic { return None; }
if Infer::method_impls(self.a, class, prop).len() < 2 { return None; }
```

`None` becomes `Callee::Static` and LLVM inlines it. `Some` becomes
`Callee::Virtual`, and where the set is two or three the emitter turns that
into a compare against each implementation and a direct call to it, the last
arm needing no test because nothing can add one after the compile. Nothing
marks a method `final`; the answer is computed from the whole program every
time. Asking per member rather than per class is what keeps an inherited
method direct: a hierarchy usually overrides a few of its methods, and
`superchain`, four classes deep with `super` at every link, has no virtual
call in it at all.

**Only a class something constructs can be a receiver.** Dispatch asks which
classes a reachable body has a `New` on, not which ones exist, so eight
levels of overrides whose leaf is the only thing anyone builds is one
implementation rather than eight. `descendants` filters to the live ones for
the same reason, which also makes the identity tests shorter, and a class
nothing builds is not emitted at all (see
[optimisations.md](optimisations.md) on what that saved). `Error` and
`CancellationError` are live whenever they exist, their instances being built
by the runtime rather than by any `New`.

`virtual_slot` is whole-program, and quietly: it reads `class_order`, which is
every class in every module the loader collected. A change that makes a class
visible without collecting its subclasses answers `None` for a class that has
one, and the call goes direct to the base's method on a derived receiver, with
no assertion on that path. A synthesised class has to mark its base
polymorphic itself, because `define_classes` walks only the classes the
program declares; `Error` and `CancellationError` each do so by hand, and a
third that forgot would get a layout without the header word and a vtable
store past the end of it.

## What the closed world is worth

`benchmarks/dispatch/run.sh` is ten programs in pairs, otherwise identical and
printing the same checksum, and the runner compares every checksum against
node. Inner-loop milliseconds, `--release`, load average 1.21:

```
case            ferrits       bun      node
mono                85       124       477
poly                84       125       478
mixed               84       177       494
field_mono          72       146       190
field_poly          72       146       191
alloc               78        82       201
alloc_poly          82        82       202
accessor            56        63       278
superchain          18        57        26
isinstance          26        49       244
```

The same ten programs on the commit before this work, built from a
`git archive` of it so the figure is measured rather than remembered:

```
mono 115   poly 639   mixed 641   field_mono 72   field_poly 72
alloc 77   alloc_poly 180   accessor 78   superchain 106   isinstance 115
```

**`poly` went from 639 to 84, and it is the same program.** Three assumptions
were in the way, each cheaper to make than to guard against.

Dispatch asked the wrong question: `virtual_slot` tested whether a class has
any subclass, not whether one overrides the method being called, so an
inherited method went through the vtable for no reason. It asks per member
now.

The release went through the vtable on every reference, not on the last one.
A borrowed receiver's decrement was an indirect call the optimiser could not
see through: it spilled the accumulator around it every iteration and could
not pair it with the increment three instructions earlier. The count is
decremented at the release site now and only the release that reaches zero
calls anything.

A virtual call was assumed to unwind, so it was an `invoke`, so it could not
be turned into a compare and direct calls. The implementations are known, so
they join the unwinding fixpoint like any direct call
([unwinding.md](unwinding.md)), and a hierarchy whose methods do not throw
keeps `nounwind`.

With those three, a call with two or three implementations becomes a compare
and direct calls, and both arms inline. On `poly` LLVM folds the whole
dispatch into one multiply:

```
mov    (%rdi),%rcx                          # the vtable
cmp    %rdx,0x10(%rcx)                      # is it Shape.area?
sete   %r13b
cvtsi2sdq 0x8(%rdi),%xmm1                   # both arms, inlined
mulsd  (%r15,%r12,8),%xmm1                  # times 2.0 or 3.0, by the flag
addsd  %xmm1,%xmm0
```

**Then the counting was the whole of what was left.** `perf stat` put all of
it in instruction count rather than misprediction or memory: 6.3 cycles an
iteration at an IPC above 5, no cache misses, 13,340 branch misses in 100
million. Ten of the thirty-odd instructions were an increment and a decrement
of a reference the array held throughout. `mark_element_borrows` gave up at
the first call, because a callee might splice the container; what decides
whether a borrow survives a call is the container and not the callee, and an
array this body made and never let out cannot be reached by anything, which
is what `confined` tests ([refcount.md](refcount.md)). `accessor` went 78 to
56 and `isinstance` 115 to 26 on that alone.

Two readings of the table are worth keeping. `field_mono` and `field_poly`
are a tie and always were: the vtable pointer costs 112 bytes of binary and
nothing measurable on field access, so it was never the expense, losing the
direct call was. And every row beats node and nine of the ten beat bun, where
four beat neither before. `alloc_poly` is the tenth and is a tie at 82, which
is what a polymorphic allocation costs once the finaliser is reached by a
compare, the remaining four milliseconds over `alloc` being the header word.
bun is flat at 124 and 125 because JavaScriptCore's inline cache does at run
time what `method_impls` does at compile time, and pays 177 on `mixed` where a
second target arrives; this pays nothing there, because both targets are
compiled in.

**The assumption is nearly always true.** Over every example and benchmark in
the repository, counted from the MIR at the time of the measurement:

```
programs compiled              166
with at least one method call   11
with any virtual call at all     4
method call sites, direct       32
method call sites, virtual       9
```

The four programs holding all nine virtual calls are the four written to test
inheritance.

## The class surface

Inheritance at any depth, `super` calls and `super.v` for an accessor, read
or written, getters and setters under every compound operator and `++`, static
members and static blocks, `#private` fields,
methods and statics, parameter properties, a field's type read from its
initialiser, `this` inside an arrow written in a class body, `abstract` at
every level including accessors, class expressions, and `instanceof` with
the narrowing it buys. `interface B extends A` works at any depth, over
several bases, and with a base declared below the interface that extends it;
the base's names come first and in its own order, which is what `Object.keys`
and `JSON.stringify` print, and a name declared again has to be the same type,
one layout having one slot for a name.

`tests/conformance/class_surface.ts` is one line of output per thing that can
be got wrong, and five of its lines were once wrong and silent. A static method
returning a number handed back an integer's bits read as a double. A `#private`
field's initialiser never ran. An overridden getter or setter was reached
through the base's. And a class with an `abstract` member emitted a module that
would not assemble. None is reachable from a program that does
not use that exact member, which is what let them sit.

A compound assignment through a setter reads through the getter once and
hands the setter the result, the receiver evaluated once, so `next().n += 1`
calls `next` once; a logical one calls the setter only where its test says to
and answers what it read where it does not. `super.v = x` calls the base's
setter on this instance and never goes through the vtable, the same as the
read. `tests/conformance/accessor_compound.ts` has each operator, static and
instance, through an override, and the typed-array compounds beside them.

A conditional over two classes in one hierarchy joins to their common base
rather than to a union nothing can build, so `cond ? new Left(i) : new
Right(i)` types. A spread claims its source's fields in the order they
enumerate rather than in layout order, so `{ ...p }` for an `{ x, y, tag }`
writes `x, y, tag` and agrees with every literal of the same shape.

## A class is a value, and its statics go with it

A static is resolved while compiling wherever the class is known, and that
is still the whole of the common case. A field of a module's class is a
module global and a static method that never reads `this` is a free function
taking no receiver. `tests/conformance/class_static_accessors.ts` and
twenty-eight other fixtures over statics and class values emit the module
they emitted before any of what follows.

**A static that reads `this` takes the class as its receiver.** `this` in a
static method, accessor, initialiser or block is the class it was reached
through, which is how `static make() { return new this() }` on a base makes
the subclass it was called on. The signature carries the receiver the way a
`function f(this: T)` does, the call hands it over ahead of the arguments,
and a body that does not read it is unchanged. The receiver is typed as the
declaring class's constructor, so a class below with a constructor of its own
arrives through the adapter a `typeof Base` already holds it in.

**Which class a value is, is which entry it carries.** Every class has one
`ts.<class>.construct`, and a constructor value keeps it under whatever
adapter it crossed in, so `ts_class_is` is the compare `instanceof` makes
against a vtable. `Analysis::static_arms` asks, for a value typed `typeof S`,
what a name resolves to on `S` and on every class under it, and groups the
answers. One group is a static nothing below declares again, read as `S`'s
own with nothing asked of the value. More than one is a compare a class, the
group naming the most classes being what is left when the others have said
no. That replaced a refusal: a `typeof Base` that might be a subclass
declaring the static again used to stop the build.

**A class written in a function keeps its statics on its constructor.** Such
a class is evaluated each time the function runs, and each evaluation is a
class of its own in JavaScript, so one global a class key gave two calls of a
factory one counter between them. The static initialisers of such a class had
also never run: `static n = 5` read back zero, with no error. The fields are
slots of the constructor's environment now, after what it captured, written
where the class expression is evaluated and in the order they are written,
with the new constructor as `this`. A static body reaches the captures of the
evaluation it belongs to through its receiver.

**Inheritance is the base constructor the environment already holds.** A
class over `extends factory()` keeps the constructor that call made in a
fixed slot, the one after the slot naming itself, so `ts_class_base` reads it
off a class it cannot name. `Derived.x` where the factory's class declares
`x` is that many bases up from `Derived`'s own constructor, a count known
while compiling, and classes the same distance below share an arm.

**A class goes where an interface of its statics is wanted, as a view.** The
relation takes a constructor into a layout the way it takes a class instance,
`data_member` and `bound_method` answering from the statics first and from
what was assigned onto the function after. The witness entry reads through
the same path a by-name read takes, with the value the view holds as the
receiver, so `interface Described { label: string; describe(): string }`
handed `Small` reads `Small.label` and calls `Small.describe` with `Small` as
`this`. A member the constructor's type declares and nothing provides reads
`undefined` where its type admits it and stops otherwise, which
`contract.md` lists.

Four things are refused by name instead of answered. A store through a
class that inherits a static makes it that class's own property in
JavaScript and leaves the base's alone, and a class here has the slots it
declares, so `Sub.n = 5` and `this.n += 1` with a `Sub` that inherits `n` are
compile errors. Storing into the base's is what this compiler used to do,
silently. A static method that takes its class, read as a value and not
called, would need the body that throws where node's does, which is built
for instance methods only. A `#private` static read through a value that may
be a class below its own, where node throws. And a static with type
parameters of its own on a class written in a function, which is one body
per set of type arguments with no receiver to reach that evaluation through.
`super` in a static body stays refused as it was.

## What a member answers, where only its body says

A method with no return annotation answered `void` and a getter was refused
for having none, so `get free() { return this.limit - this.taken }` needed the
number written down twice. A signature is built where the class is declared
and no body has been typed by then, which is why `infer_member_types` is a
pass of its own rather than a line there: by the time every file is declared,
typing a body is an ordinary question.

A field with no annotation is the same question about a slot. Only a literal
could be read at declaration time, because typing an arbitrary initialiser
asks about classes and functions the declaration pass has not reached; the
later pass has them. The layout is sorted by name and every slot is one word,
so a type settled then moves no offset.

Both refusals are held rather than dropped. A getter whose body settles
nothing and a field whose initialiser says nothing are refused after the pass
has had its rounds, at the line the member was written on.

## A `readonly` field written with a literal is that literal

`readonly _tag = "Declaration"` holds the one value it was given and nothing
may write it another, so the field's type is `"Declaration"` and not `string`.
That is `tsc`'s rule, and it is what makes a class a member of a discriminated
union: the tag has to be a literal in every arm and a different one in each.
A field a program may write widens, the way a `let` does.

Only a literal written out. A name bound to one widens here, a `const` keeping
its literal type in `tsc` and not here, so answering the literal would make the
field narrower than the value it is given.

## An optional property is a property only once something writes one

A layout has a slot for `x?: number` either way, and `Object.keys` used to
read the layout, so `{ y: 2 }` answered `["x", "y"]` where node answers
`["y"]` and the printer said `{ x: undefined, y: 2 }`. A structural layout
with an optional property now carries a word of presence bits after its
fields, so no index the MIR names moves and a layout with nothing optional
pays nothing. A literal sets the bits it wrote, a store sets the bit it
wrote, a spread carries the source's word rather than its slots, and
`delete` clears it, which is the one thing `delete` removes here. A class
has none where a declared field is an own property in JavaScript whether or
not the constructor assigned it, which is every field but one written
`declare x?: T`: that defines nothing, so the class keeps the bits and every
view enumerating its objects reads them. `tests/conformance/optional_props.ts` pins all of it
against node, including the two cases that look alike and are not, a
property left out and one written as `undefined`.

`for...in` over a layout walks what `Object.keys` answers, which reads the
presence word, and `in` over an optional property reads the same bit.

`{ __proto__: v }` in an object literal is refused on exactly the spelling that
diverges. Node answers `[]` to `Object.keys` for it and `{}` to
`JSON.stringify`, where this compiler built a field; `{ __proto__ }`,
`{ __proto__() {} }` and a computed key are own properties in node too and
compile here.

## A prototype object is a class

`Object.create(P)` with `P` a module's `const` is how Effect writes a class
without `class`, at 288 sites. `infer/proto.rs` lays each `P` out as a class
whose prototype slots are `P`'s properties, stored once where `P` is declared.
Each object made out of it is a class of its own. Its fields are what the
program writes onto it, through `Object.assign(Object.create(P), {...})` or
`const o = Object.create(P)` and `o.x = v`, and it reads the rest through
`P`'s slots. Two factories over one prototype that write different properties
make two layouts, which is what an engine's hidden classes are, so a field one
of them always writes is never optional. A `P` made out of another prototype
holds its own properties at their literal types, since nothing writes them
again, and reads the rest through that one's. A function in a slot is called
with the object as its receiver. Node prints such an object without a class
name, and so does this.

A function whose `prototype` the program sets is the same mechanism from the
other side. `const F = function (this: any, v) { this.x = v }`, however it is
cast, with `F.prototype = P`, is a class whose fields are what `F` writes onto
`this` and whose slots are `P`'s. `new F(v)` allocates one and runs `F` with
it as `this`. A call that only defines such a function, sets its prototype and
returns it is that class as a value, which is `Pipeable.Class`, so `class X
extends Pipeable.Class` has a base to extend. The store to `F.prototype` still
runs, for a program that reads it back.

What a slot call still costs is the receiver: a method declared `this: View`
reads the object through a view built at entry. Interfaces over plain classes
pay the same, 421M cycles against 73M for a loop calling one method through an
interface rather than on the class.

## A downcast is tested where the subclass is needed

`x as Sub` over a base is unchecked in TypeScript, and node reads whatever
object is there. A wrong one is a wrong load here, so the assertion is tested,
and the question is where. At the cast was too early for code that relies on
node's leniency: `const t = getDeclaredTypeOfSymbol(c, s) as InterfaceType`
followed by `if (t.flags & Object)` reads a base field off a value that may be
the error type, and only the branch that then treats it as an interface needs
it to be one.

So a `const` bound to a downcast is tested at each read that needs the
subclass, and a read of a field the base declares is not tested at all. And a
field read straight through the cast, `(constraint as
PrefixUnaryExpression).operator` over a `TypeOperatorNode`, reads the field
from whichever class the object is among those under the base that declare it
with that type, an abstract declaring class included, since its subclasses
are what is made. An object that has no such field stops, where node would
answer `undefined`. `tests/conformance/field_through_sibling_cast.ts`.

## An array of a subclass is an array of its base

`tsc` takes a `Sub[]` where a `Base[]` is wanted, arrays being covariant
there, and node hands over the same array. Here too: a subclass instance is
its base's pointer, so the array crosses as itself and every read through the
wider view is sound. What is not sound is a store through it. A `Base` put
into an array made for `Sub` is read later at `Sub`'s offsets, which is memory
the object does not have.

So the crossing is recorded, `Analysis::covariant` holding each pair, and a
store through a base's view of an array that may be a subclass's is checked
against the array's own element operations: an array keeps the table it was
made with, so `ts_array_made_for` says which class it was made for and an
instance test says whether the value is one. A store whose value's static
class is already below that class emits nothing, which is nearly every store,
and a program with no such crossing emits no test at all. A store that fails
stops the program naming both classes; node would have stored it, and there
is no representation for the array afterwards.

An array of objects where a `readonly` array of a layout they each have a view
into is wanted is the other shape, `ProjectReference[]` into `readonly {
originalPath; circular }[]`. The elements are not the layout's bytes, so the
array that crosses is one of views, built where the check stage says the
target is `readonly`: nothing can store through it, so only `===` tells it from
the original.

## What a program is told

Every construct that asks for an open world is a compile error naming it,
and the message names what to write instead. `Object.setPrototypeOf` is
declared and not built: an object here has no prototype to read, to set, or
to leave off. `new.target` is the class as a value, and a class is not a
value here. `Proxy` is declared and not built. `String.prototype.x = f` with
no declaration beside it is refused as a program cannot add `x` to
`String.prototype`; the surface is fixed when the program is compiled, and
the message names the file under `crates/ferrits/src/api/` that would carry the
member. `globalThis.x = 1` with no declaration is refused the same way, with
the sentence that `typeof x`, `"x" in globalThis` and `globalThis.x` are all
answered at compile time.

With a declaration the two last become something else, and that is
[extend.md](extend.md): `declare global { interface String { x(): string } }`
beside `String.prototype.x = function () {...}` is a member the program adds,
lowered as a direct call, and `declare global { var flag: number }` beside
`globalThis.flag = 1` is a global the program owns. What a program may not
add is a stored property on a builtin, because a layout has no slot for it,
which is the line Objective-C draws too.

A runtime check written as an operator folds. `"trimStart" in
String.prototype || (String.prototype.trimStart = ...)` is the whole of
`next`'s polyfill bundle, and `in` over a prototype is answered from the API
table, so a polyfill for a member that exists compiles to nothing. The `if`,
`&&`, `||` and `?:` forms all ask `loader::fold_bool` in the loader, the
checker and the builder alike, because minified code is all operators and the
`if` half alone covered the sources and none of the bundles.
`tests/modules/polyfill/shim.js` is `next`'s own bundle in the shape it ships
in.

## How often an open world is asked for

Measured over a tree of 518 installed packages including `next`, `webpack`,
`jest`, `react`, `mongoose`, `socket.io`, `axios` and `core-js`, by
`benchmarks/dispatch/polyfills.py`, which strips comments first because every
one of thirteen matches in `axios` for `Object.prototype.<x> =` is prose
warning about prototype pollution:

```
files scanned            13393
packages                   340

prototype writes          8691
  to a package's own      8674
  to a builtin              17
    already built here       4
core-js proto exports      183
globalThis writes          178
  spelled globalThis       113
  spelled global            65
  a name this compiler      23
```

8,674 of 8,691 prototype writes are a package declaring its own class the ES5
way, `EventEmitter.prototype.on = function ...`, which is a class and not an
open world, and this compiler has classes. The seventeen that touch a builtin
are `next`'s polyfill bundle, core-js's `Function.prototype.toString`, and a
vendored `amphtml-validator`; none is on a path a node program reaches, since
`polyfill-module.js` is referenced only from `next/dist/client/` and core-js
is imported by nothing but test files. The three members that bundle
polyfilled and this compiler lacked, `Array.prototype.at`, `flat` and
`flatMap`, are built now.

The global object is used as storage far more than as a polyfill target. Of
178 writes, the frequent names are `__next_f`, `__NEXT_DATA__`,
`_N_E_STYLE_LOAD` and `__incrementalCache`: a framework keeping module state
somewhere a second copy of itself can find it. `DOMException` at 21 and
`fetch` at 19 are the only two real feature polyfills. That is the declared
global [extend.md](extend.md) builds, and it is ten times more common than a
prototype write to a builtin.

## What an open world costs, and what other compilers charge for it

A per-object property table, or a fallback dispatch on every class, was
costed rather than assumed, and the answer got firmer while it was measured.
The cost to a call that never needed it is the 639 against 84 above, and it
is not the guard and not the header word, which measure as a tie. It is that
`method_impls`, the unwinding fixpoint and the compare-and-direct-call all
rest on knowing the complete set of implementations, and an open world
removes the set rather than lengthening it: every call goes through the
vtable, every call is an `invoke`, nothing inlines. There is no partial
version, because a prototype a program can write to is a subclass that might
exist, for every class, always. The dynamic tier is not cheap when used
either: a name looked up in a `Map` and called through the closure measured
3.4 ns an iteration against a vtable's 3.2 and a direct call's 0.4, with the
lookup hoisted out of the loop.

Every other compiled runtime draws the same line, each read from a local
clone:

- **Objective-C** made monkey-patching a supported feature and still refuses
  to extend the layout. `class_addMethod` works on any class at any time;
  `class_addIvar` refuses once a class is constructed, because instances exist
  at their old size and every subclass computed its offsets from the
  superclass's. Methods open, layout closed. What the open half costs is
  `objc_msgSend` on every call: two dependent loads and seven instructions
  before the indirect call, in a function nothing inlines.
- **HotSpot** makes this compiler's assumption (`unique_concrete_method` in
  `dependencies.hpp` is `virtual_slot`'s test by another name) and keeps a
  machine for undoing it when a class loads. A JIT can throw compiled code
  away. A shipped binary cannot, which is why "assume it and deoptimise" is
  not an option here.
- **GraalVM native-image** has the constraint under the same name, the
  closed-world assumption, and the most transferable idea: its refusal
  carries the declaration that would fix it. This compiler's messages now
  name the file the member would go in.
- **Swift** infers `final` under whole-module optimisation exactly the way
  `virtual_slot` does, and has `dynamic` as the per-declaration opt-in that
  routes one method through `objc_msgSend`.
- **AssemblyScript** dispatches an override through a switch on the runtime
  type id over every override in the program, which depends on the closed
  world more than a vtable does.
- **Go** devirtualises statically and then again from a profile, as a guarded
  direct call to the hottest callee with the indirect call as the fallback.
  That is the one mechanism that keeps inlining on the hot path while staying
  correct for an open set, and it is the shape a guarded design here would
  take: `speculate` already emits it for a closed set, so what an open one
  would need is a target to fall back to, opted into per declaration.
- **Porffor** took the opposite decision: every object is a hash table and
  every value carries a tag, so it supports the prototype writes this
  document is about and pays for them on every property access. **Static
  Hermes** makes finality the programmer's job with `@Hermes.final`, and its
  `Function.prototype.toString` answering `"[bytecode]"` is the kind of silent
  approximation this project's contract forbids.

## A class over a runtime value

`class Tick extends Event` and `class Clock extends EventTarget` extend a
value the runtime lays out rather than a class, and the instance *is* that
value: a `Tick` goes wherever an `Event` goes with no conversion, the base's
members answer on it through the table as they answer on any event, and a
listener handed an `Event` narrows back to `Tick` with `instanceof`. What the
class adds lives in a block of the class's own `%C.` layout, vtable first,
which the runtime value owns at a fixed offset after its `{rc, kind}` header
(`ext` in `runtime/event.c`) and releases through slot zero of that vtable
when it dies. The alternative, the block as the instance with the event as a
field, was ruled out by ownership rather than by cost: an event dispatched
as an `Event` outlives every name the program gave its class, and a
listener's `instanceof` has to find the class's block from the event, so the
event is what has to own it.

Three places carry it, and the rest of the compiler treats the class as a
class. `rc::native_base` answers the counting pair from the type alone, being
asked from the sum encodings and the element operations where no analysis is
at hand; it is filled per compilation by `infer::analyze`. The emitter's
`block_of` is the one place a field address or a vtable is read through the
value, for a field load or store, a virtual call and `instanceof`, where a
value the runtime made has no block and so is an instance of no class. And
`RValue::NativeNew` makes the value blank, allocates the block exactly as
`new` would and hands it over; the constructor then runs on the value as on
any object, and `super(type, options)` is `ts_event_init` filling the event
in rather than making one, `ts_event_new` being blank plus init. A chain with
no constructor takes what `new Event` takes.

A member of the value redeclared by the class is refused by name
(`t_native_override.ts`): a call through `EventTarget` goes to the runtime's
`dispatchEvent`, so an override would run on some calls and not others. A
target's block is walked by the cycle collector with its registrations,
which `tests/leaks/event_subclass.ts` holds flat for a listener stored in a
field that captured the target; an event's is not walked, events not being.

## What is left

A layout whose values were made in orders that disagree carries one word per
value saying which, and a layout whose order only the run knows keeps it as a
list per value, which `types.md` has; `console.table` and `Object.assign` into
a new object read either. Nothing else: an open world is costed at 7.6x on every method
call in every program, for a feature no reachable file in 518 packages uses.

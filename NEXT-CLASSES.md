# Prompt: classes, prototypes, and what an open world costs a closed compiler

Paste this as the next task. Nothing here is blocked on a library or on a
decision someone else has to make. What it is blocked on is a number, and the
number is now measured: `benchmarks/dispatch/run.sh`.

The question underneath every item is one question. A dependency writes to a
prototype or to the global object, and this compiler has laid the program out
already. Either that is a compile error naming the construct, or the layout
stops being fixed. There is no third answer, and most of this file is about how
expensive the second one is.

## Where this stands

Rows H, M, N and AV of `ROADMAP.md` are built: inheritance with vtables,
getters and setters, statics, `#private` fields, class expressions,
`instanceof` and the narrowing it buys, `interface B extends A` at any depth.
This is what those amount to at the machine level.

**A class is a name and a row.** `Ty::Class` carries the name;
`ClassInfo` (`src/infer/mod.rs:87`) carries everything else: the base, the
fields in alphabetical order, the methods, the `vslots` list, and one boolean
called `polymorphic`.

**`polymorphic` is set by inheritance and by nothing else.**
`define_classes` (`src/infer/decl.rs:2573`) walks the classes the program
declares, and for each one carrying `extends` it marks both ends. A class
nobody extends and which extends nobody stays false. That boolean is the whole
of the closed-world assumption, and everything below is downstream of it.

**A false `polymorphic` is a layout with nothing in front of it.**
`emit.rs:371` pushes a `ptr` into the struct only when the flag is set, and
`field_bias` (`emit.rs:2301`) shifts every field index by one to match.
Measured on `benchmarks/dispatch/field_mono.ts` against `field_poly.ts`, which
differ by one empty subclass that is never instantiated:

```
$ ./target/release/tsllvm emit --unchecked-index benchmarks/dispatch/field_mono.ts | grep '^%C.Point'
%C.Point = type { i64, i64 }
$ ./target/release/tsllvm emit --unchecked-index benchmarks/dispatch/field_poly.ts | grep '^%C.Point'
%C.Point = type { ptr, i64, i64 }
```

Sixteen bytes to twenty-four, from a class the program never makes.

**The vtable is release-first.** `emit.rs:394` writes
`@vt.C = [ptr @ts.drop.C.C, ...methods]`, slot zero being the exact release
because a base-typed pointer has to run the derived class's or it frees the
wrong fields and hands the allocator the wrong size. That is the same layout
Rust gives a `dyn Trait` (`drop_in_place`, size, align, then the methods, in
`library/core/src/ptr/metadata.rs:141`) minus the two words a class already
knows.

**`instanceof` is an identity test against a constant.** `emit.rs:2356` loads
field zero and compares it against `@vt.C` for every descendant of the named
class, because every class that can answer yes is known here. Rust cannot write
that test: its own documentation says comparing vtable pointers is unreliable,
vtables being duplicated across codegen units and deduplicated within one. One
module for the whole program is what buys it.

**A method call is direct unless class hierarchy analysis says otherwise.**
This is the load-bearing function, `virtual_slot` (`src/build/call.rs:81`):

```rust
if !ci.polymorphic { return None; }
let derived = self.a.class_order.iter()
    .any(|n| n != class && Infer::derives_from(self.a, n, class));
if !derived { return None; }
```

`None` becomes `Callee::Static` at `call.rs:1920` and LLVM inlines it. `Some`
becomes `Callee::Virtual` and `emit.rs:3231` writes the load, the index and the
indirect call. Nothing marks a method `final`; the answer is computed from the
whole program every time.

**A release is virtual too.** `emit.rs:2068`: a polymorphic class is released
through slot zero of its own vtable, because the static type may be a base. So
making a class polymorphic makes both its calls and its frees indirect, which
is why the loop below has two indirect calls in it and not one.

## What the closed world is worth

There was no number for any of this. There is now, and the pairs are otherwise
identical programs printing the same checksum.

```
$ RUNS=5 ./benchmarks/dispatch/run.sh        # load average 1.16
case            tsllvm       bun      node   bytes   checks
mono               116       124       478   39616   ok
poly               639       125       477   39784   ok
mixed              641       177       494   39896   ok
field_mono          72       144       187   27176   ok
field_poly          73       142       191   27248   ok

case         call sites
mono         virtual 0, direct to a method 1
poly         virtual 1, direct to a method 0
mixed        virtual 1, direct to a method 0
```

`mono` and `poly` differ by one subclass, declared and never instantiated.
Every receiver in both is a `Shape`, every answer is identical, and the second
is **5.5 times slower**. That is the price of the closed world, and it is worth
being exact about where it goes, because the indirect branch is the small half.

```
$ objdump -d mono.bin | grep -A2 cvtsi2sdq        # the whole loop body
cvtsi2sdq (%rcx),%xmm0
addsd  %xmm0,%xmm0
addsd  %xmm0,%xmm1

$ objdump -d poly.bin                             # the same loop
mov    (%r12),%rax
call   *0x8(%rax)          # area, through slot 1
mov    (%r12),%rax
call   *(%rax)             # the release, through slot 0
```

`area()` is `cvtsi2sdq; addsd; ret` either way. Inlined it is two instructions
in the loop; called it is a function the optimiser cannot see into, so the
reference counting that folded into a compare and a branch becomes a second
indirect call. Swift's own optimisation guide says the same thing without the
number: dynamic dispatch is slower than a direct call "because it prevents many
compiler optimizations in addition to the overhead of performing the indirect
call itself" (`docs/OptimizationTips.rst`).

Two more readings of that table matter.

**`field_mono` and `field_poly` are a tie.** The header word costs 72 bytes of
binary and nothing measurable on field access. The vtable pointer is not the
expense; losing the direct call is.

**`poly` is slower than node.** 639 against 477. A program this compiler wins
by four times with class hierarchy analysis, it loses without it. bun is flat
at 124 and 125, because JavaScriptCore's inline cache does at run time what
`virtual_slot` does at compile time, and pays 177 on `mixed` where a second
target arrives. That is the honest shape of the tradeoff: an engine with a
profile degrades gracefully, and an ahead-of-time compiler that gave up its
assumption has nothing to degrade to.

**And the assumption is nearly always true.** Over every example and benchmark
in the repository:

```
$ for f in examples/**/*.ts benchmarks/{suite,micro}/*.ts; do
    ./target/release/tsllvm --emit-mir --unchecked-index "$f" 2>/dev/null; done \
  | grep -cE 'call Virtual|call Static\("@ts\.[A-Z]'
programs compiled              166
with at least one method call   11
with any virtual call at all     4
method call sites, direct       32
method call sites, virtual       9
```

Thirty-two of forty-one method call sites are direct, and the four programs
holding all nine virtual ones are the four written to test inheritance:
`classes.ts`, `class_members.ts`, `error_subclass.ts`, `instanceof.ts`. Every
other program in the repository would pay the 5.5x for a feature it never uses.

## What a program is told today

Every construct in the brief was run rather than read. Six of the seven are
compile errors, which is the contract holding. Two things that are not in that
list are divergences, and both were found this way.

```
$ tsllvm build p.ts
String.prototype.trimLeft = function () {...}   error: `String` is not defined
Array.prototype.at = function (i) {...}         error: `Array` is not defined
globalThis.fetch = myFetch                      error: `globalThis` is not defined
Object.defineProperty(obj, 'x', {...})          error: `Object.defineProperty` is declared
                                                       but not implemented yet
Object.setPrototypeOf(a, b)                     error: `Object.setPrototypeOf` is not supported
obj.__proto__ = other                           error: `unknown` has no property `__proto__`
delete (o as any).x                             error: `delete` is only defined on a
                                                       declared property here
A.prototype.m = function () {...}               error: `A` has no static `prototype`
```

**The refusals are right and four of the messages are not.** `String` and
`Array` are refused as undefined identifiers, and the error then cascades:
`String.prototype` reports "`number` has no property `prototype`", the `number`
being a fallback type the program never wrote. One line of source produces nine
errors, none of which says what the program actually did. The contract asks for
a compile error naming the construct, and "`String` is not defined" names a
binding. `Object.setPrototypeOf` is the message the other four should read
like.

**Divergence found and fixed: `{ __proto__: v }` in an object literal.**

```ts
const o = { x: 1, __proto__: { y: 2 } }
console.log(Object.keys(o)); console.log(JSON.stringify(o)); console.log(o)
```

```
node     [ 'x' ]                   {"x":1}                       { x: 1 }
tsllvm   [ 'x', '__proto__' ]      {"x":1,"__proto__":{"y":2}}   { x: 1, ['__proto__']: {...} }
```

Written out, `__proto__:` sets the prototype and is not an own property at all.
This compiler made it a field. `src/loader.rs:891` already refuses the same key
in an imported JSON file, where it means the opposite, and the object-literal
half was never covered. It is refused now (`src/infer/expr.rs:888`), on exactly
the spelling that diverges: node was enumerated first, and the shorthand
`{ __proto__ }`, the method `{ __proto__() {} }` and a computed key are all own
properties in node and were already right here.
`examples/conformance/proto_key.ts` pins the three that agree. It carries a
`bun-diverges` line because bun sets the prototype for the shorthand too, which
the standard does not.

**Divergence found and not fixed: an optional property is always an own
property.** This is a design decision rather than an oversight, so it belongs
in this file rather than in a patch.

```ts
const o: { x?: number; y: number } = { y: 2 }
console.log(Object.keys(o)); console.log(o)
```

```
node     [ 'y' ]              { y: 2 }
tsllvm   [ 'x', 'y' ]         { x: undefined, y: 2 }
```

A layout has a slot for `x` whether or not anything was assigned to it, and
`Object.keys` and `console.log` both read the layout. `JSON.stringify` agrees
with node by accident, skipping `undefined` as the standard requires.

`delete` rests on this. `ROADMAP.md` lists `delete` as refused, and it is
refused for a property the layout must have; for one that admits `undefined` it
compiles to a store, on the reasoning written at `src/infer/expr.rs:392` that
"a `delete` and an `undefined` store say the same thing and are observable the
same way". They are not: `Object.keys` and `console.log` tell them apart. The
premise is what is wrong, not the lowering.

Three ways out, in increasing cost. Refuse `delete` on an optional property
too, which is honest and loses a construct that works for `JSON.stringify`.
Give an optional field a presence bit, one bit per optional field in a header
word, read by the three walks that enumerate (`Object.keys`, the printer,
`JSON.stringify`) and by nothing on the hot path. Or write it down in
`ROADMAP.md`'s named divergences and leave it. The middle one is cheap because
the readers are already a fixed set of three and the compiler emits all three
from the static type.

## What other compiled languages charge for extension

Every claim here is from a local clone, named.

**Objective-C is the one that made monkey-patching a supported feature, and it
refuses to extend the layout.** `class_addMethod` works on any class at any
time (`objc4/runtime/objc-runtime-new.mm:5494`). `class_addIvar` does not:

```c
// Can only add ivars to in-construction classes.
if (!(cls->data()->flags & RW_CONSTRUCTING)) {
    return NO;
}
```

Instances already exist at their old size and every subclass computed its
offsets from the superclass's. **Methods are open, layout is closed.** That is
the same line this design has to draw, drawn by the runtime with the strongest
possible reason to draw it elsewhere.

What the open half costs is every call. `objc_msgSend`'s fast path
(`Messengers.subproj/objc-msg-x86_64.s:429`) is: load the isa, mask the
selector against `cache.mask`, shift, add `cache.buckets`, load the bucket,
compare, branch, then jump. Two dependent loads and seven instructions before
the indirect call, in a function nothing inlines, on every call in the program.
Strictly more than the vtable load and indexed load this compiler emits, and
that is the price list for `class_addMethod`.

**HotSpot makes the same assumption this compiler makes, and keeps a machine
for undoing it.** `unique_concrete_method` in
`src/hotspot/share/code/dependencies.hpp:147` is `virtual_slot`'s test by
another name. The header says why the rest of the file exists:

> Dependencies represent assertions (approximate invariants) within the runtime
> system ... Compiled code which relies on such assertions must be discarded if
> they are overturned by changes in the runtime system ... We are willing to
> perform expensive recovery operations when they are overturned. The benefit,
> of course, is performing optimistic optimizations (!) on the object code.

A JIT can throw away compiled code when a class loads. **A shipped binary
cannot.** That asymmetry is the whole argument, stated by the implementation
that pays for it, and it is why "assume it, and deoptimise if wrong" is not on
the list below.

**GraalVM native-image is the closest analogue and has the most transferable
idea.** `NativeImageBasics.md:193`: "Once a native image is built, no new
elements can be added at run time ... We refer to this constraint as the
closed-world assumption." What is worth copying is not the constraint, which
this compiler already has, but the shape of the refusal
(`MissingRegistrationUtils.java:174`):

> Cannot access field X. To allow this operation, add the following to the
> 'reflection' section of 'reachability-metadata.json' and rebuild the native
> image: `{...}`

**The error carries the declaration that would fix it.** Ours name the
construct; none of them names the line the user would write. That is a small
change with a large effect, and it is on the work list below.

**Swift infers `final` exactly the way `virtual_slot` does, and says so.**
`docs/OptimizationTips.rst`: under whole-module optimisation "the optimizer can
then infer `final` by automatically discovering all potentially overriding
declarations." Swift also has the per-declaration opt-in this design might
want. `dynamic` on a method routes it through `objc_msgSend` rather than the
vtable, so the cost lands on the declarations that asked for it.

**AssemblyScript is a second whole-program compiler of this language family,
and its dispatch depends on the closed world more than a vtable does.** An
override stub switches on the object's runtime type id and calls the matching
override directly (`src/compiler.ts:6737`), the arms coming from
`resolveOverrides`, which enumerates every override in the program. There is no
arm to write for a method that might be added later. It also has `@final` as an
annotation and a diagnostic, "Class '{0}' is final and cannot be extended",
which is finality as a declaration rather than an inference. Inference is
better: nothing to write and nothing to get wrong.

**Go devirtualises statically and then again from a profile**, the second as a
guarded direct call to the hottest callee with the indirect call as the
fallback (`src/cmd/compile/internal/devirtualize/pgo.go`). That is the one
mechanism on this list that keeps inlining on the hot path while staying
correct for an open set of targets, and it is the shape any guarded design here
would take. Its itab (`src/internal/abi/iface.go:17`) is interface type,
concrete type, a hash, then the functions.

**Porffor took the opposite decision and shows what it costs.** It is an
ahead-of-time compiler for JavaScript that keeps the dynamic object model:
every object is a real hash table (`compiler/builtins/_internal_hashtable.ts`),
every value carries a runtime tag, and `Porffor.type(value)` is asked on paths
this compiler answers at compile time. It supports the prototype writes this
file is about. It pays for them on every property access in the program, which
is the same bill Objective-C sends and the same one item 4 below sends.

**Static Hermes makes finality the programmer's job**, `@Hermes.final` on a
method (`doc/TypedLanguage.md:104`), with nominally typed classes and no CHA.
It also shows the failure mode this project's contract exists to prevent:
`Function.prototype.toString` returns `"[bytecode]"` rather than the source,
"due to AOT compilation to bytecode" (`doc/Features.md:83`). That is an
approximation nobody can detect from inside the program, which is exactly what
"the alternative to a divergence is stopping" forbids.

## How often any of this fires

Measured rather than asserted, over a tree of 518 installed packages including
`next`, `webpack`, `jest`, `react`, `mongoose`, `socket.io`, `axios` and
`core-js`:

```
$ ./benchmarks/dispatch/polyfills.py <node_modules> api.json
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

**8674 of 8691 prototype writes are a package declaring its own class the ES5
way.** `EventEmitter.prototype.on = function ...` is a class, not an open
world, and this compiler has classes. Any design that treats a prototype write
as a dynamic-dispatch problem has misread 99.8 per cent of the evidence.

The seventeen that touch a builtin are worth listing because they are all of
them:

```
-      Function.prototype.toString    core-js/internals/make-built-in.js
-      Array.prototype.at             next/dist/build/polyfills/polyfill-module.js
-      Array.prototype.flat           next/dist/build/polyfills/polyfill-module.js
-      Array.prototype.flatMap        next/dist/build/polyfills/polyfill-module.js
built  Promise.prototype.finally      next/dist/build/polyfills/polyfill-module.js
built  String.prototype.trimEnd       next/dist/build/polyfills/polyfill-module.js
built  String.prototype.trimStart     next/dist/build/polyfills/polyfill-module.js
built  Promise.prototype.then         next/dist/compiled/amphtml-validator/index.js
       ... and nine `Function.prototype` and wildcard forms
```

Three qualifications, each of which makes the case for a dynamic tier weaker.

**Comments had to be stripped first.** Every one of thirteen matches in `axios`
for `Object.prototype.<x> = ` is prose warning about prototype pollution. A
scan that reports those has measured its own regular expression, which is why
`polyfills.py` strips comments and says so.

**None of the seventeen is on a path a node program reaches.**
`polyfill-module.js` is referenced only from `next/dist/client/`, and `next`'s
`main` is `./dist/server/next.js`. The rest are vendored bundles under
`next/dist/compiled/`. core-js is installed and imported by nothing but test
files and a babel bundle.

**The three genuinely missing members are the answer, not the problem.**
`Array.prototype.at`, `flat` and `flatMap` are `Todo`. Building them is a line
in `src/api/array.rs` each. A polyfill for a member that exists is dead code; a
polyfill for one that does not is a gap with a name, and naming gaps is what
the table is for.

**The global object is used as storage far more than as a polyfill target.**
Of 178 writes, the frequent names are `__next_f`, `__NEXT_DATA__`,
`_N_E_STYLE_LOAD`, `__incrementalCache`: a framework keeping module state on
`globalThis` because there is nowhere else. `DOMException` at 21 and `fetch` at
19 are the only two real feature polyfills. That is item 5's case, not item 4's,
and it is ten times more common.

## The options, costed

### 1. Refuse, naming the construct and the file

The contract's default and the baseline. Costs nothing, buys nothing, and is
already what happens for six of the seven constructs. What is wrong with it
today is only the message: "`String` is not defined" followed by eight cascaded
errors about `number`.

Work: make `String`, `Array`, `Object`, `Number`, `Promise`, `Date` and
`RegExp` known-but-refused rather than undefined, so `String.prototype.x = f`
is one error naming prototype assignment and pointing at `src/api/string.rs` as
the file that would carry the member. Take GraalVM's shape and print the line
the user would write:

```
error: a program cannot add to `String.prototype`; the surface is fixed at
       compile time. `trimLeft` is not built. To have it, add to src/api/string.rs:
           fn trimLeft() -> Str = Lower::Rt("ts_str_trim", &[Recv, Const(B(true)), Const(B(false))]);
```

This is the highest ratio of value to risk on the list and nothing else depends
on it.

### 2. Resolve it at compile time

A prototype write whose receiver and property name are both statically known is
a new method on that layout, settled before lowering. `String.prototype.trimLeft
= function () { return this.trimStart() }` becomes a member of the `String`
surface whose lowering is the function the program wrote.

What it buys: the patch costs exactly what a declared method costs, which is
nothing.

What it costs the layout: nothing, if it is restricted to methods.
Objective-C's line is the right one, and for the same reason: a data property
added to a builtin has no offset, and `Object.prototype.x = 1` would have to
appear in every layout in the program.

Why it is not first: the survey says it would fire seventeen times in 518
packages, on nothing a node program reaches, and four of those seventeen are
members that already exist. The cost is a second way for a member to enter the
API table, which `CLAUDE.md` is explicit about not wanting: "The API surface is
one table ... A member added anywhere else disagrees with it silently."
Threading a program-declared member through `infer.rs` and `build.rs` alongside
the table means `abi-check` has two sources to reconcile. Worth building when
something real needs it; the survey says nothing does yet.

### 3. Drop it at the loader

A polyfill installing a feature this compiler already has is dead code, exactly
like the bun branch the loader already drops. This is the highest-value case by
frequency, and it is smaller than it looks, because the machinery is built.

The guard is the shape `fold_binary` already handles. This is the whole of
`next`'s polyfill bundle:

```js
"trimStart" in String.prototype || (String.prototype.trimStart = String.prototype.trimLeft)
```

`fold_bool` (`src/loader.rs:927`) already answers `"Bun" in globalThis` from
`api::global_typeof`. Three things are missing, and they are pinned by running
programs rather than by reading:

**The `in` fold does not reach a prototype.** `global_typeof`
(`src/api/mod.rs:1011`) knows fourteen names and `String` is not one of them, so
`"trimStart" in String.prototype` errors before any fold applies. The API table
already knows the answer for every surface it declares; this is a lookup, not a
new mechanism.

**The fold does not reach the checker except through `if`.** Measured, and it
is the finding that decides how much of this is worth doing:

```js
if ("Bun" in globalThis) { globalThis.bunOnly = 1 }    // compiles; the arm is dropped
"Bun" in globalThis && (globalThis.bunOnly = 1)        // three errors
```

The loader's `visit_logical_expression` (`src/loader.rs:827`) skips the dead
side for import collection, but `check.rs:864` and `stmt.rs:405` fold only an
`IfStatement`. So the expression is still typed, and `globalThis` is refused
there. **Minified code is all `||` and `&&`**, which is every polyfill bundle
that ships, so the `if` half covers the sources and none of the bundles.

**The write in the live arm is still an error.** Dropping the dead arm is not
enough when the test is `"m" in X.prototype` and the answer is that the member
*is* there: then the polyfill body is the dead arm and this works. When the
member is genuinely missing, the body is live and option 1's message is the
right answer, naming the member and the file.

Work, in order: teach `global_typeof` (or a sibling that reads `api::find`) the
builtin surfaces; extend `fold_binary`'s `In` arm to take `X.prototype` on the
right; give the checker and the builder the same logical-expression fold the
loader has. Each is small, each is testable with a two-line program, and
together they turn the one polyfill file in a 518-package tree into nothing at
all.

### 4. A genuine dynamic path

A per-object property table, or a vtable on every class with a fallback
dispatch. This is the option the measurement was built to answer, and the
answer is no.

**The cost to a call that never needed it is 5.5x.** Not the guard, and not the
header word, which measures as a tie. The cost is that a call the optimiser can
see through becomes one it cannot, and with it the release folds back into a
second indirect call. 116 ms becomes 639. Against node's 477 on the same
program: a compiler that gives up class hierarchy analysis to support a feature
seventeen files in 518 packages use, and no reachable file uses, would be
slower than the engine it replaces at the thing it exists to be faster at.

There is no partial version that avoids this. `virtual_slot` asks whether *any*
class in the program extends this one. A prototype a program can write to is a
subclass that might exist, for every class, always, so the test answers yes
everywhere and every method call in every program becomes indirect.

A dynamic path costs about the same as a vtable when it is actually taken: a
name looked up in a `Map` and called through the closure measured 3.4 ns an
iteration against the vtable's 3.2, both against the direct call's 0.6. The
lookup hoisted out of that loop, so 3.4 is a floor rather than a figure; a
lookup that cannot hoist is worse. Either way the dynamic tier is not cheap
when used and ruinous when merely possible, which is the ordering that decides
this.

**If it is ever built, it is Go's shape and not Objective-C's.** A guarded
direct call to the known target with an indirect fallback keeps inlining on the
path that matters, and the guard is a compare against a constant. Objective-C's
shape, a cache lookup on every call, puts the cost on every program. And it is
opt-in per declaration the way Swift's `dynamic` is, so a program that wants it
says so and a program that does not pays nothing.

## `globalThis` as a writable surface

Separate from all of the above, more common in real code by ten to one, and
much cheaper.

`globalThis` is not a value here at all: `src/api/globalthis.rs` declares one
`Todo` member and the checker answers "`globalThis` is not defined". The
loader answers *questions about* it, which is why `typeof globalThis.Bun` folds
and `globalThis.myFlag = 1` does not.

The survey says what programs want it for, and it is not polyfilling. It is
storage: `__next_f`, `__NEXT_DATA__`, `__incrementalCache`, a framework keeping
module state somewhere a second copy of itself can find it.

**That is a layout, and this compiler builds layouts.** A name written to
`globalThis` and later read back is a field on one synthesised object, allocated
once, with the names collected across the whole program before anything is
lowered. Writes and reads become a GEP. The type of the field is what the
program assigned, which for a value written in one module and read in another is
the same whole-program question every other binding already answers.

Two things have to hold, and the second is the interesting one.

**A name the program writes must not change what feature detection answers.**
`global_typeof` says `Bun` is `undefined`, and it has to go on saying so after a
program writes `globalThis.Bun = {}`. Those are two different questions and one
name. The rule that keeps them apart: the synthesised layout holds names the
program wrote, `global_typeof` holds names the runtime has, and a program
writing a name the runtime already has is a compile error naming the collision
rather than a silent shadow. That preserves the loader's existing answers by
construction, which is what makes this safe to build before anything else here.

**A read of a name never written is `undefined`, not an error.** That is what
`"x" in globalThis` is for, and the same optional-property question from the
divergence above: the layout has a slot either way. Whichever answer is chosen
for optional fields has to be the answer here too, or the two disagree about the
same word.

## What to build, in the order the value falls

1. **The refusal messages**, option 1. Nothing depends on it, it is the contract
   working properly rather than accidentally, and it carries the line the user
   would write.
2. **`Array.prototype.at`, `flat` and `flatMap`**, which are three lines in
   `src/api/array.rs` and are three of the four real polyfills the survey found.
3. **The optional-property divergence**, decided one of the three ways above and
   written down whichever way it goes. `delete` rests on it and so does item 5.
4. **The logical-expression fold in the checker and the builder**, which is the
   half of the loader's existing mechanism that minified code needs.
5. **`in` over a prototype surface**, which turns the guard every polyfill bundle
   is written with into a constant.
6. **`globalThis` as a synthesised layout**, which is the demand the survey
   actually found.
7. **Nothing else.** Option 4 is costed at 5.5x on every method call in every
   program, for a feature no reachable file in 518 packages uses.

## Traps

**The fixed layout is what every one of these is asking for.** `Proxy`, `eval`,
`Symbol`, `new.target`, builtins as values, `delete`, a structural type with a
data member: `ROADMAP.md` lists them separately and they are one refusal. Any
design here that says "and then the object also has a table" has proposed all
seven at once.

**`virtual_slot` is whole-program, and quietly.** It reads `class_order`, which
is every class in every module the loader collected. A change that makes a class
visible without collecting its subclasses answers `None` for a class that has
one, and the call goes direct to the base's method on a derived receiver. There
is no assertion on that path.

**A synthesised class has to mark its base polymorphic itself.**
`define_classes` (`src/infer/decl.rs:2573`) walks only the classes the program
declares. `Error` and `CancellationError` each do this by hand
(`decl.rs:2373`, `decl.rs:2433`), and a third synthesised class that forgets
gets a layout without the header word and a vtable store past the end of it.

**Field order is alphabetical and a subclass's layout begins with its base's.**
Both are load-bearing and neither is written down anywhere the compiler checks.
Anything that adds a field to a class, a presence bit included, has to preserve
"a derived pointer is a base pointer" or `instanceof`, the release and every
inherited field read are all wrong at once.

**A member added outside `src/api/` disagrees with the table silently.**
`just abi` is the only thing that looks at both ends. Option 2 is the item on
this list most likely to break that, because a program-declared member is
exactly a member added elsewhere.

**`--rc-check` and `just sanitize` are the gates for a layout change, not
`cargo build`.** A class that gains a word gains it in `finish_layouts`
(`decl.rs:2900`), in `emit.rs:371` and in `field_bias`, and two of the three
agreeing is a build that compiles and frees the wrong bytes.

**The `tsc` half of `conformance.sh` is only real if `@types/node` resolves.**
Without it tsc stops at `TS2688`, says nothing about the file, and that counts
as a pass. `bun install` first.

**Measure on a quiet machine.** `benchmarks/dispatch/run.sh` prints its own
inner-loop milliseconds, but the 5.5x between `mono` and `poly` is the
difference between an inlined loop and a called one, and above a load average of
three the machine is what is being measured. `uptime` first.

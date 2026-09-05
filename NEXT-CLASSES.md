# Classes, prototypes, and what an open world costs a closed compiler

The question underneath every item is one question. A dependency writes to a
prototype or to the global object, and this compiler has laid the program out
already. Either that is a compile error naming the construct, or the layout
stops being fixed. There is no third answer, and most of this file is about how
expensive the second one is.

It was written as a prompt and is now a record: the dispatch work it asked for
is done, and so is the class surface behind it. Nine divergences and one module
that would not assemble came out of the two, all of them fixed and pinned by
`tests/conformance/class_surface.ts`. `NEXT-GENERICS.md` is what comes next,
which is generics, functions that are values, and the layout a game loop
needs.

## Where this stands

Rows H, M, N and AV of `ROADMAP.md` are built: inheritance with vtables,
getters and setters, statics, `#private` fields, class expressions,
`instanceof` and the narrowing it buys, `interface B extends A` at any depth.
This is what those amount to at the machine level.

**A class is a name and a row.** `Ty::Class` carries the name;
`ClassInfo` (`crates/tsllvm/src/infer/mod.rs:87`) carries everything else: the base, the
fields in alphabetical order, the methods, the `vslots` list, and one boolean
called `polymorphic`.

**`polymorphic` is set by inheritance and by nothing else.**
`define_classes` (`crates/tsllvm/src/infer/decl.rs:2573`) walks the classes the program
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

**The vtable is release-first.** `emit.rs` writes
`@vt.C = [ptr @ts.drop.C.C, ptr @ts.fin.C.C, ...methods]`. Slot zero is the
exact release and slot one the same work with the count already spent, because
a base-typed pointer has to run the derived class's either way or it frees the
wrong fields and hands the allocator the wrong size. Two entries rather than
one because the count is the same instruction for every class in the hierarchy
and the fields are not, which is what lets `emit_release` decrement inline and
reach the vtable only on the release that takes the count to zero. The first
two words are the layout Rust gives a `dyn Trait` (`drop_in_place`, size,
align, then the methods, in `library/core/src/ptr/metadata.rs:141`) minus the
two a class already knows.

**`instanceof` is an identity test against a constant.** `emit.rs:2356` loads
field zero and compares it against `@vt.C` for every descendant of the named
class, because every class that can answer yes is known here. Rust cannot write
that test: its own documentation says comparing vtable pointers is unreliable,
vtables being duplicated across codegen units and deduplicated within one. One
module for the whole program is what buys it.

**A method call is direct unless more than one implementation could answer
it.** This is the load-bearing function, `virtual_slot` (`crates/tsllvm/src/build/call.rs`):

```rust
if !ci.polymorphic { return None; }
if Infer::method_impls(self.a, class, prop).len() < 2 { return None; }
```

`None` becomes `Callee::Static` and LLVM inlines it. `Some` becomes
`Callee::Virtual`, and where the set is two or three the emitter turns that
into a compare against each implementation and a direct call to it, the last
arm needing no test because nothing can add one after the compile. Nothing
marks a method `final`; the answer is computed from the whole program every
time.

Asking per member rather than per class is what keeps an inherited method
direct. A hierarchy usually overrides a few of its methods, and the ones it
does not are the majority: `superchain`, four classes deep with `super` at
every link, has no virtual call in it at all.

**A release reaches the vtable only on the last one.** `emit_release`
decrements inline, because that is the same instruction whichever class this
turns out to be, and calls the finaliser through slot one only when the count
hit zero. A class with no descendant takes the ordinary direct release however
polymorphic it is: there is one layout it can be. What the vtable is for is the
part that genuinely differs, and it runs once per object rather than once per
reference.

## What the closed world is worth

There was no number for any of this, and the first one said the closed world
was worth 5.5x and that giving it up would put this compiler behind node. Both
halves turned out to be understatements, because collecting it took three
things rather than one.

The pairs are otherwise identical programs printing the same checksum, and the
runner compares every checksum against node.

```
$ RUNS=7 ./benchmarks/dispatch/run.sh          # load average 1.21
case            tsllvm       bun      node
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

The same ten programs on `3091db0`, this branch's starting point, built from a
`git archive` of it so the figure is measured rather than remembered:

```
mono 115   poly 639   mixed 641   field_mono 72   field_poly 72
alloc 77   alloc_poly 180   accessor 78   superchain 106   isinstance 115
```

**`poly` went from 639 to 84, and it is the same program.** What it cost was
three assumptions, each of which was cheaper to make than to guard against.

**Dispatch asked the wrong question.** `virtual_slot` tested whether a class
has any subclass, not whether one overrides the method being called. A
hierarchy usually overrides a few of its methods and inherits the rest, so an
inherited method went through the vtable for no reason. `Infer::method_impls`
asks per member now, which is why `superchain`, four classes deep, has no
virtual call at all.

**The release went through the vtable on every reference, not on the last
one.** A polymorphic class released through slot zero, so a borrowed receiver's
decrement was an indirect call the optimiser could not see through: it spilled
the accumulator to the stack around it every iteration and could not pair it
with the increment three instructions earlier. The count is decremented at the
release site now and only the release that reaches zero calls anything, which
is what the finaliser slot is for.

**A virtual call was assumed to unwind**, so it was an `invoke`, so it could
not be turned into a compare and direct calls. The implementations are known,
so they join the unwinding fixpoint like any direct call and a hierarchy whose
methods do not throw keeps `nounwind`.

With those three, a call with two or three implementations becomes a compare
and direct calls, and both arms inline. On `poly` LLVM then folds the whole
dispatch into one multiply:

```
$ objdump -d poly.bin                       # the hot loop, in full
mov    (%rdi),%rcx                          # the vtable
cmp    %rdx,0x10(%rcx)                      # is it Shape.area?
sete   %r13b
cvtsi2sdq 0x8(%rdi),%xmm1                   # both arms, inlined
mulsd  (%r15,%r12,8),%xmm1                  # times 2.0 or 3.0, by the flag
addsd  %xmm1,%xmm0
```

**And then the counting was the whole of what was left.** `perf stat` said all
of it was instruction count rather than misprediction or memory: 6.3 cycles an
iteration at an IPC above 5, no cache misses, 13,340 branch misses in 100
million. Ten of the thirty-odd instructions were an increment and a decrement
of a reference the array held throughout. `mark_element_borrows` already
elided those and gave up at the first call, because a callee might splice the
container. The container is what decides that, not the callee: an array this
body made and never let out cannot be reached by anything, which is what
`confined` tests. `accessor` is 78 to 56 and `isinstance` 115 to 26 on that
alone.

Two readings of the table are worth keeping.

**`field_mono` and `field_poly` are a tie, and always were.** The vtable
pointer costs 112 bytes of binary and nothing measurable on field access. It
was never the expense; losing the direct call was.

**Every row beats node and nine of the ten beat bun**, where four beat neither
before. `alloc_poly` is the tenth and is a tie: 82 against 82, which is what a
polymorphic allocation costs once the finaliser is reached by a compare rather
than through the vtable, and the remaining four milliseconds over `alloc` are
the header word being written. 639 against node's 477 was a compiler losing, at
the thing it exists to win, to support a feature no program in the repository
uses. bun is flat at 124 and 125 because JavaScriptCore's inline cache does at
run time what `method_impls` does at compile time, and pays 177 on `mixed`
where a second target arrives; this pays nothing there, because both targets
are compiled in.

**And the assumption is nearly always true.** Over every example and benchmark
in the repository, counted from the MIR:

```
programs compiled              166
with at least one method call   11
with any virtual call at all     4
method call sites, direct       32
method call sites, virtual       9
```

Thirty-two of forty-one method call sites are direct, and the four programs
holding all nine virtual ones are the four written to test inheritance.

## What a program is told today

Every construct in the brief was run rather than read. Six of the seven were
compile errors, which is the contract holding. Four things that were not in
that list were divergences, and all four came out of running the near
neighbours of the constructs that refuse.

```
$ tsllvm build p.ts
String.prototype.trimLeft = function () {...}   error: a program cannot add `trimLeft` to
                                                       `String.prototype`; the surface is fixed
                                                       when the program is compiled. `trimLeft`
                                                       is not built here, and the line that
                                                       would build it goes in crates/tsllvm/src/api/string.rs
globalThis.fetch = myFetch                      error: a program cannot add `fetch` to
                                                       `globalThis` ...
Object.defineProperty(obj, 'x', {...})          error: `Object.defineProperty` is declared
                                                       but not implemented yet
Object.setPrototypeOf(a, b)                     error: `Object.setPrototypeOf` is not supported
obj.__proto__ = other                           error: `unknown` has no property `__proto__`
delete (o as any).x                             error: `delete` is only defined on a
                                                       declared property here
```

**The messages used to name a binding rather than a construct.** `String` is
not a value here, so `String.prototype.trimLeft = f` was refused as an
undefined identifier, the fallback type cascaded into the right-hand side, and
one line of source reported nine errors none of which said what the program had
done. It reports one now, and GraalVM's shape is the one worth copying: the
refusal carries the line that would fix it.

**`{ __proto__: v }` in an object literal was an own property.** Node answers
`[]` to `Object.keys` for it and `{}` to `JSON.stringify`; this built a field
and printed it. `crates/tsllvm/src/loader.rs:891` already refused the same key in imported
JSON, where it means the opposite, and the literal half was never covered. It
is refused now on exactly the spelling that diverges: node was enumerated
first, and `{ __proto__ }`, `{ __proto__() {} }` and a computed key are own
properties there too and were already right here.

**An optional property was a property whether or not anything wrote one.** A
layout has a slot for `x?: number` either way and `Object.keys` read the
layout, so `{ y: 2 }` answered `["x","y"]` against node's `["y"]` and printed
`{ x: undefined, y: 2 }`. `for...in` and `in` refused the same question
honestly, which is what made this one worth chasing: the contract was being
held in one place and given up in another.

A structural layout with an optional property now carries a word of presence
bits after its fields, so no index the MIR names moves and a layout with
nothing optional pays nothing. A literal sets what it wrote, a store sets the
bit it wrote, a spread carries the source's word rather than its slots, and
`delete` clears it, which is the first time `delete` has removed anything here.
A class has none: a declared field is an own property in JavaScript whether or
not the constructor assigned it. `tests/conformance/optional_props.ts` pins
all of it against node, including the two cases that look alike and are not, a
property left out and one written as `undefined`.

**A runtime check written as an operator was not folded.** `if ("Bun" in
globalThis) {...}` compiled and dropped the arm; `"Bun" in globalThis && (...)`
reported three errors. The loader elided the dead side when it collected
imports and only `IfStatement` reached the checker and the builder. Minified
code is all operators, which is every polyfill bundle that ships, so this was
the difference between the machinery working and working on nothing. All four
forms now ask `loader::fold_bool` in all three places, and `in` answers over a
prototype from the API table, so `"trimStart" in String.prototype || (...)`
drops the patch beside it. `tests/modules/polyfill/shim.js` is `next`'s own
bundle in the shape it ships in and compiles to nothing.

Two smaller things came out of the same pass. A conditional over two classes in
one hierarchy joined to a union nothing can build rather than to their common
base, so `cond ? new Left(i) : new Right(i)` would not type. And a spread
claimed its source's fields in layout order, which is alphabetical, rather than
in the order they enumerate, so `{ ...p }` for an `{ x, y, tag }` said
`tag, x, y` and conflicted with every literal that wrote the same shape out.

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
in `crates/tsllvm/src/api/array.rs` each. A polyfill for a member that exists is dead code; a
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
is one error naming prototype assignment and pointing at `crates/tsllvm/src/api/string.rs` as
the file that would carry the member. Take GraalVM's shape and print the line
the user would write:

```
error: a program cannot add to `String.prototype`; the surface is fixed at
       compile time. `trimLeft` is not built. To have it, add to crates/tsllvm/src/api/string.rs:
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
Threading a program-declared member through `infer.rs` and `crates/tsllvm/build.rs` alongside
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

`fold_bool` (`crates/tsllvm/src/loader.rs:927`) already answers `"Bun" in globalThis` from
`api::global_typeof`. Three things are missing, and they are pinned by running
programs rather than by reading:

**The `in` fold does not reach a prototype.** `global_typeof`
(`crates/tsllvm/src/api/mod.rs:1011`) knows fourteen names and `String` is not one of them, so
`"trimStart" in String.prototype` errors before any fold applies. The API table
already knows the answer for every surface it declares; this is a lookup, not a
new mechanism.

**The fold does not reach the checker except through `if`.** Measured, and it
is the finding that decides how much of this is worth doing:

```js
if ("Bun" in globalThis) { globalThis.bunOnly = 1 }    // compiles; the arm is dropped
"Bun" in globalThis && (globalThis.bunOnly = 1)        // three errors
```

The loader's `visit_logical_expression` (`crates/tsllvm/src/loader.rs:827`) skips the dead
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
answer got firmer rather than softer while the measurement was being taken.

**The cost to a call that never needed it is 7.6x**, and it is not the guard
and not the header word, which measures as a tie. It is that all three
mechanisms above rest on knowing the complete set of implementations, and an
open world removes the set rather than lengthening it:

- `Infer::method_impls` cannot answer, so every call goes through the vtable.
- The unwinding fixpoint cannot see the callees, so every call is an `invoke`
  and nothing downstream of it can be speculated.
- With no set to compare against, there is nothing to turn into direct calls,
  so nothing inlines.

`3091db0` is a fair proxy for that compiler and measures 639 ms on `poly`
against 84 today, and 180 against 82 on `alloc_poly`. Against node's 477 on the
same program: a compiler that gives up the closed set to support a feature
seventeen files in 518 packages use, and no reachable file uses, would be
slower than the engine it replaces at the thing it exists to be faster at.

There is no partial version that avoids this. A prototype a program can write
to is a subclass that might exist, for every class, always, so the test answers
yes everywhere and every method call in every program becomes indirect.

The dynamic tier is not cheap when used either. A name looked up in a `Map` and
called through the closure measured 3.4 ns an iteration against a vtable's 3.2
and a direct call's 0.4; the lookup hoisted out of that loop, so 3.4 is a floor
rather than a figure. Not cheap when used and ruinous when merely possible is
the ordering that decides this.

**If it is ever built, it is Go's shape and not Objective-C's.** A guarded
direct call to the known target with an indirect fallback keeps inlining on the
path that matters, and the guard is a compare against a constant. That is now
exactly what `speculate` emits for a closed set, so the machinery for the open
one already exists and what it would need is a target to fall back to.
Objective-C's shape, a cache lookup on every call, puts the cost on every
program. And it would be opt-in per declaration the way Swift's `dynamic` is,
so a program that wants it says so and a program that does not pays nothing.

## `globalThis` as a writable surface

Separate from all of the above, more common in real code by ten to one, and
much cheaper.

`globalThis` is not a value here at all: `crates/tsllvm/src/api/globalthis.rs` declares one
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

## What is built, and what is left

Items 1, 3, 4 and 5 of the original list are done, and the dispatch work the
measurement asked for is done with them. What that leaves:

1. **`Array.prototype.at`, `flat` and `flatMap`.** Three lines in
   `crates/tsllvm/src/api/array.rs`, and three of the four real polyfills the survey found. A
   fourth, `Promise.prototype.finally`, is already built and its guard already
   folds.
2. **`globalThis` as a synthesised layout**, which is the demand the survey
   actually found: 178 writes against 17 to a prototype, and the frequent names
   are a framework keeping module state somewhere a second copy of itself can
   find it. The section above says what has to hold, and the rule that keeps it
   safe is that a name the runtime already has is a collision refused by name
   rather than a silent shadow.
3. **`for...in` and `in` over an optional property**, which are compile errors
   naming the property and are now answerable: the presence word is the thing
   they said the layout does not record. Neither is a divergence today, so this
   is a feature rather than a fix.
4. **`Object.keys` over a layout written with two property orders**, which is a
   refusal that fires more often than it should. A spread no longer causes one
   spuriously, but `{ ...p, x: 5 }` genuinely enumerates `y` before `x` where
   `{ x: 1, y: 2 }` does not, and one layout has one order. What would remove it
   is per-object key order, which is a hash table, which is the thing this
   compiler exists not to be.
5. **Nothing else.** Option 4 is costed at 7.6x on every method call in every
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
`define_classes` (`crates/tsllvm/src/infer/decl.rs:2573`) walks only the classes the program
declares. `Error` and `CancellationError` each do this by hand
(`decl.rs:2373`, `decl.rs:2433`), and a third synthesised class that forgets
gets a layout without the header word and a vtable store past the end of it.

**Field order is alphabetical and a subclass's layout begins with its base's.**
Both are load-bearing and neither is written down anywhere the compiler checks.
Anything that adds a field to a class, a presence bit included, has to preserve
"a derived pointer is a base pointer" or `instanceof`, the release and every
inherited field read are all wrong at once.

**A member added outside `crates/tsllvm/src/api/` disagrees with the table silently.**
`just abi` is the only thing that looks at both ends. Option 2 is the item on
this list most likely to break that, because a program-declared member is
exactly a member added elsewhere.

**`--rc-check` and `just sanitize` are the gates for a layout change, not
`cargo build`.** A class that gains a word gains it in `finish_layouts`
(`decl.rs:2900`), in `emit.rs:371` and in `field_bias`, and two of the three
agreeing is a build that compiles and frees the wrong bytes.

**The `tsc` half of `just conformance` is only real if `@types/node` resolves.**
Without it tsc stops at `TS2688`, says nothing about the file, and that counts
as a pass. `bun install` first.

**Measure on a quiet machine.** `benchmarks/dispatch/run.sh` prints its own
inner-loop milliseconds, and the differences it is there to show are the
difference between an inlined loop and a called one. Above a load average of
three the machine is what is being measured. `uptime` first.

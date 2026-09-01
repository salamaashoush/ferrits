# Prompt: generics, functions as values, and what a million entities a frame needs

Paste this as the next task. Nothing here waits on a library or on a decision
someone else has to make. What it waits on is one design question answered
once, and the rest follows from it.

The target is not "TypeScript, more of it". It is a program that walks a
million entities every frame and does not allocate while it does. Every item
below is scored against that, and where a feature and the frame budget
disagree, the frame budget wins and the feature is a compile error naming
itself.

## Where this stands, measured rather than assumed

Every line below was run. `refused` is a compile error naming the construct,
which is the contract working; `diverges` would be a bug and there are none
left in this area.

```
generics
  generic function, pointer argument      ok      id<string>("s")
  generic function, number argument       refused "a type argument has to be one
                                                   this compiler holds as a pointer"
  generic function, constrained           ok      <T extends { length: number }>
  generic interface                       ok      interface P<T> { a: T }
  generic type alias                      ok      type W<T> = { v: T }
  generic class                           refused "unknown type `T`"

type operators
  union of string literals                ok
  intersection                            ok      A & B is one layout
  mapped type                             ok      { [K in "a"|"b"]: number }
  keyof, indexed access                   ok
  typeof                                  ok
  conditional type                        refused only at the point where the
                                                  answer is a numeric literal

functions as values
  in a variable, argument, return         ok
  in an object field                      ok
  closure over a mutable capture          ok
  array of functions, called by index     refused "this call form is not supported"
  a method as a value (`c.m`)             refused "`C` has no property `m`"

aliasing, which is where a wrong answer would be silent
  two names for one object               shares, as node does
  a class instance aliased               shares
  an array aliased and pushed to         shares
  an object nested in two objects        shares
  an object passed to a function         shares
  a number passed to a function          copies
  a spread                               shallow, as node's is
```

**The reference semantics are already right**, which is worth saying plainly
because it is the half that would have been expensive to discover late. An
object is a pointer, assignment aliases it, a primitive copies, and a spread
copies one level. No entity system has to be written around a surprise here.

## The one design question

`class Box<T>` is refused, and generic functions take only what this compiler
holds as a pointer. Both are the same question: **what does a type parameter
become at run time?**

Two answers, and the project has already chosen the shape of one of them
everywhere else.

**Monomorphise.** `Box<number>` and `Box<string>` are two classes with two
layouts, two vtables and two sets of methods, generated on demand from the
instantiations the program writes. This is what `Ty::Class` already is, what
`specialise_plain` already does for a callee handed a layout, and what the
closed world makes possible: the set of instantiations is finite and known.
`Vec<T>` in Rust and a C++ template are this.

**Erase.** One `Box`, one layout, a pointer per field, and a number boxed to
get into one. This is what the current generic function does, which is exactly
why it refuses `number`: there is no pointer to hold one in.

For a million entities a frame the answer is not close. Erasure puts an
allocation and an indirection on every field of every entity; monomorphisation
puts none. **Monomorphise, and let the refusal for anything that cannot be
monomorphised name itself.** What cannot: a generic reached through a value
whose type argument is not known at the call, which in a whole-program compiler
means a recursive instantiation that never bottoms out. That is a compile error
naming the chain, the same way an unhandled construct is.

Read `src/infer/generic.rs` first: the machinery for a generic function is
there and the question is what to add rather than what to start.

## What to build, in the order the value falls

### 1. Generic classes, monomorphised

`class Box<T>` becomes one `ClassInfo` per instantiation, named for its
arguments. The pieces already exist: `intern_layout` interns a shape by its
fields, `class_order` is the list a vtable and the hierarchy pass walk, and
`Infer::method_impls` answers over it. What is new is the substitution and the
worklist that closes over it.

The traps are all in `CLAUDE.md`'s list and one is specific to this: a
synthesised class has to mark its base polymorphic itself, and every
instantiation of a generic base is a synthesised class.

### 2. A type parameter that can be a number

The current refusal is honest and is the whole of what stops `id(3)`.
Monomorphising removes it: `id<number>` is a body whose parameter is an `i64`
or a `double`, decided by the same representation fixpoint every other body
goes through. This is the item that makes generics usable at all rather than
usable on pointers.

### 3. A method as a value, and an array of functions

Two refusals, one shape: a function that is not called where it is named.

`c.m` has to become a closure over the receiver, which is the machinery
`this`-in-an-arrow already built this branch: an environment slot holding the
receiver and a lifted body that reads it. `fs[i](x)` is the same call the
builder already emits for a closure in a variable; what is missing is the path
from an index expression to it.

For an entity system this is the difference between a table of behaviours and a
`switch`. Worth doing, and cheap once the receiver capture exists.

### 4. Conditional types, where the answer has a representation

`T extends string ? A : B` is refused only where the answer is a numeric
literal type, which has no representation distinct from `number`. The
resolution itself is a compile-time question the checker can already ask, so
this is narrower than it looks: decide what a numeric literal type is, or
refuse it by name and resolve everything else.

### 5. The data-oriented shape, which is the point of all of it

A million entities a frame is not a language feature, it is a layout. Two
measurements already exist and they frame it:

`benchmarks/objects/millions.ts` walks five million objects in 17 ms against
bun's 20 and node's 56. That is an array of pointers to separately allocated
objects, which is the shape TypeScript's semantics describe. The stride is 24
bytes of object plus 8 of pointer, and every entity is a cache line's worth of
indirection away from the next.

An array of *values* would be one contiguous run with no pointers and no
headers: 16 bytes an entity rather than 32, and no dereference. That is the
whole of the difference between "faster than node" and "what a game loop
needs", and it is the largest single thing left in this compiler.

**What makes it possible here and nowhere else**: an object's identity is only
observable if something compares it, and the whole program is known. An array
whose elements never escape it, are never compared by identity and are never
aliased can hold them inline. `rc.rs`'s `confined` already answers a
neighbouring question about containers, and the borrow it licenses is the same
one an inline element would need.

**What decides it**: measure before designing. Write the array-of-structs
version by hand, as a `Float64Array` per field, and measure it against
`millions.ts`. If it is not several times faster the feature is not worth its
complexity; if it is, that number is the brief for it.

## What is already paid for

- **Dispatch.** A call reaches the vtable only where more than one
  implementation of that member is reachable, and only classes the program
  constructs count. Two or three implementations become a compare and direct
  calls that inline. `benchmarks/dispatch/run.sh` is ten cases and every one
  beats bun and node.
- **Counting.** A borrow of an element the container holds is not counted, and
  the region crosses calls where the container cannot be reached by them. That
  is what makes a walk over a million entities free of reference traffic.
- **Allocation.** Blocks are eight bytes apart, an object is its header plus
  its fields with nothing rounded away, and under `--rc-check` every block
  carries the size and the line that asked for it, so a free by the wrong
  measure is reported at the mistake. `rc-test.sh` runs every program that way.
- **The class surface.** Everything in `examples/conformance/class_surface.ts`,
  which is one line per thing that can be got wrong.

## Traps

**The API surface is one table.** A generic instantiation is not a member and
must not become a second way to add one. `just abi` is what checks the ends
agree and nothing else does.

**A new builtin type costs a row in `ty::BUILTINS` plus five exhaustive
matches.** An instantiated generic class is a `Ty::Class` and needs none of
them; a generic *container* that carries another type is not in that table and
costs an arm in each of the five.

**`Ty::Class` is a name, not a structure.** `Box<number>` and `Box<string>`
have to be two names, and whatever mangles them has to survive being a symbol:
`#` is not a character an unquoted LLVM identifier may hold, which is what
`infer::symbolic` exists for.

**Measure on a quiet machine and pass `--release`.** The default build is `-O1`
without cross-module inlining, so a number taken any other way is a debug
number: `alloc` is 79 ms under `--release` and 344 without, and the difference
is entirely `ts_obj_release` not inlining. `uptime` first; above a load average
of three the machine is what is being measured.

**The `tsc` half of `conformance.sh` is only real if `@types/node` resolves.**
Without it tsc stops at `TS2688`, says nothing, and that counts as a pass.
`bun install` first.

# Generics, functions as values, and what a million entities a frame needs

The four items this file used to ask for are built. What is left is the fifth,
and the measurement it was gated on has been taken: the numbers are below and
they are the brief for it.

The target has not changed. It is a program that walks a million entities every
frame and does not allocate while it does. Every item is scored against that,
and where a feature and the frame budget disagree the frame budget wins and the
feature is a compile error naming itself.

## Where this stands, measured rather than assumed

Every line below was run. `refused` is a compile error naming the construct,
which is the contract working; `diverges` would be a bug and there are none
left in this area.

```
generics
  generic function, pointer argument      ok      id<string>("s")
  generic function, number argument       ok      id(3), id(2.5)
  generic function, constrained           ok      <T extends { length: number }>
  generic interface                       ok      interface P<T> { a: T }
  generic type alias                      ok      type W<T> = { v: T }
  generic class                           ok      class Box<T>, one per argument
  generic class, inherited from           ok      class Sub extends Base<number>
  generic class, holding itself           ok      class Cell<T> { next: Cell<T> }
  static on a generic class               refused one class in JavaScript and one
                                                  per set of arguments here
  instanceof a generic class              refused names no one of them

type operators
  union of string literals                ok
  intersection                            ok      A & B is one layout
  mapped type                             ok      { [K in "a"|"b"]: number }
  keyof, indexed access                   ok
  typeof                                  ok
  conditional type                        ok
  conditional type with `infer`           ok      T extends (infer U)[] ? U : T
  numeric literal type                    refused no representation distinct
                                                  from `number`

functions as values
  in a variable, argument, return         ok
  in an object field                      ok
  closure over a mutable capture          ok
  array of functions, called by index     ok      fs[i](x)
  record of functions, called by key      ok      table["k"](x)
  a method with its receiver              ok      c.m.bind(c)
  a method as a value (`c.m`)             refused loses its receiver, as node's
                                                  does; the message says so

aliasing, which is where a wrong answer would be silent
  two names for one object               shares, as node does
  a class instance aliased               shares
  an array aliased and pushed to         shares
  an object nested in two objects        shares
  an object passed to a function         shares
  a number passed to a function          copies
  a spread                               shallow, as node's is
```

## What a type parameter became at run time

Monomorphisation, which is what the closed world makes possible. `Box<number>`
and `Box<string>` are two `ClassInfo`s with two layouts, two vtables and two
sets of methods, generated from the instantiations the program writes.
`id<number>` and `id<string>` are two bodies. Nothing is boxed to fit a shape it
does not have, and nothing is dispatched at run time that was not dispatched
before.

The pieces are in `src/infer/generic.rs`. `instantiate_class` makes the class
and queues its bodies, `drain_class_instances` types them, and the scope on
each instance is what keeps two readings of one piece of syntax apart. The
representation fixpoint walks each instantiation rather than copying the first
one's answer, which is what makes a `number` type argument work at all.

**The trap that cost the most.** Anything keyed by `NodeId` or `SymbolId` alone
is one answer for every instantiation. `a.ty`, `a.var_repr`, `a.lambdas` and
the rest each have a scoped half, and a read that goes to the plain map
directly gets the first instantiation's answer. That is a wrong type or a wrong
width rather than an error: it showed as a field holding an integer where a
`2.5` had been stored, and as a lifted lambda defined twice. Go through
`ty_at`, `var_ty_of`, `var_r`, `lam`, or the builder's `node_ty` and
`node_ty_opt`.

## What is left: the array of values

A million entities a frame is not a language feature, it is a layout. Three
programs in `benchmarks/objects/` are the same walk over five million
particles, laid out three ways, and they are what any design here has to beat.

```
                       tsllvm    bun   node   peak RSS
millions   pointers, allocation order    18     19     58     187 MB
scattered  pointers, any other order     90    157    305     187 MB
values     one array per field, no ptrs   7     11     12      82 MB
```

`millions` is the best case for an array of pointers: the objects are walked in
the order they were allocated, so the prefetcher sees every one of them coming.
`scattered` is the same array after a fixed permutation, which is what an
entity array is after a few frames of making and dropping. `values` is the same
walk with no pointers and no headers in it, written by hand as one
`Float64Array` per field.

**So the layout is worth 2.4x at best and an order of magnitude in the shape a
game loop is actually in, at 44% of the memory.** That is the number the
feature was gated on, and it clears the bar.

What it does not settle is whether the compiler should reach that layout on its
own. The `values` row is a program anyone can write today, and this compiler
already runs it faster than either engine. What the feature would add is
writing the entities as objects and getting the packed layout anyway, and that
costs:

- an escape and identity analysis over every array, because an object's
  identity is only unobservable if nothing compares it, nothing aliases it and
  nothing lets it out of the array. `rc.rs`'s `confined` answers a neighbouring
  question about containers and the borrow it licenses is the same one an
  inline element would need
- a second element ABI. `ts_array_new` already takes an element size, so the
  payload is representable, but every helper over it, `push`, `pop`, `slice`,
  `map`, `sort`, and the release path, has to know the elements are structs
  with fields to drop
- a rule for when `a[i]` is a place rather than a copy. `const p = ps[i]` would
  be a borrow into the payload and `ps[i] = q` a copy into it, which is a
  different thing from what either means today
- the five exhaustive matches a new element kind costs, and `just rc` and
  `just sanitize` as the gates rather than `cargo build`

That is the largest single thing left in this compiler, and the numbers above
are the reason to do it rather than a guess at one.

## What is already paid for

- **Dispatch.** A call reaches the vtable only where more than one
  implementation of that member is reachable, and only classes the program
  constructs count. `benchmarks/dispatch/run.sh` is ten cases and every one
  beats bun and node.
- **Counting.** A borrow of an element the container holds is not counted, and
  the region crosses calls where the container cannot be reached by them. That
  is what makes a walk over a million entities free of reference traffic.
- **Allocation.** Blocks are eight bytes apart, an object is its header plus
  its fields with nothing rounded away, and under `--rc-check` every block
  carries the size and the line that asked for it, so a free by the wrong
  measure is reported at the mistake. `rc-test.sh` runs every program that way.
- **The class surface.** Everything in `examples/conformance/class_surface.ts`,
  and now `generic_classes.ts` and `function_values.ts` beside it.

## Traps

**The API surface is one table.** A generic instantiation is not a member and
must not become a second way to add one. `just abi` is what checks the ends
agree and nothing else does.

**A new builtin type costs a row in `ty::BUILTINS` plus five exhaustive
matches.** An instantiated generic class is a `Ty::Class` and needs none of
them; a generic *container* that carries another type is not in that table and
costs an arm in each of the five.

**`Ty::Class` is a name, not a structure.** `Box<number>` and `Box<string>` are
two names, and whatever mangles them has to survive being a symbol: `#` is not
a character an unquoted LLVM identifier may hold, which is what
`infer::symbolic` exists for.

**A synthesised class has to mark its base polymorphic itself.** Every
instantiation of a generic base is a synthesised class, and the pass that marks
them walks only the classes the program declares. `instantiate_class` does it
where the class is made.

**Measure on a quiet machine and pass `--release`.** The default build is `-O1`
without cross-module inlining, so a number taken any other way is a debug
number: `alloc` is 79 ms under `--release` and 344 without, and the difference
is entirely `ts_obj_release` not inlining. `uptime` first; above a load average
of three the machine is what is being measured.

**The `tsc` half of `conformance.sh` is only real if `@types/node` resolves.**
Without it tsc stops at `TS2688`, says nothing, and that counts as a pass.
`bun install` first.

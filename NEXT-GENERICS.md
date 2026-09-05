# Generics, functions as values, and what a million entities a frame needs

The four items this file used to ask for are built, and the fifth turned out to
be two questions rather than one. What a layout is worth is measured and below.
What the code that walks it costs is measured against C rather than against the
engines, and three of the four shapes are now at that ceiling.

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
  numeric literal type                    ok      main built these while this
                                                  branch was open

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

The pieces are in `crates/tsllvm/src/infer/generic.rs`. `instantiate_class` makes the class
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

## What a data-oriented program costs, and where the ceiling is

A million entities a frame is not a language feature, it is a layout and the
code that walks it. Three programs in `benchmarks/objects/` are the same walk
over five million particles, laid out three ways:

```
                       tsllvm    bun   node   peak RSS
millions   pointers, allocation order    17     20     56     187 MB
scattered  pointers, any other order     84    157    303     187 MB
values     one array per field, no ptrs   8     11     11      82 MB
```

`millions` is the best case for an array of pointers: the objects are walked in
the order they were allocated, so the prefetcher sees every one of them coming.
`scattered` is the same array after a fixed permutation, which is what an
entity array is after a few frames of making and dropping. `values` is the same
walk with no pointers and no headers in it, written by hand as one
`Float64Array` per field, and it is a program anyone can write today.

So the packed layout is worth 2.4x at best and an order of magnitude in the
shape a game loop is actually in, at 44% of the memory. What is not settled is
whether the compiler should reach it on its own, which would cost an escape and
identity analysis over every array, a second element ABI, and a rule for when
`a[i]` is a place rather than a copy.

**The other half is what the code costs, and that is measured against C rather
than against the engines.** `OPTIMIZATIONS.md` has the table and the work that
closed it:

| | tsllvm | clang C |
|---|---|---|
| an entity update loop over two million objects, twenty passes | 57 ms | 56 ms |
| one array per field, five million elements, four passes | 8 ms | 8 ms |
| `fib(40)` | 159 ms | 155 ms |
| `new` in a loop with a ring and a release | 55 ms | 38 ms |

Three things were being paid that the machine was not. An assignment written as
a statement read the place back to answer with, which is a load on the store it
had just made. A store into a container took a second reference where the one
the local held was about to be released. And the bump allocator handed out
one-megabyte chunks, which is a size no kernel can back with a huge page.

The one still open is the fourth row, and what is left in it is the bounds
check on `ring[i & 63]`: the length and the payload pointer are reloaded every
turn because the growth path is a call the optimiser cannot rule out.
`Analysis::loop_guards` already splits a loop in two for the growth question,
so the shape a versioned bounds check needs is there.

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
  measure is reported at the mistake. `just rc` runs every program that way.
- **The class surface.** Everything in `tests/conformance/class_surface.ts`,
  and now `generic_classes.ts` and `function_values.ts` beside it.

## What `= any` on a constrained parameter means

`any` is refused outright and README's wall #1 says why. What was never settled
is the case where `any` is not a value at all: a generic *default*.

Hono declares 58 of them in the 31 files `new Hono()` reaches, and 57 carry a
constraint:

```ts
export type Handler<
  E extends Env = any,
  P extends string = any,
  I extends Input = BlankInput,
  R extends HandlerResponse<any> = any,
> = (c: Context<E, P, I>, next: Next) => R
```

`E extends Env = any` is a declaration declining to repeat itself. The most
general type it accepts is `Env`, and there is no other candidate: `any`
satisfies the constraint in `tsc` only because it satisfies every constraint.
So the default is read as the constraint, which is what
`instantiate`'s existing arm already did for `CommandDef<any>` written at a
use. The two are now one rule said in two places.

This cannot be a divergence in the direction that matters. `tsc` lets a value
of type `any` past every test, so reading it as the constraint only ever
refuses programs `tsc` accepts, never accepts one it rejects. A program that
wanted the looser reading gets a compile error naming the operation it did,
which is the contract.

**Unconstrained is `unknown`**, which is the same sentence for a parameter with
nothing to fall back to: the type it already has where no argument is written,
and the one the refusal points at. `HandlerResponse<O>` is Hono's, and it is
reached only as the constraint above rather than as a value's type.

What that costs is a narrower rule than it looks. `Cell<any>` is `Cell<unknown>`
and `Cell<string>` is a different class, so a program handing one to the other
is refused where `tsc` allows it: `g_arg_any_narrower` pins that by name. A
value can still not be read out of one without a test, so nothing here boxes
that was not already boxed, and a bare `: any` on a variable, a parameter or a
field is untouched and still the error it was. The bound is syntactic, which is
what makes it checkable; bounding `any` at run time is a different item and
still unbuilt.

Measured: the errors from `new Hono()` went from 6 `any` refusals to 1, and
what they were hiding is recursive conditional types, `object`, `string & {}`
and the web types. None of those is `any` and none of them needs boxing, which
is what the option to bound `any` at run time was reserved for. It stays
unbuilt and unneeded here.

`tests/types/g_default_any_constrained.ts` pins it.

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

**The `tsc` half of `just conformance` is only real if `@types/node` resolves.**
Without it tsc stops at `TS2688`, says nothing, and that counts as a pass.
`bun install` first.

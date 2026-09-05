# Generics

A type parameter here is one class and one body per set of type arguments,
generated from the instantiations the program writes. `Box<number>` holds a
double where `Box<string>` holds a pointer, `id<number>` and `id<string>` are
two functions, and nothing is boxed to fit a shape it does not have. That is
monomorphisation, and it is what the closed world of
[classes.md](classes.md) makes possible: every instantiation is visible when
the program is compiled, so there is no first instantiation to copy and no
run-time question about what `T` is.

## What a type parameter becomes at run time

`crates/tsllvm/src/infer/generic.rs` holds the pieces. `instantiate_class`
makes the class and queues its bodies, `drain_class_instances` types them,
and the scope on each instance is what keeps two readings of one piece of
syntax apart. The representation fixpoint walks each instantiation under its
own scope rather than copying the first one's answer, which is what makes a
`number` type argument work at all: `Box<number>`'s field is an `i64` or a
double by the same demotion every other number goes through.

Anything keyed by `NodeId` or `SymbolId` alone would be one answer for every
instantiation, and the failure is a wrong type or a wrong width rather than an
error. `a.ty`, `a.var_repr` and `a.lambdas` each have a scoped half, and every
read goes through `ty_at`, `var_ty_of`, `var_r`, `lam`, or the builder's
`node_ty`; a read of the plain map would answer the first instantiation's
type, which once showed as a field holding an integer where a `2.5` had been
stored, and as a lifted lambda defined twice. A lambda written in a generic
body is keyed by scope and syntax together for the same reason, and a
parameter property's store is walked rather than synthesised so that its field
demotes with the rest.

`Box<number>` and `Box<string>` are two names, and whatever mangles them has
to survive being a symbol: `#` is not a character an unquoted LLVM identifier
may hold, which is what `infer::symbolic` exists for. Every instantiation of
a generic base is a synthesised class, and `instantiate_class` marks its base
polymorphic where the class is made, because the pass that marks the classes
a program declares never sees it.

## What is built

Every line below is a probe that compiles, under `tests/types/` and
`tests/conformance/generic_classes.ts` and `function_values.ts`:

```
generic function, pointer argument      id<string>("s")
generic function, number argument       id(3), id(2.5)
generic function, constrained           <T extends { length: number }>
generic interface                       interface P<T> { a: T }
generic type alias                      type W<T> = { v: T }
generic class                           class Box<T>, one per argument
generic class, inherited from           class Sub extends Base<number>
generic class, holding itself           class Cell<T> { next: Cell<T> | null }
union of string literals, intersection  A & B is one layout
mapped type                             { [K in "a" | "b"]: number }
keyof, indexed access, typeof
conditional type, with `infer`          T extends (infer U)[] ? U : T
numeric literal types                   100 | 101 | 102, held as a number
functions in a variable, field, array or record, called by index or key
a method with its receiver              c.m.bind(c)
```

A conditional type's pattern is matched against the checked type rather than
compared, so `T extends (infer U)[] ? U : never` and every `Awaited` or
`ReturnType` written by hand resolve. `<const T>` keeps the literal types a
value was written with and reads each entry at its constraint. A callee is
specialised on the layout it was handed, which is the answer a whole-program
compiler has where a per-call one has to copy.

Aliasing is where a wrong answer would be silent, and every shape agrees with
node: two names for one object share, a class instance or an array passed
into a function shares, an object nested in two objects shares, a number
copies, and a spread is shallow.

## A type parameter list is one scope

`<T extends B, B extends { kind: string }>` names a parameter its own list
declares later, which is legal and which `passthroughSupertype` writes.
Binding them in order read `B` as the `unknown` it had not been given a
constraint for yet, so `T` was an `unknown` no value of `B` fits, and the
lambda a program put in that slot verified and then segfaulted.

Every name is seeded first and the list is bound twice: the first round reads
a forward name as its seed and says nothing, the second reads what that name
settled on and reports what it still cannot resolve. A cycle between two
constraints settles on the first round's answer, which is the `unknown` an
unconstrained parameter has anyway.

## A constraint is checked against what the call inferred

`f<T extends string>(x: T)` used to take a number and
`<T extends { n: number }>` a string, both of which `tsc` refuses, because the
checker read a constraint as the answer for a parameter nothing pinned and
never as a bound on one that was. Accepting a program `tsc` rejects is the
direction that compiles a layout the annotation does not license, so
`tests/types/g_constraint_refused.ts` pins the refusal.

`satisfies_bound` is the predicate and is deliberately not assignability. A
body is monomorphised on the type that arrives, so a bound asks for a shape and
never for a slot the pointer can be reused in. `string` satisfies `{ length:
number }` and no `string` may sit in one. `("a" | "b")[]` satisfies `string[]`,
and assigning one would let a plain `string` be written into it. And `unknown`
asks for nothing at all. What a receiver's members are comes
from `tc_member_of` rather than from a second copy of the rule that makes
`length` a member of a `string`, which is the difference between one answer
and two that drift. [types.md](types.md) has the rest of what that predicate
carries.

## A signature declares its own type parameters wherever it is written

`function f<A>(a: A): A` is monomorphised at the call, and for a long time
that was the only syntax whose type parameters entered scope at all. A method
in an interface, a call signature and a `(a: A) => B` written as a type each
resolved their parameters and their return with nothing bound, so
`m<A>(a: A): A` read as `unknown type A` once per occurrence of a name its own
declaration binds. That was 1,043 of the 1,909 sites Effect read, and all of
`Function.ts` and `Pipeable.ts`, which is `pipe` and `flow`.

`declared_signature` is the one place those enter scope now, and every syntax
that writes a signature goes through it, which is what `tsc` does with a single
`getSignatureFromDeclaration` over every signature declaration.

What the parameters are bound to is decided by what a value in the position
is. A closure is one value with one entry, so a signature written as a type has
no instantiation to make and nothing to read an argument off: the position
holds the widest the declaration admits, which is the constraint where a
parameter has one and `unknown` where it has none. That is the sentence
`bind_type_args` already says for a use that writes no argument, and it only
ever refuses programs `tsc` accepts.

The declared default is deliberately not read. `<A, B = never>` is how a
signature says a call infers `B`, and `never` is not a type a value has, so
reading it would answer with a parameter nothing fits.

**Repeated method names in one members list are that member's overload set.**
`Pipeable` declares `pipe` twenty times, and a layout has one slot for a name,
so they are gathered before any of them is resolved and the slot takes the
widest, exactly as repeated call signatures already did. Resolving them one at
a time gave `Pipeable` twenty fields called `pipe`, and every interface
extending it was told the name was two types at once.

What this does not buy is precision at a call. `id.same(3)` where `same` is
`<A>(a: A): A` answers `unknown` and not `number`, because the slot holds one
closure and two calls would want two entries. The precise answer is one slot
per set of type arguments, the way a generic method on a class already is, and
it is not built. A value put in such a slot has to be as wide as the slot, so
`{ show: (a: string) => a.toUpperCase() }` satisfies
`show<A extends string>(a: A): string` and an unconstrained parameter has
nothing but `unknown` to write.

## What a call site can settle, and what it cannot

A generic *function declaration* is monomorphised at the call: `read_type_args`
walks the declared parameters against the arguments written, settles each
parameter, and the body is compiled once per set. A generic method on a class
is the same walk under the receiver's own arguments. Both work because the
callee is a declaration the compiler can compile again.

A generic signature written as a *type* is not that, and the difference is the
run time rather than the checker. `interface Id { same<A>(a: A): A }` is a slot
holding one closure with one entry, so two calls at two type arguments have one
body between them; answering `number` for `id.same(3)` while that body was
compiled over `unknown` is a double read as a raw double, which verifies and
then miscompiles. The erasure above is what makes the slot honest, and the
precision it costs is real.

Three shapes, and what each would need:

- **A member of an interface.** One slot per set of type arguments, the way a
  generic class is one class per set. The layout then depends on the
  instantiations checking discovers, which is what `instantiate` already
  reserves a shape for, and the value put in the slot has to be compiled once
  per instantiation as well.
- **A `const` bound to a generic arrow**, which is how a library writes a
  combinator: `export const map = <V, U>(self: HashSet<V>, f: (value: V) => U)
  => ...`. The callee is a declaration here, so this is the same
  monomorphisation a `function` gets, and what stands in the way is that an
  arrow is not a `Function`: `GenericFn` holds one, and the builder compiles an
  arrow through the lambda path, which is keyed by scope and syntax and
  therefore already has the shape a per-instantiation body needs.
- **A `const` annotated with an overload set and bound to a call**, which is
  Effect's `export const map: { <A, B>(f): ...; <A, E, R, B>(self, f): ... } =
  internal.map`. Nothing here is a declaration to compile again: the value is
  whatever `dual(2, ...)` answered. A call could still pick which overload it
  matches and settle that overload's parameters, and the answer would have
  nowhere to go, the entry being the erased one. This is the shape that needs a
  representation decision rather than more inference.

The second is the one to build first. It is sound, it is the form a library
writes, and it reuses `read_type_args` and the scoped-lambda keying that are
already there.

## `= any` on a constrained parameter is the constraint

`any` is refused as a value's type, and `README.md`'s first wall says why. A
generic default is a different case: Hono declares 58 of them in the 31 files
`new Hono()` reaches, 57 carrying a constraint, in the shape
`E extends Env = any`. That is a declaration declining to repeat itself. The
most general type the parameter accepts is `Env`, and `any` satisfies the
constraint in `tsc` only because it satisfies every constraint, so the default
is read as the constraint. An unconstrained default of `any` is `unknown`,
which is the type a parameter already has where no argument is written.

This cannot diverge in the direction that matters: reading the default as the
constraint only ever refuses programs `tsc` accepts, never accepts one it
rejects. What it costs is a narrower rule than it looks. `Cell<any>` is
`Cell<unknown>` and `Cell<string>` is a different class, so a program handing
one to the other is refused where `tsc` allows it, which
`tests/types/g_arg_any_narrower.ts` pins by name. Nothing here boxes that was
not already boxed, and a bare `: any` on a variable, a parameter or a field is
untouched and still the error it was. Measured against Hono, the errors from
`new Hono()` went from 6 `any` refusals to 1, and what they were hiding was
recursive conditional types, `object`, `string & {}` and the web types, none
of which is `any`. `tests/types/g_default_any_constrained.ts` pins the rule.

## What a data-oriented program costs

A million entities a frame is not a language feature; it is a layout and the
code that walks it. `benchmarks/objects/` has the same walk over five million
particles laid out three ways, inner-loop milliseconds and peak RSS:

```
                                          tsllvm    bun   node   peak RSS
millions   pointers, allocation order         17     20     56     187 MB
scattered  pointers, any other order          84    157    303     187 MB
values     one array per field, no pointers    8     11     11      82 MB
```

`millions` is the best case for an array of pointers: the objects are walked
in the order they were allocated, so the prefetcher sees every one coming.
`scattered` is the same array after a fixed permutation, which is what an
entity array is after a few frames of making and dropping. `values` is the
same walk with no pointers and no headers in it, written by hand as one
`Float64Array` per field, and it is a program anyone can write today. So the
packed layout is worth 2.4x at best and an order of magnitude in the shape a
game loop is in, at 44% of the memory.

The other half is what the code costs, measured against the same programs in
C compiled with the same clang, because beating the engines says nothing
about how much is left:

| | tsllvm | clang C |
|---|---|---|
| an entity update loop over two million objects, twenty passes | 57 ms | 56 ms |
| one array per field, five million elements, four passes | 8 ms | 8 ms |
| `fib(40)` | 159 ms | 155 ms |
| `new` in a loop with a ring and a release | 55 ms | 38 ms |

Three rows are at the ceiling, and what put them there is in
[optimisations.md](optimisations.md): an assignment statement no longer reads
its place back, a store no longer takes a second reference where the local's
is about to be released, and the allocator's chunks are a size the kernel can
back with a huge page. The fourth row's gap is the bounds check on
`ring[i & 63]`, whose length and payload pointer are reloaded every turn
because the growth path is a call the optimiser cannot rule out;
`Analysis::loop_guards` already splits a loop in two for the growth question,
so the shape a versioned bounds check needs is there.

## What is refused, and what is left

A static on a generic class is refused by name: `Box` is one class in
JavaScript and one per set of type arguments here, so a static would not be
shared the way node's is. `instanceof` of a generic class is refused for the
same reason, naming no one of the instantiations. `c.m` as a value is refused
with the sentence that JavaScript hands the method back with no receiver, and
`c.m.bind(c)` is what to write.

Not built: an array whose elements are values rather than pointers, reached
by the compiler on its own. It is worth the order of magnitude above, the
packed layout is already reachable by hand, and inferring it costs an escape
and identity analysis over every array, a second element ABI, and a rule for
when `a[i]` is a place rather than a copy. Bounding `any` at run time, which
would box, stays unbuilt and unneeded.

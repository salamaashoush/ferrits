# tsllvm

`README.md` has the pipeline and `ROADMAP.md` what is done. The `NEXT-*.md`
files are per-area prompts carrying decisions already made and traps already
paid for: read the one covering what you are changing before designing against
it.

## The compatibility contract

The observable result is node's. How it is produced is ours.

**Behaviour is node's.** Output, property order, promise and timer ordering,
exit status. A program that behaves differently here has **diverged**, which is
a bug however much faster it got. `./test.sh` and `./conformance.sh` are where
that is settled, and `just ready` runs them with everything else.

**The implementation is free.** Node's internal shape is not the required
design. Its threadpool, its stream machinery and its C++ builtin boundary exist
because a JIT on one thread had no other option. Where static types, whole
program compilation or an ahead-of-time layout reach the same answer by a
shorter route, take the shorter route. That is the project.

**The surface may exceed node's.** An API node does not have is allowed, and so
is a faster implementation of one it does have. Keep a name node also has
behaving the way node's does.

**An unsupported construct is a compile error naming it.** The refusal is what
makes the freedom above safe: the alternative to a divergence is stopping,
never an approximation.

## The API surface is one table

Every method, static, global and node module is declared in `src/api/`, one
file per service, and `infer.rs` and `build.rs` both read it. A member is a
line carrying its signature and how it lowers, so the two cannot disagree about
arity, which they used to and which produced IR that verified and then
miscompiled.

Instance surfaces take the name the specification gives them, `Array.prototype`
and `String.prototype`, and statics take the bare one, `Array` and `Object`. A
service with both halves declares both in its own file.

Four ways a member lowers:

- **`Rt`** calls a runtime helper, naming its arguments by position so the
  table can reorder them, drop them, supply a default, pass the receiver or its
  length, or pass a constant the source never wrote. Most members are this.
- **`Intrinsic`** is an LLVM intrinsic over doubles, which folds for a constant
  argument and is one instruction otherwise. `Math` is all of these.
- **`Custom`** names the function that lowers it, in `src/build/lower/`, for
  the ones that are control flow: `push` growing a payload, `Map.set` storing
  through an interior pointer with the counting either side. The line reads
  `Custom(lower::array::method)`, so a member with nothing behind it and a
  lowering that outlived its member are both compile errors here.
- **`Todo`** is declared and not built. A program reaching one is told which
  member is missing, by name.

**That last one is the working loop, and it is deliberate.** Declare the whole
surface first, including what does not exist, then reduce the errors. It means
a gap is a sentence naming it rather than a member that silently is not there,
it makes what is left countable, and it keeps the contract: the alternative to
a divergence is stopping, never an approximation.

`abi-check` is what holds the ends together: a runtime function whose name
starts `ts_` must be in `src/rt/`'s table with a matching signature, anything
internal to the runtime starts `tsi_` instead, and every member's `Rt` lowering
must name a helper that exists and pass it the number of arguments it takes.

## Adding to the API surface

Three sizes of change, and the first is nearly all of them.

**A member on a surface that exists**, which is also what turning a `Todo` into
a built member is:

1. The line in `src/api/<service>.rs`, carrying the signature and the lowering.
2. If it calls a helper the runtime does not have, the helper in `runtime/` and
   its line in `src/rt/<service>.rs`, which sits beside the api file on purpose.
3. If its lowering is control flow rather than a call, the function in
   `src/build/lower/<service>.rs`, named by the member:
   `Custom(crate::build::lower::array::method)`.

Nothing else, and in particular no dispatch: a member the table names is found
by it. `just abi` then checks the helper exists and takes the number of
arguments the member passes it.

**A whole new surface** is three files carrying its name and one line
registering each:

- `src/api/<x>.rs`, plus `mod <x>;` and `<x>::MEMBERS` in `TABLES`, both in
  `src/api/mod.rs`
- `src/rt/<x>.rs`, plus `mod <x>;` and `<x>::MEMBERS` in `TABLES`, both in
  `src/rt/mod.rs`
- `src/build/lower/<x>.rs` for whatever is `Custom`, plus `pub mod <x>;` in
  `src/build/lower/mod.rs`

A surface a program can `import` is also a line in `MODULES`. A new
`runtime/<x>.c` is a line in `RUNTIME_UNITS` in `src/main.rs`, whose length is
written out beside it.

**A new builtin type** is the one that still costs more than it should. A `Ty`
variant is matched exhaustively in several places, and each match asks a
different question. There is no one table to add it to:

- `src/ty.rs`: the variant, an arm in `is_ptr`, an arm in `Display`
- `src/api/mod.rs`: an arm in the `t!` macro so the table can spell the type,
  and one in `surface_of` so a method call on a value of it finds its members
- `src/rc.rs`: `runtime_counts`, and the `dup`/`drop` pair in `counting_ops`
- `src/mir.rs`: `rc_managed`
- `src/emit.rs`: `elem_ops_symbol`

Miss one of those and the result is a leak or a double free rather than a
compile error, which is what `just rc` and `just sanitize` are for.

**Two things the table cannot spell yet**, so both halves are still written by
hand and can still disagree:

- **A constructor is not a member.** `new X(...)` is an arm in `tc_new`
  (`src/infer/call.rs`) and in `new_expr` (`src/build/new.rs`). What the table
  can say is that it knows the name and has not built it, which `has_surface`
  is for.
- **A static whose result depends on its arguments is not one either.** `ret`
  is a function of the receiver and a static has none, so `Object.entries`,
  `Promise.all` and `Array.from` are arms in `tc_call`. Prefer a signature the
  table can spell; reach for an arm only when the answer genuinely depends on
  what was passed.

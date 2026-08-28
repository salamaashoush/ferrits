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
- **`Custom`** keeps the signature here and the lowering where it is, for the
  ones that are control flow: chain fusion, `push` growing a payload, `Map.set`
  storing through an interior pointer with the counting either side.
- **`Todo`** is declared and not built. A program reaching one is told which
  member is missing, by name.

**That last one is the working loop, and it is deliberate.** Declare the whole
surface first, including what does not exist, then reduce the errors. It means
a gap is a sentence naming it rather than a member that silently is not there,
it makes what is left countable, and it keeps the contract: the alternative to
a divergence is stopping, never an approximation.

So implementing something is changing one `Todo` to an `Rt`, an `Intrinsic` or
a `Custom`, plus the runtime helper if it needs one and its line in `rt.rs`.
Adding something node does not have is a new line. Neither touches `infer.rs`
or `build.rs`.

`abi-check` is what holds the other end: a runtime function whose name starts
`ts_` must be in `rt.rs`'s table with a matching signature, and anything
internal to the runtime starts `tsi_` instead.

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

## A builtin is declared once

The surface to cover is every ES2026 method and most of node's, which is
hundreds. Declare each one in the table in `modules.rs`, on a single line
carrying both its signature and its lowering, so `infer.rs` and `build.rs` read
the same source. `Lower::Custom` is the escape where the lowering is control
flow rather than a call, which is what chain fusion and `push` growing a
payload are.

**Copying the nearest example is what to avoid here, because the nearest
example is the old way.** `charAt` and its neighbours put the signature in
`builtins.rs` and the lowering in a match arm of `build.rs`, in different files
with nothing tying them, and an arity that disagrees across the two produces IR
that verifies and then miscompiles. That is the failure the table was written
to end. Those arms predate it and stay until something forces them to move;
new work goes in the table.

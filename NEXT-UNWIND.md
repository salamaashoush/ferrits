# Prompt: real unwinding, and coroutines that cost what they should

**Done.** `NEXT.md` section 1 records what landed and what the design had to be
corrected on, and `runtime/probes/nested_foreign_catch.sh` is the measurement
that changed the catch pad. The prompt is kept below as it was written.

---

Paste this as the next task. It is one piece of work in two halves that meet in
the middle: the unwinder cannot finish until coroutines stop owning stacks, and
coroutines cannot get fast while they do. Doing either alone leaves the other
holding the bill.

---

Work in `/Users/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green, and anything new gets
   an example that matches bun, node and `tsc --strict`.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence.
3. `--rc-check` and `rc-test.sh` both ways. Half of this is where a value stops
   being owned, so a mistake is a use-after-free rather than a wrong number.
4. `--stats` is the other gate, and it is the one this work exists for. `live=`
   on the last line is what the program still holds at exit. Two of the numbers
   below are leaks and they have to reach a few hundred bytes, not megabytes.
5. Measure against bun and node. `benchmarks/micro/run.sh` and
   `benchmarks/run.sh` have the columns, and both are worthless on a loaded
   machine: check `uptime` first and expect a load average under three.

## Where this stands

Everything synchronous is ahead of both engines. Async is the one place this
compiler loses, and it loses badly:

```
case        tsllvm     bun    node
await          140      20      35     one million awaits of a resolved promise
spawn           29       5      10     start a task, then await it
```

Two leaks, both measured with `--stats`:

```
examples/leaks/throw_across_frames.ts    live=3,840,632   192 bytes a throw
benchmarks/micro/await.ts                live≈120 MB      120 bytes an await
```

The first is a `throw` past a frame that holds a counted value across the call.
The second is the coroutine frame, which nothing counts.

## Why the two halves are one piece

`NEXT.md` section 1 settles the unwinder: table-driven, `invoke` and landing
pads, `__gxx_personality_v0`, `_Unwind_RaiseException`. Read it before starting;
the design is decided and `runtime/probes/foreign_unwind.sh` proves the part
that looked expensive is free.

What it cannot do is unwind out of a task. Tasks are stackful: `makecontext`
gives each one 128 KB and `ts_switch` swaps into it, which is why `ts_await`
saves and restores a handler chain per task. A DWARF unwinder walks the machine
stack through CFI, and a `makecontext` stack does not chain back to the
scheduler, so an exception raised inside a task has nowhere to go.

Making coroutines stackless removes that stack, and with it the problem. So the
order is: unwinding for synchronous code, then stackless coroutines, and then
async unwinding costs nothing extra because a task is an ordinary call.

## Stage 1: unwinding for synchronous code

The MIR is already shaped for it. `Term::Call { unwind }` is an `invoke`,
`Term::Resume` is a `resume`, and the releases `rc.rs::insert_edge_drops` puts
on an unwind edge are the cleanup pad's body. Nothing in `mir.rs` or `rc.rs`
needs new thinking.

- `runtime.c`: `ts_throw` raises an object whose first field is an
  `_Unwind_Exception` with class `TSLLVM\0\0`. The `Handler` free list,
  `ts_handler_push`, `ts_handler_pop` and `_setjmp` all go.
- `emit.rs`: `invoke`, `landingpad`, `resume`, and a `personality` clause. A
  cleanup pad is `landingpad { ptr, i32 } cleanup`; a `try` is
  `landingpad { ptr, i32 } catch ptr null`, which takes everything because
  JavaScript's `catch` does. Pair `__cxa_begin_catch` with `__cxa_end_catch` so
  the unwinder's bookkeeping stays straight.
- `build.rs::unwind_target` answers for calls outside a `try`, not only inside
  one. That is what makes the leak stop.
- Only a frame holding a counted value across an unwinding call needs a pad.
  That is decidable after `rc.rs` has run: if a fallback unwind block ended up
  with no release in it, drop the edge and emit no pad, so a function with
  nothing to lose pays nothing.

**The cost to measure rather than assert.** `attributes #0 = { nounwind
mustprogress }` is on every function today, and that is a claim that nothing
unwinds. It has to become accurate, and a function that can throw loses
`nounwind` and some optimisation with it. Record `benchmarks/run.sh` before and
after; this is the number most likely to move the wrong way.

## Stage 2: coroutines without stacks

A stackful coroutine costs a stack, two context switches per `await`, and a
`malloc` for the task. Measured: three allocations and 120 bytes per await, all
of it leaked, at four to seven times what bun charges.

The answer is the one Rust, C++20, C# and every JavaScript engine use: an async
function becomes a **state machine**. Its frame is a heap object holding the
locals that are live across an `await` and an integer saying where to resume.
`await` returns to whoever called it, and resuming is an ordinary call to a
generated function that switches on that integer. No stack, no register save,
no `swapcontext`, and the frame is exactly as big as the live set instead of
128 KB.

**Some of this exists.** `build.rs::build_coroutine` already puts parameters in
a heap frame, `Body::coroutine` carries a `Coroutine { frame, param_lls }`, and
`FieldOwner::Frame` gives that frame a layout like any other. What is missing is
the rest of the transformation: splitting the body at each `await`, deciding
which locals cross one, and generating the resume function.

- Splitting is a CFG transformation over the MIR, which is the right level for
  it: an `await` becomes a return with a resume index, and the block after it
  becomes a resume target.
- What crosses an `await` is exactly what `rc.rs` already computes for liveness
  at `Term::Await`. Anything live there moves into the frame; anything else
  stays a register.
- The frame is a counted object, so `layout_fields` for `FieldOwner::Frame`
  returning nothing is what leaks it now. Give it the fields and a dropped
  task releases what it held, which closes the second leak.
- `ts_switch`, the hand-written assembly, `TS_STACK_SIZE`, the stack pool and
  the per-task handler chain all go. That is a large deletion and it is the
  point.

**Where to be careful.** A `for` loop containing an `await` has its induction
variable crossing the split, so it lives in the frame; getting that wrong is a
wrong answer and not a slow one. `try` around an `await` means a landing pad in
the resume function as well as the original, which is the stage where the two
halves actually meet.

## Stage 3: async unwinding, which should cost nothing

Once a task is a chain of ordinary calls, an exception raised in one walks out
through ordinary frames and the cleanup pads stage 1 already emits release what
those frames held. What is left is the boundary: something escaping an async
function has to become a rejected promise rather than reaching the scheduler.
That is a catch-all at the top of the resume function, turning the value into
`ts_promise_reject`.

## How to know it worked

- `examples/leaks/throw_across_frames.ts` under `--stats` reaches a few hundred
  bytes live, not 3.8 MB.
- `benchmarks/micro/await.ts` under `--stats` does the same, and its time gets
  near bun's 20 ms rather than 140.
- `benchmarks/run.sh` has not moved, which is what says accurate `nounwind` cost
  nothing that matters.
- `examples/async/*.ts` and `examples/conformance/async_values.ts` still match
  node, and a new example covers `try` around `await`, a throw out of an async
  function, and an await inside a loop.

## Traps

**A promise carries its value as raw bits.** Anything packing one has to widen
an integer to a double first, or the value arrives as its own bit pattern:
`await f(3)` printed 3e-323 rather than 6 until `emit.rs` learned that the only
thing reaching the fallback arm is a number held as an integer.
`examples/conformance/async_values.ts` pins every shape a body can return.

**`__gxx_personality_v0` handles a foreign exception**, so there is no LSDA to
parse and no personality routine to write. `runtime/probes/foreign_unwind.sh`
is the proof, and it should be re-run on any platform before that is trusted
there.

**A landing pad is reached with the frame intact.** That is why `rc.rs` can
keep a value live at `Block::resume` for a same-function catch and let the
handler release it. The frames being unwound *past* are the ones that need the
cleanup pad, and they are gone by the time any handler runs.

**Do not put the handler chain back.** The per-task `handlers` field exists
only because `setjmp` needed one. With table-driven unwinding the tables carry
it, and with stackless coroutines there is no separate stack to carry it for.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive and that `emit.rs::coerce` asserts
rather than falling through.

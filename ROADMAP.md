# Status

`./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh` and `./rc-test.sh`
all pass. Everything compiles through the MIR, with reference counting always
on; the direct-from-AST path is gone.

- [x] A. Closures and function types (lambda lifting, boxed captured cells)
- [x] B. Object literals, interfaces, `null`/`undefined`, `try`/`catch`/`throw`
- [x] C. Standard library: String, Array, Map, Set, iterators
- [x] D. Node surface: process, fs, path; real CLI apps
- [x] E. Promises, async/await, timers; async bodies are state machines, so a
      task owns a heap frame the size of its live set rather than a stack
- [x] F. Strict TypeScript conformance (`noUncheckedIndexedAccess` by default)
- [x] G. Optional chaining, `try`/`finally`, default parameters, destructuring
- [x] H. Tuples, class inheritance with vtables, getters and setters
- [x] I. A mid-level representation, and Perceus reference counting over it
- [x] J. A count on every heap value: strings, arrays, iterators, maps, sets,
      classes, objects, tuples, closures, environments, cells and boxes
- [x] K. Modules: `import` and `export` in every form, relative paths,
      `node_modules` and `package.json`, one MIR module for the whole program
- [x] L. `typeof`, `void`, `in`, the comma operator, `&&=`, `||=`, `??=`,
      `for...in`, and the property order those and `Object.keys` agree on
- [x] M. `enum`, static class members, `#private` fields, rest parameters
- [x] N. `instanceof` and the narrowing it buys, tagged templates, tuple
      spread, class expressions
- [x] O. Table-driven unwinding: `invoke`, landing pads and DWARF rather than
      `setjmp`, so a throw releases the frames it passes through
- [x] P. Stackless coroutines: an async body is split at each `await` into a
      state machine over a counted heap frame, so a dropped task releases what
      it was holding and nothing owns a stack
- [x] Q. `async` methods and static methods, `Promise.reject` and
      `Promise.race`, and `for await...of`
- [x] R. Generators: `function*` and `yield` over the same state machine, with
      `for...of` driving one lazily and `next()` driving it by hand
- [x] S. String literal types and unions of them, and discriminated unions of
      object shapes tagged by one. A union is a pointer plus the layout index
      in the `kind` word of the header, written only by allocations of a layout
      some union names, so an ordinary object still allocates as it did
- [x] T. The rest of the promise surface: `allSettled`, `any` with a real
      `AggregateError`, `withResolvers`, and `then`/`catch`/`finally`. A
      reaction is a task whose only `await` is of the source promise, so there
      is one suspension mechanism rather than two

## Not implemented

These are compile errors with a specific message, never silent divergence:

- `any` / `unknown`, and generics
- unions other than `T | null`, `T | undefined`, string literals, and
  discriminated unions of object shapes. Each rejection names the member that
  made it one
- `JSON.parse` / `JSON.stringify`
- import cycles, which have no evaluation order that runs each module once
- importing a value declared only in a `.d.ts`, there being no code behind it
- `delete`, there being no property a fixed layout could remove
- spreading an array into a call, whose length is not known ahead of time
- `new.target`, which is the class as a value, and a class is not a value here
- decorators, `abstract`
- builtins as first-class values (`arr.map(String)`)
- cycle detection, which will be a compile error rather than a collector
- `async function*` and `yield*`
- regular expressions, `Symbol`, `Proxy`, `eval`
- `next(v)` sending a value into a generator, and `return v` out of one
- cancelling a task, and any scope that owns its children
- threads: every count is thread-local, and the encoding's negative half
  is designed and not implemented

## Next, in order

Written here rather than in a file of its own. One tracker.

**1. Async generators and `yield*`.** `coro.rs` already splits at both
`Term::Await` and `Term::Yield`; what is new is that `next()` returns a promise,
so the generator needs the task machinery underneath it. `yield*` done properly
is not a loop around `next()`, because `return` and `throw` pass through, but a
loop is the right first version if the difference is a compile error rather than
a silent one. `next(v)` and `return v` need the other two type parameters of
`Generator`.

**2. Cancellation.** `TsTask` grows a cancelled flag and a parent, checked at
suspension points; an already-cancelled task resumes into a throw rather than
parking. The thrown value is a synthesised `CancellationError`, built the way
`builtin_aggregate_error` builds its class, including the part that marks
`Error` polymorphic itself. `AbortController` and `AbortSignal` are the surface,
which keeps the examples runnable under node. Build the flag knowing another
thread will set it.

**3. Structured concurrency.** A task group is a counted object holding its
children; leaving the scope waits, and dropping it cancels them. That waiting
belongs in the group's release, where the unwinder already runs a `finally`,
rather than on a special path. A group abandoned mid-flight holds every frame
of every child, so it needs a file in `examples/leaks/`. Decide what a
deadlocked group does before building it: `ts_await` already answers the same
question by exiting 13 when nothing is ready and no timer is pending.

**4. Parallelism.** The decision was yes, so this is the one that needs the rc
encoding's negative half. Shared values get atomic counts and the positive path
stays a plain increment. Which values are shared is a compiler question, not a
runtime one: something like Rust's `Send`, computed over the whole-program field
graph, and a value that crosses a thread without it is a compile error naming
the value, because a data race is the one class of bug `--rc-check` cannot find.
The bump allocator needs per-thread chunks, and `pump_once` has to stop being
re-entrant: `Promise.all`, `race` and `any` drive a nested loop today only
because they can. Measure it against a parallel map over a large array, against
rayon and against bun, not a microbenchmark.

## What holds while doing any of it

- `just ready` green. Do not edit a source file or a script while it runs:
  every recipe rebuilds, so a half-finished edit fails a run you were relying on
  and it reads as a regression.
- An unhandled construct is a compile error naming it.
- `--rc-check` both ways, and `--stats` flat in the iteration count. `test.sh`
  runs every file in `examples/leaks/` at two sizes, so a new leak is caught by
  adding the case rather than by remembering to measure.
- `benchmarks/micro/run.sh` holds `await` at 14 ms and `spawn` at 3 ms, and
  `benchmarks/run.sh` does not move. Check `uptime` first; both are worthless
  above a load average of three.

## Traps that have already cost a day

- Build with `Copy` and let `rc.rs` prove the moves. Hand-writing
  `Operand::Move` leaves the source dropped as well.
- `RValue::ToBits` on a counted value makes the conversion its last read, so
  the release lands before whatever the bits were handed to takes its own
  reference. Pass the pointer to the call instead.
- Inside `rc::insert`, `insert_edge_drops` runs before `place_after_call`.
  The second interposes blocks, and the first measures liveness over the graph
  as it was; the other order hides every edge whose target was just created,
  and values live across a throwing call are then released only on the way back.
- `convert` and `emit.rs::coerce` fall through silently on a pair they do not
  know, keeping the original type rather than asserting.
- A synthesised class has to mark its base polymorphic itself; the pass that
  does it walks only the classes the program declares.
- `ts_array_new` takes the element size first, not a capacity.
- The `tsc` half of the conformance gate is only real if `@types/node`
  resolves. Without it tsc stops at `TS2688`, says nothing about the file, and
  that counts as a pass.

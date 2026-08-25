# Prompt: automatic memory without a GC, and a fast Node surface

Paste this as the next task.

---

Work in `/Users/sashoush/Workspace/tsllvm`. Two goals, in this order:

**1. Replace "bump-allocate and never free" with an automatic, deterministic
memory system that has no garbage collector and no leaks.**

**2. Implement the most-used Node built-ins, and make ordinary CLI and server
programs faster than both bun and node.**

Non-negotiable constraints, in priority order:

1. `./conformance.sh` must stay green. Every example produces byte-identical
   output under tsllvm, bun and node, and passes
   `tsc --strict --noUncheckedIndexedAccess` with zero errors. A program this
   compiler accepts that `tsc` rejects is a bug, and so is the reverse.
2. `./test.sh` and `./benchmarks/verify.sh` must stay green.
3. Fix causes, never symptoms. Do not weaken a test, narrow an example, or
   special-case a benchmark to make something pass. If a test fails, the
   compiler is wrong.
4. Anything unsupported must be a compile error with a specific message.
   Silent divergence from JavaScript is the one unacceptable outcome.
5. No stop-the-world pauses, no tracing collector, no shadow stack scanning.

## Part 1: the memory system

Target: deterministic, automatic, and cheap enough that the benchmark numbers
in `benchmarks/run.sh` do not regress. Build it in this order, measuring after
each stage, because each stage removes work the next one would have to do.

**Stage 1: widen escape analysis.** `infer.rs` already stack-allocates a
`const p = new C(...)` whose every use is a field read. Extend it to:
   - objects, arrays, tuples and closures, not just class instances;
   - values passed to functions that provably do not store them, using an
     interprocedural "does this parameter escape" summary computed to a fixed
     point over the call graph;
   - values returned into a caller that immediately consumes them.
   Report the hit rate: what fraction of allocation sites become `alloca`.

**Stage 2: region inference.** For allocations that escape their frame but not
their *call tree*, infer a region and free it wholesale at the region's exit.
The classic reference is Tofte and Talpin's region inference for ML, and
MLKit's later refinements; read them before designing. A loop body that
allocates temporaries and keeps nothing is the case that matters, because it
is what a text-processing CLI does on every line.

**Stage 3: reference counting with static elision, for the rest.** Use the
Perceus scheme, from Reinking, Xie, de Moura and Leijen, "Perceus: Garbage
Free Reference Counting with Reuse". It ships in Koka and in Lean 4:
   - ownership is passed, so most increments and decrements cancel statically;
   - `drop` specialisation and reuse analysis let a unique value be updated in
     place instead of reallocated, which is what makes functional-style array
     updates fast;
   - borrowed parameters take no count at all.
   Read the paper first. A naive refcount on every assignment will be slower
   than the current bump allocator and is not the goal.

**Cycles.** Reference counting leaks cycles, and TypeScript can build them
(parent pointers, doubly-linked lists). Do not solve this with a tracing
collector. Instead:
   - decide statically which types *can* participate in a cycle: only ones
     that are mutually recursive through a mutable field;
   - for those, either require a `WeakRef`-style annotation on the back edge,
     or run trial-deletion cycle collection scoped to just those types;
   - prove the rest acyclic and let refcounting handle them exactly.
   Whatever you choose, write a test that constructs a cycle and asserts the
   memory is reclaimed, and one that asserts a program with no cycles never
   calls the cycle collector.

**Measurement is part of the deliverable.** Add `benchmarks/memory.sh`
reporting peak RSS and total bytes allocated for each benchmark and CLI app,
compared against bun and node. A memory system that is not measured is not
finished.

## Part 2: the Node surface

Implement, in this order, driven by what real programs actually import:

1. `JSON.parse` and `JSON.stringify`. Parse needs a typed target:
   `JSON.parse<T>(s)` validating against `T` at runtime and throwing on
   mismatch is the honest design, since `any` does not exist here. Make the
   parser fast: no intermediate generic value tree, decode straight into the
   target layout.
2. `Buffer` / `Uint8Array` / typed arrays, so `readFileSync` without an
   encoding stops being a compile error.
3. `node:fs` async (`fs/promises`) on the existing coroutine scheduler, plus
   streams good enough for line-by-line reading of a large file.
4. `node:http` server, and `node:net`, on a real event loop (kqueue on macOS,
   epoll on Linux) rather than the current timer-only loop.
5. `node:crypto` hashing, `node:url`, `node:util`, `node:events`,
   `node:child_process`, `node:readline`.
6. Multi-file `import` of the program's own modules, then a resolver good
   enough to compile a small dependency from npm.

For each one: add a conformance example that runs identically under all three
engines, and a `benchmarks/cli.sh` entry. Land them one at a time with the
suites green in between.

## Performance work

- Profile before optimising. The last round found a 6x loss in `replaceAll`
  from calling `memcmp` per byte instead of anchoring with `memchr`; guessing
  had pointed at substring copying, which turned out to be worth nothing.
  Add `benchmarks/profile.ts` style phase timing to any workload you optimise.
- Link the runtime as LLVM bitcode and enable LTO so runtime calls inline into
  the caller. `ts_array_at`, the string helpers and the refcount operations
  all want to be inlined.
- Small-string optimisation: store short strings inline in the header instead
  of a separate allocation.
- Interprocedural representation selection: `number` parameters currently
  fall back to `double` at closure and virtual-call boundaries. Specialise
  monomorphic call sites.
- Devirtualise more: a method with exactly one implementation in the whole
  program can be called directly even when the class is polymorphic.
- Keep `--fast-math` opt-in and the default column bit-identical to node.

## What "faster than bun and node" has to mean

Report wall clock for whole programs, not microbenchmarks, and always show
the `/usr/bin/true` exec baseline so the reader can subtract it. State
honestly where you lose. The current standing on `examples/cli/wc.ts` is:

| input | tsllvm | bun | node |
|---|---:|---:|---:|
| 6.7 MB | 79.6 ms | 82.7 ms | 141.3 ms |
| 419 KB | 15.0 ms | 26.8 ms | 50.6 ms |
| tiny | 9.6 ms | 20.4 ms | 40.8 ms |
| exec baseline | 7.1 ms | 7.1 ms | 7.1 ms |

Beat that, and do not regress `benchmarks/run.sh`.

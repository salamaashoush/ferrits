# WebAssembly

`import * as m from "./add.wasm"` reads the module and compiles it. The bytes
are on disk when `tsllvm build` runs, so everything an engine discovers at run
time is known. The type section says what every export takes and answers,
control flow is structured, and the operand stack is balanced. Each function
becomes an LLVM function, `m.add(1, 2)` is a direct call to a native symbol,
and nothing of the module survives to run time. That is the same decision
`crates/tsllvm/src/regex/` made for a pattern written in the source, and it is
its own mechanism under `crates/tsllvm/src/wasm/` rather than a path through
the API table. `mod.rs` is the shapes, `parse.rs` the binary format, `emit.rs`
the translation, `simd.rs` the vector proposal, `wasi.rs` what preview 1
declares, and `text.rs` a printer for a module, which is how a fixture checked
in as bytes is read.

## Written as IR, not through the MIR

Everything here is below what the mid-level representation describes. A wasm
value is an `i32`, an `i64`, a `float`, a `double` or a `<16 x i8>` in a
register. Going through the MIR would carry every wasm number as this
compiler's `number`, an `i64` or a `double`, and pay a truncation on every
`i32.add`. So `emit.rs` writes LLVM functions directly. The operand stack is a
compile-time list of SSA names, so `local.get 0; local.get 1; i32.add` is one
instruction. `block`, `loop` and `if` become labels and slots that `mem2reg`
turns back into the phi nodes they always were. And the vector proposal is
LLVM's own vectors, one bitcast and one instruction per opcode, so a target
with the instruction gets the instruction.

The exports are typed from the binary. `i32`, `f32` and `f64` are a `number`
and `i64` is a `bigint`, which is node's own boundary, since mapping an `i64`
to a double would lose every value above 2^53 without saying so. A memory
export answers a `WebAssembly.Memory` and a global export the value it held
when the module finished instantiating, which is what node's ESM integration
does. A `.wasm` file wins over a `.d.ts` beside it, because the sidecar that
lets `tsc` type the import is a candidate for `./add.wasm` under the rule that
finds `./m.d.ts` for `./m`, and taking it would compile the declarations and
none of the module.

## Three things that are load-bearing

**Linear memory is the `ArrayBuffer` that already exists.** A wasm memory is a
`TsWasmMemory` holding a `TsBuffer`, so a program reaches into it with the
views, the counting and the detach-on-`transfer` that are already built, and
there is no second path walking the views from the wasm side. `memory.grow`
is `ts_buffer_transfer`, so the buffer that was there detaches and every view
over it reads as length zero, which is what the specification says a grow does
and what node does. An earlier design made the memory a resizable buffer, which
never detaches, and `resizable`, `maxByteLength` and the identity of
`memory.buffer` after a grow were all observably wrong. Every load and store
checks the address against the memory's current length; V8 reserves eight
gigabytes of address space and lets the hardware do it, which does not show on
the bandwidth-bound benchmarks here and would on a pointer-chasing one. A
guard page is possible and would be a change to the buffer's allocation for
one kind of asker, a second mechanism in the one place this project has been
most careful to keep one, so it waits on a random-access measurement.

**A trap is an exception.** `ts_wasm_trap` goes through `tsi_throw_named`, so
a `try` around a wasm call takes a `WebAssembly.RuntimeError` through the same
unwinder a TypeScript `throw` uses ([unwinding.md](unwinding.md)). That works
only because the export wrappers are seeded into `mir::unwinding_bodies`
before the fixpoint runs: a wasm body is not in the MIR, so without the seed
the caller keeps `nounwind` and LLVM deletes the landing pad along with the
releases on it, and the seed has to carry up the call graph.

**What is not built is refused by name and by byte offset.** `Refusal`
carries the offset because a wasm binary has no lines, and `wasm-objdump` puts
an instruction next to it. A module using a proposal this compiler declines
stops the build and never runs approximately.

## What is built

The whole of WebAssembly 2.0. That is the core instruction set, structured
control flow, `br_table` and `call_indirect`, sign extension, non-trapping
float-to-int, multi-value blocks, and reference types with the tables
`call_indirect` goes through. Then bulk memory (`memory.copy`, `memory.fill`,
`memory.init`, `data.drop` and the table operations beside them), and all 236
opcodes of the vector proposal.

From 3.0: tail calls, so a loop written as recursion runs in constant stack;
and extended constant expressions. Multiple memories and a 64-bit address
space, which are two shapes of one refactor, every memory instruction naming
its memory and every address being the width that memory declared, with a
cross-memory `memory.copy` counting at the narrower index type. And exception
handling as `try_table`, `throw` and `throw_ref`.

A `try_table` is a landing pad and a switch on the tag, and what its clause
list does not name is raised again rather than swallowed, which is what keeps a
trap uncatchable. The pad is `catch ptr null`, because the personality routine
has no notion of a wasm tag and must select the frame for every exception. The
pass path raises the exception again through `ts_wasm_resume` rather than
`resume`: a `resume` from there left the two phases of the unwind disagreeing
about which frame handles it, and a `catch_all` took a trap it had decided not
to. Whether the unwinder carries a wasm exception is asked of the
counting pair the throw site handed over, `tsi_exc_ops == &ts_elem_wasm_exn`,
because a kind word at an offset reads an `Error`'s own first field. An
`exnref` has no destructor, wasm never releasing one, so the frame that caught
one owns it: `ts_wasm_exn_take` gives up the runtime's claim, `throw_ref`
clears the slot, and the return path drops what is left. A wasm exception does
not cross into TypeScript as itself: node hands out a `WebAssembly.Exception`,
here there is one error class, and the export wrapper converts.

Every instruction checks the types of the operands it pops, so a module whose
widths do not line up is refused by name and offset rather than translated
into IR that miscompiles, and that check found a wrong row in this compiler's
own conversion table. The section order is not the numeric order of the ids
(the tag section is 13 and sits between memory and global; the data count is
12 and comes before the code), and a comparison of the ids refused every
module with either.

`node:wasi` is complete for `wasi_snapshot_preview1`, all forty-six calls. The
preopens table is the sandbox: a module reaches nothing it cannot name from a
descriptor it was given, an absolute path is refused, and a `..` that would
climb past the root is refused rather than followed.

## What it costs

`benchmarks/micro/wasm.ts` is the measurement and `wasm.mjs` beside it the
engines' half. Against node the call boundary is eleven times faster, a
one-shot run twice, startup nothing against eleven milliseconds, and a hot loop
a tie, which is the honest answer, since an optimiser and a warm JIT reach the
same code.

## What is refused, and why

Each is one message from `parse.rs` or `emit.rs` naming the construct and the
byte.

- **The garbage collector proposal**, at the `0xfb` prefix. Everything this
  runtime counts is reference counted, and a wasm GC heap has cycles by
  construction, so the two do not compose; if it is built it is its own heap
  with its own tracing, with what crosses into TypeScript refused until there
  is a reason for it to cross.
- **Threads and atomics**, at the `0xfe` prefix, and a shared memory where its
  limits say so. The translation half is small once the runtime can share, an
  atomic load being a load with an ordering and `memory.atomic.wait` a futex,
  and the count encoding's negative half is in use now
  ([threads.md](threads.md)), so this is nearer than it was.
- **Relaxed SIMD**, whose whole point is that an implementation may answer
  either of two results, so a program's answer would depend on the host. This
  project's contract is that it does not.
- **The legacy exception instructions** `try`, `catch`, `delegate` and
  `rethrow`, which `try_table` replaced; the message says to build with the
  current proposal, which is a toolchain flag rather than a second unwinder
  shape here.
- **A module whose bytes arrive at run time.** `WebAssembly.compile` and
  `WebAssembly.instantiate` over a buffer have no type section when the
  program is compiled and no code to call. An interpreter is two thousand lines
  and slow by construction, and vendoring one is a positioning decision the
  first paragraph of `README.md` has already made.
- **The smaller ones.** An imported memory, table or global, a module's own
  being built. `table.init`, since an element segment is laid out at compile
  time, which is why a table costs nothing to instantiate. A table of more than
  2^20 entries, and a 64-bit table, a table being three arrays in the module's
  own storage. An export answering more than one value, which would want a
  `Ty::Tuple` and a rule for the order. A `v128` or a reference crossing into
  TypeScript in either direction, and a tag carrying a `v128` or an `exnref`.
  And WASI preview 2 and the component model, which are an interface type
  system and a canonical ABI wearing the same name.

## The one divergence

A wasm arithmetic operation that synthesises a NaN may answer one whose sign
differs from node's. The specification leaves the payload and the sign of such
a NaN open, and node's is whatever the host processor produces: `-0.0 / 0.0`
on x86 is `0xffc00000`, and the same expression folded at compile time is
`0x7fc00000`. Both are NaN to every program that prints one, and matching node
would mean stopping the optimiser folding constant float arithmetic at all.
`tests/wasm/simd/main.ts` pins the 228 vector opcodes whose answer is pinned;
this is the one that is not.

## How it is held

`tests/wasm/*/main.ts`, one directory per area (`compute`, `memory`,
`memories`, `simd`, `exceptions`, `traps`, `wasi`), byte-identical to node; the
WASI case has a `main.reference.ts` beside it, node having no way to hand an
import object through the ESM integration. `tests/leaks/wasm_memory.ts` and
`wasm_exceptions.ts` hold `live=` flat in the turn count, the second covering
the pair with no destructor. `just sanitize` is the gate for the bounds checks,
a wasm module being somebody else's bytes deciding where this program writes.
bun runs none of these, not implementing the WebAssembly ESM integration, and
every fixture says so with `bun-diverges`.

## What is left

Validation beyond operand types: stack height, the arity a branch carries,
whether a `br` target's types match, and the polymorphic stack after
unreachable code. A module invalid in one of those ways may still be
translated, and what comes out is undefined rather than refused. The emitter
already walks the operand stack with a type on every value and a height per
block, so what it needs is the branch-arity check at `br`, `br_if` and
`br_table` and a height check at each `end`, and node is the reference for
which modules are refused. That is the sharpest edge here and the first thing
to close. Threads over the shared count, the guard-page measurement, and the
GC proposal as its own heap follow it in that order.

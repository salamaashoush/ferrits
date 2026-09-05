# WebAssembly: what is built, and what is not

This was a prompt. It is now the record: the decisions that were made, the
traps that were paid for, and the gaps that are left with what is already
decided about each. Read it before changing anything under `crates/tsllvm/src/wasm/`.

`crates/tsllvm/src/wasm/mod.rs` is the shapes, `parse.rs` the binary format, `emit.rs` the
translation, `simd.rs` the vector proposal, `wasi.rs` what preview 1 declares,
and `text.rs` the disassembler `tsllvm wasm <file>` prints.

---

## The decision the whole thing rests on

**Compile the module. Do not interpret it.**

The bytes are on disk when `tsllvm build` runs, so everything an engine
discovers at run time is known: the type section says what every export takes
and answers, control flow is structured, and the operand stack is balanced.
Each function becomes an LLVM function and `m.add(1, 2)` is a direct call to a
native symbol. Nothing of the module survives to run time.

That is the same decision `crates/tsllvm/src/regex/` made. A pattern written in the source is
compiled to a matcher rather than fed to an engine, and a module named by an
`import` is compiled to code rather than fed to one.

It is written as IR rather than through the mid-level representation because
everything here is below what that describes. A wasm value is an `i32`, an
`i64`, a `float`, a `double` or a `<16 x i8>` in a register. Going through the
MIR would carry every wasm number as this compiler's `number`, which is an
`i64` or a `double`, and pay a truncation on every `i32.add`.

**The exports are typed from the binary.** `import * as m from "./add.wasm"`
answers signatures built from the module's own type section, so there is no
`any` at the boundary and no discovery at run time. `i32`, `f32` and `f64` are
a `number` and `i64` is a `bigint`, which is node's own boundary; a memory
export answers a `WebAssembly.Memory` and a global export the value it held
when the module finished instantiating, which is what node's ESM integration
does.

---

## What is built

Everything in WebAssembly 2.0:

- the core instruction set, structured control flow, `br_table`, `call_indirect`
- sign extension, non-trapping float-to-int, multi-value blocks
- reference types, and the tables `call_indirect` goes through
- bulk memory: `memory.copy`, `memory.fill`, `memory.init`, `data.drop`, and
  the table operations beside them
- the vector proposal, all two hundred and thirty-six opcodes

And from 3.0:

- tail calls, so a loop written as recursion runs in constant stack
- extended constant expressions
- multiple memories
- a 64-bit address space
- exception handling, as `try_table`, `throw` and `throw_ref`

And `wasi_snapshot_preview1`, complete: all forty-six calls, with the preopens
table as the sandbox.

The measurements are in `benchmarks/micro/wasm.ts`, and `wasm.mjs` beside it is
the engines' half. Against node: the call boundary eleven times faster, a
one-shot run twice, startup nothing against eleven milliseconds, and a hot loop
a tie, which is the honest answer, an optimiser and a warm JIT reaching the
same code.

---

## The gaps, in the order they are worth closing

### 1. Validation is partial, and that is the sharpest edge here

Every instruction checks the *types* of the operands it pops, so a module whose
widths do not line up is refused by name and offset rather than translated into
IR that miscompiles. That check found a real bug in this compiler's own
conversion table while it was being written.

What is not checked is the rest of validation: stack height, the arity a branch
carries, whether a `br` target's types match, and the polymorphic stack after
unreachable code. A module that is invalid in one of those ways may still be
translated, and what comes out is undefined rather than refused.

**The decision:** this is worth finishing and is not hard. `Gen` already walks
the operand stack with a type on every value; what it needs is the branch-arity
check at `br`, `br_if` and `br_table`, and a height check at each `end`. Do that
before anything else here, because every other gap is safer with it.

An engine is the reference: node refuses an invalid module with a message
naming the function and the byte, and the two should agree about *which*
modules are refused even where the words differ.

### 2. The garbage collector proposal

Refused by name at the `0xfb` prefix. It is the largest thing left: struct and
array types, a subtyping lattice, `ref.cast` and `br_on_cast`, and a tracing
collector under all of it.

**The decision made:** not by adding a second memory manager. Everything this
runtime counts is reference counted, and a wasm GC heap has cycles by
construction, so the two do not compose. If it is built, it is built as its own
heap with its own tracing, and what crosses into TypeScript is refused by name
until there is a reason for it to cross. Kotlin, Dart and Java target it; C,
C++ and Rust do not.

### 3. Threads and atomics

Refused by name at the `0xfe` prefix, and a shared memory is refused where its
limits say so.

**The decision:** this is blocked on the runtime rather than on the
translation. Every reference count here is thread-local and the encoding's
negative half is designed and not implemented, which is the last line of
`ROADMAP.md`'s own list. The wasm half is small once that exists: an atomic
load is a load with an ordering, and `memory.atomic.wait` is a futex. Do not
start it from this side.

### 4. The bounds check, where an engine has a guard page

Every load and store checks the address against the memory's current length.
V8 reserves eight gigabytes of address space instead and lets the hardware do
it, so its accesses cost nothing.

It does not show on the benchmarks here, which are bandwidth-bound, and it
would on a pointer-chasing workload. The check is one compare and a branch the
predictor gets right, and LLVM hoists the length and the data pointer out of a
loop that has no call in it.

**The decision:** a guard page is possible and is a change to
`runtime/arraybuffer.c` rather than to the translation: a wasm memory would
`mmap` its maximum with `PROT_NONE` and `mprotect` what it has grown into. That
would make the buffer's allocation strategy depend on who asked for it, which
is a second mechanism in the one place this project has been most careful to
keep one. Measure a random-access workload before spending it.

### 5. Relaxed SIMD

Refused on purpose, and this one should stay refused. Its whole point is that
an implementation may answer either of two results, so a program's answer would
depend on which host it ran on. This project's contract is that it does not.

### 6. The legacy exception instructions

`try`, `catch`, `delegate` and `rethrow`, which `try_table` replaced. Refused
by name with a message saying so. A toolchain emits `try_table` today;
emscripten still emits the old shape under an older flag, and the answer to
that is the flag rather than a second unwinder shape here.

### 7. A module whose bytes arrive at run time

`WebAssembly.compile` and `WebAssembly.instantiate` over a buffer have no type
section when the program is compiled and no code to call, so they are refused
by name. `import * as m from "./m.wasm"` is the form that works.

**The decision, unchanged:** refusing it is the right first answer and costs
nothing to revisit. Writing an interpreter is around two thousand lines and
slow by construction; vendoring one is a positioning decision, the README's
first paragraph saying this compiler has no JIT. Neither is worth it until
something actually needs the dynamic case.

### 8. The smaller refusals

Each is one message naming the construct and the byte:

- an imported memory, table or global. A module's own are built; nothing yet
  has a reason to hand one in.
- `table.init`, an element segment copied at run time. Active segments are laid
  out at compile time instead, which is why a table costs nothing to
  instantiate.
- a table of more than 2^20 entries, and a 64-bit table. A table is three
  arrays in the module's own storage rather than an allocation, so its size is
  a compile-time number.
- an export answering more than one value. Node maps one to an array; here it
  would want a `Ty::Tuple` and a rule for the order, and nothing has asked.
- a `v128` or a reference crossing into TypeScript, in either direction.
- a tag carrying a `v128` or an `exnref`, the payload being an array of
  eight-byte slots.
- WASI preview 2 and the component model, which are a different thing wearing
  the same name: an interface type system and a canonical ABI over it.

---

## Traps already paid for

**`unwinding_bodies` walks the MIR, and a wasm body is not in it.** A wasm
function throws when it traps, so the wrappers are seeded into that fixpoint
before it runs. Without the seed the caller keeps `nounwind` and LLVM deletes
the unwind edge of the `try` around it, taking the releases on it. Seeding
after the fixpoint is not enough: it has to carry up the call graph.

**`resume` out of a `catch` clause does not do what it looks like.** A
`try_table` lands in a pad with `catch ptr null`, because the personality
routine has no notion of a wasm tag and must select this frame for every
exception. Resuming from there leaves the two phases of the unwind disagreeing
about which frame handles it, and what was observed was a trap being caught by
a `catch_all` that had already decided not to take it. What the pass path does
instead is raise the exception again through `ts_wasm_resume`, which is the
shape `catch (e) { throw e }` already had.

**A value the compiler laid out keeps its count in the eight bytes before the
pointer.** Asking whether the unwinder is carrying a wasm exception by reading
a kind word at offset four reads an `Error`'s own first field, and answered
whatever happened to be there. The test is the counting pair the throw site
handed over: `tsi_exc_ops == &ts_elem_wasm_exn`, which nothing else can be.

**An `exnref` has no destructor.** wasm never releases one, so a `catch_ref`
handler that neither raises it again nor is the last thing in the program would
leak it. The frame owns it: `ts_wasm_exn_take` gives up the runtime's claim,
the frame keeps it in a slot, `throw_ref` clears the slot, and the return path
drops whatever is left. An earlier design had `ts_wasm_throw` discard whatever
was held before, which double-freed a value a TypeScript `catch` already owned.

**A wasm exception must not cross into TypeScript as itself.** Node hands out a
`WebAssembly.Exception`; here there is one error class, so the export wrapper
converts. Letting the object through would mean a `catch (e)` reading `e.name`
at an `Error`'s offset from a `TsWasmExn`.

**The section order is not the numeric order of the ids.** The tag section is
13 and sits between the memory section and the global one; the data count is 12
and comes before the code. Comparing the ids directly refused every module that
had either, and a bulk-memory module has the second.

**A cross-memory `memory.copy` takes its count at the narrower index type.** A
copy from a 32-bit memory into a 64-bit one counts in `i32`, because the source
cannot hand over more bytes than it has addresses for. Node refuses the other
spelling.

**`memory.grow` is a transfer and not a resize.** The buffer that was there
detaches and every view over it reads as length zero, which is what the
specification says a grow does to a view and what node does. An earlier design
made the memory a resizable buffer, which never detaches: `resizable`,
`maxByteLength` and the identity of `memory.buffer` after a grow are all
observable, and all three were wrong.

**A NaN an arithmetic operation synthesises has no pinned sign.** `-0.0 / 0.0`
on x86 is `0xffc00000` and the same expression folded by the optimiser is
`0x7fc00000`. Both are NaN to every program that prints one, and the
specification leaves it open. It is in `ROADMAP.md`'s divergence list; matching
node would mean stopping the optimiser folding constant float arithmetic.

**A `.wasm` file wins over the `.d.ts` beside it.** The sidecar that lets `tsc`
type the import is a candidate for `./add.wasm` under the same rule that finds
`./m.d.ts` for `./m`, and taking it compiles the declarations and none of the
module.

**`examples/**` and `benchmarks/**` are ignored and re-included by shape.** The
rule used to list extensions, and six `.wasm` fixtures and a `.mjs` went
missing until someone looked. It asks whether the name has a dot now, which is
the question its own comment was asking.

---

## How to know it worked

- `tests/wasm/*/main.ts`, one per area, byte-identical to node.
  `just conformance` runs a `main.reference.ts` beside one where node cannot run
  the same file, which is the WASI case: node has no way to hand an import
  object through the ESM integration.
- `tests/leaks/wasm_memory.ts` and `wasm_exceptions.ts`, whose `live=` has
  to be flat in the turn count. The second one covers the pair with no
  destructor.
- `just sanitize`, which is the gate for the bounds checks: a wasm module is
  somebody else's bytes deciding where this program writes.
- `tsllvm wasm <file>` prints a module, which is how a fixture checked in as
  bytes is read and how a refusal's byte offset is placed.
- bun runs none of these: it does not implement the WebAssembly ESM
  integration, and every example says so with `bun-diverges` rather than
  quietly comparing against nothing.

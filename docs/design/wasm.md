# WebAssembly

Two directions, and this document is both. A `.wasm` a program imports is
compiled into the program, which is the first half below. A program is
compiled *to* a `.wasm` with `--target wasm32-wasip1`, which is the second,
under [The target](#the-target). The two meet in the gate: every program the
target builds is run under wasmtime and, again, imported by a native program
of this compiler's own, so the second half is what tests the first.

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

## The target

`tsllvm build --target wasm32-wasip1 app.ts` writes `app.wasm`, a WASI
preview 1 command module: `_start`, one exported memory, imports from
`wasi_snapshot_preview1` and nothing else. It runs under wasmtime, wasmer and
any other preview 1 host, under node through `node:wasi`, in a browser
through a preview 1 shim, and under this compiler's own runtime by importing
it. `tsllvm run --target wasm32-wasip1 app.ts` runs it under wasmtime with
the working directory, `/tmp` and the zone database preopened and the
machine's zone in `TZ`, which is what a native build sees of the same
machine. `wasm32-wasi` is accepted as the same triple.

### Which toolchain, and why not zig

The Linux triples select `zig cc` ([cli.md](cli.md)); this one selects
wasi-sdk's clang, found through `WASI_SDK_PATH`, `/opt/wasi-sdk`, or a
`wasi-sdk*` unpacked under `~/.local/share`, and refuses by name without
one. zig knows the triple and was measured first, and two things about
exceptions ruled it out. A program here catches through the exception
handling proposal in its standardised form, `try_table` and `exnref`, which
is the only form wasmtime runs and the form this compiler's own reader
takes. The LLVM backend still writes the legacy form unless told
`-wasm-use-legacy-eh=false`. Under LTO that option has to reach the link as
well as the compile, and zig's linker does not take it. And zig's clang 21
puts the exception tag's definition into the debug string section when a
unit both throws and catches and then refuses its own object. wasi-sdk 34
carries clang 23, a libc with `setjmp` built over the same proposal for
`json.c`'s bail-out, a libunwind that defines the tag once, and a libc++
built to throw for `ada`. `toolchain::WASM_FEATURES` is the flag set:
SIMD, tail calls and the exception proposal on, and nothing an engine may
answer two ways, so relaxed SIMD, threads and memory64 are off.

### A pointer is four bytes, and everything that followed

The emitted module is neutral: `ptr` is laid out by the backend and `i64`
is eight bytes everywhere. What is not neutral is every byte count the
compiler computes of its own, and there were more of those than the code
admitted. `Ty::layout` takes the target and answers four for a pointer
where a pointer is four. `finish_layouts` and the emitter's
`struct_layout` derive a class's size, a field's offset, a tuple's, an
environment's and a coroutine frame's from it. The offsets handed to the
runtime through `ts_set_error_layout` come from the same rule, so the two
sides cannot disagree about where `message` sits.

The runtime had the same assumption in prose: "an element is eight bytes",
"a word is a pointer". Every array of pointers it built, `split`, `keys`,
`entries`, `Promise.all`'s answers and a dozen more, was built at stride
eight, which the compiled code on wasm32 reads at stride four.
`tsi_elem_width` answers a runtime-built array's stride from its element
operations, and `TS_PTR`, `ts_load_ptr` and `ts_store_ptr` are the stride
and the copies where the element is a pointer. That sweep found two
divergences the native build had been carrying: a `Map<string, boolean>`
snapshot read a byte where the runtime had written a word, so
`console.log` of such a map printed the third value wrong, and an
`AsyncLocalStorage<number>` stored its number through a `void *`. Both are
fixed at the source, and `tsi_elem_width` is what stops the first coming
back. A `bigint` that fits the word is `sizeof(void *) * 8 - 2` bits wide,
thirty here, and a `Map` keyed by `number | undefined` keeps the key in the
number half of its entry, where sixty-four bits fit on every target.

### A call is held to its type

A native call passes arguments in registers and a body that reads fewer of
them, or answers something the caller ignores, is the ordinary calling
convention. WebAssembly's `call_indirect` checks the callee's type against
the call's and traps on any difference, which is the property that makes
the table safe and also what turned four conventions here into traps.
`fn_abi_same` is strict on this target: a callback declaring fewer
parameters than the slot passes goes behind the adapter every other
mismatch already goes behind, which keeps its identity through
`TsClosureRef.identity`. A coroutine's body takes its frame and nothing
else, since the scheduler enters it with nothing else, and an async
lambda's spawner is declared under the closure ABI it is called by. The
iterator box callbacks answer the bits of a word, with `Body::returns_bits`
handing the value over owned, because the cursor calls every one through
one pointer type. A property getter takes the count a witness slot's
caller passes, and `TsPropertyGet` in `rt.h` is that signature for the C
side too. `ts_resolve_void` takes the argument every `(value: void) =>
void` is passed. Each of these was a native miscompile in waiting; a
`call_indirect` is what made them observable.

### Exceptions

`ts_throw` raises with the `throw` instruction, under the tag libunwind
defines, and the emitter's pads are the funclet form the backend wants. An
unwind edge lands on a `catchswitch` whose one `catchpad` takes everything,
and the exception object comes from `llvm.wasm.get.exception`. The handler
leaves the funclet at once through `catchret`, so the releases and the
handler body after it are ordinary code outside any funclet and carry no
operand bundle. The personality named is `__gxx_wasm_personality_v0`,
because the backend recognises that name and no other, and it is never
called, a catch-all needing no selection. What the shape costs is the
`resume`: a pad that only released what its frame held raises the same
object again through `ts_exc_rethrow`, and a throw past three cleanup
frames is four throws. A throw nothing catches is a trap the engine would
report in its own words, so the entry is `ts.program` inside a
`__main_argc_argv` that carries the one catch-all every program has and
hands what it caught to `ts_exc_uncaught`, which prints what node prints
and exits 1.

### The runtime under WASI

Preview 1 has files, clocks, random bytes, arguments, the environment and
the standard streams, and a socket only where the host handed one in
already accepted. It has no `connect`, no `listen`, no `fork`, no signals,
no terminal and no threads. So the runtime's archive for the target leaves
out the units that need one of those, and `WASM_ABSENT` in
`runtime/units.rs` is the list with the reason for each. `driver::link`
refuses a program that reaches a helper of one by the surface's name before
anything is compiled. The refused surfaces are `node:net`, `node:http`,
`fetch`, `node:worker_threads`, `tsllvm:parallel`, `node:child_process`,
`node:sqlite`, `node:crypto`, `Intl`, `node:ffi`, an addon, `tsllvm:tui`,
`tsllvm:gfx`, and a `.wasm` inside a `.wasm`. What stays is the language, the strings, the collections,
`JSON`, `Date` and `Temporal`, `node:fs` in full, `node:path`, `node:os`,
`node:readline`, streams, timers, promises, `node:zlib`, `URL` and
`Buffer`.

Three things the loop needed. The poller is a third backend in `poll.c`
over `poll_oneoff`, with the interest table in the file because one
process is one thread and one loop, and a wake is a flag for the same
reason. The thread pool runs each piece of work at submit and posts its
completion for the loop's next turn, which is the order node gives a
callback. And wasi-libc's `localtime_r` answers UTC whatever `TZ` says, so
`date.c` reads the TZif file `TZ` names under `/usr/share/zoneinfo` itself
when the host hands that directory in. `chmod` is accepted and changes
nothing, there being no mode to set, which is what node does on the other
platform without one.

### What it costs

`benchmarks/core` at `--release`, each the best of three, wall clock
including the engine's start, which is 2.3 ms under wasmtime and 20 under
node:

```
                    native   wasmtime   node    wasm/native   wasm/node
arithmetic           17 ms      20 ms   42 ms      1.14x        0.46x
class_dispatch      125 ms     133 ms  353 ms      1.06x        0.38x
map_string_keys      18 ms      32 ms   57 ms      1.77x        0.56x
closure_calls         8 ms      20 ms   35 ms      2.51x        0.56x
array_reads           6 ms      15 ms   34 ms      2.57x        0.45x
allocation_rc         5 ms      13 ms   38 ms      2.47x        0.34x
promise_await         2 ms       6 ms   36 ms      3.53x        0.16x
object_fields         3 ms      12 ms   29 ms      3.88x        0.42x
```

Compute is within fifteen percent of native. The allocation-heavy rows are two to
four times native, which is the difference between LLVM's code and
Cranelift's over the same bump allocator plus the bounds check on every
load, and every row is under half of node. A hello world is 54 KB and a
program with classes, a map, a throw and `JSON.stringify` is 80.

### How it is held

`just wasm` is the `wasm` group. Every example and every conformance
fixture is built for the target, run under wasmtime with the working
directory, `/tmp` and the zone database preopened, and held to node's
output and exit status. Then the same module runs again, imported by a
native program the gate writes beside it and started through `node:wasi`,
which is this compiler's own reader running this compiler's own output. A
program the target refuses passes with the refusal as its note, since the
refusal is the contract. `engine-lacks: wasi` marks the five fixtures
whose observable belongs to the machine: errno numbering, file modes, a
symlink to an absolute path, `statfs`, and `os.platform()`. The group
skips with a sentence where wasmtime or wasi-sdk is missing.

Running the compiler's output through its own reader found three faults
in the reader that its own fixtures had not. A body reaching its `throw`
through a `return_call` kept `nounwind`, and LLVM deleted the `try_table`
above it. A local of `exnref` type was zeroed with an integer. And a
descriptor subscription to `poll_oneoff` was refused rather than answered,
which is what a guest reading its standard input needs. All three are
fixed, and the second half of this group is what holds them.

## What is left

Under the target, in the order they are worth doing. `Intl` over ICU,
which compiles for wasm32 and is a matter of the unit list and the data
object. `node:crypto` over BoringSSL, which wants its generic C paths and
`getentropy`. `node:sqlite` with the amalgamation's WASI flags. A
`wasm-opt` pass after the link where binaryen is on the path, which is
worth measuring before it is on by default. Threads over
`wasm32-wasip1-threads` once the counting is written for a shared memory.
A browser build of `tsllvm:gfx`, which is raylib's own web platform under
Emscripten and a different host from WASI. A `.wasm` inside a `.wasm`
build is refused, the reader's IR being the native personality's shape.

Under the reader, validation beyond operand types: stack height, the
arity a branch carries, whether a `br` target's types match, and the
polymorphic stack after unreachable code. A module invalid in one of those ways may still be
translated, and what comes out is undefined rather than refused. The emitter
already walks the operand stack with a type on every value and a height per
block, so what it needs is the branch-arity check at `br`, `br_if` and
`br_table` and a height check at each `end`, and node is the reference for
which modules are refused. That is the sharpest edge here and the first thing
to close. Threads over the shared count, the guard-page measurement, and the
GC proposal as its own heap follow it in that order.

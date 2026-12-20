# WebAssembly

Two directions, and this document is both. A `.wasm` a program imports is
compiled into the program, which is the first half below. A program is
compiled *to* a `.wasm` with `--target wasm32-wasip1`, which is the second,
under [The target](#the-target). The two meet in the gate: every program the
target builds is run under wasmtime and, again, imported by a native program
of this compiler's own, so the second half is what tests the first.

`import * as m from "./add.wasm"` reads the module and compiles it. The bytes
are on disk when `ferrits build` runs, so everything an engine discovers at run
time is known. The type section says what every export takes and answers,
control flow is structured, and the operand stack is balanced. Each function
becomes an LLVM function, `m.add(1, 2)` is a direct call to a native symbol,
and nothing of the module survives to run time. That is the same decision
`crates/ferrits/src/regex/` made for a pattern written in the source, and it is
its own mechanism under `crates/ferrits/src/wasm/` rather than a path through
the API table. `mod.rs` is the shapes, `parse.rs` the binary format, `emit.rs`
the translation, `simd.rs` the vector proposal, `host.rs` every call the
three versions of WASI have and which helper each is, and `text.rs` a
printer for a module, which is how a fixture checked in as bytes is read.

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

A table is three arrays in the module's own storage for what it was
declared with, the function's number, its type and its address per entry,
so an element segment is laid out while compiling and instantiation costs
nothing, and it moves to the heap once it grows past that, up to the ten
million entries node allows one. `table.init` copies from a passive
segment kept as a constant, and `elem.drop` empties it. A 64-bit table's
indices are the width it declared, and `table.copy` reads every entry
before it writes, whichever way the ranges overlap. An export answering
more than one value answers the tuple its results spell, which is the
array node's integration answers, laid out with the program's own tuples
so a position is where the program reads it.

Threads, which is the `0xfe` prefix and a shared memory. An atomic load or
store is the load with sequential ordering, a read-modify-write is LLVM's
own `atomicrmw` or `cmpxchg` at the width the instruction names, widened
back, and `atomic.fence` is a fence. An address an atomic instruction
reaches is aligned to its width or it traps, with the words node uses,
where an ordinary access takes any alignment. `memory.atomic.wait32`,
`wait64` and `notify` are the parking lot `Atomics.wait` already had,
`tsi_atomic_wait_at` in `runtime/atomics.c` over a host address, so a wait
in the module and a wait in the program that hosts it park in one place. A
shared memory is a `TsWasmMemory` whose buffer is a `SharedArrayBuffer`
allocated at its reservation and never moved, a grow being a
compare-and-swap on its length, so every thread's pointer into it holds;
the reservation is the module's maximum or a gigabyte, whichever is
smaller, since wasi-sdk's threaded link declares the whole 32-bit space.
The emitter rereads such a memory's length at every access rather than
once per function, because another thread may have raised it.

A threaded module imports its memory and `wasi.thread-spawn`, and the
reader binds both: the memory to storage the instance makes itself, shared,
and the spawn to a thunk that hands the runtime the module's own thread
entry, which `threads_ir` writes. That entry is what a fresh instance over
the same memory would run, the start function and then `wasi_thread_start`
with the thread's id and argument, on a `pthread` of the host with an arena
of its own; a trap or a throw nothing in the thread catches is reported as
the main thread reports one and ends the program. Globals are each
thread's own, `thread_local` in the emitted module, because the proposal
gives every instance its own and `wasi_thread_start` writes the new
thread's stack pointer into one. Tables are shared, every instance's being
filled from the same segments.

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
own conversion table. The rest of validation is the operand stack's shape,
and node is the reference for which modules are refused. An instruction may
read down to the height its innermost scope started at and no further. A
scope's results are taken at its `end` and nothing may be left above the
height, every target of a `br_table` takes what its default takes, an `if`
with no `else` answers what it was given, and a scope's parameters are on
the stack when it opens. Code after an `unreachable` or a branch is walked
under the same checks with the polymorphic stack the specification gives it,
which answers a value of whatever type is asked for, and nothing of it is
written, since nothing reaches it. `tests` in `emit.rs` are the modules node
refuses and the two it does not. The section order is not the numeric order of the ids
(the tag section is 13 and sits between memory and global; the data count is
12 and comes before the code), and a comparison of the ids refused every
module with either.

`node:wasi` is complete for `wasi_snapshot_preview1`, all forty-six calls. The
preopens table is the sandbox: a module reaches nothing it cannot name from a
descriptor it was given, an absolute path is refused, and a `..` that would
climb past the root is refused rather than followed.

## A component is linked, not run

`import * as prog from "./app.wasm"` reads a component the same way. A
component is one core module or several, wrapped in a description of how
they are linked: which instance satisfies which import, which host
functions are lowered into core functions under the canonical ABI, and what
the whole exports. A `--target wasm32-wasip2` build of this compiler's own
output is one. The program's module imports the `wasi:*` interfaces
directly, and `wasm-component-ld` wraps it with a shim module of
`call_indirect` stubs and a third module whose element segment fills the
shim's table once the program's memory exists, which is what lets a lowered
import be handed the program's own `cabi_realloc`.

Everything an engine discovers when it instantiates one is a fact of the
file, so `component.rs` settles it where the program is compiled.
`parse_component` reads the sections into the index spaces the format
defines, every type resolved to a value with no index left in it, and
refuses by name what it does not read: a resource the component defines
itself, a nested component with definitions of its own, the async
built-ins, a string encoding other than UTF-8. `link` then walks the core
instances in the order the component instantiates them and binds every
import. A function is bound to the symbol of another instance's export or
to a thunk; a memory, a table or a global to the storage of the instance
that owns it, with the types held against each other, so an instruction
naming an imported memory reads the owner's buffer directly. An element
segment aimed at an imported table moves to the table's owner with its
entries resolved to symbols, so the shim's table is still laid out before
the program runs. An entry from another module is numbered on from the
module's own functions, so `table.get` and its siblings carry it as any
other. Every module of a component numbers function types from one list,
so a `call_indirect` through a shared table compares like with like. The
instances then compile as modules do, one after another. `WASI.start` on a
component calls its `wasi:cli/run`, exiting 1 where it answers an error,
which is what wasmtime does. `WASI.handle` on one exporting
`wasi:http/handler` calls its `handle` with one of the program's requests,
which the section after next is about.

A lowered import is a thunk with the flat signature the canonical ABI gives
the function, computed from the component's own type section, calling one
runtime helper with the memory and the realloc the lowering names in front
of the flat arguments. `host.rs` is the table of those helpers, 137 rows
for 0.2 beside the 46 for preview 1, each held to the component's types
the same way: an import whose interface, name or signature the table does
not carry is refused by name. The signature it is held to is read off the
helper's own row in `rt/wasi.rs`, so it is written once. The rows are
the imports wasi-libc's preview 2 bridge declares, which is every call a
program built here for the target can reach. The helpers are
`runtime/wasi2.c`, an adapter over the one host in `runtime/wasi.c`, which
is the same descriptors, the same sandbox, the same sockets and the same
streams preview 1 reaches through `runtime/wasi1.c`; `wasi_host.h` is the
line between them. What an adapter owns is its ABI: what the guest passed
and the layout its version fixes for what the host answered. The 0.2
resources are handles into one table, indices from one whose kinds are
checked, so a call handed a stream where it wanted a descriptor traps
rather than reading the wrong union member. A result wider than a word is written
through the pointer the guest passes last, at the offsets the ABI fixes for
its type, which are the offsets wasi-libc's generated bindings read. A list
or a string the host answers is bytes the guest's own `cabi_realloc`
allocated, asked for before anything else is read from the memory, because
a grow replaces the buffer.

Two things there are worth knowing. `read-directory` leaves out the two
entries a directory names itself by, as wasmtime leaves them out, because
the guest's libc puts them back. And a socket's `subscribe` answers a
pollable whose readiness is the socket's state when it is polled, a
connecting socket waiting to write and a listening one waiting to read,
since wasi-libc asks for the pollable once and blocks on it through every
state.

The gate is `hosted p2` in the `wasm` group: every program the target
builds as a component is imported by a native program and started through
`node:wasi`, exactly as the preview 1 module is, and held to node. Of the
284, 271 are compared and hold, four are refused by name and nine have no
answer to compare, which is the corpus wasmtime is held to.
`tests/wasm/component/` is a component that is not this compiler's output:
a twelve-line core module wrapped by wasm-tools, writing one line through
`wasi:io/streams`.

## One host, three ABIs

There is one WASI host, and three ways a module reaches it. Preview 1 is
forty-six flat calls with an errno. 0.2 is the canonical ABI, resources in
a handle table and a pollable to block on. 0.3 is the canonical ABI again
with the asynchronous half turned on: a call may answer a subtask instead
of a value, a stream or a future carries bytes between the guest and the
host in either direction, and a waitable set is what the guest blocks on
until one of them moves. What a file, a socket, a clock or a directory
*does* is the same in all three, so it is decided once. `runtime/wasi.c`
is the host, with the descriptors in the preopens sandbox, one handle
table, the streams over descriptors, the sockets, the clocks and the
resolver. `wasi1.c`, `wasi2.c` and `wasi3.c` are the adapters, each
decoding what its version passes and laying out what the host answered the
way its version fixes. `wasi_host.h` is the line between them: a
`tsi_wasi_` function is a thing the host does, and a `ts_wasi` function
with a version in its name is one ABI's spelling of it. On the reader's
side the same rule holds. `host.rs` is every call the three versions have,
one row each with the helper it is, and the flat signature a module is
held to is read off the helper's own row in `rt/wasi.rs`, so no signature
is written twice.

The third adapter is the one that needed designing. A 0.3 module keeps its
stack pointer in the first of the two context slots the async ABI gives a
thread, and wasi-libc's `cabi_realloc` hook takes the slot being zero as
the sign it was called from the host. So the host zeroes both slots around
every `cabi_realloc` it calls and around each export it calls, and puts
them back after, which is what wasmtime does and what the libc's hook
asserts. A call of an `async func` is one helper whichever way the
component lowered it. The helper answers the packed subtask status; a
synchronous lowering waits it out through `ts_wasi3_block` before the
thunk returns, and an asynchronous one hands the status back. Where more
than four flat words spilled to a record, the thunk loads its parameters
back out of it, with a `select` per variant slot rather than a branch.
Every canonical built-in is a thunk over one helper, the element type of a
stream or future going as two constants: its size, and its alignment with
a bit for a number and a bit for a type holding pointers. A stream of
numbers between two ends of one instance is a copy between two buffers. A
stream of strings between two instances would need relowering and is
refused by name, and a stream of anything but numbers within one instance
is what the ABI itself forbids for now, and traps here as it traps in
wasmtime.

The host makes progress only while the guest is inside a call: a copy or
a subtask that cannot finish now records the descriptor or the deadline it
waits on, and `waitable-set.wait` polls those together and completes what
is ready before delivering the first event. A set holding nothing the host
can finish is a deadlock, and it traps rather than hangs. A stream the host
produces reads what the descriptor gives into the guest's buffer. A stream
the host consumes writes the guest's buffer to the descriptor as far as it
takes now and the rest when it is writable, and dropping the guest's
writable end of a socket's `send` stream shuts the socket's write side, as
wasmtime does, which is how the peer sees the end of the data. The future
beside such a stream settles when the stream is over, with the interface's
own error code where a read or a write failed. A `run` lifted `async` is
driven too: a stackful one answers through `task.return`, and a callback
one is called with each event until it exits.

The gate is `hosted p3`, the same corpus as `hosted p2`: all 284 hold.
`tests/wasm/component3/` writes one line through a `stream<u8>`, and
`tests/wasm/async3/` is the async half by hand: a timer subtask waited
through a set, a rendezvous of two ends of one stream, a cancelled read, a
future whose reader went first, an error context, each writing a letter.
wasmtime 48 runs both components to the same lines, which is how the
expectations were checked.

`wasi:http` 0.3 is hosted over the same engine. A request and a response
are each a header list, a body stream and a future for the trailers,
which `runtime/wasi3_http.c` holds as the four resources `types` declares,
forty rows in `host.rs` beside the ninety-four of the rest of 0.3. There
are two ways across the boundary. `WASI.handle(m, request)` is the
program's: a component exporting `wasi:http/handler` is handed one of the
runtime's own `Request`s, made into the resource its `handle` takes, and
answers a promise of a `Response` made from the resource it returned,
status, headers and body, or rejected with the `error-code` it named.
Node's `WASI` has no such member, its own instantiating no component, so
a program declares it for tsc with an augmentation of `node:wasi`, which
this compiler takes as the redeclaration of a member it builds and
nothing more. `client.send` is the component's: the request it built goes
out through the runtime's own `fetch`, in `runtime/wasi3_send.c`, apart
because `fetch` is where the record layer is linked and a component that
only answers requests should carry none of it. A body crosses whole. The
reader drives a task to its end inside one call of the program. So a
request's bytes are collected before the task starts, a response's before
the promise settles, and a `send` goes out once the guest has closed the
body it sends. The program's own loop is turned inside the call, so a
server the same program runs can answer. A guest that waits on a `send`
with its body still open is waiting on itself, and traps rather than
hangs. The engine names nothing of HTTP. What `wasi_host.h` gives the
http unit is a body the guest writes read into memory, a body the host
holds produced from memory, a future the guest writes and the host only
reads, and a call that finishes once the guest has done something only it
does. `tests/wasm/http3/` is an echoing handler and a proxying one, the
second sending to a server the program runs.

## An import is a source file's export

`(import "./env.ts" "log" (func ...))` names a file. Node's ESM integration
resolves a module's import names as specifiers relative to the `.wasm`, so
a module that wants something of the program spells the program's file as
its module name and the export under it. The loader here reads it the same
way. The name goes through the resolver from the `.wasm`, the file it lands
on becomes a dependency of the file that imported the module, and the
import is bound to that file's export. A function import is a thunk with
the module's own signature calling the function's value thunk, an `i32`,
`f32` or `f64` crossing as a `number` and an `i64` as a `bigint`, the
boundary an export has in the other direction. `check_wasm_imports` holds
the two signatures against each other where the program is compiled: the
count of parameters, none of them rest or defaulted, the function neither
async nor a generator, and each parameter and the result the type the wasm
type crosses as. A memory import is bound to a `WebAssembly.Memory` the
file exports, which is why the constructor is built,
`new WebAssembly.Memory({ initial, maximum, shared })` over a descriptor
written out at the call. The module's memory instructions read that
buffer: `ts_wasm_mem_bind` holds the memory's pages to the module's
limits, throwing the `LinkError` node throws where they disagree, and the
instance then holds a second count on one `TsWasmMemory`.

When the module is instantiated is what the integration fixes, and it is
where a module with imports differs from one without. A module whose
imports are all the runtime's is instantiated before `main`. One bound to
a file's exports is instantiated at the head of the importing file's top
level, `instantiate_wasm_at`, after every file it depends on has run and
before anything in the importer can call it. The memory it imports is a
value that file's top level makes, which is why. The importer is the earliest file
in module order that imports the module, so two files importing one
module share one instance, as node's module cache gives them one.

An imported table or global is still refused by name, `WebAssembly.Table`
and `WebAssembly.Global` not being built to supply one. A module name that
is not a relative specifier, `env`, is refused with the two spellings that
mean something: a relative one names a file, and `wasi_snapshot_preview1`
names the runtime. An export that is a value holding a function rather
than an `export function` is refused too, the thunk being a declared
function's. `tests/wasm/imports/` is the fixture, a module importing two
functions and a memory from `env.ts`, byte-identical to node 26, which
runs the integration behind an experimental warning.

## What it costs

`benchmarks/micro/wasm.ts` is the measurement and `wasm.mjs` beside it the
engines' half. Against node the call boundary is eleven times faster, a
one-shot run twice, startup nothing against eleven milliseconds, and a hot loop
a tie, which is the honest answer, since an optimiser and a warm JIT reach the
same code.

## Bytes at run time

`WebAssembly.compile`, `WebAssembly.instantiate` over a buffer and
`new WebAssembly.Module(bytes)` are refused, and this is the measurement
behind the refusal, taken so that it is a decision rather than a reflex.
Two questions: what a program pays for an engine it may never call, and
what an engine's answer costs against the reader's. The second is
`benchmarks/micro/wasm.ts`'s three shapes, best of five interleaved on a
quiet machine, in milliseconds, with the time to bring the engine up
beside them:

```
                          startup   boundary   collatz   hash
reader, this compiler           0          3        27     19
wasmtime 48, cranelift        1.2      2,463        47     18
wasmtime 48, winch                     2,468       156     19
wasmtime 48, pulley          1.05      3,527       434    287
wasm3                        0.07        314       349     68
```

wasmtime's C API, `libwasmtime.a` at 68 MiB with cranelift, winch and the
pulley interpreter behind one `wasm_engine_new`, reaches the reader's loop
and the reader's hash, a JIT's optimiser and LLVM's being the same
optimiser twice. Its boundary is eight hundred times slower, a call
through `wasmtime_func_call` being a trampoline and a vector of tagged
values where the reader's is a direct call the optimiser inlined away.
What a program pays for it is what a static archive charges for what is
referenced: a hello world linked against the archive and naming nothing in
it is 15,984 bytes, the size it is without the archive, and one that
creates an engine is 35.7 MB. wasm3 is the other shape, an interpreter in
twenty-seven thousand lines of C that vendoring would put under `runtime/`,
272 KB linked and up in seventy microseconds, thirteen times slower than
the reader on the loop and a hundred on the boundary. The reader itself at
run time would be LLVM in every binary, which is the compiler and not a
program.

The refusal stands, and the reason the numbers put beside the size is the
types. The exports of bytes the compiler never saw have none, so every call
through them would be an `any`, of which this compiler has none; and what
a program reaching for `instantiate` has wanted, everywhere this compiler
has met one, is a module on disk with imports the program supplies, which
is the section above. Should a run-time engine ever be wanted, wasm3 is
the shape: an interpreter behind `WebAssembly.instantiate` over a buffer,
answering exports typed `any`, at 272 KB and the numbers above.
`new WebAssembly.Instance(mod, imports)` over a module the program imports
would be the reader's own path with the program's imports, and it has no
spelling tsc accepts: the module value it needs is a source-phase import,
`import source m from "./x.wasm"`, which node 26 runs and tsc 7.0.2
rejects. The import binding above is that path under the spelling that
exists, and the engine, were there one, would see only bytes the compiler
never saw.

## What is refused, and why

Each is one message from `parse.rs` or `emit.rs` naming the construct and the
byte.

- **The garbage collector proposal**, at the `0xfb` prefix. Everything this
  runtime counts is reference counted, and a wasm GC heap has cycles by
  construction, so the two do not compose; if it is built it is its own heap
  with its own tracing, with what crosses into TypeScript refused until there
  is a reason for it to cross.
- **Relaxed SIMD**, whose whole point is that an implementation may answer
  either of two results, so a program's answer would depend on the host. This
  project's contract is that it does not.
- **The legacy exception instructions** `try`, `catch`, `delegate` and
  `rethrow`, which `try_table` replaced; the message says to build with the
  current proposal, which is a toolchain flag rather than a second unwinder
  shape here.
- **A module whose bytes arrive at run time.** `WebAssembly.compile` and
  `WebAssembly.instantiate` over a buffer have no type section when the
  program is compiled and no code to call. The section above is the
  measurement, and names wasm3 as the shape should that ever change.
- **The smaller ones.** An imported table or global in a core module a
  program imports directly, `WebAssembly.Table` and `WebAssembly.Global`
  not being built to supply one, and an import from a module name that is
  not a relative specifier; a function or a memory import is bound to the
  export of the file the name resolves to. Inside a component each import
  is bound to the instance that defines it, and a shared memory is the
  host's to make. A shared memory with no maximum, which the proposal
  forbids. A table declared with more than ten million entries, which is
  node's own limit on one and the most this compiler writes out. A `v128`
  or a reference crossing into TypeScript in either direction, and a tag
  carrying a `v128` or an `exnref`.
- **Of a component.** A resource the component defines itself, a nested
  component with definitions of its own, a string encoding other than
  UTF-8, an import that is not a `wasi:*` interface, a `wasi:*` interface
  at a version other than 0.2 or 0.3, and the `thread.*` built-ins, which
  no toolchain builds yet. `wasi:http/handler` as an import, which is what
  a middleware asks of the host and nothing here supplies. A stream of
  strings or lists between two instances,
  which would need relowering, and a stream or future of anything but
  numbers within one instance, which the ABI forbids. Each is named at its
  byte.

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
`memories`, `simd`, `exceptions`, `traps`, `wasi`, `imports`, `threads`,
`component`), byte-identical to node; the
WASI case has a `main.reference.ts` beside it, node having no way to hand an
import object through the ESM integration. `tests/leaks/wasm_memory.ts` and
`wasm_exceptions.ts` hold `live=` flat in the turn count, the second covering
the pair with no destructor. `just sanitize` is the gate for the bounds checks,
a wasm module being somebody else's bytes deciding where this program writes.
bun runs none of these, not implementing the WebAssembly ESM integration, and
every fixture says so with `bun-diverges`.

## The target

`ferrits build --target wasm32-wasip1 app.ts` writes `app.wasm`, a WASI
preview 1 command module: `_start`, one exported memory, imports from
`wasi_snapshot_preview1` and nothing else. It runs under wasmtime, wasmer and
any other preview 1 host, under node through `node:wasi`, in a browser
through a preview 1 shim, and under this compiler's own runtime by importing
it. `--target wasm32-wasip2` writes a component instead, the same code
wrapped for a preview 2 host with `wasi:sockets` among its imports, which is
what turns the network on, and `--target wasm32-wasip3` is the same again
over the preview 3 libc; [Preview 2 and 3](#preview-2-and-3-a-socket) is
what the two carry that the first does not. `--target
wasm32-wasip1-threads` is preview 1 with a shared memory and `pthread`s,
which is `node:worker_threads` and `ferrits:parallel`, under [Threads](#threads).
`ferrits run --target <triple> app.ts` runs any of them under wasmtime with
the working directory, `/tmp` and the zone database preopened, the machine's
zone in `TZ`, and for a component the host's network, which is what a native
build sees of the same machine. `wasm32-wasi` is accepted as the same triple
as `wasm32-wasip1`, and `target::Wasm::of` is every spelling.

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

A component's link goes through `wasm-component-ld`, which wasi-sdk's
driver selects for the preview 2 and 3 triples itself: it runs wasm-ld and
wraps the core module with the preview 1 adapter. Its own parser reads
`-mllvm` as `-m llvm` and the option after it as a run of short flags, so
the four backend options `WASM_BACKEND_OPTIONS` names reach it as
`--mllvm=<option>`, which it forwards by name, and `wasm_link_features` is
the one place the two spellings live.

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
out the units that need one of those, and `WASM_ABSENT` and
`WASIP1_ABSENT` in `runtime/units.rs` are the two lists with the reason for
each: what no WASI has, and what preview 1 has not. `driver::link` refuses a
program that reaches a helper of one by the surface's name before anything
is compiled. Under preview 1 the refused surfaces are `node:net`,
`node:dgram`, `node:dns`, `node:tls`, `node:http`, `node:http2`, `fetch`,
`WebSocket`, `EventSource`, `ferrits:sql`, `node:worker_threads`,
`ferrits:parallel`, `node:child_process`, `node:ffi`, an addon, `ferrits:tui`,
`ferrits:raylib`, and a `.wasm` inside a `.wasm`. What stays is the language,
the strings, the collections, `JSON`, `Date` and `Temporal`, `node:fs` in
full, `node:path`, `node:os`, `node:readline`, streams, timers, promises,
`node:zlib`, `URL`, `Buffer`, and, the three libraries compiling for
wasm32, `Intl` over ICU, `node:crypto` and `crypto.subtle` over BoringSSL,
and `node:sqlite`.

Three things the loop needed. The poller is a third backend in `poll.c`
over `poll_oneoff`, with the interest table in the poller rather than on
the host's side, and a wake is a word in the poller, which
[Threads](#threads) is about. The thread pool runs each piece of work at
submit and posts its completion for the loop's next turn, which is the
order node gives a callback. And wasi-libc's `localtime_r` answers UTC whatever `TZ` says, so
`date.c` reads the TZif file `TZ` names under `/usr/share/zoneinfo` itself
when the host hands that directory in. `chmod` is accepted and changes
nothing, there being no mode to set, which is what node does on the other
platform without one.

### Preview 2 and 3: a socket

Preview 2 is a component over `wasi:cli`, `wasi:filesystem`, `wasi:clocks`
and `wasi:sockets`, and the last is what the target was missing: `connect`,
`listen`, UDP and a resolver. wasi-libc carries the bridge, a descriptor
table over the component's resources with `socket`, `bind`, `connect`,
`accept4`, `getaddrinfo` and the rest declared as POSIX declares them, and
its `poll` is over pollables rather than descriptors, each `pollfd` becoming
the readable or writable pollable of the stream behind it. So the third
backend in `poll.c` is the same code on preview 2 as on preview 1; what
changed is which units are in the archive. `TS_HAS_SOCKETS` in `rt.h` is
now `__wasip1__`'s complement, the eleven socket units come back, `nghttp2`
and `picohttpparser` with them, and `TS_HAS_CHILD` is the guard that used to
share its name, `child.c` needing a `fork` no preview has. What a program is
refused on preview 2 is `node:worker_threads`, `ferrits:parallel`,
`node:child_process`, `node:ffi`, an addon, the two terminal surfaces and a
nested `.wasm`.

The socket units had never been built at four bytes a pointer, and the
sweep [above](#a-pointer-is-four-bytes-and-everything-that-followed) had
four more things to find in them. Every array of strings or records they
built was at stride eight, which `TS_PTR` and `tsi_elem_width` now answer.
A closure sqlite calls, a user function or an aggregate's step, was called
without the count the closure ABI ends on, which a native call drops on the
floor and a `call_indirect` traps on. `TsRecWordSegment` held its boolean in
a word where the shape holds an `i1`, which agreed on x86-64 by padding and
put `segment` eight bytes past where a wasm32 program read it, so the C side
is a `bool` now and `abi-check` compares it as the `i8` it is. And wasi-libc
aligns every `sockaddr` to sixteen bytes, which made each work record
holding one wider than the `TsWork` at its head and the cast from the
queue's pointer to the record's a `-Wcast-align` error. `tsi_work_record`
in `pool.h` is that cast said once, and `TsSockAddr` in `addr.h` is the two
families this runtime opens rather than the 128 bytes `sockaddr_storage`
reserves for every family a platform has.

Two divergences belong to the platform and are named in
[contract.md](contract.md). `wasi:sockets` resolves a name to addresses and
never an address to a name, so `dns.lookupService` fails where node answers
`localhost`, and wasi-libc's datagram socket has no broadcast flag, so
`setBroadcast` changes nothing. Finding the first turned up a native one:
`getnameinfo` was called without `NI_NAMEREQD`, so an address with no name
answered its own digits where node throws `getnameinfo ENOTFOUND`, and the
error named `getaddrinfo` besides. Both are node's now.

The three libraries are the rest of the archive. BoringSSL compiles for
wasm32 under its generic C paths, `-DOPENSSL_NO_ASM` said outright rather
than left to its architecture detection finding nothing, with `getentropy`
as its entropy and `OPENSSL_NO_SOCK` where the WASI has no `connect`; its
123 assembly files are left out rather than compiled to as many empty
objects. ICU knows Linux, Darwin, Windows and Emscripten and WASI is none of
them, so it is told what wasi-libc has not: no `mmap`, which is how the data
package would be opened from a file and never is here, and no `tzset`,
`timezone` or `tzname`, `localtime` answering UTC whatever `TZ` says. The
data package is the same `.incbin`, under the section directive the wasm
assembler takes. sqlite compiles under its own `__wasi__` block with the
amalgamation's defines unchanged, wasi-libc's single-threaded `pthread`
stubs answering for its mutexes. The three are in every WebAssembly build,
preview 1 included: a program that hashes or formats a number no longer
needs a socket to be allowed to.

Preview 3 is preview 2 with async: `stream`, `future`, and imports that
return before they finish. wasi-sdk 34 ships its libc and wasmtime 48 runs
it by default. Nothing in this runtime is written against the async
surface; what it gets is wasi-libc's bridge over it, `poll` over a
waitable-set and a blocking read that blocks. The whole corpus runs under
it and answers what node answers, one row of the table below a millisecond
or two slower, so the triple is accepted and held, and the async surface is
there for a later runtime to reach for. The reader hosts the result, under
[One host, three ABIs](#one-host-three-abis).

wasmtime withholds the network unless asked, so `ferrits run` and the gate
hand a component `-Sinherit-network`, `-Stcp`, `-Sudp` and
`-Sallow-ip-name-lookup`, which `driver::wasmtime_args` answers for both. A
preview 1 module gets none of them, having nothing to reach the network
with.

### Threads

`--target wasm32-wasip1-threads` is preview 1 with a shared memory and
`pthread_create` over `wasi:thread-spawn`, which is what wasi-sdk's
threaded sysroot is. The triple turns on the atomics and bulk-memory
proposals and puts `--shared-memory` and `-lpthread` on the link, and the
link here adds `--import-memory`, `--export-memory` and a `--max-memory` of
wasm32's whole four gigabytes, since a memory every thread shares is the
host's to hand out and has to say how far it may grow. `worker.c` and
`parallel.c` come back for it, so `node:worker_threads` and
`ferrits:parallel` are what the triple carries that preview 1 does not. The
counting was already written for it, a shared value's count being negative
and updated atomically on every target ([threads.md](threads.md)), and a
module binding a worker's file holds is a `thread_local` the emitter
already wrote, which the backend lays out against `__tls_base` once the
atomics proposal is on.

What had to change was the poller. Its interest table was a file-scope
array, which one process being one loop allowed, and is a field of the
poller now, one per loop; a worker is a loop. Its wake was a flag only the
waiting thread could set. It is still a word in the poller, and what makes
another thread's write to it count is that a wait with no descriptor
sleeps on that word: `memory.atomic.wait32` parks the loop until a
`notify` on the same word or the deadline, which is what a pool completion
and a worker's message do, and it costs nothing while idle. A wait with
descriptors in it cannot be woken that way, `poll_oneoff` knowing nothing
of the word, so it waits in slices of a millisecond and reads the word
between them. Measured under wasmtime with nothing to do, that is 1,900
host calls a second and nine milliseconds of CPU over two, with a wake seen
within the slice; the futex path is one call and thirty-five microseconds.
Preview 1 has no descriptor but the standard streams, so the slice is paid
by a program reading its standard input and by nothing else. With a second
thread to run it on, the pool is the pool, four threads absorbing the
blocking calls, and `Atomics.wait` is the parking lot rather than a sleep.

`sysconf` answers one processor under WASI, having no way to ask, so
`ferrits:parallel`'s pool is one wide unless `FERRITS_PAR_THREADS` says
otherwise, which is what the gate and the table below set.
`benchmarks/threads/map_par.ts` at `--release`, best of three, wall clock:

```
threads     native   wasmtime 44
1           169 ms        188 ms
2            89 ms        105 ms
4            49 ms         65 ms
8            28 ms         48 ms
16           21 ms         42 ms
```

The scaling is the native build's; what the wasm column carries on top is
about twenty milliseconds of engine start and thread spawn, nearly the same
at every width.

The same module hosted by the reader, on the same machine, best of three,
with the native build measured beside it that day:

```
threads     native   hosted
1           161 ms   165 ms
2            82 ms    84 ms
4            42 ms    44 ms
8            24 ms    28 ms
```

No engine starts and a thread is a `pthread`, so the four milliseconds at
eight are the spawn and the atomics the guest's own pool pays. The gate is
`hosted threads` in the `wasm` group, the threaded corpus built for the
triple and hosted by the reader with the pool eight wide, held to node or
to the native build as the wasmtime run is. A program hosting a module
that imports `wasi.thread-spawn` is in the thread sanitiser's corpus as
well, which is what holds the spawn's own bookkeeping: the id it answers
was once read back through the record the new thread frees first, a race
the sanitiser reports by ordering where the gate under load reported it
one run in eight. `tests/wasm/threads/` is a hand-written module spawning
a thousand threads into one shared word.

Which engine is the awkward part. A module here throws through the
exception-handling proposal, which wasmtime compiles from 37, and a
threaded one imports `wasi:thread-spawn`, which wasmtime 47 removed with
`-S threads` and the crate behind it; the RFC that did so points at preview
3's cooperative threads, which wasi-sdk 34 does not build, and at the older
releases. So the engines that run a threaded module are 37 to 46, with
`-S threads`, `-W exceptions` and `-W shared-memory`, each a switch there
and a default or an absence in 48. From 45 the CLI also warns on stderr on
every run that the flag is going, which a gate comparing merged output
reads as the program's, so the gate wants 37 to 44 and 44 is what this was
measured on. `toolchain::wasmtime_threads` finds one through
`FERRITS_WASMTIME_THREADS`, then as `wasmtime44` on the path or beside the
installer's own, then as the ordinary wasmtime where its version is inside
the window; `ferrits run` refuses by name without one, and the gate's
threaded checks skip with the same sentence, or with the warning's where
the engine found is 45 or 46. A browser needs `SharedArrayBuffer` and the
headers that unlock it, so the browser story is wasmtime-first.

### wasm-opt

binaryen's `wasm-opt` is a second optimiser over the module wasm-ld wrote,
and where it is on the path a `--release` build runs it at `-O3` after the
link, with every proposal `WASM_FEATURES` turned on named to it, and puts
the result where the module was. `FERRITS_WASM_OPT` names one that is not
on the path. Measured on `benchmarks/core` under wasmtime 48, best of five,
wall clock, with binaryen 132:

```
                    module     wasm-opt     bytes    wasm-opt
arithmetic           20 ms        19 ms    64,787      57,156
class_dispatch      132 ms       132 ms    73,251      63,878
map_string_keys      31 ms        28 ms    76,496      66,535
closure_calls        20 ms        20 ms    73,842      64,146
array_reads          15 ms        15 ms    73,120      63,712
allocation_rc        13 ms         8 ms    73,244      63,897
promise_await         6 ms         5 ms    98,008      85,378
object_fields        12 ms        12 ms    73,373      63,948
```

Twelve percent of size on every row, nothing lost anywhere, and the
allocation row's own loop halves, 7.0 ms to 3.6, which is binaryen's
inlining reaching what LLVM's did not across the runtime's small helpers.
So it is on wherever it is found. On the component targets the link is
two steps, because wasm-opt reads a core module and a component is what
`wasm-component-ld` wrapped. The linker is handed a linker by path. The
path is a script the driver writes into the link's scratch directory,
which runs the SDK's own wasm-ld and then wasm-opt over the module it
wrote, before the component is wrapped around it. The custom sections the
wrapping reads survive, wasm-opt copying what it does not understand. It
is not a build's dependency: a machine without it builds the same program
a little larger, and the gate on such a machine holds that one.

### What it costs

`benchmarks/core` at `--release`, each the best of three, wall clock
including the engine's start, which is 2.3 ms under wasmtime and 20 under
node. The preview 1 and node columns are the first measurement; the other
two previews were measured beside it, on the same machine, with the same
binaries as `just wasm` runs:

```
                    native   wasmtime   node    wasm/native   wasm/node    p2     p3
arithmetic           17 ms      20 ms   42 ms      1.14x        0.46x    20 ms  20 ms
class_dispatch      125 ms     133 ms  353 ms      1.06x        0.38x   132 ms 132 ms
map_string_keys      18 ms      32 ms   57 ms      1.77x        0.56x    32 ms  32 ms
closure_calls         8 ms      20 ms   35 ms      2.51x        0.56x    20 ms  20 ms
array_reads           6 ms      15 ms   34 ms      2.57x        0.45x    16 ms  16 ms
allocation_rc         5 ms      13 ms   38 ms      2.47x        0.34x    13 ms  16 ms
promise_await         2 ms       6 ms   36 ms      3.53x        0.16x     7 ms   8 ms
object_fields         3 ms      12 ms   29 ms      3.88x        0.42x    13 ms  13 ms
```

Compute is within fifteen percent of native. The allocation-heavy rows are two to
four times native, which is the difference between LLVM's code and
Cranelift's over the same bump allocator plus the bounds check on every
load, and every row is under half of node. A component costs nothing on
compute and a millisecond on the rows that are all allocation, which is the
adapter's `cabi_realloc` in front of the same bump allocator. What it costs
is size, with wasm-opt over all three: a hello world is 38 KB as a preview
1 module, 72 as a preview 2 component and 91 as preview 3, the difference
being the adapter and the libc's bridge; `hello.ts` with a class, a map, a
throw and `JSON.stringify` is 62, 97 and 116.

### How it is held

`just wasm` is the `wasm` group, six checks per program. Every example
and every conformance fixture is built for preview 1, run under wasmtime
with the working directory, `/tmp` and the zone database preopened, and
held to node's output and exit status. Then the same module runs again,
imported by a native program the gate writes beside it and started through
`node:wasi`, which is this compiler's own reader running this compiler's
own output. Then the program is built for preview 2 and for preview 3 and
each component is run under wasmtime with the network as well, and held to
node again, and each component is hosted by the reader the same way the
module was. A program the target refuses passes with the
refusal as its note, since the refusal is the contract. `engine-lacks: wasi` marks the six
fixtures whose observable belongs to the machine: errno numbering, file
modes, a symlink to an absolute path, `statfs`, `os.platform()`, and a
reverse lookup. Of the 284 programs, 258 are compared on preview 1 and 17
refused; on preview 2 and 3 it is 270 and 5, the five being three that
start a worker, one addon and one child process. Then every program that
starts a thread, the `tsan` group's twenty-three, is built for the
threaded triple and held to node under wasmtime 44 with the pool eight
wide. The group skips with a sentence where wasmtime or wasi-sdk is
missing, the preview 3 checks where wasmtime is older than 48, and the
threaded checks where no wasmtime between 37 and 44 can be found.

The ledger holds the other half of the question, which is how much of the
surface each target carries. Every probed member the native build has is
checked again under each of the four triples with the same probe.
`ferrits check --target` answers the refusal without a wasi-sdk, since what
a target leaves out is read off the module rather than linked. The counts
are in `docs/ledger.md` under *Under the WebAssembly targets* and in the
block `just ledger` writes into `docs/roadmap.md`. A member the native
build has that a target neither builds nor refuses by name is listed there
as a failure, and there are none.

Running the compiler's output through its own reader found three faults
in the reader that its own fixtures had not. A body reaching its `throw`
through a `return_call` kept `nounwind`, and LLVM deleted the `try_table`
above it. A local of `exnref` type was zeroed with an integer. And a
descriptor subscription to `poll_oneoff` was refused rather than answered,
which is what a guest reading its standard input needs. All three are
fixed, and the second half of this group is what holds them.

### The browser

`ferrits build --target wasm32-browser app.ts` writes `app.wasm`, the same
preview 1 module the first target writes, and beside it `ferrits.js`, the
page that hosts it, and `app.html` once, a page that loads the two and is
the program's to keep. `ferrits run --target wasm32-browser app.ts` serves
the three from a local port and opens Chrome on them, headless where there
is no display or `FERRITS_HEADLESS` says so, and with ANGLE over SwiftShader
either way. The page brings the standard streams and the exit status back
over the same port, so a terminal sees what the native build would print,
byte for byte, and the gate compares it to node.

Shared host modules are copied to unique adjacent files and renamed into
place after the copy completes. Concurrent builds can serve the same output
directory, so truncating `ferrits.js` in place let a page import an empty
module and wait forever without reaching the runtime. Readers now keep a
complete file through replacement; a compiler test holds an open reader
across an update and exercises concurrent writers.

Adjacent writes to the same stream share an HTTP post. The host flushes when
64 KiB has accumulated, when the stream changes, at the next microtask, and
before posting the exit status. Bytes are copied when written, so reusing a
WebAssembly buffer cannot change queued output. Posts remain serialized to
preserve order. `tests/browser/host.mjs` checks burst output, buffer reuse,
stream switches and exit delivery.

**The toolchain is wasi-sdk's again, and the host is this project's.** Rust
has two browser targets, and both were read: `wasm32-unknown-unknown`,
where wasm-bindgen writes JavaScript per module from what the module
declares and web-sys is the DOM generated from 654 WebIDL files, and
`wasm32-unknown-emscripten`, a second toolchain with its own libc and its
own JavaScript libraries. raylib's two web platforms are written against
the second, `emscripten/html5.h` at 45 functions and `emscripten_set_main_loop`
for the frame. What that toolchain would add here is an emsdk beside
wasi-sdk, a libc that is not the one every other target links, and its
libraries by weight before dead-code elimination: `libwebgl.js` 175,668
bytes, `libhtml5.js` 116,558 and `libglfw.js` 76,558. What the runtime
actually asks of a page is smaller and known exactly. rlgl under
`GRAPHICS_API_OPENGL_ES3` calls 94 GL functions, read off the preprocessed
unit and declared as imports by `runtime/browser/gengl.py` from the GLES
loader header raylib vendors; the loop asks for a frame; the platform asks
for a canvas, a title, a cursor and the clipboard; raudio asks for a
device. `runtime/browser/ferrits.js` answers all of it in 50,030 bytes. It
is the WASI a page can supply, with a file system in memory behind the file
calls so a program writes an asset and raylib reads it back; the loop; the
canvas with its events; a Web Audio context with a worklet in it; the
page's own `fetch`; and WebGL 2 behind the 94, with objects in a table since WebGL hands out
objects where GL hands out integers. That is miniquad's shape and wasm-bindgen's, with
nothing between the module and the page but what the module imports.

Generated DOM imports take a caller-owned error slot. The page catches browser
exceptions into a length-delimited packet, and C checks the slot before wrapping
any result. C then raises through the existing runtime unwinder, after the
JavaScript import has returned. Each nested call owns its slot; successful calls
need no second import or error allocation. The generator marks these wrappers as
throwing rather than `NOUNWIND` and chooses temporary names that cannot shadow
WebIDL parameters such as `error`.

The packet keeps a built-in class tag separate from the mutable display name:
a DOMException named `SyntaxError` is not a JavaScript `SyntaxError`. Name and
message strings keep their lengths, including embedded NULs. Promise rejection
uses the same packet without the old fixed-size truncation. Failed callback
registration copies the error before releasing callback references; failed
removal retains the registration so it can be retried. `tests/browser/dom_exceptions.ts`
and `dom_catch.ts` exercise catches, finally blocks, reentrancy and callback cleanup
through compiled browser code; `tests/browser/host.mjs` tests the host boundary.

**The loop is the page's.** A page cannot wait, and the runtime's loop was a
turn around a wait. Its re-entrant half already existed, `ts_loop_pump(0)`
being everything ready now and every timer due and never a wait, and the
page drives that: `ferrits_turn` runs one and answers when the next is due,
which becomes a `setTimeout`, or -1 with nothing left, which is where node
exits. A frame is `frameGap`, a promise the runtime hands the frame loop
once a frame and `requestAnimationFrame` settles through `ferrits_frame`,
so the frame drawn after the `await` is drawn inside the browser's own
frame callback at the display's time; on a desktop the same promise is
already settled when it is answered and the `await` costs a microtask.
A turn's answer can be stale, which only JSPI makes possible and which
ended a program in the middle of its work: `ferrits_turn` is one of the
exports wrapped `promising`, so it answers a promise, and a delivery into
the module can land before that promise settles. The `-1` it then carries
means "nothing left" as of when the turn ran, and the delivery has queued
work since. Every entry into the module counts, a turn remembers the count
it was issued at, and an answer from an older one requests a fresh turn.
Input and audio deliveries can invalidate an answer without running a turn
of their own; discarding the answer without replacing it loses the next timer. `?trace=loop` writes the turns and their
answers where the program's standard error goes, which is what that was
found with.
What the page calls is kept by `used` on each definition, since the release
link internalises a function nothing in the module names before the backend
reads its export name; naming them to the linker instead, which is what this
did first, extracts the archive member defining each, and a program with no
window carried raylib's platform for the sake of a key event it could never
be sent. `ts_run_loop` returns as soon as the top level has, which is what
the module being a reactor rather than a command makes room for: wasi-libc's
`_start` would `exit` after `main`, so the page calls `_initialize` and
then `__main_void`, the fetch of the arguments `_start` makes, and drives
turns from there. The top level itself is a coroutine under this target,
`main.body` spawned by `main`, because a module's top-level `await` is
otherwise `ts_await`, a nested pump that waits for a promise only a frame
can settle. A body that suspends keeps nothing in its frame, and the
escape analysis holds the top level to that under this target as it holds
every async function: an object built there and read after an `await` was
whatever the next stack held. `benchmarks/raylib/pace.ts` is the claim: 181 frames in 3.04
seconds at 59.6 fps in a headless page while a 16 ms interval ticked 182
times of 188 expected, against 60.0 and 180 of 187 on the desktop. In a
Chrome window with the GPU, `examples/raylib/bounce.ts` shows 60 FPS by
raylib's own counter, and 10 under SwiftShader, which is why the pacing
check is held at thirty and a headed run gets the GPU. ASYNCIFY is not
used: it doubles the code it touches, and the re-entrant turn needs it for
nothing.

**JSPI is for the three nested pumps.** `Promise.any`, `Promise.allSettled`
and a task group's join wait inside a call rather than at an `await`, and
natively they pump the loop until the promise settles. In a page that pump
has nothing to run the moment what it waits for is the page's to deliver,
a response, a frame, a timer, and it exited 13 there. With JavaScript
Promise Integration the page suspends the module at that point instead:
the pump runs everything ready and every due timer, then calls `wait` with
the next timer's distance, a `WebAssembly.Suspending` import that answers a
promise, and the page resolves it after its next delivery into the module,
or after that many milliseconds, whichever is first; the pump resumes from
the call and looks again. The entries that run the program's own code,
`__main_void`, the turn, a DOM listener or frame callback and a socket's
events, are wrapped with `WebAssembly.promising` so an activation may
suspend inside one, and `guard` reads what an export answered through
`after`, which is the value or a promise of it. Two refusals keep it sound, each written where the program's output goes
before the exit 13 node would give: a browser without JSPI, and a wait
inside a listener the program dispatched itself, where a frame of the
page's sits between the export and the import and cannot be suspended
across.

**A second activation gets a shadow stack of its own.** wasi-libc keeps one
stack pointer in a global, and what is on that stack is the C runtime's
address-taken locals, the program's own IR passing no struct by value. An
activation suspends with the pointer where its own frames end, so a call
entered after that starts below and overlaps nothing; what overlaps is the
first one resuming, since it carries on below its own suspension point and
that is exactly where the second one's frames are. So a call entered while
another has not answered yet runs on a block of its own: `__stack_pointer`
is exported by the browser link, `ferrits_stack_alloc` is where a megabyte
block comes from, the page switches the global for the length of the call
and puts it back after, and `wait` restores the suspending activation's own
pointer when it wakes it. The blocks are the module's to allocate and are
allocated on the way into a suspension, which is the one moment nothing
else's frames are below the pointer for `malloc`'s own frame to land on.
Eight of them, reused; a program with more calls than that live at once is
refused by name rather than handed a stack another is using, and none has
reached it. `?trace=loop` counts them: one in `tests/browser/jspi.ts`,
whose last two checks are a pump resumed under another one's.

What that replaced was a refusal that never fired. The page held one
boolean for "an activation is suspended", and every delivery cleared it
before the next entry, so two pumps suspended at once were the ordinary
case rather than the refused one and the hazard above was live. The
condition that matters is not how many are suspended at an instant but how
many have been entered and not answered, which is what the page counts
now. `tests/browser/jspi.ts` holds all three pumps, inside the top level
and inside a turn. Chrome ships JSPI; Firefox has it behind a preference
the runner's profile sets; Safari has it in progress.

**The window is a canvas and a seam.** `runtime/browser/platforms/rcore_web.c`
is raylib's platform over the page, taken by `rcore.c` through the
relative include the vendored tree does not otherwise answer. It is the
canvas and its WebGL 2 context, the page's events written into `CORE.Input`
by exports where raylib's Emscripten platform writes them from callbacks,
`PollInputEvents` rotating the state as that platform's does, and nothing
that waits. The
JavaScript half is written as the window and not as raylib's: the canvas,
its size, its events and the frame are what a later surface over WebGPU
asks the same page for, with rlgl's 94 imports beside them rather than
under them.

**The sound card is a worklet, and the mixer stays on the page's thread.**
miniaudio's Web Audio backend is Emscripten's: `EM_ASM` for its
JavaScript, and for an `AudioWorklet` a pthread stack and ASYNCIFY to wait
while the worklet loads. raudio's device here is miniaudio's custom
backend instead, `runtime/browser/platforms/raudio_web.c`, which `raudio.c`
includes under `TS_BROWSER` and names in `InitAudioDevice`, and it is
asynchronous: it has no read, write or loop callback, so miniaudio starts
no device thread and waits on nothing, which is what lets a build with no
threads open a device at all. The worklet plays what it holds and, before
it runs out, posts the page a request; the page calls `ferrits_audio_pull`,
which runs raudio's mixer into a buffer in the module's memory, and posts
the samples back. So the mixer runs between two of the program's tasks
exactly as an input event does, and nothing in raudio is entered while the
program is inside it, which natively is what its mutex is for. The cost is
a queue: the page answers only between tasks, so the worklet keeps two
chunks of 512 frames asked for and grows that by one each time the page
was busy long enough for it to run dry. Measured with `?trace=audio` in
headless Chrome at 48 kHz, drawing a frame a sixtieth of a second:

```
frame busy for    queued when asking    ran dry    the context's own    output, as Chrome reports it
 0 ms             896 frames, 18.7 ms   0          10.7 ms              24 to 48 ms
 8 ms             896 frames, 18.7 ms   0          10.7 ms              40 to 48 ms
14 ms             1,408, 29.3 ms        once       10.7 ms              40 to 48 ms
```

A sound played now is heard after what is queued, half a chunk on
average before the next request, and the two latencies Chrome adds to
every page. raylib's own Emscripten build takes miniaudio's default there,
a `ScriptProcessorNode` period of 2,048 frames, 42.7 ms, before the node's
own buffering. A context made before anyone has touched the page is
suspended by the browser's autoplay rule, and the host resumes it on the
first key or click; `ferrits run` starts Chrome with that rule off. Outside
a secure context a page has no worklet, and `audio.open()` throws there as
it does on a machine with no sound card.

**`fetch` is the page's own, and the objects are not.** Every other target
fetches through `httpc.c`: a socket, a record layer, a parser and a redirect
chain. A page needs none of it and has more than it, the connection pool,
the cache, HTTP/2 and the cookie jar of the browser it is in, so
`runtime/fetch_web.c` is the two ends and nothing between them. A request
crosses in pieces, one import per part, and the response comes back through
exports: a head, then the body as the page reads it, then an end or a
failure in the browser's own words. The bytes travel through a buffer the
module hands out, `ferrits_fetch_room`, because a page may not allocate in
the module's memory; `response.body` is the page's reader pushed through
`tsi_msg_body_push`, so a consumer that stops reading stops the page's
reader, and an `AbortController` here is one there.

What that needed first was the object model standing apart from the server.
`Headers`, `Request` and `Response` were `http.c`'s, which is 4,200 lines of
listening socket, and they are `runtime/message.c` now: every build carries
the objects and a build may leave out the server. That is why a preview 1
module, which has no `listen` either, can write `new Response(body)` today
when it could not before. The two halves share `message.h`, the structs and
the eleven helpers the parser reads a request into, because a call per field
would be the parse again.

Two things about a page's `fetch` are the page's rather than this
compiler's. A relative URL resolves against the page, which is what makes
`fetch("ferrits.js")` the fixture's whole claim and what no other target can
do. And cross-origin is the browser's rule: a request the page's policy
declines fails with the browser's message, where a native build would have
connected. `redirect: "manual"` is the second, and it is a divergence
[contract.md](contract.md) names: a browser answers an opaque redirect,
status 0 and no headers, where node answers the 3xx itself.

**The DOM is the page's objects held by number.** `ferrits:dom` is the Web
platform's own interfaces, generated from its WebIDL by
`runtime/browser/genidl.py` the way `ferrits:raylib` is from `raylib.h`, and
what it stands on is one type: `JsValue`, a value the page holds by an
index into a table the page keeps. A JavaScript object has no shape a
module can hold, so what crosses is the index, what this side holds is a
counted object with the index in it (`runtime/dom.c`), and its drop is the
page forgetting the entry, so an element nobody holds is one the page can
collect. One type for every interface rather than one per interface: which
interface a handle is, is the class over it in `lib/@ferrits/dom/`, where an
`Element` is a class holding one exactly as a `Texture` is a class holding
raylib's handle, and `new HTMLElement(el.raw)` is how a program says the
handle `createElement` answered as an `Element` is the `HTMLElement` it
knows it to be, which is the standard's own signature and not a loss here.

Three things cross beside a handle and each has one rule. A string in is
its bytes and their length. A string out is written by the page into a
room the module hands out, `ferrits_dom_room`, called from inside the import
(a module re-entered from the page, which is wasm-bindgen's own allocator
call), and the import answers the length, or -1 for a nullable member's
`null`, which becomes the runtime's own `null` on this side. A listener is a
closure this side keeps and a number the page holds: `addEventListener`
answers that number, `removeEventListener` takes it, and an event arrives
through `ferrits_dom_fire` as a handle. The number is never reused, so an
event in flight cannot land on a listener added after its own was removed.

One rule about the loop, found by the fixture: a listener the program
fires itself, `button.click()` inside one of its own calls, runs inside
that call, and the page must not run a turn after it. It did, the loop was
empty, and the page ended the program mid-call. `ferrits.js` counts its
depth in the module and schedules a turn after a listener only at depth
zero, which is a click from a person.

The generator reads the vendored files under `runtime/browser/webidl/`
and writes six halves from one parse: the imports (`browser/dom.h`), the
wrappers (`dom_api.c`), the runtime table, the member table under
`ferrits:dom/raw`, the page's side (`browser/dom.js`, loaded only where the
module imports it) and the classes. It reads statements rather than lines,
so a member written over two lines, one typed `sequence<T>` or one behind
a `[ChromeOnly]` on the line above is seen and named rather than dropped,
which the first version did to a hundred of them without a word. 129
interfaces, 1,651 members built and 891 declared and refused by name, each
with its reason: the `on*` event-handler attributes, which
`addEventListener` is the spelling of; the members Gecko's files gate
behind `[ChromeOnly]`, a preference or a function, which no other browser
has by that name (the handful every browser has since shipped, Shadow DOM
and unprefixed fullscreen among them, are named ungated in the generator);
`any`, a callback of a shape this binding does not carry, and the
interfaces not vendored. Sixty-one constants are `static readonly` on their
classes.

Four more things cross now, each with one rule. An optional argument is
one arity each, `nodeCloneNode` and `nodeCloneNodeDeep`, and leaving it out
is WebIDL's own absence rather than a default this side made up:
`toggle(token, false)` removes where `toggle(token)` flips. A dictionary
crosses as one argument per member with an absence value per kind, NaN, -1,
a null string, a null handle, and the page rebuilds the object; the
standard's overloads beside it, `scrollTo(options)` and `scrollTo(x, y)`,
are declared one each on the class and told apart by count and `typeof`.
A variadic of nodes and strings, `append(a, "b", c)`, is staged item by
item into a list the page keeps and taken whole by the call, so the page's
own method sees one call with every argument and `after` keeps its order;
nothing runs between the stage and the call, the module being one thread. A
`sequence<T>` argument is staged the same way wherever it sits, which is
what `new Blob(["hello", " ", "world"])` is, and the alternatives of its
item the wire does not carry are named on the method rather than dropped: a
`BlobPart` is a string or a `Blob` here and a `BufferSource` is not.
A sequence answered comes back through the room as a count and then each
item, and a `Promise` answered is held by number until the page's own
settles, which is a task of the page's and so a turn of the program's
after it: a rejection crosses as the error's name and message, so `catch`
reads the browser's own `EncodingError`. `requestAnimationFrame` is written
by hand beside `addEventListener`, a listener fired once with the page's
time.

**A class is made over a handle the page answered, and over the standard's
own arguments where its interface declares a constructor.** `new
CustomEvent("ping", { cancelable: true })` and `new Event(type)` are what a
program that wants an event of its own writes, and `document.createEvent`
plus `initEvent` is what it had instead. The two are overloads on one
class, told apart by the first argument: a string, a number, a function, a
list, or a dictionary with a member the standard requires, none of which a
handle is. Fifty-nine constructors are built this way, from the eleven
events through `Blob`, `File`, `DOMRect`, `Range`, `Text`, `DataTransfer`
and the three observers; one is refused, `PromiseRejectionEvent`, whose
dictionary requires a `Promise<any>`. Where nothing about the first
argument can tell the two apart the construction is a static `create`
instead, which is the shape this checker can express, and no interface
here needs it yet. The implementation signature takes the union and every
argument past the first as optional, since the handle constructor beside it
passes one; what a call may write is the two signatures above it, which the
checker now reads. It collected a class's constructor overloads and threw
them away, so a declared signature was worth nothing and the
implementation's own arity was the whole rule:
`tests/types/constructor_overload.ts` pins both against `tsc` and node.

**An observer's callback is a listener under another name.** The three,
`ResizeObserver`, `MutationObserver` and `IntersectionObserver`, take a
function, which is not a value a page's table can hold, so it crosses as
the number `runtime/dom.c` keeps the closure under, exactly as
`addEventListener`'s does, and the page fires it through
`ferrits_dom_notify` with the entries as a list in the room and the observer
as a handle. An active listener or observation keeps the page callable after
its initial work returns. Delivery does not end an observation, and each
observer tracks its targets so `unobserve(a)` leaves `b` observed.
`disconnect()` stops observations but permits observing again. `using` an
observer calls its `[Symbol.dispose]()` when the scope ends, disconnecting
it and releasing the Wasm callback permanently. Disposing through two
handles is safe; observing a disposed object is refused. A page object
collected without explicit disposal also releases its callback through a
`FinalizationRegistry`, as wasm-bindgen does. Cycles through captured Wasm
values still need explicit disposal.

Callbacks hold a reference throughout invocation, including when they
remove or dispose themselves. Their temporary handles and references are
released by the host's `finally` on return or rejection, including JSPI
suspension. The invocation owns them independently of its registration.
A one-shot listener
releases its registration before invoking the callback, so recursive
dispatch cannot call it again. Synchronously dispatched listeners use the
unwrapped export: a promising wrapper would turn a throw into an ignored
rejection instead of returning it to the browser's `dispatchEvent`.
`tests/browser/dom_lifetime.ts` holds these lifetimes in an actual page;
`tests/browser/host.mjs` holds idle scheduling, cancellation and registration
cleanup without depending on rendering timing.

Registration storage follows peak active callbacks. IDs increase without
repeating, and each new ID must name a free slot under the table's mask.
Lookup checks the entire ID, so reusing storage cannot redirect a delayed
event. Growth doubles the mask and preserves distinct occupied slots. The
32-bit ID space is checked before exhaustion rather than wrapping.

The GL object table also reuses storage. Deleting an already-deleted object
does not return its slot twice. Uniform locations are cached per program,
invalidated by relinking, and released when the program is deleted. A
deleted current program retains its locations until unbound, matching
[GL's deferred deletion](https://registry.khronos.org/OpenGL/specs/gl/glspec30.pdf).
The host regressions exercise 10,000 shader lifetimes and repeated deletion;
the relink and buffer cases were also checked against Chrome's WebGL 2.

**An interface the standard indexes is iterated over `item(i)`.**
`list[i]` has no spelling on a class here, an index signature not being a
class element this checker takes, so `for (const n of list)` and
`[...list]` are what a program writes, generated as a `[Symbol.iterator]`
over `length` on thirteen of them. Where the standard gives no `item`
either, which `DataTransferItemList` is, the iterator reads the anonymous
indexed getter through a member of its own rather than inventing a name the
interface has not got.

`createElement("button")` is an `HTMLButtonElement` by TypeScript's own
`lib.dom` overloads, which the class declares one per tag and answers by
constructing the class the tag names, so the object is the element's own
and not a view over it; the checker answers a class method's matched
overload as it already did a function's, which
`tests/types/method_overload_literal.ts` pins against `tsc`. A handle held
as an `Element` becomes the interface a program knows it to be through
`HTMLInputElement.from(el)`, which is what `as HTMLInputElement` says in
`lib.dom` and what this checker's `as` does not do between classes. Two
things the model does not do: preserve identity, since the same node
handed over twice is two handles (`isSameNode` is the DOM's own answer),
and hold a program's exception thrown inside a listener the program
dispatched synchronously, which the browser's `dispatchEvent` swallows as
it does for any listener. `innerHTML` and its siblings are refused on
purpose: a string the page parses as markup is how a page is broken into.
`tests/browser/dom.ts` mutates the document and reads it back through
every one of these, `dom_make.ts` makes the objects rather than finding
them, and every other target refuses the module by name before anything
links.

**`WebSocket` is the page's socket under the runtime's object, and
`EventSource` is the runtime's own over the page's `fetch`.** Every other
target speaks RFC 6455 itself in `ws.c`, over a socket of its own. A page
has no socket and has the whole of that in its `WebSocket`, so
`runtime/ws_web.c` is the two ends: the same `TsWs` surface the table
names, held by number on the page, a message out through an import with
its bytes and a message in through an export with its bytes in a room, the
event built inside the listener walk only where something wants one, as
the native unit builds it from a frame. The page's own socket is kept at
`arraybuffer` whatever the program said, so the bytes cross once and this
side makes the `Blob` or the buffer `binaryType` asks for. An open socket
keeps the page from deciding the program is over, as a watched descriptor
does natively. What a page's socket cannot do is an error naming it rather
than a frame not sent, and [contract.md](contract.md) lists the four.
`eventsource.c` needed nothing: it is `fetch` with an `Accept`, the
event-stream parser over the body as it arrives and a reconnect, and
reaches no socket, so it links as it stands over `fetch_web.c` and a source
in a page behaves as it does natively, the stream being cross-origin and
the browser's rule. `tests/browser/ws.ts` and `events.ts` connect to
`net_server.ts`, this project's own `WebSocketServer` and
`ServerSentEvents` built natively by the gate and started before the page,
which prints the two ports it took.

**The platform answers high DPI, gamepads and dropped files.** A canvas is
sized twice over: its CSS size is the screen raylib draws in, and its
backing store is that times the scale, which is the device's pixel ratio
where the program asked for `highDpi` and 1 otherwise, so `GetRenderWidth`
answers 640 for a 320-wide window at 200% and `screenScale` puts a program
drawing in screen coordinates on every backing pixel, as GLFW's platform
does on a high-DPI desktop. Input arrives in CSS pixels and is scaled to the
screen, so a canvas the page has stretched still reports where in the
screen it was hit. The gamepads are `navigator.getGamepads()` read once a
frame from `PollInputEvents` in the standard mapping, written where
raylib's Emscripten platform writes them and with its numbering of the
buttons, and `SetGamepadVibration` is the pad's `vibrationActuator`. A file
dropped on the canvas is written into the page's volume under `/drop/` and
its path handed to the platform, so `LoadDroppedFiles` answers it and
`readFileSync` reads it, which is what a program written for the desktop
already does with a dropped file.

Two things that found were not the platform's. `tests/browser/input.ts`
dispatches a `mousedown` on the canvas through `ferrits:dom` and reads it
back through `ferrits:raylib`, and it exists because the host had two methods
named `listen`, the input wiring and the DOM's registration, and the DOM's
won: no key or click reached a program in a page from the DOM commit to
this one, and `interact.ts` drives raylib through automation events and
could not see it. And the compiled runtime is cached in two partitions,
vendored and this project's, keyed by their sources; raylib's `rcore.c`
takes its platform from `runtime/browser/platforms/` by `#include`, which
the vendored key did not cover, so an edit to the platform rebuilt nothing
and the archive answered the old code. `browser/` is part of the vendored
key now, and `content_key.rs` has the test.

**What the target refuses by name** is what a page has not got: the socket
units and everything over them, which is `node:net`, `node:http`,
`node:http2`, `node:dgram`, `node:dns`, `node:tls`, `WebSocketServer` and
`ferrits:sql`; `node:child_process`, the terminal surfaces, `node:ffi`, an
addon, and a nested `.wasm`. Each carries a page's own reason rather than
WASI's, since a page has no socket at all where preview 1 merely has no
`connect`. `fetch`, `WebSocket` and `EventSource` are not refused, being
the page's own or over it, and `node:fs` is not: the file calls go to a
volume in memory rooted at `/` with `/tmp` in it, which lives as long as
the page.

Three things the page found, none of them in the JavaScript. wasi-sdk 34's
backend turns a C call in tail position into `return_call`. For a struct
passed by value it copies the struct into the caller's shadow-stack frame,
restores the stack pointer, and tail-calls with pointers into the frame it
gave up, so `UpdateModelAnimation(*model, *anim, frame)` posed nothing
until a read after the call kept it from being a tail call.
`-fno-optimize-sibling-calls` is on every C unit under the WebAssembly
targets now. The program's own IR passes no struct by value and keeps its
tail calls. rlgl's `rlSetUniformMatrices` under OpenGL ES uploads
raylib's row-major matrices untransposed, WebGL refusing the transpose
flag, and upstream's ES example shaders transpose them back in GLSL; the
vendored copy transposes them in C, so one skinning shader serves both
hosts. And GLSL 330 core is GLSL ES 3.00 under another header, which
`Shader` in the shaped layer rewrites for a page, so a program writes the
desktop header once; OpenGL ES has no polygon mode, so a wireframe is drawn
solid there, as raylib's own web platform draws it.

What it costs, `--release` with wasm-opt, bytes:

```
hello with a timer and an await      73,782 wasm     50,030 ferrits.js
pace.ts, a window and two labels    214,814          913,288 native, stripped
golden_audio.ts, a device and a mix  424,744
golden.ts, the whole binding        903,780
```

**How it is held.** `just browser` is the `browser` group. Every example and
every conformance fixture is built for the target, run in headless Chrome
and held to node's output and exit status; a refusal by name passes with
the refusal as its note, and `engine-lacks: browser <what>` marks what a
page has not got. Then `benchmarks/raylib/golden.ts`, the pixel gate, runs in
a page and is held to `golden: ok`, which is the same pixels it answers
natively less the wireframe; `golden_audio.ts` to `golden audio: ok`,
whose last check is the worklet having taken samples from the page; and
`interact.ts` and the frame benchmark to their own verdicts. `tests/browser/`
is what only a page can run, held the same way: `fetch.ts` fetches the page
it is running in, which is a relative URL and therefore a claim node cannot
be asked to check; `dom.ts` mutates the document and `dom_make.ts`
constructs, observes and iterates over it; `ws.ts` and `events.ts`
run against `net_server.ts`, which the gate builds natively and starts
first, reading the ports off its first line and ending it after. The group
skips by name without wasi-sdk
or without a Chrome on the path or in `FERRITS_CHROME`. `pace.ts` is a
rate, which eight SwiftShader pages beside a parallel gate cannot hold,
so `just raylib` runs it in a page on a quiet machine, as it runs
`coexist.ts` natively.

**Review against Rust's browser bindings.** The WebIDL generator and the
counted handle boundary follow the same broad design as
[web-sys](https://wasm-bindgen.github.io/wasm-bindgen/web-sys/index.html).
The ownership comparison uses wasm-bindgen's `makeClosure` and
`makeMutClosure` in `crates/cli-support/src/js/mod.rs`: both retain a
closure during invocation and release it in `finally`. The browser host
now applies that lifetime rule to listeners, frame callbacks and observers.
Fetch cancellation also wakes a reader parked on backpressure, so closing
a response cannot retain a pending operation forever.

This is not full parity with Rust's browser ecosystem. A general JavaScript
value, catchable synchronous DOM exceptions, class indexing, worker hosting
and the remaining WebIDL interfaces need separate coverage. The current
canvas backend is WebGL 2; the canvas/input separation is useful preparation
for WebGPU, but there is no WebGPU implementation. The graphics measurements
above establish the shaped layer's native cost on the measured workloads;
they do not establish zero overhead for every browser call. Safari and real
gamepad input remain outside this machine's automated checks.

**Browser callback cost.** `benchmarks/browser/callbacks.ts` warms the
dispatch path, then measures a million deliveries and a million registration
pairs through the actual DOM. Three alternating runs in headless Chrome 152
on Linux, built with `--release`, gave median dispatch times of 362 ms before
slot reuse and 352 ms after. Registration pairs took 1,440 ms and 1,403 ms.
Those small timing differences overlap the run-to-run variation; the clear
gain is memory. Final Wasm linear memory fell from 33.1 MiB to 12.1 MiB,
from the same 8.1 MiB initial memory. Five million pairs still ended at
12.1 MiB. These are memory capacities, not JavaScript heap measurements.
The graphics pacing fixture separately delivered 181 frames at 58.7 fps
under SwiftShader while its 16 ms interval fired 179 times.

To repeat the callback and memory measurements, build a bundle and serve
the measurement page beside it:

```sh
out=$(mktemp -d)
target/release/ferrits build --release --target wasm32-browser \
  benchmarks/browser/callbacks.ts -o "$out/callbacks.wasm"
cp benchmarks/browser/measure.html "$out/measure.html"
python3 -m http.server 8000 --bind 127.0.0.1 --directory "$out"
```

Open `http://127.0.0.1:8000/measure.html`; `?count=5000000` increases the
workload. Frame pacing is `ferrits run --release --target wasm32-browser
benchmarks/raylib/pace.ts`. Keep other graphics workloads idle when measuring
it. Neither benchmark establishes performance parity with Rust across apps.

## What is left

Under the target, in the order they are worth doing. Preview 3's async
surface, which wasi-libc bridges today and a runtime written against
`stream` and `future` would not need bridged, and preview 3's cooperative
threads once wasi-sdk builds them, which is where a threaded module goes
when the engines that run wasi-threads are gone. A `.wasm` inside a
`.wasm` build is refused, the reader's IR being the native personality's
shape.

Under the browser. The rest of the DOM: the 891 members refused by name,
of which the ones worth building next are the interfaces still not
vendored, `Animation` and the Web Animations API, `FormData`, `URL` and
`URLSearchParams` (which the runtime has of its own, so what a page's
would be is a second spelling and has to be decided rather than
generated), and `AbortController` beside the one `fetch` already takes;
then `list[i]` itself, which wants an index signature on a class and is a
checker change rather than a generator one, the iterator being what stands
in for it. Upstream keeps `Animatable.webidl` under `unstable/`; it is
available to vendor. The wire still needs a general JavaScript value for
keyframes and event data, same-arity overload selection for `FormData`, and
nullable numbers that preserve `null` rather than coercing it to zero.
Those are prerequisites for widening the generated surface reliably.
A gamepad in the gate, which wants a pad a page can be handed and has
nowhere to get one: no headless browser carries a synthetic pad, Gecko's
own `GamepadServiceTest` is `[ChromeOnly]` and so out of a page's reach,
and a virtual pad through `/dev/uinput` wants a privilege the user running
the gate has not got. What holds that path today is a person with a pad
plugged in and a headed run, and nothing in `just ready` does. And
Safari, which has no headless mode and no build for this machine: Firefox
runs every page fixture and the graphics and audio gates under
`FERRITS_BROWSER=firefox`, measured on 155.0.1, and Safari is a browser a
person opens the page in.

Under the reader, in the order a program meets them. A `v128` or a
reference crossing the boundary. An imported table or global once
`WebAssembly.Table` and `WebAssembly.Global` exist to supply one. A
request whose body streams into a component rather than crossing whole,
which wants the reader's engine driven by the program's loop rather than
inside a call, and `wasi:http/handler` as an import for a middleware.
Then the guard-page measurement, and the GC proposal as its own heap.

# Prompt: WebAssembly, loaded and run

Paste this as the next task. It is one piece of work whose interesting half is
a decision rather than an implementation, and the decision is made below: read
it before designing against it.

---

Work in `/home/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `just ready` stays green, and anything new gets an example under
   `examples/conformance/` that is byte-identical under tsllvm, bun and node on
   both streams and clean under the `tsc` flags `conformance.sh` uses.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence. This applies to a wasm module the same way it applies to
   TypeScript: a section, an opcode or a WASI call that is not built is refused
   by name and by offset.
3. Every stage that allocates adds a case under `examples/leaks/` whose `live=`
   is identical at two sizes, and `just rc` passes both ways.
4. `just sanitize`. A wasm module is somebody else's bytes deciding where this
   program writes, so the address sanitiser is the gate that matters most here
   and the bounds checks are what it is checking.
5. Measure against bun and node. Both run wasm through a JIT, so the numbers
   are the point of the design below rather than a footnote to it.

## Where this stands

Everything this needs from the byte layer is built and gated, and it was built
knowing this was next. Do not write a second mechanism for any of it.

- **`ArrayBuffer` is resizable and transferable**, and the buffer holds its
  live views and rewrites their `data` and `len` itself rather than the views
  polling it. A wasm memory is exactly that: `memory.grow` replaces the bytes
  and every view has to follow. A memory is an `ArrayBuffer` with
  `maxByteLength` set from the module's memory limits, and `grow` is `resize`.
- **Detaching is already a length of zero** pointing at a shared one-byte
  dummy, so a detached view reads `undefined` and drops a store with no test
  anywhere on the element path. `memory.grow` detaching the old buffer in node
  needs nothing new.
- **Every access through a view shares one alias set.** Two views of different
  widths over one memory cannot be reordered across each other, which is what
  a program reaching into a wasm memory at two widths does constantly.
- **`DataView` is the same view under a surface that carries no width**, which
  is what an unaligned read at a computed offset wants, and its accessors are
  already the fastest column on `benchmarks/micro/dataview.ts`.
- **`bigint` exists**, so an `i64` at the boundary is representable. It has to
  be: node maps wasm `i64` to `bigint` and throws a `TypeError` for a `number`
  where one is wanted.
- **`runtime/arraybuffer.c` names its byte order.** wasm memory is
  little-endian whatever the host is, and `read_bytes` and `write_bytes`
  already take the order as an argument rather than assuming one.

## The decision this work is about

**Compile the module. Do not interpret it.**

Where the bytes are known when the program is compiled, translate the wasm to
MIR and let LLVM do codegen, exactly as TypeScript is translated. Then
`instance.exports.add(1, 2)` is a direct call to native code with no dispatch,
no stack machine and nothing of the module surviving to run time.

This is the same decision `NEXT-ES2026.md` already made for regular
expressions, in the same words: a literal pattern is known at compile time so
compile it to MIR, and a computed one builds the same program at run time and
runs it through an interpreter. Do the known one first; it covers almost every
use.

It is also the project's whole thesis applied to somebody else's bytecode.
Node and bun both JIT: they see the module for the first time when the program
runs, so they pay a compile at startup and a warmup after it. Here the module
is on disk when `tsllvm build` runs.

Nothing about wasm makes it harder to translate than TypeScript. Most of it
makes it easier:

- Every local, parameter and result carries a declared type.
- Control flow is structured. `block`, `loop` and `if` are scopes, and `br n`
  names one by depth rather than by address.
- The stack is statically balanced, so the operand stack is a compile-time list
  of MIR operands and never exists at run time.
- There is no GC in the MVP, so a linear memory is one `ArrayBuffer` and
  nothing in it is counted.

A wasm function becomes a MIR body with the same shape a TypeScript function
gets. The stack machine is a translation detail, not a runtime one.

**The loader already has the hook.** `SOURCE_EXTS` in `src/loader.rs` is the
list of extensions read as TypeScript, and anything else is refused rather than
guessed at, which is the comment above it about `./data.json`. `.wasm` joins
that list as a kind of module the loader knows and hands to a different parser.

## How `exports` is typed, which is the other half of the decision

There is no `any` here, and `Ty::Unknown` is a closed set of six shapes with no
function among them. Node types a wasm export `any` and finds out at run time.

**Read the module's type section and synthesise the shape.** The binary
declares every export's signature exactly: `(func (param i32 i32) (result
i32))` is `(a: number, b: number) => number` with nothing to infer. So
`import * as m from "./add.wasm"` answers a `Ty::Shape` whose fields are
`Ty::Fn` values built from the module's own types, interned into
`Analysis::shapes` like any other object type.

That is better than node's, and it is decidable only because the bytes are
there at compile time, which is the same reason the compilation above is
possible. The two halves of this decision are one decision.

The mapping is fixed by the specification and by node's own boundary. `i32`,
`f32` and `f64` are `number` and `i64` is `bigint`. A memory export is an
`ArrayBuffer`. A global export is its value type, with a setter where the
global is mutable. What is left has no value here and is refused by name:
`v128`, a `funcref` or `externref` export, and a table export until something
needs one.

## The one decision left open

**What a module whose bytes arrive at run time does.**
`WebAssembly.instantiate(await res.arrayBuffer())` has no type section when the
program is compiled and no native code to call.

Three answers, and this work should pick one deliberately rather than drift
into the third:

1. **Refuse it by name.** The contract's own answer, and it costs nothing to
   revisit. `WebAssembly.instantiate` over bytes not known at compile time is a
   compile error saying so, and `WebAssembly.compile` of a path is the form
   that works. This is the right first answer.
2. **Write an interpreter.** Around two thousand lines, no dependency, and slow
   by construction. It is only worth it if something actually needs the dynamic
   case.
3. **Vendor one.** `runtime/vendor/NOTICE` is the standard to meet: what is
   vendored here is small, single-purpose C that was measured against its
   alternative before it landed. wasm3 is MIT and is that shape. WAMR is
   Apache-2.0 and larger. Wasmtime's C API is a JIT and a very large Rust
   dependency, and the README's first paragraph says this compiler has no JIT,
   so taking it is a positioning decision and not only a build one.

Whichever is chosen, the compiled path and the dynamic path must answer the
same values, and one conformance example should run the same module both ways
to hold them together.

## Stages

**Stage 1. The binary, declared and refused.** Parse the whole module format,
build nothing. Every section, every opcode and every type is either understood
or a compile error naming it and its offset. This is the working loop
`CLAUDE.md` describes and it is what makes the gap countable: a malformed
module and an unsupported one produce different messages.

**Stage 2. `import m from "./add.wasm"`, for a module with no imports.** The
type section becomes a `Shape`, each exported function becomes a MIR body, and
the calls are direct. Start with `i32` and `f64` parameters and results and no
memory at all: that is the whole of a pure computation and it is where the
translation of the stack machine gets settled.

**Stage 3. Linear memory.** One `ArrayBuffer` per memory, `memory.size` and
`memory.grow` onto `byteLength` and `resize`, and every load and store bounds
checked against it. A trap is `WebAssembly.RuntimeError` through
`tsi_throw_named`. The exported memory answers as an `ArrayBuffer`, so a
program reaches into it with the views that already exist.

**Stage 4. The rest of the instruction set.** `br_table`, `call_indirect` and
the table it goes through, the saturating and sign-extension opcodes, and
`i64` against `bigint` at the boundary. Each of these is a stage-1 refusal
becoming a translation.

**Stage 5. `node:wasi`.** Around forty-five preview-1 functions, and the
easiest part of the whole piece: `fd_read`, `fd_write` and `path_open` are
`runtime/fs.c`, `clock_time_get` is `runtime/date.c`, `random_get` is
`runtime/math.c`, `args_get` and `environ_get` are `runtime/sys.c`. What is new
is the preopens table, which is the sandbox: `preopens: { '/sandbox':
'/real/path' }` and a descriptor that cannot escape it.

**Stage 6. The dynamic tier**, if the decision above chose one.

## How to know it worked

- A conformance example per stage, byte-identical under bun and node. Both
  have `WebAssembly` and node has `node:wasi`, so there is a reference for
  every line of this.
- A leaks example: a memory is a buffer with views on it, and an instance
  dropped while a view of its memory is still held is the case
  `examples/leaks/array_buffer.ts` already has the shape of.
- `just sanitize`, which is the gate for the bounds checks.
- A benchmark against both engines. The claim this design makes is that an
  ahead-of-time module beats a JIT that has to see it first, and a claim
  nobody measured is a guess. `benchmarks/micro/` is where it goes, and it
  needs a load average under three to mean anything.

## Traps, all of which have already cost something

**`memory.grow` is `resize`.** The buffer patches its live views itself, which
is the whole reason it holds a list of them. Writing a second path that walks
the views from the wasm side would be two mechanisms for one invariant, and the
one that already exists is the one `just rc` and the leaks examples cover.

**A detached view needs no test.** Its length is zero, and every read and
write already goes through the bounds check that produces. Adding a detach flag
to the element path would put a branch on the hottest loop in the runtime to
answer a question the length already answers.

**wasm memory is little-endian on a big-endian host.** `read_bytes` and
`write_bytes` in `runtime/arraybuffer.c` take the order as an argument for this
reason. Nothing in the translation may load at the host's order.

**`i64` is `bigint` and not `number`.** Node throws a `TypeError` for a number
where an `i64` parameter is wanted, and answers a `bigint` from an `i64`
result. Mapping it to a double would lose values above 2^53 silently, which is
the divergence this whole surface exists to avoid.

**A `bigint` at the boundary is a heap value.** `benchmarks/micro/bigint64.ts`
is the measurement: it went from 163 ms to 11 by killing four allocation
patterns, and the fast path `NEXT-ES2026.md` wants is still not built. A wasm
export with `i64` parameters called in a loop pays that. Measure before
assuming it is fine, and if it is not, the tagged small-value path is the fix
rather than a special case at the boundary.

**A trap is not an abort.** `unreachable`, an out-of-bounds access and an
integer division by zero are all `WebAssembly.RuntimeError` in JavaScript,
catchable by an ordinary `try`. `tsi_throw_named` is what raises one.

**The start function runs at instantiation**, before any export is called, and
it can trap. Whatever holds the instance has to be releasable from a landing
pad at that point.

**Float results carry NaN payloads that the specification does not pin.** This
is the same class of problem `runtime/vendor/fdlibm` is vendored for: a
last-ulp difference is still a different answer, and a conformance example
comparing float output against two engines will find it.

**`conformance.sh` compares stderr.** A module that traps writes a stack node
formats its own way, so an example that means to test a trap catches it and
prints something of its own rather than letting it escape.

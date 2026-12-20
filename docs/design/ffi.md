# Foreign functions

`node:ffi` calls into a shared library, and here the same argument this
compiler makes everywhere is one instruction: a signature written out at
`dlopen` is known before the program runs, so a foreign call is an LLVM `call`
with the C types on it, where node reads the same signature through libffi at
every call. `crates/ferrits/src/api/ffi.rs` is the table and
`crates/ferrits/src/build/lower/ffi.rs` the lowering; `tests/conformance/ffi.ts`
is libc's `qsort` sorting through a TypeScript comparator, byte-identical to
node.

## A signature read at the call is not read at run time

`dlopen`'s definitions object is read while compiling, each symbol becomes a
field of type `Ty::Foreign` carrying its C signature, and a call through one is
an LLVM `call` with those types on it. Over a hundred million calls of
`int addi(int, int)` out of a `-O2` shared object, nanoseconds per call
(`benchmarks/ffi/`):

```
C, through a dlsym pointer     0.89
ferrits                         1.25
bun:ffi                        2.14
node:ffi                      17.61
```

Node is twenty times the C floor because it builds every call through libffi's
generic path, and everything that buys is a signature this compiler already
read. The loop this emits is the loop the C emits, instruction for instruction:

```
mov   %ebx,%edi              mov   %r15d,%edi
mov   $0x1,%esi              mov   $0x1,%esi
call  *%r12                  call  *%r14
cltq                         cltq
add   %rax,%r14              add   %rax,%rbx
inc   %rbx                   inc   %r15
cmp   $0x5f5e100,%rbx        cmp   $0x5f5e100,%r15
jne                          jne
```

`perf` counts 1,024,394,072 instructions against the C's 1,024,202,083, the
same billion plus a different startup, and what is left between 0.89 and 1.25
is 720 million cycles against 523 million for those same instructions, which is
code placement rather than work.

A signature this compiler cannot read is a compile error naming it: a computed
key, a type name built at run time, a definitions object that is not written
out. That refusal is what makes the rest safe, since libffi is what the
alternative would have to be and there is no cif to fall back to.

## The C type decides the machine form

`int32` and `float64` are both `number` to the checker, so `Ty::Foreign`
carries the C signature rather than a `Ty::Fn`. It matters twice over: which
instruction the call is, and how the caller holds the answer. An `int32`
accumulated into a double cannot live in a register across the call, x86-64
having no callee-saved xmm register, so the loop spilled and reloaded it every
iteration and paid a `cvtsi2sd` besides, 3.72 ns a call for a call that was
already the right instruction. `CType::repr` is what closes that, and both call
forms go through it.

A `pointer` answer is `bigint | null`: `malloc` can fail, node's own
declaration says so, and a program that has to check gets a type that makes
it. In argument position it stays a `bigint`, an address being something the
program already has. `null` for the library path is the null pointer and not
the singleton, those being two different addresses here; it is the one place
`dlopen`'s argument is not a string. A null address from `dlsym` is refused
whether or not `dlerror` says anything, there being no symbol at address zero
for that to be wrong about, and the alternative being a jump to zero several
statements after the mistake.

## Handles and callbacks

Dropping the handle does not close the library. Every address `dlsym` handed
over is a bare pointer into the image, held in a record that knows nothing
about the handle, so `const { functions } = dlopen(...)` drops the handle at
the destructure, and a `dlclose` there unmapped the memory the first call
jumped into. Node keeps a library loaded for as long as the process holds it
too, and `close` is the program saying it is done.

A callback needs a thunk, and the thunks are written while compiling. A C
callback is one word and a closure here is two, so something has to carry the
second; `node:sqlite` puts it in the `void *` its own API takes, and a bare
function pointer has no such slot, so the thunk's identity carries it instead.
The emitter writes sixteen per signature, each knowing its own slot, and
`registerCallback` takes the next free one; libffi writes one at run time and
needs memory that is both writable and executable to do it. Running out is an
error naming the count. `registerCallback` takes its two arguments in either
order, because node's runtime does and its declarations spell only one of
them.

One behaviour exceeds node's rather than diverging from it, and no fixture
may rely on it: the argument order above. A `pointer` parameter of a
registered callback arrives as the address on both sides, so a comparator
handed to `qsort` can read what it is comparing; node 26.10.0 sorts four
`i32`s through `getInt32` in one.

## What is left

The ledger counts `node:ffi`'s surface member by member; most of what node
exports beyond `dlopen`, `dlsym`, `registerCallback` and the typed reads and
writes is undeclared here. `node:ffi` needs no flag from node 26.10, which
still prints an `ExperimentalWarning` for it, and it is prefix-only, which
`PREFIX_ONLY` in `crates/ferrits/src/api/mod.rs` records.

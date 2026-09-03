# Node-API: an addon linked while compiling

This was a research brief and is now an area with a built half. It carries what
a `.node` file on this machine asks a host for, what linking one into a
compiled program costs, what that buys, and what is left.

`runtime/napi.c` is this side of the boundary and `runtime/napi_todo.c` the
part declared and not built. `src/loader.rs` resolves a `.node` and the
declarations beside it, `Infer::declare_napi` points each export at its
wrapper, and `Emitter::napi_module` writes them. `benchmarks/napi/verify.sh` is
the gate and `run.sh` beside it is the research harness the measurements came
from, which hosts a published addon in C and settles nothing about the
compiler.

`README.md` has the pipeline and `ROADMAP.md` what is done. Read `NEXT-WASM.md`
beside this: hosting somebody else's compiled code is the same problem twice,
and the answers there are not the answers here.

---

## What is built

```ts
import { add, describe } from "./addon.node";

console.log(add(2, 3));
const d = describe({ width: 3, height: 4, label: "panel" });
console.log(d.area, d.summary, d.square);
```

That compiles and runs. The `.node` file is a `NEEDED` entry the linker
resolved, its registration runs before the program's first statement, and each
call is a wrapper holding the conversions its signature decided.

**What crosses**, in both directions and recursively: `number`, `boolean`,
`string`, an object whose fields are those, and an optional of anything
pointer-shaped. A function may answer `void`. What an addon throws becomes a
throw here, so a `try` around a call takes it and the message is the addon's.

**What is refused, and where.** An addon with no declarations beside it, at the
import. A signature carrying something else, at the import, naming the
parameter and the rule. A Node-API function the runtime declares and has not
built, at the call, naming the function. An addon with no Node-API entry point
at all, at startup, saying that a V8-ABI build is the usual reason.

**Against the two of the four that ship declarations for their binding**, both
unmodified and published:

| whole process: start, load, call | here | node | |
|-|------|------|-|
| `oxc-parser`, `rawTransferSupported()` | 1.2 ms | 11.7 ms | 9.7x |
| `benchmarks/napi/addon.ts`, six calls | 0.30 ms | 11.7 ms | 38x |

Both answer what node answers: `true` for the first, and for the second a
`diff` against `addon.mjs` under `--release`, `--rc-check` and `--sanitize`.
`swc`'s `getTargetTriple()` answers `x86_64-unknown-linux-gnu` on both sides
too.

`rolldown` ships no `.d.ts` for its binding package, and `rspack`'s is 3,454
lines that reach four things outside this compiler's type system. Neither is a
Node-API gap; see the last section.

---

## What the research settled

The section above is what the compiler does. This is what was measured before
it did, in C, against every addon on this machine, which is where the two
decisions came from.

**Link the addon. Do not open it.** A `.node` file is an ELF shared object, so
the linker can take it the way it takes any other, and `napi_register_module_v1`
becomes a symbol resolved before `main`. That removes a `dlopen` and every
`dlsym` behind it, and it is what makes the rest of this cheap.

**The addon's own `.d.ts` is the signature table.** napi-rs generates it from
the same attributes that generated the addon, so the two cannot disagree about
arity. That is the same shape `node:ffi` already has: `dlopen`'s definitions
object is written at the call and read while compiling, and here the file is
written by the addon's build instead of by the program.

Against a C host with 43 of the 161 functions, which is `benchmarks/napi/run.sh`:

- `oxc-parser`'s `parseSync("test.js", "let x = 1")` answers a 353 byte AST
  **byte-identical to node's**, out of the unmodified published
  `parser.linux-x64-gnu.node`.
- 22 of the 24 distinct addons on this machine register. The 2 that do not are
  V8-ABI builds, and both of their packages also ship a Node-API build that
  does.
- Registration never reached more than **14** Node-API functions, `rspack`
  included. The union across all 22 is **22**.
- `parseSync` plus reading `.program` off the result took **18** in total.

And it is faster than node at both ends:

| what | here | node | |
|------|------|------|-|
| `parseSync` + `.program`, 9 byte source | 764 ns | 1040 ns | 1.36x |
| `parseSync` + `.program`, 4000 byte source | 20.0 us | 19.6 us | parity |
| `rawTransferSupported()`, no arguments | 3.7 ns | 8.0 ns | 2.2x |
| `add(i, 3)` round trip through `hello.node` | 11.4 ns | 13.4 ns | 1.18x |
| whole process: start, load, one parse | 989 us | 12.2 ms | 12.4x |

That last row is the one worth having. It is `hyperfine -N` over 3676 runs
against 248, and it is what a program built around `oxlint` or `swc` or
`rolldown` would get for nothing.

Above it sits the ceiling, and that is the honest half. A Node-API call
cannot become one instruction the way a `node:ffi` call did, because the addon
was compiled to ask questions: `add` alone makes four calls back into the host
before it answers. `node:ffi` reads a signature while compiling and emits the
`call` the C would have written; here the signature is compiled into somebody
else's object file and the questions are already there. What the boundary can
be made is cheap, not absent.

---

## What was measured, and how to measure it again

```
./benchmarks/napi/run.sh --census
```

- node 26.8.1 exports **161** `napi_*` and `node_api_*` symbols, and the two
  headers declare exactly 161. The counts agree, which is worth knowing before
  trusting either.
- **230** paths named `*.node` under `$HOME`. **21** of them are not binaries
  at all: session debris and test fixtures that took the extension. Do not
  quote 230.
- **169** are x86-64 ELF, which is the only set this machine could load. The
  rest are Windows, macOS and ARM builds of the same packages wearing different
  platform names.
- Those 169 are **24 distinct addons** once a package's platform copies are
  folded together.

Inside those 169 is the finding, and it is not the one the brief expected:

- **84** import `napi_*` symbols, which `nm -uD` sees.
- **85** import none and resolve the whole table with `dlsym` at load instead.
- **8** reference V8 directly and can never be loaded by anything but node.
  They are the `abi137` and `abi115` builds of `cbor-extract` and
  `msgpackr-extract`, and both packages ship a `node.napi.*` build beside them.

So there is no population of V8 addons here to write off. There are 8 files, in
2 packages, both of which also ship the Node-API build that works.

**The 85 are why `nm -uD` is not the census tool.** napi-rs's `dyn-symbols`
feature, which every recent `@napi-rs/*`, `oxc`, `oxlint`, `oxfmt`, `rolldown`
and `unocss` build here uses, stores the function table as a run of names in
`.rodata` and fills it with `dlsym` against `Library::this()`, which is
`dlopen(NULL)`. `napi-sys-3.3.0/src/lib.rs` is where that macro lives. An addon
built that way looks like a V8 addon to a symbol table and is nothing of the
kind.

**106 is a count of import tables, not of what runs.** It is the union of the
imported symbols over the 84, and it is the number the brief carried. Every
addon that registered here reached at most 14, and the ones with the widest
import tables reached fewest: `swc` imports 45 and calls 6, `lightningcss`
imports 55 and calls 7. An import table is what a build system linked, not what
a program does.

---

## The decision the whole thing rests on

### The addon is a shared object, so the linker can have it

```
clang -O2 -o host host.o mini.o parser.linux-x64-gnu.node \
  -Wl,-rpath,'$ORIGIN' -Wl,--export-dynamic-symbol=napi_'*'
```

`readelf -d` then shows the addon as a `NEEDED` entry beside libc, and
`napi_register_module_v1` is a call the linker resolved. Opening the same file
at run time costs 231 to 339 microseconds for the `dlopen` alone, before any
registration, which is a quarter of the entire 989 microsecond run above.

This is the same decision `src/wasm/` made and for the same reason: the bytes
are on disk when `tsllvm build` runs. What differs is how much of the addon
that buys. A wasm module's type section says what every export is, so nothing
of the module survives to run time. A `.node` file says only that it has a
registration function, and everything the program will name is built by running
it. An addon's code is opaque and stays opaque; what is bought is the link and the
entry, not the exports.

### The `.d.ts` is what a `dlopen` definitions object is

```ts
export declare namespace lzma {
  export function compressSync(input: string | Uint8Array): Buffer
  export function decompress(input: Uint8Array, signal?: AbortSignal | null): Promise<Buffer>
}
export declare class Lzma2Compressor {
  constructor(options?: Lzma2CompressorOptions | undefined | null)
  update(chunk: string | Uint8Array): Buffer
  finish(): Promise<Buffer>
}
```

That is `@napi-rs/lzma`'s own `index.d.ts`, generated by napi-rs from the
`#[napi]` attributes that generated the addon. It is not a hand-written
approximation and it cannot drift, which is exactly the argument
`src/api/mod.rs` opens with about a member and its lowering being one line.

This compiler already resolves `.d.ts` files: `src/loader.rs` has them in its
extension list and reads a type package's declaration entry, which is how
Hono's published types work here. So the typing question below is answered by
machinery that exists.

### Two registration protocols, not one

`napi_register_module_v1` is the modern entry and is what napi-rs emits. The
older `NAPI_MODULE(...)` macro emits a constructor that calls
`napi_module_register(&mod)` before `main`, handing the host a struct with the
entry inside it. `bufferutil` and `@parcel/watcher` are that shape, and both
work once `napi_module_register` exists to catch what arrives. It is one
function and it is not optional.

### The export list is 8 KB, and it is measured

A `dyn-symbols` addon calls `dlsym` against the running image, so the host has
to publish the names. Three ways, measured on the same host:

| link flag | binary | exported | works |
|-----------|--------|----------|-------|
| none | 64,368 | 0 | no |
| `-rdynamic` | 76,656 | 179 | yes |
| `--export-dynamic-symbol=napi_*` | 72,560 | 171 | yes |
| `--version-script` alone | 64,368 | 0 | no |

`-rdynamic` costs 12 KB and publishes every other symbol in the program with
it. `--export-dynamic-symbol` with a glob costs 8 KB and publishes 161 names
that were going to be a public ABI anyway. A version script does not force
anything into `.dynsym` for an executable and is not an alternative.

Without the list, napi-rs's own loader falls back to a stub per symbol that
prints `Node-API symbol napi_create_function has not been loaded` and answers
`napi_invalid_arg`. That is a run-time refusal naming itself, which this
project would have had to build and gets for free from the addon.

---

## The value model: a `napi_value` is not the `unknown` box

The brief's central question was whether the described box behind `Ty::Unknown`
can carry a napi handle. **No, and it does not have to.**

It cannot, for two reasons that are each fatal on their own.

`Ty::Unknown` here is not TypeScript's top type. `src/ty.rs` says so: it is the
closed set of six shapes a value from outside the program can have, which is
what `typeof`, `Array.isArray` and `=== null` can answer between them. A
`napi_value` is any JavaScript value at all, including a function, an external
pointer, a symbol, a class instance with a native object wrapped inside it, and
a threadsafe function. Widening that set is not adding a member; it is the
dynamic tier behind every value that `Ty::Unknown`'s comment exists to refuse.

And the record shape underneath is the wrong shape. `TSI_UNK_REC` is a `Dict`,
which is a `Map<string, T>` at run time. An addon builds its exports with
`napi_set_named_property`, so a dictionary is what registration wants. But
everything a program then reads off the result is a `Shape`, whose fields are
at fixed offsets with no runtime name table at all: there is no `object.c` in
`runtime/`, because `Object.keys` over a layout is a constant array the emitter
wrote. Routing an addon's answers through `unknown` would make every field read
a string lookup, in a compiler whose whole argument is that it does not do
that.

**What it should be instead** is one row in `ty::BUILTINS`: an opaque counted
handle, with its `dup`/`drop` pair and its element operations, exactly as
`Ty::Hash` and `Ty::CryptoKey` are. The `.d.ts` then says which tsllvm type
each handle converts to at each crossing, and the conversion is emitted where
the crossing is written. `parseSync(filename: string, source: string)` wraps
two `TsString`s and unwraps one result; nothing in that path is `unknown`, and
nothing asks a value what it is.

`unknown` is still the right answer for the one case where the `.d.ts` itself
says `any` or `unknown`. That is a member of the surface, not the surface.

**A handle scope is a bump arena, and that is where this gets cheap.** bun
spends `napi_handle_scope.h` on a GC-visited vector of write barriers, because
JSC has a tracing collector and a handle has to keep its value reachable
against it. There is no collector here. A scope is a mark into an arena, a
handle is a pointer past it, opening one is reading a counter and closing one
is storing it back, and the counted values in the run are released on the way.
`benchmarks/napi/mini.c` does exactly that in 447 lines, which is why 43
functions got as far as they did against 10,687 lines in bun.

---

## The typing question: read the sibling `.d.ts`

Three candidates were on the table. They are not equal.

**Read the `.d.ts`.** Every napi-rs package ships one, generated from the same
source as the addon. It gives the compiler a shape for the module, a signature
for every export, a class per `#[napi]` type and an interface per options bag.
It is what makes the call site monomorphic and the boundary conversions
compile-time. Take it.

**Give the import `unknown` and make the program narrow it.** This fails on the
first line of the value-model section: `unknown`'s six shapes cannot hold a
class instance or a function, so the narrowing a program would have to write
does not exist. It would also make every field a dictionary lookup.

**Refuse the import by name.** This is the honest answer if the staged plan
below is not taken, and it is what the compiler does today. It is not an
answer once the `.d.ts` is there to read.

What stays refused either way is an addon with no `.d.ts` beside it. That
is a compile error naming the file, in the same voice as a signature `node:ffi`
cannot read: the alternative is discovering the surface at run time, which is
the thing this compiler exists not to do.

---

## What the spike established

`benchmarks/napi/` is the whole of it. `mini.c` is 447 lines implementing 43
functions, `stubs.py` generates the other 118 from the headers as counting
stubs, and `host.c` links one addon and calls one export.

```
./benchmarks/napi/run.sh                                    # add(2, 3) -> 5
./benchmarks/napi/run.sh path/to/x.node                     # register and dump
./benchmarks/napi/run.sh path/to/x.node parseSync a.js 'let x = 1'
./benchmarks/napi/run.sh --bench path/to/oxc.node 'let x = 1'
NAPI_TRACE=1 ./benchmarks/napi/run.sh path/to/x.node fn     # the call sequence
```

Three things came out of it that no amount of reading would have.

**A stub has to answer `napi_ok`, not a failure.** A stub that returns
`napi_generic_failure` stops the addon at the first one and says nothing about
the rest. Answering `napi_ok` with the caller's result untouched lets a
registration run to the end and name everything it wanted, which is the whole
measurement. It also means the crash comes later and somewhere else, which is
what `NAPI_TRACE` is for.

**The gap between one addon and the next is found by tracing, not by reading.**
`parseSync` failed after registration succeeded, and the trace named the two
missing functions in one line each: `napi_new_instance` and `napi_wrap`. Adding
them took ten minutes. The loop of trace, implement, re-trace is the method,
and it converges fast because the addons are all asking for the same things.

**A property table cannot live in the value union.** In JavaScript a function
is an object, and `napi_define_class` puts the prototype's methods on the class
value. Sharing the storage with the callback pointer overwrote the constructor
with its own first method, and the fault landed inside the addon with nothing
naming it. Every value carries properties or none do.

`benchmarks/napi/hello.c` is the smallest real addon there is: five
napi symbols, built by plain clang with no node-gyp, and `node -e` answers 5
for it too.

---

## The corpus, addon by addon

Every distinct addon on this machine, linked at build time against the 43
function host. `table` is what its import table names, `used` what registration
actually reached, and `needs` the features beyond plain values and properties.
Everything marked `dlsym` is napi-rs, and so are `lightningcss`, `rollup`,
`rspack`, `swc` and `@tailwindcss/oxide`.

| addon | link | table | used | needs |
|-------|------|-------|------|-------|
| rolldown | dlsym | dlsym | 14 | class, ref, tsfn |
| rspack | linked | 81 | 14 | class, ref, symbol, tsfn |
| @napi-rs/tar | dlsym | dlsym | 13 | class, ref, tsfn |
| rollup | linked | 44 | 11 | class, ref, tsfn |
| @napi-rs/lzma | dlsym | dlsym | 10 | class, ref, tsfn |
| oxc-parser | dlsym | dlsym | 10 | class, ref, tsfn |
| oxfmt | dlsym | dlsym | 10 | tsfn |
| oxlint | dlsym | dlsym | 10 | tsfn |
| @napi-rs/wasm-tools | dlsym | dlsym | 9 | class, ref, tsfn |
| @tailwindcss/oxide | linked | 38 | 9 | class, ref, tsfn |
| barq-compiler | dlsym | dlsym | 8 | tsfn |
| @parcel/watcher | linked | 49 | 7 | finalizer, old entry |
| lightningcss | linked | 55 | 7 | tsfn |
| swc | linked | 45 | 6 | class, ref |
| bufferutil | linked | 6 | 4 | old entry |
| cbor-extract (napi) | linked | 10 | 4 | |
| msgpackr-extract (napi) | linked | 10 | 4 | |
| yuku-codegen | linked | 23 | 4 | |
| yuku-parser | linked | 15 | 4 | |
| @mitata/counters | linked | 6 | 3 | |
| classic-level | linked | 38 | 3 | |
| zigpty | linked | 21 | 3 | |
| cbor-extract (abi137) | linked | 8 | V8 | never |
| msgpackr-extract (abi115) | linked | 8 | V8 | never |

Between them the 22 that register reach 22 distinct functions, and the shape of
that distribution is the point: `napi_create_object`, `napi_create_function` and
`napi_set_named_property` are all 22 of 22, `napi_create_string_utf8` and
`napi_define_properties` are 13, and the tail is one addon each.

**`napi_create_threadsafe_function` is 12 of 22 and is the one hard thing.** It
is 12 because napi-rs calls it during registration for any module with an async
export, whether or not the program ever uses one. Registration is satisfied by
handing back a handle; a call through one is a queue onto somebody else's event
loop, and that is the item this document cannot cost from the spike.

**`napi_get_uv_event_loop` is 0 of 22.** Nothing here wants libuv's loop
handle, which removes the worst of the three hard problems before it starts.

---

## The stages, and where they stand

Each stage says which addons it buys, by name, because that is the only useful
form of the question.

### Stage 1, built: register, and call an export whose values cross

70 of the 161 functions are written and the other 91 refuse by name. On the
compiler's side: `Dep::Napi` in the loader carrying the declaration file,
`Infer::declare_napi` pointing each export's symbol at a wrapper,
`Emitter::napi_module` writing them, and `napi_link` in `main.rs` putting the
`.node` file on the command line.

A handle is a cell in an arena and a scope is a mark into it, which is the
whole of what an engine's handle scope is for once there is no collector to
hold a value against. `benchmarks/napi/mini.c` guessed 419 lines for this and
`runtime/napi.c` is 1,180, the difference being counting: a handle owns a
reference, a scope releases a run of them, and a throw closes the scope before
it unwinds.

This buys `bufferutil`, `@mitata/counters`, `zigpty`, `cbor-extract`,
`msgpackr-extract`, `yuku-parser` and `yuku-codegen`, and every export of any
addon whose signature carries. `oxc-parser`'s `rawTransferSupported` and
`swc`'s `getTargetTriple` are the two published ones proved end to end.

**An object crosses field by field**, recursively and in the layout's own
order, which is what an options bag and a plain result are. An optional
crosses when what it wraps is pointer-shaped, `undefined` being the null
pointer here and `null` a singleton. An optional `number` is a spare NaN
instead, which is a second encoding and is refused.

### Stage 2, not built: classes, references and wrapping

`napi_define_class`, `napi_new_instance`, `napi_wrap`, `napi_unwrap`,
`napi_create_reference` and `napi_get_reference_value` all exist in
`runtime/napi.c` already, because a registration reaches them. What is not
built is the compiler's half: a `.d.ts` `class` becomes a `Ty::Class` with
fields at offsets, and an addon's instance is a handle whose members are
`ts_napi_get`. That wants a type of its own, which is a row in `ty::BUILTINS`
and an arm in each of the five exhaustive matches `CLAUDE.md` lists.

This is what `oxc-parser.parseSync`, `swc.transformSync`, `rolldown` and
`rspack` all need next. The C harness walked it end to end for `oxc-parser`,
so the shape is known and the cost is the type rather than the runtime.

An accessor is the performance item here, and it is not avoidable. An addon's
result carries getters, so `result.program` is a call and cannot be a GEP. What
the `.d.ts` buys is knowing that while compiling, so the call is direct and
monomorphic rather than a lookup.

### Stage 3, not built: the asynchronous half

`napi_create_async_work` and its four siblings, `napi_call_threadsafe_function`
and the rest of that family, `napi_create_promise` and the deferred pair. This
is where a `Promise<Buffer>` in a `.d.ts` becomes a promise this scheduler
drives, and it is the stage whose cost nothing here has bounded: a threadsafe
function is a queue onto an event loop from another thread, and this project's
loop is not node's.

Creating one is built, because 12 of the 22 registrations ask for one whether
or not the program ever uses it: napi-rs makes one for any module with an async
export. A call through it is where it stops, by name.

It is also the stage nothing on this machine needs in order to be useful. Every
addon in the table has a synchronous export, and the four in the title,
`swc.transformSync`, `oxc-parser.parseSync`, `oxlint`, `rolldown`, are reached
by stages 1 and 2.

### What each stage refuses

A function the host does not implement is not a silent wrong answer, and this
is the contract rather than a nicety. The whole surface exists:
`runtime/napi_todo.c` is the 91 declared and not built, generated from the
headers by `benchmarks/napi/gen-todo.py`, each one throwing with its own name
in the message. That is what `Lower::Refused` does in the API table and what
`Refusal` does for a wasm proposal.

They are not padding. A linked addon does not load at all unless every symbol
it imports is defined, and `swc` imports 45 while calling 6. Answering
`napi_ok` with the caller's result untouched would be the alternative, and it
faults several calls later with nothing naming the cause.

---

## The recommendation

**The target is napi-rs, and the four that matter are `swc`, `oxc`, `rolldown`
and `rspack`.** That is a scope decision rather than a finding: an addon built
another way is welcome to work and none of it is designed for. All four are
napi-rs, as are 13 of the 24 addons here, and those 13 are every one that
anybody would build a program around.

The other 11 cost almost nothing to carry anyway. One, `@parcel/watcher`, is
node-addon-api and wants the older entry plus `napi_set_property` and
`napi_add_finalizer`. Eight are hand-written C, C++ or zig and reach 3 or 4
functions each: `bufferutil`, `classic-level`, `zigpty`, `@mitata/counters`,
`yuku-parser`, `yuku-codegen` and the Node-API builds of `cbor-extract` and
`msgpackr-extract`. Two are the V8 builds and are out of scope forever.

**Stage 1 is built and stage 2 is what to build next.** Stage 1 came to 1,180
lines of runtime, 730 generated for the refusals, and about 400 across the
loader, the checker and the emitter. That is the size of `node:ffi`, which is
1,119 lines, and it was the right anchor.

Stage 2 is smaller than stage 1 was, because the runtime half of it already
exists: what is left is a type for an addon's class instance, which is a row in
`ty::BUILTINS` and an arm in each of the five exhaustive matches. It buys
`swc.transformSync`, `oxc-parser.parseSync`, `@tailwindcss/oxide`, `rollup` and
every `@napi-rs/*` package whose surface is a class.

What argues for it is not that Node-API is cheap. It is that this compiler is
unusually well placed to host it, and stage 1 bore each of these out:

- The link is a build-time question and this is a build-time compiler. A whole
  process that loads `oxc-parser` and calls one export is 1.2 ms against node's
  11.7.
- A handle scope is a bump arena because there is no tracing collector to hold
  values against. The apparatus bun needs does not exist here, and what
  replaced it is a mark and a walk.
- The `.d.ts` is a generated table and this compiler is built around a table
  that cannot disagree with what it describes.
- `node:ffi` already has the parts that are shared: `ts_ffi_open` and
  `ts_ffi_sym` for the addon that must still be opened, `TsLibrary` for holding
  an image with a count on it, and the thunk pool in `emit.rs::ffi_pool` for
  the reverse direction, where the addon calls a TypeScript closure.

Against it, stated plainly: it is a permanent dependency on an
ABI this project does not control, whose surface is 161 functions and grows,
and whose semantics are V8's object model written down. Every one of the 161 is
a promise to behave the way node behaves. The compatibility contract in
`CLAUDE.md` already says the observable result is node's, so this is that
contract applied to a much larger surface than any single module.

**Do not build stage 3 until something needs it.** It is the only part with an
unbounded cost, nothing here requires it, and the shape of the answer depends
on decisions `NEXT-CONCURRENCY.md` owns.

---

## What is rejected, and why

- **Embedding a JavaScript engine to host the addons.** It answers the question
  by abandoning the project.
- **`node:ffi` as a substitute.** It does a different job: a C function whose
  signature the program wrote out. Node-API is for a published addon nobody is
  going to rewrite. Its machinery is reusable and its purpose is not.
- **Rewriting an addon in TypeScript, per package.** Cheaper than this for one
  package and no answer at all for the general case.
- **V8-ABI addons.** 8 files here, in 2 packages, both of which ship a
  Node-API build beside them. Permanently out of scope and, on this evidence,
  costing nothing.
- **A `napi` shim over wasm.** Different ecosystem, different binaries, does not
  load a single file on this machine.
- **`napi_value` as the `unknown` box.** Two reasons, both in the value model
  section above, and either is enough.

---

## Traps already paid for

- **`nm -uD` is not the census tool.** Half the x86-64 addons here import no
  napi symbol and resolve the table with `dlsym` at load. GNU `nm` also reads
  no Mach-O and no PE at all, so a cross-platform corpus answers zero through
  it and looks like a population of V8 addons. `census.sh` uses `llvm-nm` and
  `llvm-readobj` for those two.
- **An import table is not a call graph.** `swc` imports 45 and calls 6.
  Counting what a build system linked and calling it a cost is wrong in the
  expensive direction.
- **A `.node` file can carry a SONAME.** `bufferutil.node`, `watcher.node` and
  `classic_level.node` all do, so `DT_NEEDED` records the SONAME rather than
  the path the linker was given, and the copy has to carry that name or the
  loader will not find it. The error blames a missing library and says nothing
  about the rename.
- **A napi callback may answer a null handle.** napi-rs does it for every `()`
  method. Treating null as anything but `undefined` faults inside the addon.
- **A stub that fails stops the measurement, and a stub that succeeds is a
  fault.** The research harness answers `napi_ok` with the result untouched, so
  a registration runs to the end and names everything it wanted; the runtime
  throws instead, because a handle the addon reads and nobody wrote faults
  several calls later with nothing naming the cause. The two want opposite
  things and both are right.
- **An exception crossing the boundary is the wasm problem again, and the seed
  is not the whole of it.** The wrappers are in `mir::unwinding_bodies`'s seeds,
  and the throw was still uncaught: a wrapper is written by hand and had been
  emitted with `#0`, which is `nounwind`, so LLVM deleted the unwind edge of the
  `try` around it. Both halves are needed, the seed for the callers and the
  attribute for the wrapper itself.
- **A throw has to close the scope before it unwinds.** A wrapper's own
  `ts_napi_scope_close` is on the path a throw no longer takes, so every helper
  that can throw is handed the mark and closes to it first. Without that a
  caught exception leaked the run of handles the call had taken.
- **The addon goes before the runtime archive.** An archive is scanned once and
  a member taken only for a symbol already undefined. With the addon after it
  nothing had yet asked for `napi_*`, the whole surface was left out, and `swc`
  failed to link against a runtime that defines every symbol it imports.
- **`--as-needed` drops the addon.** Nothing in the program has an undefined
  symbol the addon satisfies: the entry is read through a handle rather than by
  reference. Without `--no-as-needed` around it the `NEEDED` entry is not
  written and the registration finds nothing.
- **Two addons both export `napi_register_module_v1`.** A direct reference binds
  to whichever the loader saw first, so a program naming two would register one
  of them twice. `dlopen(path, RTLD_NOLOAD)` answers a handle to an image
  already mapped, which costs no load and tells them apart.
- **`ts_str_flatten` gives bytes and a length, not a C string.** A slice ends
  where the slice does. Reading the addon's thrown message with `%s` walked off
  the end into freed memory; `--rc-check` printed its poison, and a release
  build would have printed whatever was next.
- **A `napi_value` carries properties whatever it is.** A function is an object
  in JavaScript and `napi_define_class` puts the prototype's members on the
  class value. Sharing that storage with the callback pointer overwrote the
  constructor with its own first method, and the fault landed inside the addon.
- **The two ends of the curve are different questions.** On a 9 byte parse the
  boundary is what separates 764 ns from node's 1040; on a 4000 byte parse the
  same difference is inside the noise around 20 microseconds. A benchmark that
  reports only one of those is reporting a choice.

---

## What actually blocks the remaining two, and it is not Node-API

`rspack` ships a 3,454 line generated `.d.ts` and a program that imports one
export of it gets four errors from the other 3,450: `any`, a computed property
name, `Record<string, unknown>` on one side of an `&`, and a `String` this
compiler has never heard of. `@oxc-project/types`, which `oxc-parser`'s
declarations import for the AST, is 700 lines in the same shape.

Three gaps on that road were closed getting `oxc-parser` and `swc` to load, and
each is general rather than a Node-API concession:

- **An intersection distributes over a union.** `{ a } & (B | C)` is
  `({ a } & B) | ({ a } & C)`, which is TypeScript's own rule.
  `FormalParameter` is `{ decorators? }` joined to a union of four patterns,
  and the union was refused for not being a layout, which is true of the union
  and false of every member of it.
- **A name on both sides of an `&` takes the narrower type.**
  `decorators?: []` against `decorators?: Array<Decorator>` is the empty tuple.
- **`import("pkg").T` resolves.** A generated declaration names a type from
  another package that way rather than importing it at the top, and it was
  outside the supported subset.

**The one that is left is the shape of the problem, not another arm.** A
declaration file is checked whole, and a program that imports one name from it
pays for every declaration in it. Making that lazy is what would let a large
published `.d.ts` be useful without the whole of its type graph being
supported, and it is a change to when the checker resolves rather than to what
it can resolve. It is worth measuring before it is designed: nothing here has
established what fraction of a real package's declarations a program reaches.

`rolldown` is a different miss and a smaller one: its binding package ships no
`.d.ts` at all, so there is nothing to read. Its wrapper package has one, and
finding a declaration file across a package boundary is a resolution question
this does not answer yet. Today the rule is `<stem>.d.ts` or `index.d.ts`
beside the addon, and anything else is refused naming both paths it tried.

---

## How to know it worked

- `./benchmarks/napi/verify.sh` is the gate: `addon.ts` against node's own
  answer under `--release`, `--rc-check` and `--sanitize`, plus the two
  refusals. It builds the addon with plain clang and needs node's headers.
- `./benchmarks/napi/run.sh` prints 5, which is the C harness rather than the
  compiler.
- `./benchmarks/napi/run.sh <addon>` registers every addon in the table above
  and dumps an export tree that matches the package's own `.d.ts`.
- `--census` reproduces 230, 169, 84, 85 and 8.

`just abi` holds the helper table against `runtime/napi.c`; the 91 refusals and
the `napi_*` surface are outside it by name, and the addon is what holds those
instead. `just rc` and `just sanitize` are the ones that matter here, and both
have already caught something: a handle owns a count, a scope releases a run of
them, and neither is a question `cargo build` has an opinion about.

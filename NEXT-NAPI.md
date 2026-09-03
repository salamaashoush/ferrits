# Node-API: what a published addon costs here, measured

This was a research brief. It is now the record: what a `.node` file on this
machine actually asks a host for, what linking one into a compiled program
costs, and what is left between that and a member of the API table.

Nothing is built. `benchmarks/napi/` is the harness the numbers came from, and
it runs against the real addons, not against a model of them.

`README.md` has the pipeline and `ROADMAP.md` what is done. Read `NEXT-WASM.md`
beside this: hosting somebody else's compiled code is the same problem twice,
and the answers there are not the answers here.

---

## The answer, before the reasoning

**Link the addon. Do not open it.** A `.node` file is an ELF shared object, so
the linker can take it the way it takes any other, and `napi_register_module_v1`
becomes a symbol resolved before `main`. That removes a `dlopen` and every
`dlsym` behind it, and it is what makes the rest of this cheap.

**The addon's own `.d.ts` is the signature table.** napi-rs generates it from
the same attributes that generated the addon, so the two cannot disagree about
arity. That is the same shape `node:ffi` already has: `dlopen`'s definitions
object is written at the call and read while compiling, and here the file is
written by the addon's build instead of by the program.

Against a host with 43 of the 161 functions:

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

## The staged plan

Each stage says which addons it buys, by name, because that is the only useful
form of the question.

### Stage 1: register, and call an export whose arguments are values

Roughly 25 functions: the 22 registration reached, plus `napi_get_cb_info`,
`napi_get_value_double`, `napi_get_value_string_utf8`. Plus the compiler side:
a `Dep::Node(u32)` in the loader beside `Dep::Wasm(u32)`, a `Ty::Napi` row in
`ty::BUILTINS`, the `.d.ts` read as the module's type, and a lowering that
builds a scope, converts by the signature, calls, and converts back.

This buys `bufferutil`, `@mitata/counters`, `zigpty`, `cbor-extract`,
`msgpackr-extract`, `yuku-parser` and `yuku-codegen` outright, and the
synchronous half of `oxfmt`, `oxlint` and `lightningcss`.

The runtime half is `benchmarks/napi/mini.c` rewritten against this project's
own values, and that rewrite is most of the stage: a handle is a counted
pointer here rather than a `Val` in an arena, and every conversion is a `dup`
or a `drop` that `just rc` will have an opinion about. Call it the size of `runtime/ffi.c` and
`src/build/lower/ffi.rs` together, which is about 750 lines, plus the loader
and type-system work.

### Stage 2: classes, references and wrapping

Six more: `napi_define_class`, `napi_new_instance`, `napi_wrap`, `napi_unwrap`,
`napi_create_reference`, `napi_get_reference_value`. This is what `swc`,
`oxc-parser`, `rolldown`, `rspack`, `@tailwindcss/oxide`, `rollup`,
`@napi-rs/tar`, `@napi-rs/lzma` and `@napi-rs/wasm-tools` all need, and it is
the stage the spike already walked through end to end for `oxc-parser`.

A `napi_ref` is a count, so it is this project's count. The one that is not is
`napi_add_finalizer`: a finalizer is a destructor the addon owes and the host
runs, and running it at the right moment is a reference counting question that
`just rc` and `just sanitize` are the gates for, not `cargo build`.

An accessor is the performance item here, and it is not avoidable. An addon's
result carries getters, so `result.program` is a call and cannot be a GEP. What
the `.d.ts` buys is knowing that while compiling, so the call is direct and
monomorphic rather than a lookup.

### Stage 3: the asynchronous half

`napi_create_async_work` and its four siblings, `napi_call_threadsafe_function`
and the rest of that family, `napi_create_promise` and the deferred pair. This
is where a `Promise<Buffer>` in a `.d.ts` becomes a promise this scheduler
drives, and it is the stage whose cost the spike cannot bound: a threadsafe
function is a queue onto an event loop from another thread, and this project's
loop is not node's.

It is also the stage nothing on this machine needs in order to be useful. Every
addon in the table has a synchronous export, and the four in the title,
`swc.transformSync`, `oxc-parser.parseSync`, `oxlint`, `rolldown`, are reached
by stages 1 and 2.

### What each stage refuses

A function the host does not implement is not a silent wrong answer, and this
is worth stating because it is the contract. For a `dyn-symbols` addon,
napi-rs's own loader prints the name and answers `napi_invalid_arg`. For a
linked addon the symbol has to exist or the link fails, so the host defines it
and it throws by name. Either way a program reaching a gap stops and says which
one, which is what `Lower::Refused` does in the table and what
`Refusal` does for a wasm proposal.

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

**Build stages 1 and 2.** They are about 30 Node-API functions and around 1,500
lines across the runtime, the lowering, the loader and the type. That is the
size of `node:ffi`, which is 1,119 lines and already landed, and it buys `swc`,
`oxc`, `rolldown`, `rspack`, `oxlint`, `oxfmt`, `lightningcss`, `rollup`,
`@tailwindcss/oxide` and every `@napi-rs/*` package on this machine.

What argues for it is not that Node-API is cheap. It is that this compiler is
unusually well placed to host it:

- The link is a build-time question and this is a build-time compiler. A quarter
  of the run that node spends on `dlopen` is not spent.
- A handle scope is a bump arena because there is no tracing collector to hold
  values against. The apparatus bun needs does not exist here.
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
- **A stub that fails stops the measurement.** Answer `napi_ok` and leave the
  result untouched, or a registration says nothing about anything past its
  first gap.
- **A `napi_value` must be able to hold properties whatever it is.** A function
  is an object in JavaScript and a class value carries its statics on itself.
- **An exception crossing the boundary is the wasm problem again.** Node-API's
  protocol is a pending exception checked after each call and this compiler's is
  `_Unwind_RaiseException`. A wrapper that can throw has to be seeded into
  `mir::unwinding_bodies` the way `emit.rs` seeds `wasm_unwinding`, or the
  caller keeps `nounwind` and LLVM deletes the landing pad along with the
  releases on it. This has not been built and the seeding is not optional.
- **The two ends of the curve are different questions.** On a 9 byte parse the
  boundary is what separates 764 ns from node's 1040; on a 4000 byte parse the
  same difference is inside the noise around 20 microseconds. A benchmark that
  reports only one of those is reporting a choice.

---

## How to know it worked

- `./benchmarks/napi/run.sh` prints 5.
- `./benchmarks/napi/run.sh <addon>` registers every addon in the table above
  and dumps an export tree that matches the package's own `.d.ts`.
- `./benchmarks/napi/run.sh <oxc> parseSync a.js 'let x = 1'` and the same
  parse under node differ in no byte.
- `--census` reproduces 230, 169, 84, 85 and 8.

If any of this is built, `just abi`, `just test`, `just rc`, `just sanitize`
and `just ready` apply as they do to anything else, and the reference counting
gates are the ones that matter: a `napi_ref` with a finalizer is a lifetime
question, and `cargo build` has no opinion about it.

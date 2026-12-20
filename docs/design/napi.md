# Node-API addons linked while compiling

A `.node` file is a shared object that node would `dlopen` and ask to register
itself. Here it is handed to the linker with the rest of the program, so the
dynamic loader maps it before `main` and `napi_register_module_v1` is a symbol
already resolved when registration runs. The declaration file napi-rs generated
beside the addon is the signature table: every export is compiled against it,
every conversion across the boundary is decided while compiling, and nothing at
run time asks a value what it is. `runtime/napi.c` is this side of the ABI,
`runtime/napi_async.c` the half that needs the event loop, and
`runtime/napi_todo.c` the 49 functions declared and not built, each refusing by
its own name. `crates/ferrits/src/loader.rs` resolves the addon and its
declarations, `declare_napi` in `crates/ferrits/src/infer/decl.rs` points each
export at a wrapper, `napi_module` in `crates/ferrits/src/emit.rs` writes the
wrappers, and `crates/ferrits/src/build/lower/napi.rs` is a member read off an
addon's object. `benchmarks/napi/verify.sh` is the gate, run as `just napi`.

Hosting somebody else's compiled code is the same problem
[WebAssembly](wasm.md) has, and the answers differ: a wasm module's type
section says what every export is, so nothing of the module survives to run
time, while a `.node` file says only that it has a registration function and
everything the program will name is built by running it. What linking buys here
is the link and the entry, not the exports.

## What a program can write

```ts
import { minify, minifySync } from "@rspack/binding";
console.log(minifySync("const x = 1 + 2; console.log(x);", "{}").code);
console.log((await minify("const y = 2 * 3;", "{}")).code);
```

`@rspack/binding` is a napi-rs loader: JavaScript that asks `process.platform`
and opens one of a dozen platform packages. Every one of those questions is
answered before the program runs, so the loader is read for the package it
would have opened rather than compiled, that package's `.node` file is linked
into the program, and the calls are compiled against the declarations napi-rs
generated beside the loader. The second line is rspack's own tokio runtime
answering from a thread this program never made.

What crosses, in both directions and recursively:

| | |
|-|-|
| `number`, `boolean`, `string` | by value |
| an object whose fields carry | field by field, in the layout's order |
| an array whose element carries | a loop the compiler emits |
| a record, `{ [k: string]: T }` | a `Map<string, T>` here and keys there |
| `Buffer`, a typed array, `ArrayBuffer` | without a copy, both ways |
| an optional of any of those | all three encodings: a pointer, a box, the spare NaN |
| a union of any of those | the tag it already carries going in, `typeof` coming back |
| a `Date`, a `bigint` | the milliseconds inside one, the words of the other |
| a class the addon declared | opaque and counted, its members its own accessors |
| an `ExternalObject<T>` | a pointer the addon owns, with its finalizer |
| a function of the program's | one `napi_callback` per signature, the closure in `data` |
| an `AbortSignal` | an object carrying the program's own signal, with `onabort` |
| a `Promise<T>` of any of those | settled on this loop, converted where it settles |

A function may answer `void`. A class carries its constructor, its accessors
and its methods. What an addon throws becomes a throw here, so a `try` around a
call takes it and the message is the addon's; what it rejects becomes a
rejection, and an `await` inside a `try` takes that.

Four published addons, unmodified, as whole programs (`benchmarks/napi/swc.ts`,
`oxc.ts` and `rspack.ts` beside their `.mjs` twins, measured on this machine):

| | here | node | |
|-|------|------|-|
| `swc.transformSync`, whole process | 1.0 ms | 12.9 ms | 12.6x |
| `swc.transform`, whole process, asynchronous | 1.2 ms | 13.0 ms | 11x |
| `rspack.minifySync`, whole process | 2.4 ms | 15.5 ms | 6.5x |
| `rspack.minify`, whole process, asynchronous | 8.6 ms | 15.1 ms | 1.75x |
| `oxc.parseSync`, whole process | 1.2 ms | 11.7 ms | 9.7x |
| a two-argument call, steady state | 11.1 ns | 17.8 ns | 1.6x |
| a getter on an addon's object | 12.5 ns | 36.7 ns | 2.9x |

bun runs the `swc` program in 7.2 ms, between the two.

The rspack row is the honest one and it is not this boundary's cost. rspack's
asynchronous export starts its own tokio runtime, which is six milliseconds of
thread creation the addon does; node pays it too and it disappears under twelve
milliseconds of engine startup, while here it is the whole program. What the
boundary adds to it is the two promises and one turn of the loop.

## The addon is a shared object, so the linker takes it

```
clang -O2 -o host host.o mini.o parser.linux-x64-gnu.node \
  -Wl,-rpath,'$ORIGIN' -Wl,--export-dynamic-symbol=napi_'*'
```

`readelf -d` then shows the addon as a `NEEDED` entry beside libc, and
`napi_register_module_v1` is a call the linker resolved. Opening the same file
at run time costs 231 to 339 microseconds for the `dlopen` alone, before any
registration, which is a quarter of the 989 microsecond whole-process run
measured in `benchmarks/napi/run.sh`.

`napi_link` in `crates/ferrits/src/driver.rs` is the link line a program with an
addon gets, and each of its parts is load-bearing.

The addon is written before the runtime archive. An archive is scanned once and
a member taken only for a symbol already undefined; with the addon after it
nothing had yet asked for `napi_*`, the whole surface was left out, and `swc`
failed to link against a runtime that defines every symbol it imports.

`--no-as-needed` is around it, because nothing in the program has an undefined
symbol the addon satisfies: the entry is read through a handle rather than by
reference, and under `--as-needed` the `NEEDED` entry is not written and the
registration finds nothing.

A runpath names the directory the package put the addon in. A `.node` file can
carry a `SONAME`, and `bufferutil.node`, `watcher.node` and
`classic_level.node` all do, so `NEEDED` records that name rather than the path
the linker was given; a copy of the addon has to keep the name or the loader
will not find it, and the error blames a missing library without mentioning the
rename.

The export list is measured. An addon built with napi-rs's `dyn-symbols`
feature resolves the whole Node-API table with `dlsym` against the running
image, so the host has to publish the names. Three ways, on the same host:

| link flag | binary | exported | works |
|-----------|--------|----------|-------|
| none | 64,368 | 0 | no |
| `-rdynamic` | 76,656 | 179 | yes |
| `--export-dynamic-symbol=napi_*` | 72,560 | 171 | yes |
| `--version-script` alone | 64,368 | 0 | no |

`-rdynamic` costs 12 KB and publishes every other symbol in the program with
it. `--export-dynamic-symbol` with the two prefixes, `napi_*` and
`node_api_*`, costs 8 KB and publishes names that were going to be a public
ABI anyway. A version script does not force anything into `.dynsym` for an
executable and is not an alternative. Without the list, napi-rs's own loader
falls back to a stub per symbol that prints `Node-API symbol
napi_create_function has not been loaded` and answers `napi_invalid_arg`.

`--undefined=napi_create_threadsafe_function` anchors `runtime/napi_async.c`
into every program with an addon. A `dyn-symbols` addon has no undefined
`napi_*` at all, so a unit nothing else named would be a name that answers "has
not been loaded" the first time the addon asks. Registration reaches
`napi_create_threadsafe_function` in 12 of the 22 addons in the corpus
below.
It costs 8 KB and no loop. What starts the loop is `ts_run_loop`, and whether
that is called is `drains_loop`'s question rather than the linker's.

Two addons both export `napi_register_module_v1`. A direct reference binds to
whichever the loader saw first, so a program naming two would register one of
them twice. `ts_napi_register` in `runtime/napi.c` therefore opens the addon's
own path with `dlopen(path, RTLD_NOLOAD)`, which answers a handle to an image
already mapped, costs no load, and tells the two apart by which image the
symbol is found in.

## The declaration file is the signature table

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
`#[napi]` attributes that generated the addon. It cannot drift from the binary,
which is the argument `crates/ferrits/src/api/mod.rs` opens with about a member
and its lowering being one line, and it is the same shape `node:ffi` has:
[`dlopen`'s definitions object](ffi.md) is written at the call and read while
compiling, and here the file is written by the addon's build instead of by the
program. The compiler already resolves `.d.ts` files for
[published type packages](modules.md), so an addon's declarations are an
ordinary unit whose types resolve the way any other declaration file's do;
nothing about it is special except that the code behind it exists and is this
addon's.

Three other answers to the typing question were on the table and are not
equal. Giving the import `unknown` and making the program narrow it fails on
the value model below: `unknown`'s six shapes cannot hold a class instance or a
function, so the narrowing a program would have to write does not exist, and it
would make every field a dictionary lookup. Refusing the import by name is what
the compiler does where there is no declaration file to read. Reading the file
is the answer wherever there is one.

**Finding the file.** A `.node` named by its path looks for `x.d.ts` beside
`x.node`, which is what a hand-written addon looks like, then `index.d.ts` in
the same directory, which is what a generated one does. Neither exists for a
platform package: napi-rs publishes the binary alone in
`@swc/core-linux-x64-gnu` and generates the declarations into the family
package beside the loader, so the loader takes the platform suffix off the
package's own name and asks the family, which is how
`@swc/core-linux-x64-gnu/swc.linux-x64-gnu.node` compiles against
`@swc/core/binding.d.ts`. A napi-rs loader imported by its package name goes the
other way round: `napi.packageName` (or the package's own name) and
`napi.binaryName` from its `package.json` give the family and the local build a
checkout has beside the loader, and the platform package for this target is
resolved in the loader's place. Every platform package's `main` is its `.node`
file, so resolving the name is the whole of finding the addon.

The target suffix is node's `platform` and `arch` plus the C library on Linux,
which is the one place two builds of the same architecture are not
interchangeable; `ldd --version` is what napi-rs's own loader asks, and a musl
host answers "musl libc". It is the host's suffix rather than a `--target`'s,
which is what leaves cross-compiling a program that links an addon open.

**The marker is required.** Every file napi-rs generates carries
`auto-generated by NAPI-RS` in its first lines, and two decisions rest on it:
that a `.js` is a loader to be read rather than code to be compiled, and that a
`.d.ts` describes the addon rather than a library over it. `@swc/core` is why
the second matters. Its `index.d.ts` is the library's surface and its
`binding.d.ts` is the addon's, and pairing the addon with the first would give
a program a signature its implementation does not have. `@rspack/binding` ships
a hand-written `binding.d.ts` that re-exports the generated
`napi-binding.d.ts`, so every candidate beside the loader is checked for the
marker and the generated one is taken.

**What the declarations become.** `declare_napi` runs as soon as a declaration
file's own exports are collected, before the import that names them is bound.
For each exported function it rewrites every class the addon's own file
declared into `Ty::Addon`, an object on the other side of the boundary rather
than a layout here. That is `addon_ty`, which walks an optional, an array, a
record and a promise. It then asks `napi_unbuildable` whether the signature is
one the boundary can carry, and points the export at
`@ts.napi.<addon>.<name>`, the wrapper the emitter writes. A signature it
cannot carry is not an approximation: the export keeps the body it does not
have, and the import gets a sentence naming the parameter and the rule.

Every `number` an addon answers is a double, and the representation fixpoint
cannot see a wrapper because it walks bodies. So `napi_demote` decides from the
signature what a body would have forced: every `number` field of a layout that
crosses, and every `number` element of an array or record that crosses, is held
as `Repr::F64`. Missing one is a wrong answer rather than a slow one, which is
what `repr::demote_elem` says about the same question: `total([1, 2, 3, 4.5])`
answered 10 before it was there.

Two addons cannot share one declaration file, because the wrapper an export
gets has to name one registration; the compiler says so at the file.

## The value model: a `napi_value` is not the `unknown` box

The central question was whether the box behind `Ty::Unknown` can carry a napi
handle. It cannot, for two reasons that are each fatal on their own, and it
does not have to.

`Ty::Unknown` here is not TypeScript's top type. `crates/ferrits/src/ty.rs` says
so: it is the closed set of six shapes a value from outside the program can
have, which is what `typeof`, `Array.isArray` and `=== null` can answer between
them. A `napi_value` is any JavaScript value at all, including a function, an
external pointer, a symbol, a class instance with a native object wrapped inside
it, and a threadsafe function. Widening that set is not adding a member; it is
the dynamic tier behind every value that `Ty::Unknown`'s comment exists to
refuse.

And the record shape underneath is the wrong shape. `TSI_UNK_REC` is a `Dict`,
which is a `Map<string, T>` at run time. An addon builds its exports with
`napi_set_named_property`, so a dictionary is what registration wants. But
everything a program then reads off the result is a `Shape`, whose fields are at
fixed offsets with no runtime name table at all; there is no `object.c` in
`runtime/`, because `Object.keys` over a layout is a constant array the emitter
wrote. Routing an addon's answers through `unknown` would make every field read
a string lookup, in a compiler whose whole argument is that it does not do that.

**What it is instead** is a row in `ty::BUILTINS` per class the addon declares,
`Ty::Addon`: an opaque counted handle with its `dup`/`drop` pair, exactly as
`Ty::Hash` and `Ty::CryptoKey` are. The declaration says which type each handle
converts to at each crossing and the conversion is emitted where the crossing
is written. `parseSync(filename: string, source: string)` wraps two
`TsString`s and unwraps one result; nothing in that path is `unknown`, and
nothing asks a value what it is. `unknown` stays the right answer for the one
case where the declaration itself says `any` or `unknown`, and that is a member
of the surface, refused at the import, not the surface.

**An object is a property list, not a `Dict`.** `TsNapiObj` in `runtime/napi.c`
is deliberately not shared with the rest of the runtime. An addon builds its
exports with string keys at run time and reads them back the same way, while a
program reads a field the compiler placed at an offset; one structure serving
both would make every field access a lookup. What crosses is converted where
the crossing is written and a `TsNapiObj` never reaches a program. The list is
walked with `strcmp`, and two ways of making that walk cheaper, a hash per key
and a first-byte guard before the compare, were both tried on `prop_of` and
both were slower on everything measured: the keys are short property names and
the objects are small, so the compare was never the cost.

Every value carries properties or none do. In JavaScript a function is an
object, and `napi_define_class` puts the prototype's methods on the class
value. Sharing that storage with the callback pointer overwrote the constructor
with its own first method, and the fault landed inside the addon with nothing
naming it. An external is an object too: `napi_create_external` is a pointer
the addon owns with a finalizer, carried by the same object header `napi_wrap`
writes into, and the tag is what tells `typeof` to answer `napi_external`.

**A handle scope is a bump arena.** bun spends `napi_handle_scope.h` on a
GC-visited vector of write barriers, because JSC has a tracing collector and a
handle has to keep its value reachable against it. There is no collector here,
so a scope is a mark into an arena, a handle is a pointer past it, opening one
is reading a counter and closing one is storing it back, releasing the counted
values in the run on the way. The arena is blocks rather than one array,
because a handle is a pointer into it and a `realloc` that moved would
invalidate every one an addon is still holding. The first block is a static and
the rest are in a vector, so a scope under a thousand handles deep is a
constant address and no load at all, and an addon answering a large array no
longer walks a chain from the head for every element. `undefined`, `null`, `true` and
`false` are singletons outside the arena, so `napi_get_undefined` costs one
load and a scope close never reaches them.

A `TsNapiVal` is sixteen bytes rather than twenty-four: an `int16_t` tag, a
bit for whether the payload is this scope's to release, and eight bytes of
payload. Measured both ways, it is a trade rather than a win: a getter is 7 per
cent faster at sixteen and an array 4.6, while a layout crossing field by field
is 7.5 per cent slower, which is the property record either side of a size
class. Two of three and a smaller arena, so sixteen.

Three consequences of the arena are invariants the runtime keeps. A cached
export handle must not be a cell in it: a wrapper's own scope closes at the end
of the call and the cell is reused by the next one, so `ts_napi_export` answers
`&p->value`, the property's own storage, which outlives every scope. A handle
onto an object has to say what the object is, so the tag is written where the
object is made rather than assumed at the handle: an addon's array handed back
to it once read as an object with no elements. And `napi_wrap`'s optional
reference is not the object; it is node's weak reference and has to stay weak,
because the addon is told to delete it from the finalizer and a count holding
the object up is a finalizer that never runs.

A napi callback may answer a null handle; napi-rs does it for every `()`
method, and null is `undefined`. `napi_unwrap` has to fail where nothing was
wrapped, because napi-rs takes an `ok` as permission to `Box::from_raw` what
came back, and what it answers has to be the addon's own pointer and nothing
this side keeps in the same field.

## Two registration protocols

`napi_register_module_v1` is the modern entry and is what napi-rs emits. The
older `NAPI_MODULE(...)` macro emits a constructor that calls
`napi_module_register(&mod)` before `main`, handing the host a struct with the
entry inside it. `bufferutil` and `@parcel/watcher` are that shape, and both
work because `napi_module_register` exists to catch what arrives. It is one
function and it is not optional. An addon with neither is refused at startup,
saying that a V8-ABI build is the usual reason.

Registration runs once, before the program's first statement, in the base
scope that never closes. An addon may answer a different object than it was
given, which node takes as the module's exports; `oxc-parser` does. Every
export the program names is then resolved there rather than at the first call:
`napi_fns` is exactly the set the program wrote, so nothing is resolved that
nobody asked for, and an export the addon does not have stops the program at
startup naming it, whether or not the branch that calls it runs. What that
costs a call is the load, the compare and the branch that used to be on every
one after the first.

## A call is the conversions the signature decided

A wrapper is written as IR by `napi_module` in `crates/ferrits/src/emit.rs` and
never goes through the MIR. It opens a scope, converts each argument by the
type the declaration gave it, and calls through the handle the export resolved
to. It converts the answer before the scope closes, because the handle it is in
is one of the cells that close releases, and then closes the scope. No discovery, no
dispatch, and nothing at run time asking what a value is.

A member read is the one half that does go through the MIR, in
`crates/ferrits/src/build/lower/napi.rs`, because it is written where the
program writes it and is an expression like any other. What it costs is a
call: napi-rs declares an accessor for every field of a `#[napi]` class, so
`result.program` is the addon's own getter running, and no arrangement here
makes it a load. What the declaration buys is that the call is direct and the
conversion is decided while compiling. `RValue::NapiFrom` carries the answer's
conversion and `RValue::NapiInto` an argument's, so the walk is written once
and the emitter reads it for wrappers and member reads alike.

Each read opens a scope of its own, and consecutive reads off one object do
not share it. Sharing was built and measured: removing the first close was
worth 0.75 ns a pair on
`console.log(r.errors.length, r.comments.length)`. It also leaked 96 bytes of
`oxc-parser`'s own memory that one read alone did not, because holding an
addon's handles open across a second call into it changes when that addon's own
objects are finalized, and 0.75 ns does not buy the right to make that change.

A conversion out of a handle is owned. `RValue::NapiFrom` once sat in
`rc::owns_result`'s borrowing arm, so every member read off an addon's object
leaked what it built; only a member read goes through the MIR, and what a
wrapper answers is a `Call`, which is why the boundary fixture never saw it and
`oxc-parser` under `--sanitize` did. See [reference counting](refcount.md) for
the rule it broke.

**An exception crosses the boundary** the way a [wasm trap](wasm.md) does, and
the seed is not the whole of it. The wrappers are seeded into
`mir::unwinding_bodies` so their callers keep their landing pads, and the
wrapper itself must not be emitted `nounwind`, or LLVM deletes the unwind edge
of the `try` around it. A throw also has to close the scope before it unwinds:
a wrapper's own `ts_napi_scope_close` is on a path the throw no longer takes, so
every helper that can throw is handed the mark and closes to it first. The
addon's thrown value is read as a message by `tsi_napi_message`, and
`ts_str_flatten` gives bytes and a length rather than a C string: reading it
with `%s` once walked off the end into freed memory, which `--rc-check`'s poison
reported and a release build would have printed. See
[unwinding](unwinding.md).

**A function of the program's** is one `napi_callback` per signature with the
closure in Node-API's own `data` pointer, so there is one thunk rather than the
pool of sixteen [`node:ffi` writes](ffi.md): a Node-API function carries a
`void *` and a bare C function pointer does not. Neither its parameters nor its
answer may be another function; there is one level of this and nothing asked
for two.

**An `AbortSignal`** crosses inward only. What napi-rs wants from one is
`onabort` rather than `addEventListener`; `napi-3.12.1`'s `task.rs` is where
that is written, `napi_remove_wrap` to find a stack it may already have left
there, `napi_wrap` to leave its own, and `signal.onabort = fn`. The object the
addon is handed belongs to the signal rather than to the wrapper's scope, which
dies with the call and would take the addon's `onabort` and its wrapped state
with it before the abort they were waiting for; `tsi_signal_set_view` is where
it lives, and one signal has one.

## The asynchronous half is a unit of its own

`Flag::LOOP` is a property of the unit a helper is defined in, not of the
helper: every `ts_` name a loop-owning unit defines is marked, and a program
calling any of them drains the loop at the end of `main`, which is the call
that roots the poller and the pool. One promise helper beside the conversions
would have marked them all, and `benchmarks/napi/addon.ts` is 105 KB without
the loop and 409 KB with it. So `runtime/napi_async.c` is a separate unit and
`ts_napi_promise` and `ts_napi_from_signal` are the two helpers carrying
`LOOP` in `crates/ferrits/src/rt/napi.rs`. What crosses back into it is
`napi.h`'s `tsi_napi_*`: the handle arena, the counted value and the refusal
are all `napi.c`'s and none is duplicated. See [concurrency](concurrency.md)
for the loop itself.

**A promise** the addon makes is a `TsPromise` under an object, and
`napi_create_promise` is the only writer of that pointer, which is what
`napi_is_promise` reads. The deferred is the promise itself holding a
reference of its own; Node-API requires exactly one settle and that settle is
where the reference goes. A settle takes the value off its handle and onto the
heap as a `TsNapiHeld`, because the settle and the conversion are not in the
same scope and need not be in the same turn. The conversion is a function the
emitter wrote for what the declaration said the promise carries, handed to
`ts_napi_promise`, because what the promise holds is decided by the declaration
and cannot be decided by this side. An already-settled promise, which is what
an addon wrapping a synchronous answer does, is converted at the call rather
than in a turn of the loop, which keeps the settle where node has it and puts a
conversion that refuses back inside the `try` the program wrote. And the
addon's promise is marked handled, because the program awaits the promise this
side made: without that, a rejection a `try` did catch was also reported as one
nobody handled.

**Async work** is the shape every napi-rs `async fn` actually runs on: an
execute callback on a pool thread and a complete callback on the loop's. Both
halves exist already and the join is a `TsWork`. Nothing `execute` touches may
be a counted value, which is the pool's own rule and Node-API's too: node gives
the execute callback no usable `napi_env`, because it runs where no JavaScript
value is reachable. The completion runs in a scope of its own, because the
wrapper whose scope it might have used returned turns ago. The work is freed by
`napi_delete_async_work` and nowhere else, which is Node-API's rule: the addon
is the only thing that knows whether it wants to queue the same work again.

`napi_cancel_async_work` withdraws work no thread has reached, answers
`napi_generic_failure` for the rest as node does, and owes the completion with
`napi_cancelled` on the next turn; an addon waiting for it would otherwise
wait for ever. This is where the two engines differ, and neither is wrong by
Node-API, which documents the outcome as best effort. A program that starts a
transform and aborts it in the next statement is a race. Node completes the
transform in eight runs of eight, and this cancels it in eight of eight, warm
pool or cold. `c.abort()` here is a handful of instructions and under V8 it is
a spec-shaped event dispatch, so the pool thread wins there and the main thread
wins here. Matching node would mean matching V8's latency, which is
not a thing to build.

**A threadsafe function** is a queue onto this loop from a thread this program
does not own, which is how every napi-rs `async fn` answers: the future runs on
the addon's own runtime and the settle arrives here. Three things it has to be,
and each is a lock rather than a hope. The queue is the loop's completion
queue, posted to under its own lock. The function the addon registered is held
by a count rather than by a handle, because a handle is a cell in a scope that
closed at the end of the call that made it. And a referenced one holds the loop
open, because otherwise the program reaches the end of `main`, finds nothing in
flight, and calls itself deadlocked while the addon's thread is still working.
An item is `malloc`ed rather than `ts_alloc`ed, because it is made on a thread
the bump allocator knows nothing about. The finalizer is posted as the last
item rather than run where the release happened, which keeps it behind the
calls already queued.

`napi_async_init` and `napi_async_destroy` hand out a context nothing reads:
`napi_make_callback` is the only consumer Node-API has for one and it refuses
by name, so what the context carries is the fact that the addon asked and an
identity it can pass back.

## What is measured, and how

`benchmarks/napi/verify.sh` is the gate, run as `just napi`, and it is fifteen
lines that all have to say `ok`. It builds `addon.c` with plain clang against
node's headers, no node-gyp, and compiles `addon.ts` under `--release`,
`--rc-check` and `--sanitize`, diffing each against node running `addon.mjs`
over the same `.node`. The three builds are there because a handle owns a count
and a scope releases a run of them, so a leak or a double free shows under the
second and third and nowhere else. It checks the three refusals, an addon with
no declarations, a parameter of `unknown` and an answer of `Promise<unknown>`,
by their messages. It checks the family lookup through `@swc/core`. And it runs
`swc`, `oxc` and `rspack` as whole programs through their package names under
`--release` and `--rc-check`, byte-identical to node. Not `--sanitize` for
those: LeakSanitizer over a published addon reports the addon's own
allocations, and `oxc-parser` leaks between two and seventeen objects of its
own depending on the run, entirely inside `parser.linux-x64-gnu.node`. A
`skip` means the package is not in the bun cache on this machine and is not a
failure.

`just abi` holds `crates/ferrits/src/rt/napi.rs` against the two runtime units.
The 49 refusals and the `napi_*` surface are outside it by name, because those
are the addon's calls inward and nothing the compiler emits; what holds them is
the addon itself, which fails to link without one it imports and prints the
name of one it cannot `dlsym`.

`benchmarks/napi/run.sh` is the research harness the decisions came from, and
it settles nothing about the compiler. `mini.c` is 447 lines implementing 43 of
the 161 functions, and `stubs.py` generates the other 118 from the headers as
counting stubs. `host.c` links one addon and calls one export, and `hello.c` is
the smallest real addon there is, five napi symbols, for which `node -e`
answers 5 too. `--census` runs `census.sh` over every `.node` file on the
machine, `--bench` times `parseSync` in a loop, and `NAPI_TRACE=1` prints the
call sequence. Against that host:

- `oxc-parser`'s `parseSync("test.js", "let x = 1")` answers a 353 byte AST
  byte-identical to node's, out of the unmodified published
  `parser.linux-x64-gnu.node`.
- 22 of the 24 distinct addons on this machine register. The 2 that do not are
  V8-ABI builds, and both of their packages also ship a Node-API build that
  does.
- Registration never reached more than 14 Node-API functions, `rspack`
  included. The union across all 22 is 22.
- `parseSync` plus reading `.program` off the result took 18 in total.

| what | here | node | |
|------|------|------|-|
| `parseSync` + `.program`, 9 byte source | 764 ns | 1040 ns | 1.36x |
| `parseSync` + `.program`, 4000 byte source | 20.0 us | 19.6 us | parity |
| `rawTransferSupported()`, no arguments | 3.7 ns | 8.0 ns | 2.2x |
| `add(i, 3)` round trip through `hello.node` | 11.4 ns | 13.4 ns | 1.18x |
| whole process: start, load, one parse | 989 us | 12.2 ms | 12.4x |

The last row is `hyperfine -N` over 3676 runs against 248. The two ends of the
curve are different questions: on a 9 byte parse the boundary is what separates
764 ns from 1040; on a 4000 byte parse the same difference is inside the noise
around 20 microseconds, and a benchmark reporting only one of those is
reporting a choice.

Above that sits the ceiling. A Node-API call cannot become one instruction the
way a `node:ffi` call did, because the addon was compiled to ask questions:
`add` alone makes four calls back into the host before it answers. `node:ffi`
reads a signature while compiling and emits the `call` the C would have
written; here the signature is compiled into somebody else's object file and
the questions are already there. What the boundary can be made is cheap, not
absent.

The research harness and the runtime want opposite things from a stub, and
both are right. A stub that returns `napi_generic_failure` stops the addon at
the first one and says nothing about the rest, so `mini.c` answers `napi_ok`
with the caller's result untouched, which lets a registration run to the end
and name everything it wanted. That is exactly what a runtime must not do: the
addon reads a handle nobody wrote and faults several calls later with nothing
naming the cause. `runtime/napi_todo.c` throws instead, naming the function.

## The corpus, addon by addon

`./benchmarks/napi/run.sh --census` reproduces these:

- node 26.10.0 exports 161 `napi_*` and `node_api_*` symbols, and the two
  headers declare exactly 161. The counts agree, which is worth knowing before
  trusting either.
- 230 paths named `*.node` under `$HOME`. 21 of them are not binaries at all:
  session debris and test fixtures that took the extension.
- 169 are x86-64 ELF, which is the only set this machine could load. The rest
  are Windows, macOS and ARM builds of the same packages wearing different
  platform names.
- Those 169 are 24 distinct addons once a package's platform copies are folded
  together.
- 84 import `napi_*` symbols, which `nm -uD` sees. 85 import none and resolve
  the whole table with `dlsym` at load instead. 8 reference V8 directly and
  can never be loaded by anything but node: the `abi137` and `abi115` builds
  of `cbor-extract` and `msgpackr-extract`, and both packages ship a
  `node.napi.*` build beside them.

The 85 are why `nm -uD` is not the census tool. napi-rs's `dyn-symbols`
feature, which every recent `@napi-rs/*`, `oxc`, `oxlint`, `oxfmt`, `rolldown`
and `unocss` build here uses, stores the function table as a run of names in
`.rodata` and fills it with `dlsym` against `Library::this()`, which is
`dlopen(NULL)`; `napi-sys-3.3.0/src/lib.rs` is where that macro lives. An
addon built that way looks like a V8 addon to a symbol table and is nothing of
the kind. GNU `nm` also reads no Mach-O and no PE, so a cross-platform corpus
answers zero through it; `census.sh` uses `llvm-nm` and `llvm-readobj` for
those two.

An import table is not a call graph either. 106 is the union of imported
symbols over the 84, and it is the number an estimate would carry; every addon
that registered reached at most 14, and the ones with the widest import tables
reached fewest: `swc` imports 45 and calls 6, `lightningcss` imports 55 and
calls 7.

Every distinct addon on this machine, linked at build time against the 43
function host. `table` is what its import table names, `used` what registration
reached, and `needs` the features beyond plain values and properties.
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

Between them the 22 that register reach 22 distinct functions, and the shape
of that distribution is the point: `napi_create_object`,
`napi_create_function` and `napi_set_named_property` are all 22 of 22,
`napi_create_string_utf8` and `napi_define_properties` are 13, and the tail is
one addon each. `napi_create_threadsafe_function` is 12 of 22 because napi-rs
calls it during registration for any module with an async export, whether or
not the program ever uses one. `napi_get_uv_event_loop` is 0 of 22: nothing
here wants libuv's loop handle.

The estimate that started this was 30 functions and about the size of
`node:ffi`. What it took was 112 functions written, 49 refusing by name, and
about 1,900 lines across the loader, the checker and the emitter, nearly four
times that. The synchronous half alone came in at twice the estimate; the rest
is the asynchronous one, which the estimate costed at nothing because it did
not see the threadsafe function coming.

## What is refused, and why

Each refusal is a sentence naming what it found, at the earliest place it can
be known.

At the import: an addon with no declarations beside it and none in its family
package, naming both paths that were tried. A napi-rs loader whose generated
declarations are not beside it. A platform package whose entry is not a
`.node` file, or one not installed because a package manager skipped the
optional dependency. Two addons taking their surface from one declaration
file. And a signature the boundary cannot carry, naming the parameter and the
rule. Those are: a parameter or answer of `unknown` or `any`; a function
answered by the addon or nested inside one the program passes; a rest
parameter; a generator; an export declared `async` rather than answering
`Promise<T>`; a `Promise<T>` in parameter position; a union two of whose
members answer one `typeof`; and
anything else with no conversion pair in `runtime/napi.c`. The message says
what does cross: a `number`, a `boolean`, a `string`, bytes, or an object or
array of those.

At startup: an addon with no Node-API entry point, and an export the
declarations carry that the addon does not have.

At the call: a Node-API function the runtime declares and has not built, by
name, thrown from `runtime/napi_todo.c`.

`exportString` in the same family refuses an encoding other than UTF-8, and
`rolldown` is refused by the marker rule rather than by a message: its build
bundles the napi-rs loader into `dist/shared/binding-*.mjs` and generates
`binding-*.d.mts` beside it, and neither carries the marker any more, so
nothing it ships says which of its files describes the addon. Dropping the
marker requirement to reach it would give every program that imports
`@swc/core` a signature its implementation does not have.

Six alternatives were rejected. Embedding a JavaScript engine to host the
addons answers the question by abandoning the project. `node:ffi` as a
substitute does a different job, a C function whose signature the program wrote
out, where Node-API is for a published addon nobody is going to rewrite; its
machinery is reusable and its purpose is not. Rewriting an addon in TypeScript
per package is cheaper than this for one package and no answer for the general
case. V8-ABI addons are 8 files here in 2 packages, both of which ship a
Node-API build beside them, and are permanently out of scope. A `napi` shim
over wasm is a different ecosystem with different binaries and loads no file on
this machine. And `napi_value` as the `unknown` box fails for the two reasons
in the value model above.

Against all of it, stated plainly: this is a permanent dependency on an ABI
this project does not control, whose surface is 161 functions and grows, and
whose semantics are V8's object model written down. Every one of the 161 is a
promise to behave the way node behaves, and `benchmarks/napi/verify.sh` is the
only thing holding that promise.

## What is left

**The 49 functions that refuse by name.** `runtime/napi_todo.c` is generated
by `benchmarks/napi/gen-todo.py` from `js_native_api.h` and `node_api.h`,
which are the only place the signatures are written down; a function that
grows a body in `napi.c` or `napi_async.c` disappears from it on the next run.
Editing the file is editing the generator. None of the 22 registering addons
reached one of these, and they group as follows.

- Strings in other encodings: `napi_create_string_latin1`,
  `napi_create_string_utf16`, `napi_get_value_string_latin1`,
  `napi_get_value_string_utf16`, `node_api_create_external_string_latin1`,
  `node_api_create_external_string_utf16`. A string here is UTF-8 and
  `napi_create_string_utf8` is what every registering addon used.
- Property keys: `node_api_create_property_key_latin1`,
  `node_api_create_property_key_utf16`, `node_api_create_property_key_utf8`.
- Coercion: `napi_coerce_to_bool`, `napi_coerce_to_number`,
  `napi_coerce_to_object`. `napi_coerce_to_string` is built.
- The object model beyond a property list: `napi_delete_property`,
  `napi_get_all_property_names`, `napi_get_prototype`,
  `node_api_set_prototype`, `napi_has_own_property`, `napi_instanceof`,
  `napi_object_freeze`, `napi_object_seal`,
  `node_api_create_object_with_properties`.
- Type tags: `napi_type_tag_object`, `napi_check_object_type_tag`.
- `DataView`: `napi_create_dataview`, `napi_get_dataview_info`,
  `napi_is_dataview`.
- Shared and detached buffers: `napi_detach_arraybuffer`,
  `napi_is_detached_arraybuffer`, `node_api_create_buffer_from_arraybuffer`,
  `node_api_create_sharedarraybuffer`,
  `node_api_create_external_sharedarraybuffer`,
  `node_api_is_sharedarraybuffer`.
- Syntax errors: `node_api_create_syntax_error`,
  `node_api_throw_syntax_error`. The other three error kinds are built.
- Fatal: `napi_fatal_error`, `napi_fatal_exception`.
- Callback scopes: `napi_open_callback_scope`, `napi_close_callback_scope`,
  `napi_make_callback`.
- Async cleanup hooks: `napi_add_async_cleanup_hook`,
  `napi_remove_async_cleanup_hook`. The synchronous pair is built.
- Instance data: `napi_get_instance_data`, `napi_set_instance_data`.
- The environment: `napi_get_node_version`, `napi_get_uv_event_loop`,
  `node_api_get_module_file_name`, `napi_run_script`. The loop handle is 0 of
  22 in the corpus, and there is no script engine to run one in.
- Memory: `napi_adjust_external_memory`, `node_api_post_finalizer`.

**A namespace of exports.** `@napi-rs/lzma` declares
`export declare namespace lzma { export function compressSync(...) }`, and
`declare_napi` reads a file's function exports rather than the functions
inside a namespace it exports; a program importing `lzma` is told it is not
exported. Every `@napi-rs/*` package with more than one codec is that shape.

**A large published declaration file is checked whole.** `rspack` ships a
3,454 line generated `.d.ts` and a program that imports one export of it pays
for every declaration in it; `@oxc-project/types`, which `oxc-parser`'s
declarations import for the AST, is 700 lines in the same shape. Three gaps on
that road were closed getting `oxc-parser` and `swc` to load, each general
rather than a Node-API concession: an intersection distributes over a union, a
name on both sides of an `&` takes the narrower type, and `import("pkg").T`
resolves. What is left is a change to when the checker resolves rather than to
what it can resolve, and it is worth measuring before it is designed: nothing
has established what fraction of a real package's declarations a program
reaches. See [the type system](types.md).

**Cross-compiling a program that links an addon.** The platform suffix is the
host's, and an addon is a compiled object; a `--target` build would need that
platform's copy of the package, which nothing resolves.

**Where the room for optimisation is.** A property is still a linked list, and
a different structure above some number of properties is the honest fix, but
nothing measured yet asks for one. A `napi_value` at sixteen bytes is a trade
rather than a win, and the third case would want measuring against the
allocator. Both sides walk an array a slot at a time and the arena is a bump,
so an addon answering ten thousand nodes takes ten thousand cells before the
first is read; a scope per element would bound it. And consecutive member
reads still open a scope each, for the finalization reason above.

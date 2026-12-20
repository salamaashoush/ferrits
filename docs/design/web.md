# The Web platform surface

The globals a browser and node share are built here as globals, over the same
mechanisms the rest of the runtime uses. `URL` over ada, the Encoding
Standard's decoder, the Streams Standard on the poller, and `fetch` on the HTTP
client. `crypto.subtle` on BoringSSL, `structuredClone` as the emitted copy a
`postMessage` uses, and `EventTarget` on the listener lists every emitter
shares. `CompressionStream` on zlib-ng, and `WebSocket` and `EventSource` on
the socket layer. Each mechanism has its own document; this one is about the surface as a
surface, the decisions that are the web platform's rather than one mechanism's,
and where the row-by-row inventory lives, which is the generated ledger in
[../roadmap.md](../roadmap.md) rather than a list typed here.

## Where each piece lives

| specification | built over | document |
|---|---|---|
| URL, URLSearchParams | ada, the parser node ships | [io.md](io.md) |
| Encoding: TextEncoder, TextDecoder, the two streams | `runtime/encoding.c` | [io.md](io.md) |
| Streams: Readable, Writable, Transform, pipeTo, pipeThrough, tee | the poller's interest | [io.md](io.md) |
| Fetch: fetch, Request, Response, Headers, Blob, File | `runtime/httpc.c`, `runtime/blob.c` | [http.md](http.md) |
| Web Crypto: crypto, SubtleCrypto, CryptoKey | BoringSSL, on the threadpool | [crypto.md](crypto.md) |
| HTML: structuredClone, MessageChannel, MessagePort, timers, queueMicrotask | the clone walk, `runtime/worker.c`, the loop | [threads.md](threads.md), [concurrency.md](concurrency.md) |
| DOM Events: Event, EventTarget, CustomEvent, AbortController, AbortSignal | `runtime/emitter.c`, `runtime/cycle.c` | [network.md](network.md), [concurrency.md](concurrency.md) |
| WebSocket, EventSource, CompressionStream | `runtime/ws.c`, `runtime/sse.c`, zlib-ng | [network.md](network.md) |
| WebAssembly JS API | `crates/ferrits/src/wasm/` | [wasm.md](wasm.md) |
| WebCodecs: AudioData, AudioDecoder, AudioEncoder, the encoded chunks | `runtime/codec_audio*.c`, libopus | [media.md](media.md) |
| Console, performance, atob, btoa, the URI functions | `runtime/console.c` and the table | [io.md](io.md) |

## Decisions that are the platform's

**Both spellings of a listener share one list per event.** The `ws` package's
`on("message", f)` and the standard's `addEventListener("message", f)` are rows
in `crates/ferrits/src/api/event.rs` under one name, told apart by a `dom` flag,
and `runtime/emitter.c` carries each listener's shape beside its closure. That
is what makes a program mixing them run its listeners in registration order,
which the standard requires; two lists would have been two orders. The event
object is built inside the walk, at the first listener that wants one and
shared by the rest, so an `on`-only socket allocates nothing it did not before
and the broadcast benchmark is untouched. An `on*` setter replaces in place,
keeping its entry's position, because appending would deliver twice.

**`Event`, `MessageEvent`, `CloseEvent` and `ErrorEvent` are four surfaces over
one `TsEvent`**, so `instanceof` over an event is the one builtin whose test is
a call rather than a constant: which one a value is, is a field on it.
`MessageEvent.data` is a sum of `string | ArrayBuffer | Blob`, and reading it
is control flow that widens the box's tag into the union. `instanceof` over a
union whose right side names a builtin type is what that waited on: `typeof`
answers `"object"` for every object, so `builtin_named` resolves the name
through the row that already holds the type's surface, and
`is_builtin_instance` carries the one subtyping JavaScript has here, node's
`Buffer` being a `Uint8Array`. `1n instanceof BigInt` is refused rather than
answered, there being no wrapper object here to be the true case.

**An `EventTarget` is the open-set emitter**, and it costs nothing because the
standard fixes the signature: a listener takes one `Event` whatever the name,
and a program that wants more narrows with `instanceof`. Three rules read off
node 26 separate it from `on`: registering one function twice for one name
registers it once, a listener removed during a dispatch is not called, and one
added during a dispatch is not called. `dispatchEvent` answers false only where
a cancelable event had `preventDefault` called, and `CustomEvent.detail` is an
`unknown` where node types it `any`, `null` where the options named none. What
made it buildable was the cycle collector going through a closure
([refcount.md](refcount.md)): a listener capturing the object it is registered
on is the shape every emitter makes, and `runtime/cycle.c` walks a target's
registrations, the second value the runtime lays out that the collector
traverses, the first being an array.

**`join` writes what each element converts to**, through the conversion
`String(x)` goes through, so an array of objects is `[object Object]`, a nested
array is its own elements joined, and a class is whatever `toString` it
declares answers. A type with no string form is named where it is written
rather than printed as `[object]`, and `Date` and `Map` are what that reaches.
The loop is emitted at the call because what an element converts to is a
compile-time question all the way down, and a second runtime kind to switch on
would still not have reached a class's own `toString`.

**Four narrowings** a program written against web types writes are built and
held against node, bun and `tsc --strict` in `tests/conformance/narrowing.ts`:
a user type predicate (`v is T`), an assertion function (`asserts v is T`),
`"a" in x` over a discriminated union, and a `switch` on a discriminant. A
predicate travels on the signature for a `function`, on the binding for a
closure and on the class table for a method, and carries which parameter it is
about as a position; widening `FnTy` to carry it was rejected, since every part
of the compiler hashes and compares that type. `xs.filter(isStr)` answers
`string[]` because the rule sees what the function argument proves.

**Two things read off node's `WebSocket`**: `binaryType` defaults to `"blob"`
(bun's is its own `"nodebuffer"`, the one thing the two engines disagree about
in `tests/extensions/websocket.ts`), and node fills neither half of a socket's
`ErrorEvent`, so this matches `message` and puts what it knows on the `Error`,
which is the object the `ws` spelling's listener already gets. Node's gzip of
`"hello hello hello hello"` through `CompressionStream("gzip")` is written out
in `tests/conformance/compression_streams.ts`, and this compiler's own
compressed bytes are never printed, because zlib-ng and zlib agree on what a
stream means and not on which valid encoding they write.

## What is declared and not built

Read from the tables at this writing; the ledger is the authority.
`FormData` is a type, a `fetch` body and what `formData()` answers, the
multipart encoder and parser being `runtime/formdata.c`'s
([http.md](http.md)). `ByteLengthQueuingStrategy` and `CountQueuingStrategy` are refused with the
sentence that a chunk counts as one here. `ReadableStream.prototype.values` and
`WritableStream`'s `signal` are `Todo`. On `Event`, `target`, `currentTarget`
and `composedPath` are `Todo`, as are `MessageEvent.source` and `ports` and
`ErrorEvent`'s `filename`, `lineno` and `colno`. `EventSource`'s
`addEventListener` and `withCredentials` are `Todo`, because a server chooses
an `event:` name while running and the event table resolves a signature from a
name it can see, so every event reaches the `message` listener carrying its
name. Reading `onabort` back is `Todo`. `PerformanceObserver`,
`URLPattern`, `DOMException`, `BroadcastChannel`, `navigator`, `localStorage`
and `reportError` are not types or globals here at all, which the node ledger
reports as such.

## Two leaks found and left, with their repro

A temporary in a chain where the call rejects and a `.catch` with a padded
handler swallows it leaks sixteen bytes a turn:

```ts
const t = new TransformStream<Uint8Array, Uint8Array>({
  transform(_c, ctl): void { ctl.error("boom"); },
});
await t.writable.getWriter().write(new Uint8Array(3)).catch((): void => { n++; });
```

Binding `t.writable` to a local, binding the writer, declaring the handler's
parameter, or writing `try`/`catch` instead are each clean, so it is the
temporary in the chain and not the transform. And LeakSanitizer reports a
module-level object's array where a cycle collection has run in the same
program. It is not a leak, the object being still reachable and `--stats live=`
flat, but it means `just sanitize` fails on such a program. So every fixture
puts a cyclic group inside a function, which is also the only way a group is
ever released.

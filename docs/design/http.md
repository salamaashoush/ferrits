# HTTP, JSON and the API server

An API server is a route, a request body, a `JSON.parse` of it, a store and a
document written back, and `benchmarks/todo/run.sh` is that program on all
three routes against bun, node and axum. It reads 469,034 requests a second on
`GET /todos` against axum's 346,125, bun's 248,347 and node's 186,313, and
1,578,488 pipelined against 656,367. The p50 is 132 microseconds against 183
and 336, holding 7.9 MB where bun holds 122 and node 179. This document is the two
halves of that program the server loop does not own: JSON in both directions,
and the request and response surfaces on both of node's spellings, `serve` and
`createServer`. It also covers the client that `fetch` and `http.request`
share, HTTP/2 over nghttp2, and what the three frameworks a node program is
written with stop on today. The loop, the poller and the server's batching are
[io.md](io.md)'s; sockets, WebSockets and the typed emitters are
[network.md](network.md)'s.

## `JSON.parse` reads into the type where one is written

`JSON.parse(text) as Config`, `const c: Config = JSON.parse(text)`, a return, an
argument, an assignment and a generic `parse<T>` all say what the document is
while the program is being compiled, so the reader is emitted from that type,
which is `JSON.stringify` read backwards (`build/lower/json_read.rs`). The
runtime is a cursor with a call a token; what is built is the layout, a number
in its field and not a cell behind a tag, an object its layout and not a table,
and nothing is narrowed afterwards because there was never an `unknown`. A
layout's names are one constant and the runtime answers each as the index of
its field, tried first at the position after the last, so the emitted reader is
a jump table. A union of primitives is decided by the token, a discriminated
union by its discriminant read ahead, and a type that holds itself by a
function a layout rather than a walk written out in place. A document the
compiler can read, a literal or a `const` holding one, is read while compiling
and leaves no call at all.

On 31.5 MB of records that is 23 ms against serde's derived struct at 44
(34 with borrowed strings), bun's 65 and node's 72, the same checksum from all
of them; `benchmarks/json/parse_typed.ts` is that case against serde's derive.

A document that is not valid JSON fails with node's message at node's
position on this path too, the mismatch path reading the document again as any
value first. A valid document that is not the type is where this and node
part: node answers a value the annotation lied about and a layout has nowhere
to put one, so it is a `TypeError`, as `x as T` on an `unknown` is.

A name the type does not declare is kept, with its value, where the document
had it. A program that reads `package.json` as an interface naming the three
members it edits and writes the file back has to write back the other twenty.
So a layout a document is read at is `open` ([types.md](types.md)), and its
reader is `ts_json_read_open` in place of `ts_json_read_key`, which reads such
a name and its value into a record the object keeps where the other passes
over them. The record is made at the first such name, so a document that is
exactly its type makes none and is the layout it always was.

`JSON.parse(text, reviver)` is the generic read and then a walk emitted once a
program, leaves first, as the standard's `InternalizeJSONProperty` is. The
reviver is called on the object or array holding each value, the root's being
the `{"": value}` the standard makes for it, so a `function` reviver reads its
holder as `this`; a replacer is called the same way. The receiver is a hint on
the member in `crates/tsllvm/src/api/json.rs`, the table's `Fn(..)` having no
way to spell one. The third `context` argument is not built, and the installed
`tsc` does not declare it: a reviver taking three parameters is an error there.

What a replacer answers is walked as a plain value. A list or an object it
builds is typed, and widened into an `unknown` it would keep the typed slots
that walk cannot read, so it is made plain as it leaves the replacer, where its
type is still in hand: `json_answering` in the builder is the flag, up for the
answer and for what a literal or a `?:` in it holds, and down inside any call
or cast. A `Map` and a `Set` reach a replacer as themselves, so `instanceof`
is true of them, and inside a literal replacer `value instanceof Map` names the
one kind of `Map` the value being written can hold, read off its type. One the
replacer hands back untouched is written `{}`.

## `JSON.parse` answers `unknown` where nothing says more

The reader in `runtime/json.c` is one pass over the bytes with the containers
on an explicit stack rather than the C one, so nesting costs no frame. A string
with no escape in it is a view over the document rather than a copy, and a name
is interned, so a page of records reads its seven names once and not once a
row. The numbers go through Eisel-Lemire, which is what took the table of
readings from 1,691 ms to 699 and took `strtod` and the locale it reads its
decimal point from off the path. `runtime/tests/dec2flt_test.c` holds that
against `strtod` over two million values. `benchmarks/json/run.sh`, milliseconds for
the inner loop, every engine reading the same corpus off disk:

| case | tsllvm | bun | node | serde_json |
|---|---:|---:|---:|---:|
| a page of records, parsed | 219 | 219 | 324 | 463 |
| a feed of text, parsed | 226 | 258 | 225 | 386 |
| a table of readings, parsed | 699 | 735 | 823 | 917 |
| a document written back out | 122 | 183 | 133 | 116 |
| both halves together | 351 | 406 | 457 | 585 |

Every message, position, line and column is node's, which
`tests/conformance/json_parse.ts` pins; the class is the program's one `Error`
with `name` set to `SyntaxError`, since `e instanceof SyntaxError` is a compile
error naming the class. Duplicate keys keep the last, `1e999` is `Infinity`,
and `__proto__` is an ordinary key, as in node. A document nested deeper than
ten thousand is refused as a `RangeError` where node reads a million: the
reader could go on, and what cannot is letting the result go again, a nested
container's release being recursive. `JSON.rawJSON` and `isRawJSON` are built,
the brand costing nothing at run time because `Ty::RawJson` carries it.

## `JSON.stringify` is an emitted walk

The writer is a walk the compiler emits over the layout it was handed: the
field names are constants quoted at compile time, a name and its value go over
in one call, and nothing at run time asks a value what it is. 39 ms on a 27 KB
document against node's 37 and bun's 39, from 307 before it was measured. A
type with no document of its own writes what the standard says: `{}` for a
`Map` and a `Set`, a function and a symbol left out of an object and `null` in
an array, a `TypeError` for a `BigInt`. A type that holds itself is written by
a function of its own that keeps the path of what it has open, so a value
holding itself is node's `TypeError` with V8's own description of the way
round. A `toJSON` is called with the name the value is held under. A replacer,
the function and the list of names alike, is decided a value at a time, so the
value is made plain by a walk emitted from its type and written by one emitted
once a program (`build/lower/json_replace.rs`). The one walk the compiler cannot emit is over
an `unknown`, two of whose six shapes are made of the type, so `ts_json_unknown`
walks that one over the same explicit stack the reader uses, which is what lets
a document go back out as deep as it came in. The shortest digits of a double
come from Dragonbox rather than `snprintf` at rising precision: 7 nanoseconds
against 1,052, agreeing with Ryū on 2.6 million values, and that is `String(n)`
and every log line as well as JSON.

## The request body, on both surfaces

`req.text()` and `req.bytes()` on `serve`'s `Request` answer a body that
arrived with its headers borrowed where it lies and one that did not collected
across as many reads as it takes; chunked is decoded, framing that cannot be
trusted is a 400, and 16 MB is the cap. `req.body` is a `ReadableStream` filled
from the connection as the bytes arrive ([io.md](io.md)). Node's own spelling
is a surface on the same core. `req.on("data")` and `req.on("end")` are rows in
`crates/tsllvm/src/api/event.rs` and two listener lists on `TsMessage`, and the
body is handed over after the request listener has returned rather than during
it. The bytes come out of `tsi_msg_buffered_bytes`, which is what
`request.bytes()` reads too, so reading through either marks the body disturbed
for both. `TsMessage` is what a `Request`, a `Response`, an `IncomingMessage`
and a `ServerResponse` all are, and one `render` writes every answer.
`setEncoding` is refused by name, making the chunk a string being a second type
for one event.

`http.createServer` registers a `request` listener over `serve`'s loop, and the
framing is node's: `end(body)` on its own sends a `content-length`, and a
`write` before it sends the head and the body chunked, one chunk per `write`,
which `tests/extensions/http_server.ts` reads off a socket rather than through a
client because a client would hide it. `benchmarks/server/load.c` is the load
generator for both server benchmarks and decodes both framings for the same
reason.

## `fetch`, and the client under it

**The objects are not the client, and not the server either.** `Headers`,
`Request` and `Response` are `runtime/message.c`, which names no socket:
one layout for a request and a response, the body in whichever of its forms,
and the four readers over it. Every build carries it, so a preview 1 module
with no `listen` and a page with no socket at all can still write
`new Response(body)`; what a build may leave out is `http.c`, the server, and
`httpc.c`, the client. The two halves of the old file share `message.h`, the
structs and the eleven helpers, because the server reads what picohttpparser
parsed straight into those fields and a call per field would be the parse
again.

`runtime/httpc.c` is a request writer, a response parser over the same
picohttpparser the server reads requests with, and a pool keyed on scheme,
host and port, so a burst is one connection rather than one each. It drives a
watcher one operation at a time the way `runtime/http2.c` drives a session, so
it works over TLS unchanged and `ts_fetch` is the one function in it that names
`tls.c`, for the size reason `ts_serve_tls` is the one in `http.c`
([crypto.md](crypto.md)). Two surfaces sit on it: `fetch` with the Web's
`Request`, `Response` and `Headers`, and `http.request`, `http.get` and the
`https` pair, whose `ClientRequest` has two events with known signatures,
`response` and `error`, so it needed no general emitter.

`http.request` and `http.get` take all three of node's shapes,
`(url[, options][, callback])` and `(options[, callback])`, the callback
being a one-time `response` listener and the options read where they are
written: `hostname`, `host`, `port`, `path`, `protocol` and `defaultPort`
assemble the target, over a URL where one was also given, and a protocol the
module does not speak is node's `TypeError` at the call; `method` and
`headers` are the head; `auth` is a Basic `Authorization`; `setHost: false`
leaves `Host` out; `timeout` is the idle time after which `timeout` fires,
which node reports and does nothing about; `signal` fails the request with an
`AbortError` through `error`; and `agent` names the pool. The rest of node's
list, `family`, `localAddress`, `socketPath`, `lookup`, `createConnection`
and the parser knobs, is refused by name with why
(`crates/tsllvm/src/api/http.rs`). `IncomingMessage`, `ServerResponse`,
`ClientRequest`, `Server` and `Agent` are exported as types, and a name
imported out of `node:http` is the module's own: `Server` there is
`http.Server` where the bare name is `serve`'s.

`http.Agent` is the pool with its policy, one per agent in `runtime/httpc.c`:
`maxSockets` bounds the connections one origin has open and a request past it
waits its turn, `maxTotalSockets` bounds them all, `maxFreeSockets` bounds the
idle ones kept, `keepAlive` decides whether any is, `scheduling` picks the
most recently returned or the longest idle, and `destroy` closes the idle
ones. An idle connection is parked (`tsi_watch_park` in `runtime/net.c`):
registered for readability without keeping the loop up, so the first FIN or
unasked-for byte takes it out of the pool and closes it, as a free socket's
`close` does in node's agent. Before that a connection the server had closed
stayed pooled until a request tried it, and whether the last one of
`tests/leaks/sse.ts` was pooled or closed decided its `live=` by 280 bytes. `globalAgent` is one per module and keeps connections alive, as node's
has since 19; `new Agent()` neither keeps nor bounds, so its requests say
`Connection: close`, which is node's rule for a pool that would never reuse
one; `agent: false` is a connection of the request's own. A name that
resolves to several addresses is tried at each in turn, which is what makes
`localhost` reach a server listening on `127.0.0.1` when the resolver answers
`::1` first, and a connect refused at every one of them is node's
`AggregateError` with an empty message. `tests/conformance/http_agent.ts` and
`http_client_options.ts` hold both.

A chunked body's trailers are read on both sides rather than parsed as the
next message, which they were: `req.trailers`, `rawTrailers` and the two
`Distinct` views answer them, and `res.addTrailers` writes them after the
last chunk. A `ClientRequest` has `finish`, `timeout` and `close` beside
`response` and `error`, its head read back with the `Host` row node adds,
`path`, `method`, `host` and `protocol`, `setTimeout`, the two socket
options, and `abort`, which fails it with node's `socket hang up`; a
response's `socket` is a view over the connection, and the request's is
refused, being the pool's (`tests/conformance/http_client_request.ts`).

The wire bytes were read off node through a raw socket rather than out of its
documentation, and every one is a line in `tests/extensions/fetch_wire.ts`:
the header set `fetch` adds and its order, that a string body carries
`text/plain;charset=UTF-8` and bytes carry none, that a `HEAD` gets `connection:
close`, that a `content-length` disagreeing with the body is a refusal. The two
spellings write different heads and both are node's: `fetch` writes the
connection's fields first and folded and adds its own where the program wrote
none, `sec-fetch-mode` being the one it sends either way, and `http.request`
writes what the program set first and then `Host`, `Connection` and
`Content-Length` capitalised.

The promise settles on the head and not the body, which is node's behaviour
and the whole reason `res.body` is a stream: a message holds a filler rather
than a connection, a table of two functions, `await_body` and `body_stream`, so
the server and the client answer the same two questions and neither file names
the other. There are three fillers now rather than two: the third is a page's
own `fetch` under `--target wasm32-browser`, `runtime/fetch_web.c`, which has
no wire of its own at all and pushes what the browser reads through the same
table ([wasm.md](wasm.md)). `tests/extensions/fetch_stream.ts` reads a body past the watermark
and is what says the chunks arrive as they land. A compressed body is the
exception: `content-encoding` has to be inflated whole before any of it means
anything, so the response is held until complete and `res.body` yields once,
which is a named divergence. `json()` rejects where `JSON.parse` throws
through one reader, `json.c` carrying a `jmp_buf` that `json_fail` takes
instead of throwing. One reason-phrase table, node's `http.STATUS_CODES`,
serves the server's status line and the client's `statusText`, and
`Response.statusText` answers what arrived, since `new Response("x").statusText`
is empty under node. A body's media type is set at construction rather than
when rendered, because `res.headers.get("content-type")` can see it.

The init is `method`, `headers`, `body` (a string, bytes, an `ArrayBuffer`, a
`URLSearchParams` or a stream framed as it goes), `redirect`, `duplex` and
`signal`. The response is `status`, `ok`, `statusText`, `url`, `redirected`,
`type`, `headers`, `bodyUsed`, `body`, `text`, `bytes`, `json`, `arrayBuffer`,
`blob` and `clone`, with `Response.json`, `redirect` and `error` beside them.
`Headers` has its constructor, the three iterators and `forEach`, which is
`entries()` with the pair the other way round over a snapshot. `Blob` keeps the
parts it was made from, because `stream()` yields one chunk per part and a
slice keeps the parts it spans. A failed `fetch` rejects with node's
`TypeError: fetch failed`, carrying the socket's error as its `cause` where the
connection could not be opened, and a port on the Fetch Standard's bad-port
list, node's own copy of it, fails before anything connects with a `cause` of
`bad port`. `redirect: "error"` fails the
request the moment a redirect's head arrives, as `unexpected redirect`. A
`FormData` body goes as the multipart undici writes, under a boundary of
undici's shape carried by the media type, a string's line endings as CRLF
and a file's name and type in its part, and `formData()` reads one back off
either message, multipart by its boundary or urlencoded, rejecting anything
else with node's words (`runtime/formdata.c`, `tests/conformance/fetch_form_data.ts`).
A built `Request` keeps `redirect`, `signal` and the standard's policy
words, each checked against its list where it is written, and
`fetch(request)` reads the first two off it where the call gave neither.
`abort()` with no reason and `AbortSignal.timeout` carry node's two errors
([concurrency.md](concurrency.md)); a `Headers` walks with `for...of` as
its `entries()` do. `node:url`'s `fileURLToPath` and `pathToFileURL` are
built, with node's three refusals.

## An init that is a value

An init written out at the call, with every name written too, is read while
compiling: each property becomes a call, nothing is laid out, and a name the
init does not have is an error naming it. That is still the path a literal
takes, and the code it emits did not change when the second path arrived.

Every other init is a value. `RequestInit`, `ResponseInit` and `HeadersInit`
are the types the check stage reads out of the platform's declarations: a
layout of optional members, and a union of a `Headers`, a record and an array
of pairs. So an init is held in a variable, taken as a parameter, chosen by a
condition, spread from another or written under an assertion like any other
object. Where it reaches a constructor or `fetch` the lowering reads the
members the standard names off its layout, each `undefined` where the value
left it out, and the runtime applies them in the standard's order
(`build/lower/http.rs`, `build/lower/httpc.rs`, and the `init` half of
`runtime/message.c`). A member the layout does not declare is not read, which
is node's own rule for a dictionary.

**A `Response`** reads `status` as WebIDL's `unsigned short`, so `200.7` is
200, and holds it to 200 through 599 with node's `RangeError`; `statusText`
to the reason phrase's grammar; fills the headers; and then refuses a status
that has no body, 204, 205 or 304, on a response that was given one. The
last two are `TypeError`s. The written-out path makes the same checks, since
`ts_msg_set_status` could always raise.

**A header list** is filled from whichever form the type says, and a union
of the forms is told apart by its tag. Each entry goes through the standard's
`append`: the value loses the white space round it, a name that is no token
or a value holding a NUL, a CR or an LF is a `TypeError` quoting it, a name
written in two cases is one row, and `set-cookie` stays apart. A record is
walked in the order an object lists its own properties, integer-like names
first. An object of strings held in a variable is a layout rather than a
record, and is copied into one in the order it defined its properties.

**A `Request`** is made from its input, a string, a `URL` or another
`Request`, and the init is laid over it. The six methods the standard
normalises are upper-cased and any other is kept as written; the init's
headers replace the input's; a body brings the media type its kind has
unless the headers named one; and where the init brings no body the input's
moves over, which leaves the input used. `fetch(input, init)` with an init
that is a value, or an input that is a union, makes that request and sends
it, which is the standard's own first step. `typeof fetch` answers the
platform's parameters, the union and the optional init, where the table
writes `_` for both.

**A body** whose kind is known only as the program runs is extracted by its
tag: a string, bytes, an `ArrayBuffer`, an `ArrayBufferView` through the
three properties it declares, a `Blob`, a `URLSearchParams`, a `FormData`,
a stream, and `null` or `undefined` for none.

`dispatcher` is undici's member of an init and is not the standard's. What is
done with one, and the three checks the written-out path still does not make,
are in [contract.md](contract.md).

## The six modules the frameworks stop on

What Express, Fastify and Hono stop on was measured rather than predicted, at
express 5.2.1, fastify 5.12.1 and hono 4.13.5, and none of them stopped on a
member. Fastify wanted three modules, `node:async_hooks`,
`node:diagnostics_channel` and `node:perf_hooks`; Express wanted four,
`querystring`, `string_decoder`, `tty` and `async_hooks`, and a computed
`require`; Hono stopped on its own shipped JavaScript, whose declarations are a
parallel tree per-file resolution cannot reach. All six modules are built.

`node:querystring` is not `URLSearchParams` under another name. A name written
twice answers an array, the separator and equals sign are arguments, a
malformed escape travels unchanged where `decodeURIComponent` throws, and a
thousand names is a limit rather than an error. `parse` answers a
`Record<unknown>` made without a prototype, which prints as `[Object: null
prototype]`. `node:string_decoder` is not `TextDecoder` either. node's label
set is its own, its `latin1` is ISO-8859-1 rather than windows-1252, `hex` and
`base64` are encodings there, and `end` drops a trailing half code unit. The
decoders are shared in `runtime/encoding.c` and the surface is not: five
hundred random chunkings across all seven encodings agree with node, except
where the answer is half a surrogate pair. `node:async_hooks` has
`AsyncLocalStorage` and `AsyncResource`. A store is a slot on the task, and
every task, timer and microtask captures the context in force where it was made
and installs it where it runs. `run` restores on both edges out of the body,
and `disable()` moves a generation counter. The hook surface is refused by name,
an id that is always zero being worse than saying so, and `AsyncResource.bind`
is refused because it answers a function made at run time.
`node:diagnostics_channel` is a listener list under a name on
`runtime/emitter.c`'s rules, carrying the type of the message it publishes;
`traceSync` and its four neighbours are refused, each calling a function with a
`this` and a variadic list. `node:perf_hooks` is two readings of two clocks
taken at the same instant so that adding them is `Date.now()`, and `node:tty`
is `isatty` beside the stream `process.stdout` already is.

Re-run after the six, Express and Fastify answer one error each, both
structural. Express stops on a computed `require` in `lib/view.js`, which is
CommonJS conditional loading and is refused by name. Fastify stops on a genuine
import cycle in `@fastify/ajv-compiler`, two files requiring each other at the
top of a body, which node runs with partial exports and which has no order that
runs each module once. Hono's source, as against its `dist`, is the type
system's frontier and is [types.md](types.md)'s.

## HTTP/2

Both halves are built over nghttp2, which is a byte-in, byte-out state machine
with no I/O and no event loop of its own, twenty-six plain C files and 151,976
bytes linked. The client answers a `Response` and multiplexes several requests
down one socket; the server takes `http.serve`'s handler unchanged, as
`http2.serve(listener, handler, context)`, TLS with ALPN `h2`. Neither goes
near the HTTP/1.1 connection code, there being nothing to share but the
request and the response. A response whose body is a stream goes through
nghttp2's deferred data provider. It asks for bytes whenever it has room, which
is more often than a stream has any, so the read callback defers the frame and
the chunk that arrives resumes it. Answering zero would be read as the end of
the body, which is why this used to be a 501. No `content-length` goes out and
`END_STREAM` is what says the body is over. `getPackedSettings` writes the same
bytes node does. It skips the warning node prints where `maxHeaderSize`
overwrites `maxHeaderListSize`, that process warning channel being one this
compiler does not have, and the divergence is named. `http2.createServer`, the cleartext
server, is refused by name: h2c is a second protocol path on top of node's
event-shaped server and no browser speaks it. Node's event-shaped server, whose
`stream` event carries a duplex, waits on node's own stream classes.

## What the profile says

`benchmarks/todo/soak.sh` puts the server's processor time at 1.53
microseconds a request on the POST route, against axum's 2.22 and node's
4.60, and its resident size flat to the kilobyte over four minutes. Under
`perf` at depth sixteen the general allocator is about 14 per cent of that and
the C library's copies and wipes another 12. A small table carrying its
entries and its index inside itself took a page of records 15 per cent faster
and is in; removing a redundant `memset` from three constructors measured as
nothing (467,535 against 469,034) and is in as a provably redundant wipe rather
than a saving. What the call graph points at is per-request allocation on the
`createServer` path, a fresh `ServerResponse` message, its accumulator and the
promise `end` settles, where the request message is already reused across a
connection. Keeping the response on the connection the way `take_req` keeps
the request is not written, because ownership of a response is not the
connection's alone and a count wrong either side of the emit is a use after
free on the busiest path in the runtime.

## What is left

HTTP/3, which is the nghttp2 argument again with ngtcp2 and picotls or quicly,
plus a UDP path in the poller. It is a larger argument as well: QUIC is its own
transport rather than a framing over the socket that is here, and it wants a
connection demultiplexed by connection id over one descriptor, which is the
opposite of every assumption in `runtime/net.c`. The reviver's `context`.
Node's event-shaped HTTP/2 server. And the response reuse above, once its
counts are worked out and measured.

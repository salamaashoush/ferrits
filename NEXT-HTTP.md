# Prompt: JSON that parses, and the HTTP surface an API server needs

`NEXT-IO.md` built the server. This file is about what a program written for
that server still cannot do, and the two things it is short of are `JSON.parse`
and a request body. Everything else here follows from those.

Read `CLAUDE.md` first. The contract there is what decides every design
question below, and the one that comes up most is this: **a name node also has
behaves the way node's does**. `net/promises` and `dgram/promises` are separate
modules precisely so that nothing on a node module is a name node does not
have. That rule has already been broken once and caught, and the details are
under "Traps" below.

## Where this stands

Built, and byte-identical to node 26.8.1 and bun where a gate can say so:

- `node:net` in full: `createServer`, `connect`, `createConnection`, `isIP`
  and its two halves, `server.listen`/`address`/`close`, socket `write`/`end`/
  `destroy`/`remoteAddress`/`remoteFamily`, and `on`/`once`/`off`/
  `addListener`/`removeListener` over ten events.
- `node:dgram`: `createSocket`, `bind`, `send`, `close`, `address`, and
  `message`/`listening`/`close`/`error`.
- `node:dns`: `lookup` through `getaddrinfo`, and `resolve4`, `resolve6`,
  `resolveCname`, `resolveNs`, `resolvePtr`, `resolveTxt`, `resolveMx`,
  `resolveSrv`, `resolveSoa`, `reverse`, `getServers`, `setServers` through a
  stub resolver of our own in `runtime/dns.c`.
- `node:http`'s `createServer`, as an adapter over `serve` rather than a second
  server: the request listener is handed a message and a `ServerResponse`, and
  the promise `end` settles is what `serve`'s parking, ordering and batching
  already knew how to wait on.

The numbers, which are the bar (`benchmarks/*/run.sh`, medians, lower better):

```
net    echo       tsllvm 201   bun 383   node 397
dgram  pingpong   tsllvm 278   bun 533   node 547
dns    resolve    tsllvm  14   bun  42   node  62
micro  await       9 / spawn 2 / timers 1, against bun 21/5/1 and node 26/10/6
```

## What is missing, in the order it blocks things

### 1. `JSON.parse`, and it is the first thing — **built**

Everything below is what was decided and is now what the code does, kept here
because the reasoning is what a change to it has to argue against.
`tests/conformance/json_parse.ts` pins the answers and the messages,
`tests/leaks/json_parse.ts` the releases, `runtime/tests/dec2flt_test.c` the
numbers against `strtod`, and `benchmarks/json/run.sh` the speed against bun,
node and `serde_json`. Three things went differently from the plan below:

- **There is no depth limit in the reader.** The containers are an explicit
  stack, so `[[[[[...` costs no C frame at all. The limit that does exist,
  ten thousand, is there because *releasing* a nested container is recursive,
  and it is named in `ROADMAP.md` under the divergences.
- **The error is node's**, message for message, including the position, the
  line, the column and the window of the document that the "Unexpected token"
  family quotes. What is not node's is the class: there is one `Error` here, so
  what it carries is `name` set to `SyntaxError`.
- **`JSON.stringify` of an `unknown` is built too**, as the one walk the
  compiler cannot emit: two of the six shapes are made of the type, so the
  switch would have no end. `ts_json_unknown` walks it over the same explicit
  stack the reader uses, which is what lets a document go back out as deep as
  it came in.

The original text follows.



Nothing that reads a request body or a configuration file can be written
without it. It is also `ROADMAP.md`'s own item 1, and the design was settled
before this file: **it answers `unknown`**, which `crates/tsllvm/src/ty.rs` already documents
as "the closed set of shapes a value that came from outside the program can
have ... which is what `JSON.parse` answers". `unknown` works today, including
`typeof` narrowing and `Array.isArray`, so nothing in the type system is in the
way.

What is in the way is the representation, and this is the part worth reading
twice before writing any C.

**An `unknown` is a low-bit tagged pointer.** It is not a tag in the `kind`
word: that is `Ty::Union`, and the comment in `ty.rs` about the kind word is
about that one. `RValue::SumNew` in `crates/tsllvm/src/emit.rs` is the whole of the encoding:
the member's word is `ptrtoint`-ed and the tag is `or`-ed into the low bits.
Four slots, from `ty::SumSlot`: a pointer member carries the tag in itself and
allocates nothing, `null` is the singleton with tag zero, `true` and `false`
are two more singletons, and a `number` keeps an eight-byte cell because it
needs all sixty-four bits.

**The tags are computed, not chosen.** `ty::sum_slots` hands them out by what
retaining the member costs, so that a retain is two comparisons rather than a
table. For `ty::unknown_members()` the answer works out as

```
null / undefined  0        array<unknown>  3
boolean           1        record<unknown> 4
string            2        number          5
```

but **do not hard-code that**. It falls out of `sum_slots` and would change if
the member list or `rc_before_pointer` did. Hand the runtime the tags the way
`ts_set_error_layout` hands it the `Error` layout: computed by the emitter from
the same function everything else reads, passed once at startup. That is the
established pattern for exactly this and there is no second source to drift.

The runtime needs four things it does not have:

- the `true` and `false` singletons, which are `TRUE_VALUE` and `FALSE_VALUE`
  in `emit.rs`. The `null` one it already has, through `ts_set_null`.
- the six tags.
- `ts.eops.Unknown`, the element operations the compiler emits for an
  `unknown`. An array or a record of them cannot be built without it, and
  `eops_symbol` is where the name comes from.

So: `ts_set_unknown_layout(true_v, false_v, tags, ops)`, called from the same
place in `emit.rs` that calls `ts_set_null` and `ts_set_error_layout`.

Then the parser itself in `runtime/json.c`, beside the writer. Points that are
decisions rather than code:

- **A depth limit.** `[[[[[...` is a stack overflow in a recursive descent
  parser and is what a hostile body looks like. Node's limit is large and it
  does not crash; pick one and refuse past it.
- **The error is a divergence unless it is worked at.** Node throws
  `SyntaxError: Expected property name or '}' in JSON at position 1`, with the
  position and a message per case. `tsi_throw_message` throws the program's
  `Error`, and the class is wrong as well as the text. Decide whether to match
  node's wording or to say plainly in `ROADMAP.md` that the message diverges;
  do not leave it unstated.
- **Duplicate keys, big integers and `__proto__`.** Node keeps the last
  duplicate, parses `1e999` as `Infinity`, and treats `__proto__` as an
  ordinary key in `JSON.parse` (unlike an object literal). Each is one line and
  each is a silent divergence if missed.
- **The reviver argument.** `JSON.parse(text, reviver)` exists. Declaring it
  and not building it is the working loop this project uses; answering it
  wrongly is not.

Performance is worth designing for rather than retrofitting, because a body
parse is on every request an API server serves. The writer beside it already
sets the standard: `JSON.stringify` is emitted where the call is and walks the
type rather than a value. A parser cannot be, because the shape is not known,
so what it can do instead is what `runtime/http.c` does with requests: read the
bytes where they lie. The body is already a `TsString` over the connection's
buffer, so a string member can borrow rather than copy where the source has no
escapes, and the number path should be the same `strtod`-free scan the writer's
inverse uses. Measure against node and bun on a document of a few kilobytes,
which is what an API request is, not on a 27 KB one, which is what
`benchmarks/micro/json.ts` already covers for the writer.

### 2. A request body — **built**

`req.on("data")` and `req.on("end")` are rows in `crates/tsllvm/src/api/event.rs` and two
listener lists on `TsMessage`, and the body is handed over from `call_handler`
after the request listener has returned. It is a surface on the one core and
not a second one: the bytes come out of `tsi_msg_buffered_bytes`, which is what
`request.bytes()` reads too, and reading them through either marks the body
disturbed for both.

`setEncoding` is declared and not built, for the reason below rather than
against it: making the chunk a string is a second type for one event, and what
`@types/node` gives a `net.Socket`'s chunk is still `string | Buffer`, so
`tests/extensions/http_body.ts` and its reference differ by the same one
annotation `http_server.ts` and its reference do.

`benchmarks/todo/` is the app and the measurement the section below asks for,
and `benchmarks/server/load.c` — the trap at the bottom of this file — is
written: it decodes both framings, because node answers `writeHead` plus
`end(body)` chunked and a client that only understands a declared length
reports node as having failed.

The original text follows.



`http.IncomingMessage` has `method`, `url` and `headers` and nothing else. A
program cannot read what was posted, which is half of what an API server is.

The bytes are already there. `serve`'s `Request` has `text()` and `bytes()` and
the body is buffered by the time a handler runs, so this is a surface question
rather than a plumbing one: node's `IncomingMessage` is a `Readable`, so it is
`req.on("data", chunk)` then `req.on("end")`, and the events have to be
delivered on a turn after the listener could have been registered. Both are
rows in `crates/tsllvm/src/api/event.rs` and a slot each on `TsMessage`.

Two things to get right. The chunk is a `Buffer` in node and a `Uint8Array`
here, which is the same object at run time and prints differently; see the type
note under "Traps". And the body has to be handed over after the request
listener returns, not during it, because a listener registers its `data`
handler and then returns, exactly as `net.Socket`'s does.

`req.setEncoding("utf8")` belongs with this and is worth building at the same
time rather than after, for the reason in the traps below.

### 3a. What the three frameworks actually stop on, measured

Written after the client was built and the three were compiled, because the
list below is not what the section after this one predicted. None of them stops
on a member. `bun install`ed at hono 4.13.5, express 5.2.1 and fastify 5.12.1,
and `tsllvm check` over a four-line program using each:

- **Hono** stops on its own JavaScript: eight unannotated parameters, eight
  unannotated fields, a private `#` field, an empty array literal with no type,
  and three computed method names. Its declarations exist and are not reachable
  per file: they are a parallel tree, `dist/types/http-exception.d.ts` beside
  `dist/http-exception.js`, and TypeScript's own algorithm resolves a relative
  `./http-exception.js` to `dist/http-exception.d.ts`, which is not there.
  `pair_types` is doing the right thing and finding nothing. tsc never notices
  because it never compiles `dist/*.js` at all.
- **Express** stops on four modules, `node:querystring`, `string_decoder`,
  `tty` and `node:async_hooks`, and on a computed `require` that cannot be
  resolved ahead of time, which is what CommonJS conditional loading looks
  like.
- **Fastify** stops on three modules and nothing else so far:
  `node:async_hooks`, `node:diagnostics_channel` and `node:perf_hooks`.

So the shortest list belongs to Fastify and not to Hono, which is the opposite
of what "Hono first, it is Web-standard" predicts: being Web-standard decides
what a framework *asks the runtime for*, and none of these three got far enough
to ask. What decides the order is whose JavaScript this compiler can type and
whose dependencies it has.

That makes the honest next step a module at a time rather than a framework at a
time, and `node:stream` and a general `EventEmitter` are still on the list
because Express and Fastify both reach them the moment their imports resolve.
Hono needs neither and needs something larger: either types inferred for
unannotated JavaScript, or a declaration tree resolved by a rule TypeScript
does not have.

### 3. What Express actually needs on top

Express is the target because it is the thing an API server is written with,
and it is a useful forcing function: it is ordinary JavaScript and it exercises
the surface the way real programs do. It is also a long way off, and being
precise about why is more useful than a plan that pretends otherwise.

- **A general `EventEmitter`.** Express extends it, and so do its `Request` and
  `Response`. What is built is `on`/`once`/`off` on four builtin surfaces,
  resolved at compile time from `crates/tsllvm/src/api/event.rs`: the name is a literal and
  the receiver's surface is in a table, which is what makes the listener's
  parameter types decidable and the call a store into a known field.
  `class Thing extends EventEmitter` has an open set of names and no signature
  for any of them, so what a listener is handed has no answer.
  `runtime/emitter.c` is already exactly what a user emitter would use; the
  lists and every rule about them are generic. What waits is the typing, and
  the shape that works is declaring the events in the type, which is how
  `@types/node` has modelled it since node 20:
  `class S extends EventEmitter<{ data: [Uint8Array]; close: [] }>`. That keeps
  every call monomorphic. A fully dynamic `emit(name, ...args)` over a computed
  name is a different question and probably a refusal.
- **`Buffer`.** Not built at all, and Express touches it everywhere.
  `crates/tsllvm/src/api/buffer.rs` says it waits on typed arrays growing the rest of their
  surface, which is `subarray` and the aliasing decision behind it,
  `NEXT-IO.md` stage 11. A `Buffer` is a `Uint8Array` subclass, so most of it
  is that plus `toString`, `from`, `concat` and the read/write integer family.
- **Streams on `req` and `res`.** `pipe`, `Readable`, `Writable`. The
  `ReadableStream` half of `NEXT-IO.md` stage 8 is built and is the Web
  standard's; node's own stream classes are a different surface over the same
  ideas.
- **The rest of `ServerResponse`.** `writeHead`'s second argument is an object
  of headers, which needs a member that can take an object literal;
  `removeHeader`, `getHeaders`, `headersSent`, `flushHeaders`, and `end` taking
  bytes.
- **`req.socket`, `res.socket`, `server.on("connection")`.** Express and most
  middleware reach for these.
- **`querystring`, and `url.parse`.** `URL` and `URLSearchParams` are built;
  node's older `url.parse` is a different shape and is what a lot of middleware
  still calls.

The honest order is: request body, then `Buffer`, then the general
`EventEmitter`, then node's streams. Nothing before `JSON.parse`.

### 4. The client half — **built, as `fetch`**

`runtime/httpc.c` is the request writer, the response parser and the pool. It
drives a `TsWatch` one operation at a time the way `runtime/http2.c` drives a
session, so it has nothing to do with readiness and works over TLS unchanged;
`ts_fetch` is the one function in it that names `tls.c`, for the reason
`ts_serve_tls` is the one in `http.c`.

Four things settled it and are worth not re-deciding.

**The wire bytes were read off node through a raw socket.** Not out of its
documentation, which does not say them. What had to be measured: the header set
`fetch` adds and the order it writes them in; that a string body carries
`text/plain;charset=UTF-8` and bytes carry none; that a `HEAD` gets
`connection: close`; and that a `content-length` disagreeing with the body is a
refusal, as a `transfer-encoding` is. Every one is a line in
`tests/extensions/fetch_wire.ts`, because a server that echoes what it was
sent is the only way to see them.

**The promise settles on the head.** Node's does, and it is the whole reason
`res.body` is a stream rather than a view over bytes that were buffered first.
What it cost was making a message hold a *filler* rather than a connection: a
table of two functions, `await_body` and `body_stream`, so the server and the
client answer the same two questions and neither file names the other. That is
the same split `TsTlsOps` is and for the same size reason.

**A coded body is the exception and is written down.** `content-encoding` has
to be inflated whole before any of it means anything, so a compressed response
is held until the body is complete and handed over then. `ROADMAP.md` names it.

**`http.request` and `http.get` are still `Todo`**, and not because the client
is missing: `ts_http_client_request` is the plaintext entry and is already
there. What they need is a `ClientRequest`, which is a `Writable` and an
`EventEmitter`, and those are section 3 above.

What the surface came to, so that a gap is countable rather than a surprise:

- **The init**: `method`, `headers`, `body`, `redirect`, `duplex`, `signal`. A
  body is a string, a `Uint8Array`, an `ArrayBuffer`, a `URLSearchParams` or a
  `ReadableStream`, and which it is decides the framing and the media type at
  the call rather than at run time.
- **The response**: `status`, `ok`, `statusText`, `url`, `redirected`, `type`,
  `headers`, `bodyUsed`, `body`, `text`, `bytes`, `json`, `arrayBuffer`,
  `clone`; and `Response.json`, `Response.redirect`, `Response.error`.
- **`Headers`**: the constructor, `get`, `set`, `has`, `delete`, `append`,
  `getSetCookie`, `keys`, `values`, `entries`.
- **`Request`**: the constructor, and `fetch` of one.
- **Refused by name**: `blob()` and `formData()`, which need a `Blob` and a
  `FormData`; `redirect: "error"`, which needs a rejection this cannot tell
  from a failure; and `Headers.forEach`, which is `entries()` with the pair the
  other way round.

Three things about the parse are worth keeping.

**`json()` answers rather than raises.** `JSON.parse` throws and a `json()` has
to reject, and they are one walk over one document: `json.c` grew a `jmp_buf`
on the reader that `json_fail` takes instead of throwing. It is safe because
`json_fail` already released the reader before it left, so there is nothing
half-built for the jump to strand.

**One reason-phrase table.** A server writes it on the status line and a client
reads it back as `statusText`, and there were two of them for a commit before
they disagreed about 418. `tsi_status_text` is node's own `http.STATUS_CODES`,
and `Response.statusText` answers what arrived rather than what the table says,
because `new Response("x").statusText` is the empty string under node.

**Extracting a body sets the media type at construction.** Not when the
response is rendered, which is where it used to happen: `res.headers.get(
"content-type")` can see it, and node answers the type on a `Response` nothing
has sent.

## The first thing to build, concretely

A todo API and a benchmark for it, because it is the smallest program that
needs all of the above and it will find what this file has not thought of.

- `examples/` gets an app that serves `GET /todos` and `POST /todos`, keeping
  them in a JSON file through `fs/promises`. `JSON.stringify` is built; the
  read back and the request body are what item 1 and item 2 are for.
- `benchmarks/todo/run.sh` measures both routes with `oha`, which is installed,
  against node and bun running the same file. `benchmarks/net/run.sh` is the
  model to copy: one file for all three engines, because `node:http` is node's
  surface on every one of them, and a checksum line every engine has to agree
  on so that an engine which quietly did less work is reported rather than
  congratulated.

That last point is not a style note. The DNS benchmark was measuring
systemd-resolved until it was made self-contained, and bun answered 6399 of
6400 queries from an in-process cache until the names were made distinct. A
benchmark that cannot tell two things apart is worse than none.

## What the profile says next, measured rather than guessed

`benchmarks/todo/soak.sh` puts the server's processor time at 1.53 microseconds
a request on the POST route, against axum's 2.22 and node's 4.60, and its
resident size flat to the kilobyte over four minutes. Under `perf` at depth
sixteen, the general allocator is about 14 per cent of that (`cfree` 8.4,
`malloc` 3.4, `calloc` 2.3) and the C library's copies and wipes another 12.

Two things were tried and one of them worked:

- **A small table now carries its entries and its index inside itself.** Three
  allocations became one, the bytes being the same either way, and a page of
  records parsed 15 per cent faster for it. That is in.
- **Removing the second `memset` from `msg_new`, `headers_new` and
  `http_new`** — `ts_alloc` already hands back a zeroed block — **measured as
  nothing.** 467,535 requests a second against 469,034 before it, which is
  noise. It is still in, being a provably redundant wipe, but it is not a
  saving and the note here is so that nobody measures it again.

What the call graph actually points at is the response, and it is not in the
collections at all. `cfree` under load is `drain` → `handler_settled`, and what
is being freed is per request on the `createServer` path:

  - a fresh `TsMessage` for the `ServerResponse`, where the *request* message is
    already reused across a connection by `take_req`
  - a `calloc` of `SrvRes` and a `malloc` of its accumulating `out` buffer,
    both thrown away at the end of every request
  - the promise `end` settles

A `take_res` beside `take_req`, keeping the response, its `SrvRes` and that
buffer's capacity on the connection, removes two allocation and free pairs per
request and is the same argument the JSON writer's shared buffer already makes.

**It is not written, and the reason is worth reading before writing it.**
Ownership of a response is not a connection's alone: `call_handler` drops its
reference immediately after the listener returns, and what keeps the object
alive from there is the promise `res_finish` settled with it, or a closure the
handler kept it in. `take_req`'s `rc != 1` test is the shape to copy, but the
counts either side of the emit have to be worked out rather than assumed, and
getting one wrong is a use after free on the busiest path in the runtime rather
than a slow server. Measure `POST /todos` before and after: anything under two
per cent is not worth that.

## Traps, all of which have already cost something

**A pointer the runtime stores is a reference or it is a dangling one.** The
message holds the request that is filling its body, and the hand-over took no
reference for it. Nothing was wrong until a consumer paused: with no chained
step outstanding the request was freed, its reference to the message went with
it, and freeing the message detached the stream from the source that was about
to fill it. What that produced was not a crash but a silence, the reads stopped
and nothing restarted them, which is the hardest shape to find.
`tests/extensions/fetch_stream.ts` reads a body past the watermark for
exactly this reason, and no gate before it could have.

**Clearing the pointer and releasing the reference are two things.** The fix
above put both in one function, and it read `r->res` after the caller had
already nulled it: the message was never told, so a `text()` asked afterwards
parked on a body nothing was going to settle. Each caller clears the pointer
while it still holds the message, and the release is separate and last, because
it may free the thing it is called on.

**An array payload grown with `realloc` is freed with a size the allocator
never saw.** `ts_array_new` counts what it allocates, so `--stats` reported a
live count that had underflowed and `tests/leaks/` read it as a leak of
eighteen quintillion bytes. `tsi_array_reserve` is the accounted grow and
anything filling an array by hand goes through it.

**A body a filler hands to a stream has to be given up, not forgotten.**
`take_body(m, NULL, 0)` clears the pointer and leaves the bytes with nobody to
free them; `tsi_msg_drop_body` is the one that lets go of them.



**`benchmarks/server/load.c` did not exist and never had.** It does now, and
the first thing the gate reported when it ran was that node answers
`res.writeHead(...)` followed by `end(body)` with `Transfer-Encoding: chunked`,
so a client that only understands a declared length calls node a failure. It
decodes both, times every response into a histogram rather than a sample, and
reports the percentiles and the peak resident size beside the rate. That is the
shape any future load case should take: a gate that reports nothing is worse
than no gate, and one that reports a rate without a latency or a memory figure
beside it is most of the way there.

**Node's types are wider than node's runtime, and the conformance gate is
where that surfaces.** `@types/node` gives a `data` chunk `string | Buffer`,
because `setEncoding` would make it the first, and `server.address()`
`AddressInfo | string | null`, because of unix sockets and a server that is not
listening. This runtime implements none of those, so its types are narrower and
accurate, and a program written against them is rejected by `tsc --strict`.
That has bitten three times. `tests/extensions/http_server.ts` and its
`.reference.ts` differ by exactly one annotation for this reason. Building
`setEncoding` makes the chunk union honest rather than an artefact and lets the
two converge, which is the argument for doing it early.

**A listener may destroy the emitter it is on.** `server.close()` inside a
`listening` listener frees the list `tsi_emit` is walking. `runtime/emitter.c`
snapshots the list and retains each closure for the duration, which also gets
node's semantics right: a listener added during an emit does not run in it, one
removed still does, because node clones its handler array. Any new emitter uses
`tsi_listen`/`tsi_emit`/`tsi_listeners_free` and gets all of that; writing a
second list is how those four rules stop agreeing.

**The cycle a listener makes is handled by the terminal state, not by weak
references.** `socket.on("data", c => socket.write(c))` is a reference from the
socket to itself and is what every echo server in node looks like. The
listeners are released when the object reaches its terminal state rather than
when its count falls, so the closures let go then. `crates/tsllvm/src/api/events.rs` used to
say this waited on weak references; it does not. `tests/leaks/net_events.ts`
and its three neighbours measure it.

**A numeric host must not go to the thread pool.** `net_start` resolves nothing
for an address, which is what node does. Sending it to the pool cost a thread
hand-off each way on every `listen` and every `connect`, and made the order two
servers bind in a race. Fixing that immediately broke the opposite thing:

**No event may fire on the turn that caused it.** With the bind synchronous,
`net.connect` could complete before the program registered its listeners, which
is the line after. The connect now always goes through the poller even when
`connect()` succeeded outright, which defers it for nothing. `listening` is
still emitted synchronously from `listen`; every ordinary shape registers
first so it works, but `server.listen(0, cb); server.on("listening", cb2)`
misses `cb2`. Deferring it needs a next-tick primitive the runtime does not
expose.

**The poller's interest is one answer, so every state that wants a descriptor
has to be in it.** Registering a `data` listener while a socket was connecting
replaced the write interest the connect was waiting on, and the connect was
then never reported. `events_sync` asks about `connecting` first for that
reason.

**A record's fields are laid out alphabetically and enumerated in the order
they are written.** `crates/tsllvm/src/api/record.rs` carries both halves and `abi-check`
compares the layout against the C struct, because writing the struct in the
printed order is silent memory corruption rather than a build failure.
`Srv` is where the two visibly differ. Every field pins `Repr::F64`, or
representation selection could make a `number` an `i64` under the struct.

**Read the answer, not the documentation.** Node's own docs say `resolveMx`
answers `{ priority, exchange }`; node 26 answers a `type` as well, in all
three of its APIs, and `resolveSoa` answers a `type` that is always
`undefined`. Both are observable through `console.log` and `Object.keys`. Every
record in `crates/tsllvm/src/api/record.rs` was written from what node printed.

**A `const` is bound before its initializer is typed, and held in a cell.**
`const server = http.createServer((req, res) => { ... server ... })` is how
node's documentation writes every example. Three things make it work: the type
is recorded first, from the annotation or from `predicted_ty`; the variable is
boxed because a closure captures the binding and the value is not there yet;
and the cell is made **before** the initializer runs, because making it after
means the closure captured the empty slot and the assignment replaced it. That
last one was a segmentation fault rather than a wrong answer, and the comment
above the code claimed it was already true.

**`--rc-check` cannot see a leak.** It traps on a count that goes wrong, and a
reference that is never released is not one: nothing goes wrong, one thing just
never comes back. `--stats` at two sizes is what finds those, which is what
`tests/leaks/` is and why every new surface adds one. Three leaks in this
work were found that way and none of them any other: a bare `catch` dropping
the exception it caught, `net.connect` never releasing the promise its name
lookup made, and a discarded `listen` promise.

## How to know it worked

`just ready`, and each gate on its own when you know what your change can
break. The numbers to hold, from the last full run:

```
test.sh          all green
conformance.sh   83 programs, identical under bun and node 26.8.1
rc-test.sh       133 programs agree, 0 failing
reproducible.sh  392 compilations over 3 runs each
abi-check        591 helpers, 4 layouts, 6 records, 18 events, 708 members
clippy           clean, and it is denied rather than warned
```

Every new surface adds a case under `tests/conformance/` where all three
engines can run it, under `tests/extensions/` with a `.reference.ts` where
they cannot, and one under `tests/leaks/` if it allocates. A benchmark that
does not certify the engines did equal work is not a benchmark.

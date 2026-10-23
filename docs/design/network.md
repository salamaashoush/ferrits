# Sockets, events and WebSockets

Node's networking is event-shaped: a server hands a socket to a callback, a
socket hands bytes to a `data` listener, and the order the listeners were
registered in is part of what a program observes. That shape exists because a
JIT on one thread had no other option, and it is the opposite of what compiles
well: a name looked up at run time, an arguments array built per emit, and a
state machine spread over closures that share the object. This area is how
that surface is built here anyway, for `node:net`, `node:dgram`, `node:http`'s
server and client, the `ws` package's server, WebSockets, server-sent events
and `EventTarget`, without the general `EventEmitter` under any of it. The one
decision the rest follows from is that **an event's listener signature is a
function of the receiver's type and the name written at the call**, both of
which the compiler can see. Every builtin emitter has a closed set of event
names, so `on("data", f)` is a store into a known field with a listener type
decided before the program runs; where the standard fixes the signature instead
of the name, which is what `EventTarget` does, the set may be open. The
promise-shaped surfaces beside these, `net/promises` and `dgram/promises`, are
this project's own and are the ones that monomorphise; the event loop and the
socket layer they all sit on are [io.md](io.md)'s.

## Two socket shapes, and why one surface cannot say both

A `net/promises` `Listener` and `Socket` and a `node:net` `net.Server` and
`net.Socket` are one runtime object, a `TsWatch`, under four types. The split
between the two halves is node's own between `fs` and `fs/promises`, and the
reason they cannot be one type is not taste. A promise-shaped socket is read
when the program asks and an event-shaped one whenever there are bytes, so
`write` answers a promise on one and a boolean on the other, and a single
surface cannot say both. Mixing them is a type error rather than something the
runtime refuses at the call; `const s: net.Socket = await connect(...)` is
"expected `net.Socket`, found `Socket`" from `tsllvm check`. The same pair
exists for datagrams, where `dgram/promises`' `UdpSocket` and node's
`dgram.Socket` are two types over one descriptor, and where a datagram
delivered to a listener and one answered to a caller are two readers the
runtime would otherwise have to interleave.

`net/promises` is `listen(port, host?)` and `connect(port, host?)`, answering a
`Listener` with `accept`, `close`, `port`, `address` and `fd`, and a `Socket`
with `read(buf)`, `write(buf)`, `shutdown` and `close`. A read fills the
caller's own `Uint8Array` where it lies and answers how many bytes arrived, so
it costs no copy; a write is every byte or an error, so the partial write a
stream socket is entitled to is the runtime's problem. `dgram/promises` is the
same shape for a datagram: `bind(port, host?, reuse?)`, `receive(buf)`,
`sendTo(buf, port, host)`, and the sender of the last datagram left on the
socket as `senderAddress` and `senderPort`, because one receive may be
outstanding at a time and there is therefore never a question of which datagram
is being asked about. `sendTo` parses a destination that is already an address
on the loop thread and sends it in the same turn; only a name costs a resolver
and a thread hand-off, which is what lets `node:dns` be built on this socket
without going through a lookup to reach a resolver's address.

Both of this project's modules bind loopback by default, and `listen(0, "")`
is how a program asks for every interface in as many words: a server that
answers the whole network by accident is a worse mistake than one that has to
be told to. Node's own `dgram.Socket.bind` binds every interface, because that
is node's surface and node's default; the safer one lives under the name that
is this project's to decide. **Nothing on a node module is a name node does not
have.** `net/promises` and `dgram/promises` are separate modules for that
reason, and the one place this slipped, a `port` property on `net.Server`
where node has `address()`, is gone.

`node:net`'s own event surface is `createServer(listener?)`, `server.listen`,
`server.address()`, `server.close()`, and `listening`, `connection`, `close`
and `error` on the server; a socket has `data`, `end`, `close`, `error`,
`drain` and `connect`, with `write` answering node's boolean (whether the
caller may keep writing without waiting for `drain`, not whether the bytes have
gone), `end`, `destroy`, `address()` and the six address properties.
`net.connect` and `createConnection` are one function, as they are in node,
and answer a socket before it is connected that says so through `connect`,
which is the whole difference from `net/promises`, where the promise is the
report; both take `{ port, host, noDelay, keepAlive, keepAliveInitialDelay,
timeout }` written out as well as the positional form. `once`, `off` and
node's `addListener` and `removeListener` aliases are built; several
listeners on one event run in registration order. A `data` chunk is a
`Buffer`, the same object a `Uint8Array` is under the type whose `toString`
is the text, which is what `data += chunk` in every node program depends
on. `write` takes a string or bytes and a callback, answers node's boolean,
and what the kernel would not take is held and sent as the socket drains,
with `drain` when it has; `end` waits for those bytes before the FIN and
`finish` says it went. `pause` and `resume` take the socket off the poller's
read side and back; `setNoDelay`, `setKeepAlive` and `setTimeout` reach the
descriptor and the idle clock, `timeout` firing and nothing else; `close`
carries `hadError`; and `bytesRead`, `bytesWritten`, `readyState`,
`connecting`, `pending` and `destroyed` are the readings. A name that
resolves to several addresses is tried at each until one takes, and refused
at all of them is node's `AggregateError`. `tests/conformance/net_server.ts`
is a program written entirely against node's surface, which is why it is a
conformance case rather than an extension: bun and node run the same bytes
and all three agree.

`net.isIP`, `isIPv4` and `isIPv6` are pure text and live in `runtime/addr.c`,
a unit of its own because none of it opens a descriptor. A helper defined in
`net.c` is marked `LOOP` and drags `ts_run_loop` and everything it roots into
any program that calls it, so a command-line tool validating an address would
otherwise link the poller and the thread pool for three string comparisons. The
grammar is node's rather than the platform's, and the difference is not
cosmetic at either end: `inet_pton` accepts a leading zero on some libcs and
reads `0177.0.0.1` as octal on others, where node answers 0 for both, and no
libc accepts the `%zone` suffix node's own regular expression does, so
`::1%eth0` would be 0 here and 6 there. What node accepts is written out as a
parser of RFC 4291's shape: at most one `::`, eight sixteen-bit groups counting
a trailing dotted quad as two, and eight exactly when there is no `::` at all.

## The cycle every echo server makes

`socket.on("data", c => socket.write(c))` is what every echo server in node
looks like, and it is a reference from the socket to itself: the socket holds
the listener, the listener holds the closure, and the closure captured the
socket. Reference counting frees everything except a cycle, and the answer
here needs no weak reference. **The listeners are released when the object
reaches its terminal state rather than when its count runs out.** A socket
that closes frees its lists, the closures let go of the socket then, and the
count reaches zero the ordinary way. `tests/leaks/net_events.ts` holds it:
built with `--stats`, `live=` on the last line has to be the same at 500 turns
and at 1,000, and the same fixture exists for `dgram`, `http`, WebSockets, SSE
and `EventTarget` under `tests/leaks/`. `just leaks` is the gate.

That terminal state is also what a general emitter over a user class does not
have, which the section on `EventEmitter` below comes back to.

A related shape is a name used inside its own initializer's callback, which is
how node's documentation writes every server it has:
`const server = http.createServer((req, res) => { ... server.close() ... })`.
Three things have to be true for that to compile and run. The binding's type is
recorded before the initializer is typed, from the annotation or from what the
table says the call answers. The variable is held in a cell rather than copied,
because JavaScript captures the binding and the value is not there yet. And
the cell is made before the initializer runs rather than after, which is what
makes the closure's capture and the assignment the same storage; making it
afterwards was a segmentation fault rather than a wrong answer.
`tests/conformance/net_self_reference.ts` pins it.

## The listener lists: `runtime/emitter.c`

`runtime/emitter.c` is the half of `node:events` that has nothing to do with
what is emitting: a list per event, appended in registration order, with
`once`, `off` and the standard's handler attribute. `net.Socket` was the first
to need it, `dgram.Socket` was the second, and the second is the reason it is a
unit of its own rather than a copy: three emitters keeping their own lists
would be three places for the rules below to stop agreeing. What stays with
each emitter is which events it has and when they fire, both of which are
irreducibly its own; `net`'s read loop and `dgram`'s `rinfo` are not the same
code and should not be. The unit owns no descriptor, leaves no work on the
loop, and exports nothing under `ts_`, so a program that registers a listener
links no poller through it.

The rules, each of which is easy to get subtly different in a second copy:

- Listeners run in the order they were registered, which is observable:
  `on("listening", a)` before a `listen` callback `b` has to run `a` first.
  The list is appended to, never pushed onto.
- A `once` listener is unlinked before it runs, so one that makes the same
  event fire again cannot see itself still registered.
- `off` matches by function identity and removes the first match, so a lambda
  written at the `off` call removes nothing, there and here. It answers
  whether anything was removed, which is what node's
  `diagnostics_channel` `unsubscribe` reports and every other caller ignores.
- A listener may register another, remove another, or take the emitter down
  while the list is being walked. The walk snapshots the list and holds each
  closure for its duration, because `server.close()` inside a `listening`
  listener frees the list underneath, and following `next` afterwards read
  freed memory. Node clones its handler array for the same reason: one added
  during an emit does not run in it, and one removed during an emit still does.

A registration carries a mode and a shape. The mode is `on`, `once`, `off` or
the setter, passed by the compiler so that there is one helper per event rather
than four. The setter is the standard's `ws.onmessage = f`, which replaces
whatever the last assignment put there *in place*, keeping its position in the
list. Assigning twice therefore does not deliver twice, and an
`addEventListener` either side of it keeps its order. The shape is which calling convention the
closure was compiled under: `TS_SHAPE_ARGS` takes the event's arguments
positionally, which is `ws`'s and node's, and `TS_SHAPE_EVENT` takes one event
object, which is the standard's. **One list holds both spellings**, because a
program that mixes `on("message", ...)` and `addEventListener("message", ...)`
has to see its listeners run in the order it registered them, and the
specification requires it. Under the standard's shape registering one function
twice for one name registers it once, where node's `EventEmitter.on` appends;
that is why the rule is keyed on the shape rather than being a mode.

Arity is a property of the event and is fixed. `close` takes none, `data`
takes a chunk, and a datagram's `message` takes the bytes and where they came
from. An `EventSource`'s `message` takes three, the data, the name the server
chose and the id it carried, which is the widest event there is. A closure is
called through a pointer, so the count has to be the one the type declared and
not the one the source happened to write. The checker pads a lambda's
parameters for exactly that reason, and an emit with more than three arguments
traps rather than guessing a calling convention. Arguments that are not
pointers get a shape of their own, because a `boolean` is an `i1` and a
`number` is a `double`, and neither travels in the register a pointer does.
`tsi_emit_data(bytes, bool)` is a WebSocket's message, `tsi_emit_close(double,
reason)` its close, `tsi_emit_num` a worker's message or exit code, and
`tsi_emit_bool` a `postMessage(true)`. Keeping the call through the pointer at
the type the callee was compiled as is what a control-flow-integrity check
looks at.

An emit that has to serve both shapes takes four hooks: a constructor for the
event object, its release, and a phase callback. The object is built at the
first listener that wants one and shared by the rest, so an emit that reaches
only positional listeners allocates nothing and takes the direct call it always
did; `stopImmediatePropagation` stops the positional listeners too, because
they are the same object's and the standard stops all of them. Building the
object is the caller's, because what it is differs per event, and the walk is
this unit's, because its rules do not.

## An event's signature is decided at compile time

`crates/tsllvm/src/api/event.rs` is the table a run-time lookup would otherwise
be. Node's `EventEmitter` keeps `_events`, an object from name to listener;
`emit` finds the entry and hands the listener whatever `emit` was passed. None
of that survives being typed. Here the name at a call is a string literal, the
receiver's type is known, and the pair decides the listener's signature, so a
row is a surface, a name, which spelling it is, a rule for the parameter types
and the runtime helper that stores the listener:

```
args "net.Socket.prototype" {
    data(Bytes) = "ts_socket_on_data";
    ...
}
dom "WebSocket.prototype" {
    message(MessageEvent) = "ts_ws_add_message";
    ...
}
```

`args` is the positional spelling and `dom` the standard's; one surface may
have both, and `WebSocket` does, as separate rows because the listener types
differ. The parameter rule is a function rather than a list because some
parameters are records, which have to be interned into the program's own shape
table before they are a type. Two are functions of the receiver: a
`Readable`'s `data` carries whatever that stream's chunks are, and a
`MessagePort`'s `message` carries what the other end was declared to send
([threads.md](threads.md)). `set` names a helper per event rather than a slot
number, because a slot would be a constant on this side and a constant in C
with nothing comparing them; a named helper is checked by `just abi`, both that
it exists and that it takes the emitter, the listener, the mode and the record's
counting pair. An empty `set` is this table's `Todo`: a `Worker`'s `error` and
`messageerror` are rows with no helper, which reads as declared and not built,
where a name absent from the table reads as "`Worker` has no `error` event",
a claim about node that would be false.

`crates/tsllvm/src/build/lower/event.rs` is the one lowering behind `on`,
`once`, `off`, `addListener`, `removeListener`, `addEventListener` and
`removeEventListener` on every surface, five node names over two operations.
It reads the literal, finds the row, types the lambda against the row's
signature, and emits a call to the row's helper with the emitter, the closure,
the mode and the counting pair for whichever parameter is a record, which the
runtime needs because it builds that value and cannot name the shape it built.
Nothing about sockets is in it, so `dgram.Socket` and `http.Server` register
listeners exactly as `net.Socket` does, each contributing rows rather than a
copy of the code.

Two refusals fall out of the design and both name what they refuse. A name
that is not one of the surface's is a compile error listing the ones that are:
`s.on("frobnicate", ...)` on a `net.Socket` answers "`net.Socket` has no
`frobnicate` event. One of `data`, `end`, `close`, `error`, `drain`,
`connect`". And **the event name has to be a literal**: `s.on(name, ...)` with
`name` a variable answers "an event name has to be written out here, because
it is what decides the listener's parameters", followed by the same list. A
computed name has no decidable listener signature, which is the rule the rest
of this compiler follows and is what makes the table usable at all.

`node:events` itself is the general one, and it is TypeScript rather than
this table: `lib/node/events.ts`, a `NODE_SOURCES` row for `node:events` and
`events`. The open set of names a user emitter has is typed the way
`@types/node` has modelled it since node 20, the events declared in the
type, `class S extends EventEmitter<{ data: [Uint8Array]; close: [] }>`, and
an emitter declared with no map takes any name and any arguments, its
listeners `(...args: any[]) => void`. The class keeps a list of listeners per
name in a `Map` and walks a copy of it per `emit`. The rest is in the order
node's `lib/events.js` has it. `newListener` comes before a listener is added
and `removeListener` after it is gone, and a `once` is a wrapper
`rawListeners` answers. `errorMonitor` hears an `error` first, and an
unhandled one is thrown. The listener limit's warning names
`this.constructor.name`, and `eventNames` is in `Reflect.ownKeys` order:
array indices, then strings, then symbols. `once` and `on` are functions of the module and statics of the
class, the same function objects, and `on` listens from the call: its
iterator is a class of the module that `for await` walks by the iterator
protocol and closes through `return()` at a `break`.

What making it a library cost was compiler mechanisms rather than anything
about events: a generic method answering the receiver's class for `this`,
`instanceof` over a generic class asked of every instantiation, a generic
class's statics shared by one home instantiation, a literal method's
contextual `this`, `apply` over a tuple, and the iterator protocol. The
builtin emitters keep their closed tables; how one of them is also an
`EventEmitter` a program can pass where one is wanted is
[the plan](../plans/node-http.md)'s next step.

## `dns`: a stub resolver rather than c-ares

`node:dns/promises` has two halves that answer different questions, and node
draws the same line: programs depend on which side they are on, so the two are
not one member with a flag. `lookup` is `getaddrinfo` on a pool thread. It
answers what this machine is configured to believe, which includes
`/etc/hosts` and whatever else nsswitch names, applies the search list and
`ndots` itself, and is what `net.connect` and `fetch` resolve through. What it
answers is `{ address, family }`, a record the runtime lays out: sixteen bytes
holding a pointer and a double in every program there will ever be, so
`ts_alloc` and two stores is the whole of it. The one thing the runtime never
learns is which shape it built, because a shape's id is interning order and
varies per program, so the counting operations arrive as an argument the
compiler emitted at the call. `just abi` compares the layout in
`crates/tsllvm/src/api/record.rs` against the struct in `runtime/dns.c` rather
than trusting either. The fields are ordered alphabetically and not in the
order either side writes them, which is the mistake that would otherwise be
silent memory corruption. `lookupService` is `getnameinfo` on the same pool,
an address and a port back to a host name and a service name, with the address
parsed rather than resolved so that a name there is an argument error and not
a second lookup, which is node's rule too.

`lookup` is in both modules and is one member. Its second argument is node's
`integer | Object`: a family, or the options `family`, `hints`, `all`, `order`
and `verbatim` written out at the call. `all`, `order` and `verbatim` are read
as the literals they are, the first because it decides whether one record is
answered or a list and the other two because they pick an order the call is
told; `family` and `hints` are values, and node's checks on them are made where
node makes them, as a `TypeError` at the call in node's words, in both forms.
`dns.lookup` is the `dns/promises` call with the callback as its reaction,
handed `(err, address, family)`, the record's two fields rather than the
record, or `(err, addresses)` where `all` was written `true`. A host that is
already an address is answered as it was written, with no resolver asked and no
family applied to it, and is settled before the call returns. Under the
callback form that is node's `process.nextTick`, so a callback whose answer was
already in hand when it was registered joins the tick queue in the order it was
registered rather than the microtasks (`tests/conformance/dns_lookup.ts`).
`dns.ADDRCONFIG`, `dns.V4MAPPED` and `dns.ALL` are read from the runtime, which
answers the platform's own `AI_*` numbers out of the headers its `getaddrinfo`
call is compiled against, so the platform is the one being compiled for.

What the callback's parameters are typed as is the table's hint after the host
alone or after a family, and the check stage's answer after an options object,
from the overload `tsc` picks off `all`: a hint is handed types rather than
what was written. What is left of that is one import form. The check stage has
no type for `import dns from "node:dns"`, having no synthetic default for a
declaration with no default export, so under that import an unannotated
callback after an options object is refused and asks for its annotation.

`resolve4`, `resolve6`, `resolveCname`, `resolveNs`, `resolvePtr`,
`resolveTxt`, `resolveMx`, `resolveSrv`, `resolveSoa`, `reverse`,
`getServers` and `setServers` go to the configured nameservers on the wire,
through a stub resolver in `runtime/dns.c` rather than through c-ares, which
is what node vendors. It reads `/etc/resolv.conf` once, up to three
`nameserver` lines in any of the four forms node accepts, with glibc's defaults
of a five-second timeout and two attempts where the file's `options` line
names neither. Nothing else in the machine's configuration is read: the search
list and `ndots` belong to `lookup`, and applying them here as well would make
the two halves answer differently for the same name.

The one structural decision is **one socket per configured server, shared by
every query that asks it**. A socket per query was the obvious shape and costs
nine syscalls each: a `socket`, two `fcntl`, a `connect`, a `send`, an
`epoll_ctl` to arm, a `recv`, an `epoll_ctl` to disarm and a `close`. Shared, a
query costs the `send` and its share of a `recv`, and a batch of thirty-two
arms the poller once. That is what c-ares does, and it is most of the
difference between matching node here and beating it; the price is that an
answer has to be matched to its question by transaction id, and the socket
being connected to one server is what still makes the kernel drop anything
that did not come from it. The descriptor is registered only while a query is
outstanding, so an idle resolver holds the loop open for nothing. One attempt
is one datagram and one timeout; a server that does not answer moves to the
next, running out of servers starts the next round, and running out of rounds
is `ETIMEOUT`. A `send` the kernel refuses moves on at once rather than waiting
out the timeout, which is what makes a dead first nameserver cost nothing.

The message is RFC 1035's, read with the length in hand. A compressed name is a
back-pointer into the same buffer, so one that points forward or at itself is a
loop, and a record claiming more bytes than arrived is a read past the end;
both are what a hostile answer looks like and both are refused rather than
survived by luck. Every query carries EDNS0 asking for a 4,096-byte answer,
because without it anything over 512 bytes is truncated and a TXT or NS answer
of any size passes that easily. An answer that is truncated even so is failed
with `EBADRESP` rather than read partially: retrying over TCP is what node does
and is not built, and the records that did fit would answer a question nobody
asked. Six of the members are one helper with the record type passed as a
constant the source never wrote, which is what `Arg::Const` in the table is
for, so the query is built in one place rather than six. `resolveTxt` answers
an array per record rather than a flat list, because where one TXT record's
character-strings were split is part of what was published. `resolveSoa` is the
one whose promise carries the record itself rather than a list of one, which is
what node answers.

`benchmarks/dns/run.sh`, medians in milliseconds of the inner loop, every
engine on its own fastest path, `--release`: tsllvm 14, bun 42, node 62.

## `dgram`'s own surface

`dgram.createSocket("udp4")` answers node's `dgram.Socket`: `bind`, `send`,
`close`, `address()`, the four socket options and the two membership calls,
and `message`, `listening`, `close` and `error` listeners. The `message`
listener is handed `(msg, rinfo)`, the bytes and a `RemoteInfo` record, which
is the one event on any surface handed two arguments and is why `tsi_emit`
takes a count rather than a flag. The record is laid out by the runtime under
the same rule `dns.lookup`'s is. `setBroadcast`, `setTTL`, `setMulticastTTL`
and `setMulticastLoopback` answer nothing and throw nothing, because a kernel
that refuses one leaves the socket as it was; `addMembership` and
`dropMembership` answer whether the kernel took it, because a group that could
not be joined is a socket that will hear nothing, which is worth knowing at
the call.

`benchmarks/dgram/run.sh`, the same method, a ping-pong: tsllvm 278, bun 533,
node 547. `benchmarks/net/run.sh`, a TCP echo through `node:net` with one file
for all three engines because the surface is node's own on each: tsllvm 201,
bun 383, node 397. All three scripts run under `just bench`.

## `http.createServer` is an adapter, and its framing is node's

`node:http`'s server is genuinely an adapter over `serve`, the handler-shaped
server [http.md](http.md) describes, and nothing under it is a second server.
`createServer(listener?)` registers a `request` listener; the listener is
handed an `IncomingMessage` to read and a `ServerResponse` to fill in, and the
promise that `end` settles is the one `serve`'s parking, ordering and batching
already knew how to wait on. The server's events are `request`, `listening`,
`close`, `error` and `upgrade`; the message's are `data` and `end`, which is
how node's surface reads a body, with the chunk a `Uint8Array` because node's
`Buffer` is a subclass of it that is not built and the bytes and the methods
are the same under the name they actually have. `listen(port, host?, cb?)`
answers the server so registrations chain, reports the bind through the
callback or `listening` rather than through what it returns, and hands over no
reference of its own: the program already holds one. `https.createServer` is
the same server with a TLS context on it ([crypto.md](crypto.md)).

The framing is node's, which is the part that is easy to get almost right, and
it is decided the way node decides it even though the bytes leave differently.
Node's head is on the wire by the time `writeHead` or the first `write`
returns, so `end(body)` on its own is the only case where the length is known
when the head goes: it sends a `content-length`. A `write` before `end`, or a
`writeHead` that named no `content-length`, means the head went out without
one, so the body is chunked, one chunk per `write`, with the boundaries the
program made. This server buffers the whole response and sends it in one write
at `end`, which is what lets a response be one syscall, but `ts_res_head_written`
and `srv_chunk` in `runtime/http.c` record the same decision at the same moment
node makes it, so the bytes on the wire are node's. `tests/extensions/http_server.ts`
reads them off a raw socket rather than through a client, because a client
would hide exactly that. Two refusals follow from the one-write design and both
say why. `flushHeaders` has no head to send early, and a no-op would make
`headersSent` say the head had gone when it had not. `appendHeader` would make
`getHeader` answer `string | string[]` for that name, a union that would change
what every other `getHeader` in the program answers, and `setHeader(name, a +
", " + b)` is the join written where the program means it.
`setEncoding` on the message is refused for a reason that is this area's.
It decides the type of the `data` listener's parameter, and that listener was
compiled before the call runs. `new TextDecoder().decode(chunk)` is the string
at the point the program wants one. `writeHead` takes all three of node's
shapes, a status, a status and a reason, and either with an object of headers
written out at the call.

`req.socket` and `res.socket` are one `net.Socket` per connection, a view
over the descriptor the server keeps owning: its addresses, its options and
`destroy` are the connection's, its `close` fires when the connection goes,
and reading or writing through it is refused by name, the server owning the
readiness. `close()` on the server is node's: no more connections are
accepted, the idle ones close now and the busy ones once they have answered,
and `close` fires when the last has gone, which the callback is a one-time
listener for; `closeAllConnections` and `closeIdleConnections` are the two
halves as calls. A response's `finish` is its bytes leaving and `close`
follows, then the request's; a request cut short by its peer reports
`aborted`, `error` for a listener that asked, and `close`. The `Date` line is
capitalised, as node writes it. The server's timeouts are node's socket
timer as a sweep a second over the open connections: an idle keep-alive
connection is closed after `keepAliveTimeout` and the second of slack node
adds, which is also what the `Keep-Alive` line advertises; a busy one quiet
for `timeout` reaches the server's `timeout` listener with its socket, or is
closed where there is none; and a head or a request past `headersTimeout` or
`requestTimeout` is answered 408. `connection` is handed the same socket.
`tests/conformance/http_server_timeouts.ts` holds the four.

`upgrade` is the event that stops a request being one. The listener is handed
the request that asked and the `WebSocket` it became, and the connection is
finished with: the descriptor, the record layer and the bytes read past the
request all move to `runtime/ws.c`, and `http.c` never looks at a WebSocket
again. That handover is the whole of the boundary between the two files, and
the next section is what happens on the other side of it.

## The client's two heads

`http.request(url, options?)` and `http.get`, and the `https` pair, are node's
own client: the program is handed a `ClientRequest`, writes into it, ends it,
and is told the answer through a `response` event carrying an
`IncomingMessage`, with `error` for a connection that never answered. Those two
events are the surface's whole set, which is why this needed no general
emitter and was the first surface to show that it did not. `fetch` is the Web
one, and `runtime/httpc.c` is the one implementation of both: a request
writer, a response parser over the same picohttpparser the server reads
requests with, and a pool keyed on scheme, host and port so a burst is one
connection rather than one each. What is inside a request and a response is
[http.md](http.md)'s.

The two write different heads and both are node's, read off node 26 through a
raw socket rather than out of its documentation, because the documentation does
not say what goes on the wire and a server that echoes what it was sent makes
every difference observable (`tests/extensions/fetch.ts` is that server).
`fetch` writes the connection's own fields first and folded, `host` and
`connection`, then what the program wrote, then its defaults, then
`content-length` last. Its defaults are four that are skipped where the program
wrote its own, `accept: */*`, `accept-language: *`, `user-agent: node` and
`accept-encoding: gzip, deflate`, and one that goes out either way,
`sec-fetch-mode: cors`; a request that asked for `accept: text/event-stream`
therefore carries that row and not a second one saying `*/*`, which is the
case an `EventSource` turned up. `http.request` writes what the program set
first and then `Host`, `Connection` and `Content-Length` capitalised, and adds
nothing. Neither order is required by anything; both are what node does.

## WebSockets on the socket layer that exists

RFC 6455 is built at both ends in `runtime/ws.c`, and nothing was vendored for
it: the handshake is one SHA-1 and one base64, both of which BoringSSL already
provides for `node:crypto`, and the framing is a two-byte header, a length in
one of three widths and a four-byte mask. What the HTTP server did not have
was the upgrade. A request carrying `Upgrade: websocket` hands its descriptor,
its record layer and whatever was read past it to `tsi_ws_adopt`, and
`tsi_watch_adopt` in `runtime/net.c` is the other half, a watcher over a
descriptor somebody else opened. A connection is then driven the way
`runtime/http2.c` drives a session: `ts_socket_read` and `ts_socket_write`
chained with `tsi_promise_continue`, so there is no second poller and no
second read loop, and `wss` is the same code with a record layer under it that
no line above the wire knows about. One function names `tls.c`, `ws_open_tls`,
for the reason `ts_fetch` is the one in `httpc.c`: the scheme is in the URL
and learned at run time, so a program that writes `wss` links the record layer
and one that writes `ws` does not. The client is `new WebSocket(url,
protocols?, options?)` with `ca`, `servername`, `rejectUnauthorized` and
`perMessageDeflate` the options it reads, and a name it does not is an error
naming it rather than one dropped; `binaryType`, `readyState`, `url`,
`protocol`, `extensions` and `bufferedAmount` are the properties, and
`send`, `close(code?, reason?)`, `terminate`, `ping` and `pong` the calls.
`send` decides the opcode at the call from whether its argument is a string or
bytes, because a text frame and a binary frame are different things a receiver
can tell apart.

**The event set is closed, and both spellings of it are built.** `ws`'s
positional spelling is `open()`, `message(bytes, isBinary)`, `close(code,
reason)`, `error(err)`, `ping(bytes)` and `pong(bytes)`, the message shape `ws`
has had since version 8. The standard's spelling, which is what node's own
`WebSocket` global has, is `addEventListener` and the `onopen`, `onmessage`,
`onclose` and `onerror` setters, handing an `Event`, a `MessageEvent`, a
`CloseEvent` and an `ErrorEvent`; `ping` and `pong` have no standard spelling
because the Web standard has no way to be told a control frame arrived. The
standard's half waited on `MessageEvent.data`, which is
`string | ArrayBuffer | Blob`, and `Ty::Sum` is now that union
([types.md](types.md)); which of the two binary shapes a frame arrives as is
the socket's `binaryType`, node's default being `"blob"`, so it is decided
where the value is read. Both spellings share one listener list per event, and
the event object is built inside the walk only where a standard listener wants
one. Reading a handler attribute back, `console.log(ws.onmessage)`, is declared
and not built: a listener list holds closures the runtime cannot hand back as
values.

What the protocol requires and what a naive implementation gets wrong are both
in `tests/extensions/websocket.ts` and its reference. A client masks every
frame and a server masks none, and each refuses the other's, an unmasked frame
reaching a server being a protocol violation rather than a leniency. A control
frame is never fragmented, and an incoming ping is answered whether or not
anything is listening. A text message that is not valid UTF-8 fails the
connection rather than being substituted, and a length written in other than
its shortest form is a protocol error. The end that *started* the close
handshake is the end that closes the connection while the other waits, which is
what puts the two `close` events in node's order rather than the reverse.
`close` starts that handshake; `terminate` closes the connection now, and both
ends see 1006 because there was no code on the wire, which is what a server
does to a client that has stopped answering pings.

One divergence is a decision of this runtime's and is written down in
`runtime/ws.c`: a message past 128 KiB goes out as 64 KiB continuation frames
here and as one frame in `ws`. Fragmenting is optional and every conforming
peer reassembles, so this is a choice: a message the size of a file starts
sending before the last of it has been framed, and the continuation path is
exercised by every program that sends one rather than only by a peer that
happens to fragment. A program that sets `maxFragments` low and talks to this
runtime's own client therefore trips a bound that `ws` talking to `ws` would
not. The default of 16,384 fragments is four hundred times past what
`maxPayload` allows, so nothing reaches it by accident. A compressed message is
never fragmented, because fragmenting one means a flush per fragment, which is
most of what the extension saves.

## A server in the `ws` package's shape

Node has no WebSocket server at all: `http.createServer` plus an `upgrade`
listener hands a program a raw socket and leaves RFC 6455 to it, so what every
WebSocket program in node is written against is the `ws` package, and
`new WebSocketServer({ port })` is the shape it has. That name is a global here
and is also what `import { WebSocketServer } from "ws"` resolves to: `"ws"` is
in `MODULES` beside the node ones, so a program pasted out of an application
compiles without an edit, and `WebSocket` comes out of it too. There is no
name here whose behaviour node's decides, so the option bag was read off `ws`'s
own `doc/ws.md` and its sources rather than guessed, because an application
that sets one of these and behaves differently here is a divergence whatever
the name did.

It is an `http.Server` with a hook on its upgrade rather than a second accept
loop, so everything a connection costs is already paid there, and what the
server adds is three things. `path` decides the target it answers on, compared
up to the query against the request's target where it lies in the loop's read
buffer, a `memcmp` and no allocation; a handshake for another target is
answered 400 before a socket is made for it. `clients` is a `Set` of the open
sockets, built the first time a program asks for one. The runtime's own list is
a pointer on each socket and one on the server, so a server that broadcasts
through a list of its own pays no hash for a connection. `clientTracking:
false` leaves `clients` empty rather than absent, the property being a `Set` in
`ws`'s own declarations. And `connection` is handed `(socket, request)`, which
is `ws`'s order and the reverse of `upgrade`'s, deliberately: a program that
only wants the socket writes one parameter, and the request is what a program
routing on the target or reading a cookie off the handshake asks for. A plain
HTTP request to a server that binds its own port is answered 426 Upgrade
Required, which is the answer `ws` installs a request handler to give. The
bind is a turn later than the constructor, and that is not decoration. node's
`listen` is always asynchronous and `ws` relies on it, while a bind for a
numeric host finishes inside the call here. Without the delay,
`wss.on("listening", ...)` on the line after the constructor would be
registered after the event it was waiting for.

`{ server }` takes the upgrades of a server the program already has and binds
nothing of its own, which is how an HTTP application and a WebSocket route
share a port and is the shape `ws` is used in far more often than `{ port }`.
It takes either server this compiler has, which are one `TsHttp` under two
types, node's own from `http.createServer` or `https.createServer` and the one
`serve` answers. A handshake is taken before the handler or the `request`
listener sees it either way, so pages and sockets share a port whichever shape
was written. A `wss://` server is `https.createServer` with the same attachment
on it. Several may attach to one server, walked in attachment
order, the first whose `path` and `verifyClient` take the handshake getting
it; that is what `ws` reaches `noServer` and `handleUpgrade` for, and written
this way it needs no `Duplex` to pass around. `close()` on an attached server
stops taking upgrades and leaves the site up, which is what `ws` does;
`close()` on one that bound its own port closes the sockets it has open, which
is the same decision `Server.close` made one layer down.

The rest of the bag: `verifyClient` runs before there is a socket, so a
handshake it refuses is a 400 and no `connection` event, and it is handed the
request, which is where a token, a cookie or an `authorization` field is read
from. `handleProtocols` is asked which of the subprotocols a client offered
this server takes, where without it the first is chosen. `maxPayload`,
`maxFragments` and `maxBufferedChunks` are the three bounds a peer is held to.
The whole reason any of them exist is that without them the other end decides
how much memory this process uses. They are, in order: what one message may be
as one frame or several, how many frames one message may be made of, and how
many reads may arrive without a whole frame coming out of them. The second and
third are what answer a peer that sends a million empty continuations or
dribbles a byte a read, neither of which `maxPayload` sees. `closeTimeout` is
how long the close handshake is waited for before the connection is taken
down, which is the one way a program that closed everything still did not
exit. `autoPong`, `skipUTF8Validation`, `allowSynchronousEvents`,
`clientTracking` and `backlog` are each a flag with an effect, and
`terminate`, `shouldHandle` (the `path` compare on its own, for a program
routing upgrades by hand) and `address()` are the rest of the surface a
deployment touches.

Two of the defaults matter as much as the values, and they are the compiler's
rather than the runtime's. `ws` documents a number for each bound and a zero
that turns it off, and the two are not the same answer. The runtime cannot tell
a zero a program wrote from one nobody did, so
`crates/tsllvm/src/build/new.rs` supplies `ws`'s number where nothing was
written and passes a written zero through: 104,857,600 bytes for `maxPayload`,
16,384 for `maxFragments`, 262,144 for `maxBufferedChunks`, and 30,000 ms for
`closeTimeout`. The checker in
`crates/tsllvm/src/infer/call.rs` refuses an option name it does not know,
`port` and `server` together, and a spread, before the lowering reads any of
them.

Two options are refused with the reason rather than being ignored, and the
compiler's message is the reason. `noServer`: "a server that binds nothing is
only useful with `handleUpgrade`, which takes the `Duplex` node's `upgrade`
event hands over; this one hands over a `WebSocket`, so there is no socket of
that shape to pass it. Several `{ server, path }` servers on one `http.Server`
are what `noServer` routes between, and they are built". `WebSocket`, the
option naming a class to instantiate: "the socket a connection answers is a
builtin type rather than a class, so there is nothing to extend and nothing to
name here".

## `permessage-deflate`

`perMessageDeflate` is the one option that changes what goes on the wire, and
it is built over the zlib-ng already vendored for `node:zlib`
([crypto.md](crypto.md)). RFC 7692 is a raw deflate stream per direction held
open across messages: a message is deflated, flushed, and the four bytes of
empty stored block a flush ends with are dropped, which the reader appends
back before it inflates; the first frame of a compressed message carries RSV1
and its continuations do not. The server takes `true` or the parameters
written out, `threshold` (1,024 bytes by default, under which a message goes
uncompressed), `serverNoContextTakeover`, `clientNoContextTakeover`,
`serverMaxWindowBits` and `clientMaxWindowBits`, and a name that is not one of
the five is an error naming it; a client's `perMessageDeflate` is only whether
the handshake offers the extension, the parameters being the server's answer.
What the two ends settle is four parameters, and the pair that matters is the
two "no context takeover" flags, because keeping the window is what makes a
chat room compress well and giving it up is thirty-two kilobytes a connection
back. `WebSocket.extensions` answers what the two ends settled rather than
being declared and refused.

Measured against the real `ws` client on a 2,600-byte message: 2,733 bytes on
the socket without the extension, 223 with it, and 306 with both windows reset
and the server's bounded to twelve bits, which is the trade those parameters
are. `ws` negotiated, inflated and compressed against this server in both
directions without a change, and `tests/extensions/websocket_deflate.ts` holds
the protocol half of that. The bound on what a peer can make this process allocate
travels with the extension: `maxPayload` is checked on the inflated length
rather than the frame, because a kilobyte of zeroes is a few dozen bytes on the
wire and whatever the sender chose once it is inflated. A compressor that fails
is not a reason to lose the message; it goes out uncompressed, which every peer
can read. The persistent stream takes a flush from its caller, because this
extension ends every message with `Z_SYNC_FLUSH` where `CompressionStream`
writes `Z_NO_FLUSH` per chunk and `Z_FINISH` once, and the bytes on the wire
differ.

## Rooms, and what a broadcast costs

`publish` is not node's and is not `ws`'s; bun has it, and the reason to is
arithmetic. `wss.clients.forEach(c => c.send(m))` builds the frame once per
socket, and a server masks nothing, so those bytes are the same for every
recipient. `sock.subscribe(room)`, `unsubscribe`, `isSubscribed` and
`wss.publish(room, message)` build them once and answer how many sockets the
message reached, which the loop could not tell anyone; `publish` with no room
reaches every socket the server has open. A socket that negotiated
`permessage-deflate` and keeps its window is framed for itself, because what
it compresses against is everything it has already been sent; a room whose
sockets reset their window after every message all deflate the same input the
same way, so one pass serves the room.

Uncompressed that is bookkeeping and the measurement says so. Measured on this
machine, four thousand broadcasts of a four-kilobyte message to thirty-two
clients: 73 ms of processor through `publish` and 72 ms through `send` in a
loop, because framing once saves the header and the payload is copied per
socket either way. Compressed it is 9 ms against 256 ms, twenty-eight times
less, because the loop pays a deflate per socket and zlib-ng deflates at
84.4 MB/s at level 6 (`runtime/vendor/NOTICE`) where it copies at gigabytes.
bun's own figures put the same gap at twenty-six times, for the same reason.
The head comment of `tests/extensions/websocket_publish.ts` carries the
measurement beside the fixture.

The throughput measurement is against bun's own benchmark, `bench/websocket-server`
in bun's repository: a chat room of thirty-two clients, every message echoed to
all of them, delivery confirmed per message. Its published figures put `ws` on
node at 123K messages a second and bun's own `publish` at 4.17M. Measured on
this machine, with the thirty-two clients spread over sixteen processes so the
client is not what is being measured; there is no script for it under
`benchmarks/`, and the harness is bun's:

| | msgs/s | server CPU | per CPU-second | peak RSS |
| --- | --- | --- | --- | --- |
| tsllvm, `for (c of clients) c.send(m)` | 22.4M | 64.7% | 34.6M | 41 MB |
| bun 1.4, `ws.publishText("room", m)` | 10.5M | 64.3% | 16.3M | 52 MB |
| `ws` 8.21.3 on node 26 | 0.48M | 66.7% | 0.72M | 120 MB |

Twice bun's throughput and twice its work per unit of processor, against bun's
*publish*, which frames a message once for the room, using the per-socket
`send` that bun's own chart puts twenty-six times slower than that. None of the
three saturates a core here; the client harness is the ceiling for all of them.

`perf` is what got it there, and the first reading was not subtle: 83% of the
server was in `memcpy` and its own code was 14%. Three things, in the order
they mattered. The parser compacted its buffer before every frame rather than
once after the loop, which is a move of everything still unparsed per frame
and quadratic in the frames a read carries, and a room broadcasting to
thirty-two clients puts thirty-two frames in one read; it takes an offset now.
A frame was two reservations and two copies, the header half being two to
fourteen bytes, and a `memcpy` of a length the compiler cannot see is a call
into the C library that costs more than the bytes it moves; it is one
reservation and one small copy. And what went out was copied into a fresh
array for every write; the queue is a `TsArray` now and goes to
`ts_socket_write` as it stands, with the buffer the last write finished with
kept for the next one, so a connection settles at the high-water mark of a
batch and allocates nothing after that. That put libc at 10% and left the
reading legible, which turned up two more. Validating a text message allocated
a string and copied the message into it purely to find out whether it decoded,
and is a pass over the bytes now. The step object driving a socket's read and
write was allocated and freed per operation, two a message, and the socket
keeps the last one. Together those took another seven per cent off the
processor a message costs.

## Server-sent events, both ends

`text/event-stream` is a stream of bytes with a framing on it, and both halves
of that were already here: the stream is the one a `Response` body has been
since the server was written, and the client's transport is `fetch`. What was
missing was the framing, and it is in the runtime rather than in a helper each
program writes because there is one rule everybody gets wrong. A newline inside
a `data` value starts a second `data:` line rather than travelling as a byte.
So `"data: " + s + "\n\n"` over a message with a line break in it has written
two events, one of them malformed. Neither name below is node's. Node has no
server side at all, its `EventSource` is behind `--experimental-eventsource` in
node 26, and bun 1.4 has neither, so this was written against the format and
against the answers node's flagged client gives, both read off a socket. Both
directions were then crossed: node's own `EventSource` reads this server's
framing, and this client reads node's server including the reconnect.
`tests/extensions/sse.ts` and its reference hold it.

`new ServerSentEvents()` is the server half, in `runtime/sse.c`: `send(data,
event?, id?)`, `retry(ms)`, `comment(text)` for the keep-alive that is the only
thing that gets through an intermediary that would otherwise time the
connection out, `close`, `bufferedAmount`, `body` as the stream on its own for a
program building its own `Response`, and `response()` carrying the two headers
the format needs. `new EventSource(url)` is the client, in
`runtime/eventsource.c`: `fetch` with `Accept: text/event-stream`, the same
parser run over the body a chunk at a time, and a reconnect carrying the
`retry` the server sent and the `Last-Event-ID` it saw, with `readyState`
going 0, 1, 0 again while it reconnects and 2 once closed, which is what node's
does. The two are two units rather than one, and that is not filing: the client
reaches `ts_fetch`, and `ts_fetch` is where the record layer is linked, so a
program that only serves an event stream would otherwise carry BoringSSL's SSL
layer, 1.2 MB, for a client it never opens. It is the same argument that keeps
`runtime/httpc.c` out of `runtime/http.c`.

**The format's event set is open and the surface's is closed**, which is the
one thing here that is not the standard's. A server chooses an `event:` name
while it is running, and `api/event.rs` resolves a listener's parameter types
from a name it can see, so there is no signature to resolve for one of those.
Every event therefore reaches the `message` listener as `(data, type, id)`,
carrying the name the server gave it, where node sends a named event only to
`addEventListener(name)` and an unnamed one only to `onmessage`. The
standard's `MessageEvent` holds the three together, and a record parameter
would have to be interned per program, so they are three arguments and
`tsi_emit` grew its three-argument shape for it; `EventSource.lastEventId` is
the same id read off the source. `addEventListener` and `removeEventListener`
on an `EventSource` are declared and refused by name for that reason, and
`withCredentials` is declared and not built because every request this makes
carries no credentials, so the flag would answer a constant `false` under a
name that means something else in a browser.

## `EventTarget`, `Event` and `CustomEvent`

`EventTarget` is the open-set half of what `api/event.rs` does. There the name
at the call decides the listener's signature, which needs a closed set; here
the standard fixes the signature instead, so the set may be open and a listener
always takes one `Event`, whatever the name. A program that wants more narrows
with `instanceof`, which for an event is a read of the value rather than a
constant: `Event`, `MessageEvent`, `CloseEvent`, `ErrorEvent` and `CustomEvent`
are five surfaces over one `TsEvent` in `runtime/event.c`, differing in which
fields are filled rather than in what a value is, so which one it is, is a
field on it. The type checker is what keeps a `CloseEvent`'s `code` off a
`MessageEvent`, from the surface the listener declared. `CustomEvent.detail` is
an `unknown` where node types it `any`, which is the same value said honestly
and narrowable before it is read. `dispatchEvent` answers false where a
cancelable event had `preventDefault` called on it and true otherwise;
`bubbles`, `cancelable`, `eventPhase` (`NONE` outside a dispatch and
`AT_TARGET` inside one, there being no tree), `isTrusted`, `composed`,
`timeStamp`, `stopPropagation` and `stopImmediatePropagation` all answer what
the standard says of an event that travels nowhere.

Three rules separate `addEventListener` from `on`, and all three were read off
node 26 rather than out of the specification: registering one function twice
for one name registers it once, a listener removed while a dispatch is running
is not called, and one registered while it is running is not called either.
The options object's one member here is `once`; `capture` and `passive`
describe a tree there is none of, and `signal` wants an `AbortSignal` on a
surface that has no other use for one, so each is refused where it is written:
"`addEventListener` has no `capture` option; it takes once". An `AbortSignal`
is an `EventTarget` and has the standard's spelling only, so `signal.on(...)`
is "`AbortSignal` has no method `on`", which is node's `TypeError` said at
compile time.

What blocked this surface was the cycle, and the answer is that the collector
goes through a closure. A listener that captures the target it is registered on
is the same cycle every emitter makes, but an `EventTarget` has no terminal
state at which to release its lists. `crates/tsllvm/src/cycle.rs` therefore has
a node for every captured environment and one for the closure, whose edges are
every environment there is, because a slot of function type says nothing about
which lambda is in it. A closure the walk can follow must have an environment
it can follow, or its release would let go of a reference the trial decrement
had already taken. `runtime/cycle.c` walks a target's registrations, which
makes it the second value the runtime lays out that the collector goes through,
the first being an array. Before that a cycle through a listener leaked 192
bytes a turn; `tests/leaks/event_target.ts` now holds `live=` flat. What is
still out of reach through a closure is a captured variable something
*assigns* to, which is a heap cell with no layout number, so its slot is not an
edge ([refcount.md](refcount.md)).

## `CompressionStream` and `DecompressionStream`

Both are built over the zlib-ng `node:zlib` already uses. The three format
names, `"gzip"`, `"deflate"` and `"deflate-raw"`, are the three framings a
one-shot already takes, and both answer the `TransformStream<Uint8Array,
Uint8Array>` this compiler has, so `readable`, `writable` and `pipeThrough` are
the members they already were. The format has to be written out at the call,
because a computed one has no decidable class: `new CompressionStream(f)` with
`f` a variable is "`new CompressionStream` takes "gzip", "deflate" or
"deflate-raw" written out here". Input that stopped short of the trailer is
refused rather than answered short. And `runtime/stream.c` names nothing in
`runtime/zlib.c`: a transform whose steps are three function pointers is what
keeps 150 KB of zlib off every program that touches a stream, which is the rule
the tables in `net.h` already keep for the record layer.

## Where each rule is kept

`http.c` and `net.c` name nothing in `tls.c` or `http2.c`, because both are on
every program's path and `tls.c` reaches 1.2 MB of SSL layer; the tables of
function pointers in `net.h` and on `TsHttp` are what keep them apart, `httpc.c`
follows the same rule with `ts_fetch` and `ts_https_request` as its only
exceptions, and `ws.c` with `ws_open_tls`. A pointer the runtime stores is a
reference or it is a dangling one, and a helper that hands an `Error` to a
listener hands the reference over with it: `tsi_emit1(&list,
tsi_error_new(msg))` gives the error away, and dropping it afterwards is a use
after free the moment a listener keeps it. A member declaring `_` for a
parameter has its argument's own shape read by the lowering rather than checked
against `unknown`, which is what lets `writeHead`'s header object and the `ws`
option bags be checked name by name. `--rc-check` traps on a count that goes
wrong and cannot see a reference never released, which is what `--stats` at two
sizes under `tests/leaks/` is for.

Every surface here carries the three cases the repository asks of one. First a
program under `tests/conformance/` where node and bun can run the same bytes:
`net_server.ts`, `dgram_socket.ts`, `dns_service.ts`, `event_target.ts`. Then
one under `tests/extensions/` with a `.reference.ts` where they cannot, or
where bun and node disagree and node is the contract: `http_server.ts`,
`net_events.ts`, `websocket.ts`, `websocket_server.ts`,
`websocket_attached.ts`, `websocket_deflate.ts`, `websocket_publish.ts`,
`websocket_tls.ts`, `sse.ts`. And one under `tests/leaks/` if it allocates. `just check` runs every group
with programs built `-O1`; `just ready` is the same at `--release` and is what
a commit needs; `just abi` holds every event's helper and every member's
lowering against the runtime's table.

## What is left

`dns.resolveCaa` and `dns.resolveNaptr` are declared and not built, and the
resolver already reads both record types. What blocks them is the shape: a CAA
record's last key is its tag, so node answers `{ critical, type, issue }` for
one record and `{ critical, type, iodef }` for another, which is a union of
layouts rather than a record, and a record with every tag optional would print
the absent ones where node prints nothing. NAPTR is the same question asked
about `replacement`. A TCP retry for a truncated answer is not built either; a
truncated answer is `EBADRESP`.

A `net.Socket` lacks `ref`, `unref`, `setEncoding` (refused for the reason
`IncomingMessage`'s is) and a Unix domain `path`; `allowHalfOpen` is refused
with why.

`EventEmitterAsyncResource` and the `EventTarget` halves of `once`, `on` and
`getEventListeners` are not built; `node:events` is otherwise whole.

`WebSocketServer`'s `noServer` and `WebSocket` options are refused by decision
with the reasons quoted above. Reading `ws.onmessage` and its three siblings
back is declared and not built. `EventSource.addEventListener`,
`removeEventListener` and `withCredentials` are declared and not built for the
reasons in that section. `Event.target`, `currentTarget` and `composedPath`
are declared and not built: the first two because one `TsEvent` serves every
emitter, so answering what a socket's `open` fired on and what `dispatchEvent`
fired would be a union over every emitter there is, and the third because
there is no tree. `MessageEvent.source` and `ports` want a `MessagePort` on a
message event; `ErrorEvent.filename`, `lineno` and `colno` are a script
location, and there is no script.

`node:stream`'s `Readable` and `Writable` have their event surfaces built with
closed sets and no emitter under them, in `runtime/nodestream.c` as adapters
over the web streams ([io.md](io.md)), and `Readable.from` is built; but
`new Readable()` and `new Writable({...})` are "unknown class" and `Transform`
and `Duplex` are not exported. The type is not the problem, since one type can
carry both `stream.Readable.prototype` and `stream.Writable.prototype` the way
the four `Event` subclasses share one struct. What blocks a `Transform` is the
shape a program writes. node takes `cb(null, value)` and `this.push(value);
cb()`, and the second is the only one that emits more than one chunk per input,
which is the reason anyone writes a `Transform` at all. `this` inside a method
of an object literal is "`this` outside a method" here, so that form cannot be
written. What would land without it is a one-in-one-out mapper, which
`TransformStream` already does in full with a controller that can enqueue as
often as it likes. `this` in an object literal comes first, or neither does.

`Readable.from` over a generator or an async generator is the one `Readable`
that is not an adapter. An array is pushed whole because its elements exist
before the stream does; a generator's body is the program's own code, so when
each step runs is a line printed in a different place, and node's answer is not
one rule. Measured on node 26: a `for await` over an async generator finds it a
step ahead, one over a sync generator finds it exactly level until a turn of
the loop passes between two chunks, a `data` listener finds a sync generator a
step ahead and an async one level, and a stream nothing reads never starts its
generator. The web stream's appetite is one rule for every consumer and cannot
say that, so `FromSource` in `runtime/nodestream.c` is node's object-mode
`Readable` with a mark of one and `from.js` over it, cut down to the state such
a stream reaches and with node's names so the two read side by side; each tick
there is `tsi_defer_tick` here. A web stream is made only where `Readable.toWeb`
or a `pipe` asks for one, and is fed the way node's adapter feeds one, by
listening. Leaving a `for await` early destroys the stream, which is `return()`
on a generator stopped at a `yield`, and `tests/conformance/readable_from_iterator.ts`
holds every one of those orders to node.

Three things there are not node's. An async generator has no `return()` or
`throw()` in this compiler, so one behind a destroyed stream is let go rather
than closed and its `finally` does not run, which is what a `break` out of a
`for await` over one already does. `destroy(error)` closes a sync generator
with `return()` where node calls `throw(error)`, so a `catch` around the
`yield` it stopped at is not entered. And a builtin iterator, a `Set` and a
`Map` are refused by name, nothing stepping one of those from the runtime.

A zlib stream is one of node's, a `Transform`, and is the first duplex here:
`TsDuplex` holds one of each half and says whose listeners hear what, so
`readable.pipe(createGunzip())` pipes into its write half and answers the
stream, and `for await` steps its read half. [crypto.md](crypto.md) has the
machine between the halves. `stream.Duplex`, `Transform` and `PassThrough` as
classes a program constructs are not built over it yet.

HTTP/3 is [http.md](http.md)'s, and the part of it that is this area's is the
UDP path: `runtime/dgram.c` opens and polls `SOCK_DGRAM`, so the descriptor
half exists, and what does not is a connection demultiplexed by QUIC connection
id over one socket rather than one descriptor per peer, which is the opposite
of every assumption in `runtime/net.c`.

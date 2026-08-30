# Status

`just ready` passes: the differential tests, the conformance suite against bun
and node, the reference-counting gate, the C tests, the same runtime and the
same compiled programs on Linux in a container, the benchmark outputs, and the
address and undefined-behaviour sanitisers. Everything compiles through the
MIR, with reference counting always on; the direct-from-AST path is gone.

- [x] A. Closures and function types (lambda lifting, boxed captured cells)
- [x] B. Object literals, interfaces, `null`/`undefined`, `try`/`catch`/`throw`
- [x] C. Standard library: String, Array, Map, Set, iterators
- [x] D. Node surface: process, fs, path; real CLI apps
- [x] E. Promises, async/await, timers; async bodies are state machines, so a
      task owns a heap frame the size of its live set rather than a stack
- [x] F. Strict TypeScript conformance (`noUncheckedIndexedAccess` by default)
- [x] G. Optional chaining, `try`/`finally`, default parameters, destructuring
- [x] H. Tuples, class inheritance with vtables, getters and setters
- [x] I. A mid-level representation, and Perceus reference counting over it
- [x] J. A count on every heap value: strings, arrays, iterators, maps, sets,
      classes, objects, tuples, closures, environments, cells and boxes
- [x] K. Modules: `import` and `export` in every form, relative paths,
      `node_modules` and `package.json`, one MIR module for the whole program
- [x] L. `typeof`, `void`, `in`, the comma operator, `&&=`, `||=`, `??=`,
      `for...in`, and the property order those and `Object.keys` agree on
- [x] M. `enum`, static class members, `#private` fields, rest parameters
- [x] N. `instanceof` and the narrowing it buys, tagged templates, tuple
      spread, class expressions
- [x] O. Table-driven unwinding: `invoke`, landing pads and DWARF rather than
      `setjmp`, so a throw releases the frames it passes through
- [x] P. Stackless coroutines: an async body is split at each `await` into a
      state machine over a counted heap frame, so a dropped task releases what
      it was holding and nothing owns a stack
- [x] Q. `async` methods and static methods, `Promise.reject` and
      `Promise.race`, and `for await...of`
- [x] R. Generators: `function*` and `yield` over the same state machine, with
      `for...of` driving one lazily and `next()` driving it by hand
- [x] S. String literal types and unions of them, and discriminated unions of
      object shapes tagged by one. A union is a pointer plus the layout index
      in the `kind` word of the header, written only by allocations of a layout
      some union names, so an ordinary object still allocates as it did
- [x] T. The rest of the promise surface: `allSettled`, `any` with a real
      `AggregateError`, `withResolvers`, and `then`/`catch`/`finally`. A
      reaction is a task whose only `await` is of the source promise, so there
      is one suspension mechanism rather than two
- [x] U. A poller beside the timer heap, kqueue and epoll behind one interface,
      and a threadpool for the syscalls POSIX has no asynchronous form of. The
      Linux half is built and run in a container as part of `just ready`,
      because everything here is written on macOS and the other branch rots
- [x] V. `node:fs/promises` against node 26: every export either built or
      declared and named, with `Stats` and `FileHandle` as counted types and
      the rejection text taken from libuv's table rather than `strerror`'s
- [x] W. `Uint8Array`: indexing, iteration, spread, compound assignment, and
      the methods that are a `memset`, a `memcpy` or a `memchr` with the range
      clamped the way `Array.prototype.slice` clamps it
- [x] X. Sockets, as `node:net/promises`. A watched descriptor is a counted
      object the poller holds a reference to, and an event batch takes one on
      every tag before it handles any of them, so a watcher freed by an earlier
      event in the same batch is still there when a later one names it
- [x] Y. `TextEncoder` and `TextDecoder` to the Encoding Standard: the label
      table, the byte-order marks, `fatal`, `ignoreBOM`, and a chunked decode
      that carries its state. UTF-8, UTF-16 both ways and windows-1252 are
      decoded and any other label the standard has is refused by name
- [x] Z. An HTTP server, as the Web-standard `serve(port, handler)`. One read
      buffer and one write buffer for the whole loop, every response of a batch
      in one `send`, and nothing built for a request nobody reads. 841 thousand
      requests a second against node's 67 and bun's 7 with sixteen pipelined,
      and 1.11 microseconds of CPU a request against a bare C server's 0.92
- [x] AB. `ReadableStream`, as `req.body` and `Response.body`, filled from the
      connection as the bytes arrive and consumed with `for await` or through a
      reader. `for await` reuses the lowering written for an async generator,
      because from the loop's side the two are the same pair. Backpressure is
      the poller's interest rather than a queue: a handler that stops reading
      stops the reads, and eight megabytes cannot go anywhere until it starts
      again. `new Response(stream)` answers with one, chunked and a chunk at a
      time, so a handler can hand the request's own body straight back out, and
      `new ReadableStream({ pull })` is one it makes rather than one it was
      given: nothing is built until the socket has taken the chunk before it
- [x] AC. The rest of the Streams Standard. `WritableStream` and the writer
      that holds its lock, `TransformStream` and the controller a transformer
      enqueues through, `pipeTo`, `pipeThrough` and `tee`, and the encoding
      streams that fall out of the last two. A write waits for the sink to have
      room, which is what makes `await writer.write(chunk)` into a transform
      nobody is reading hold still rather than run away with memory, and a
      teed branch's cancel waits for the other branch the way the standard
      says. What is left is BYOB and the compression streams, and each of them
      names itself
- [x] AD. `URL` and `URLSearchParams`, over `ada`, which is the parser node
      itself ships: what a URL answers is what node answers by construction
      rather than by chasing IPv4 shorthand radix rules, the percent-encoding
      sets and IDNA. Every component reads and writes, `url.searchParams` is
      one object per URL and writing to it rewrites the query, and the query
      walks as its pairs. It is not the fastest of the three, which
      `runtime/vendor/NOTICE` measures and says why it is here anyway
- [x] AE. `JSON.stringify`, as a walk the compiler emits over the layout it
      was handed: the field names are constants and quoted at compile time, a
      name and its value go over in one call, and nothing at run time asks a
      value what it is. 39 ms on a 27 KB document against node's 37 and bun's
      39, from 307 before it was measured. A type the walk cannot write is a
      compile error naming it rather than the `{}` the standard would answer
      for a `Map`
- [x] AF. The shortest digits of a double, over Dragonbox rather than
      `snprintf` at rising precision until the answer read back: 7 nanoseconds
      against 1052, measured beside Ryū's 18 and agreeing with both on 2.6
      million values. That is `String(n)`, every concatenation and every log
      line, not only JSON
- [x] AG. A named function answers what its body answers. It was `void`
      whatever it returned, so a helper making an object had to declare an
      interface for it; the first `return` decides now, which is the rule a
      lambda already followed
- [x] AA. A request body, buffered. `req.text()` and `req.bytes()` answer it and
      `new Response(bytes)` sends one; a body that arrived with its headers is
      borrowed where it lies and one that did not is collected across as many
      reads as it takes. Chunked is decoded rather than answered 501, framing
      that cannot be trusted is a 400 rather than a guess, and 16 MB is the cap.
      758 thousand requests a second reading a 64-byte body against bun's 77
      and node's 61, which took holding a batch's answers until the loop would
      otherwise sleep and parsing the rest of a batch where it lies
- [x] AH. The six free functions that get between text and a wire format:
      `encodeURI`, `decodeURI`, `encodeURIComponent`, `decodeURIComponent`,
      `btoa` and `atob`. Each pair shares one table of reserved characters read
      from both ends, so what `encodeURI` declines to escape is what `decodeURI`
      declines to decode and the round trip cannot drift. The decoders are
      strict where a `TextDecoder` is forgiving: an overlong form, a surrogate
      written as bytes and anything above U+10FFFF are refused rather than
      replaced. `atob` has two messages rather than one, and which failure gets
      which is not what the standard's prose suggests, so the order of the
      checks was settled by enumerating every short string over
      {alphabet, `=`, invalid, space} against node. All four count and then
      build, so none of them takes a scratch buffer the arena could not reclaim.
      A free function whose lowering is a runtime call now comes off the table
      like a module member, so the four left in the builder are the four whose
      lowering is control flow

- [x] AI. `Date`, as an instant and the civil calendar over it. A counted object
      holding one double, because JavaScript compares two dates by identity;
      the calendar is Howard Hinnant's arithmetic here rather than another
      `localtime_r`, and only the zone comes from the operating system, which
      is the table node reads too. The offset is cached per date and again in
      19-day segments, which is V8's own constant and V8's own assumption with
      it, so a column of timestamps costs one zone lookup rather than one per
      getter: 65 ms against node's 90 and bun's 96 over six getters on three
      million dates, byte-identical including the extended-year ISO form.
      `parse` is declared and not built, matching node there meaning V8's own
      grammar
- [x] AJ. `console.log` of a composite value, which is node's `util.inspect`
      and not a formatting of our own: `reduceToSingleString` and
      `groupArrayElements` ported with their constants, so an array of seven
      numbers is columns and a wide object is one field a line, exactly where
      node puts the breaks. The walk is emitted from the static type, so the
      `[Object]` at the depth limit and the field names are constants; the
      widths, which nothing static can know, are measured at run time. Arrays,
      objects, tuples, maps, sets and nullable fields all print, and none of
      them did before
- [x] AK. The rest of `console` and the part of `node:util` it is written in
      terms of. node defines its console as `util.format` over `util.inspect`
      and so does this, one walk reached two ways: `format` is the console
      emitter with the sink swapped for a buffer. The `%s %d %i %f %j %o %O %c`
      substitutions are planned at compile time, the format string being a
      literal, so nothing at run time reads it. `util.types` is 42 predicates
      that all fold to constants, the checker having already answered what a
      value is. Printing went from 45 ms to 25 ms for four hundred thousand
      lines against node's 387 and bun's 107, by dropping `FILE *` locking for
      one buffer and a write; the syscall count is unchanged, per-line flushing
      being what node does on POSIX
- [x] AL. `console.table`, which is node's `cli_table.js`: the box characters,
      the layout, and the detail that makes a table line up at all, which is
      that a column is as wide as its widest cell in *display* columns. A CJK
      ideograph counts two and a combining mark none, over node's own ranges.
      The columns come from the type of the rows rather than from walking them,
      so the header is a list of constants; what is left for run time is the
      widths. `node:console` resolves as a module and reaches the same members
      the global does, being the same object in node
- [x] AM. The standard descriptors as the stream objects node exposes, and the
      `Console` class over a pair of them. `process.stdout` answers `.write`,
      `.fd`, `.isTTY`, `.columns` and `.getColorDepth`, with the terminal-only
      ones absent rather than false when the descriptor is a pipe, which is
      what node's are: it puts them on `tty.WriteStream` and a redirected
      descriptor is a `Socket`. `console.log` writes to the same descriptor
      through the same path, so the two interleave as the program wrote them.
      A `Console` is two streams and its own group depth, and its methods are
      the global's run against it rather than a second implementation

## Not implemented

These are compile errors with a specific message, never silent divergence:

- `any` / `unknown`, and generics
- unions other than `T | null`, `T | undefined`, string literals, and
  discriminated unions of object shapes. Each rejection names the member that
  made it one
- `JSON.parse`, which answers a value whose type is not known ahead of time.
  `JSON.stringify` is built
- import cycles, which have no evaluation order that runs each module once
- importing a value declared only in a `.d.ts`, there being no code behind it
- `delete`, there being no property a fixed layout could remove
- spreading an array into a call, whose length is not known ahead of time
- `new.target`, which is the class as a value, and a class is not a value here
- decorators, `abstract`
- builtins as first-class values (`arr.map(String)`)
- cycle detection, which will be a compile error rather than a collector
- `async function*` and `yield*`
- regular expressions, `Symbol`, `Proxy`, `eval`
- `next(v)` sending a value into a generator, and `return v` out of one
- cancelling a task, and any scope that owns its children
- threads: every count is thread-local, and the encoding's negative half
  is designed and not implemented

## Next, in order

Written here rather than in a file of its own. One tracker.

Async generators, cancellation and structured concurrency were the first three
here and are done; `NEXT-CONCURRENCY.md` is what they left behind. Sockets, HTTP
and the request body were `NEXT-IO.md`'s stages four, five and seven and are
done too. What is left of that file is at the end of it and is not repeated
here.

`NEXT-IO.md` carries the decisions each of these rests on, as its stages 9 to
12. This is the order and the reason for it.

**1. What a request is still for.** `JSON.parse`, which `req.json()` needs and
which answers a value whose type is not known ahead of time: the honest version
answers a declared shape and refuses anything else, and that wants deciding
before the code. And `node:http`'s `createServer` as an adapter over `serve`,
which is what makes an existing program run. `URL`, `URLSearchParams`, the
options object and `JSON.stringify` are done.

**2. `fetch`.** Last, because it needs all three: a client, `URL`, streams for
the body, and connection pooling.

**3. `subarray`, and the aliasing decision behind it.** Independent of every
one of those. Two views over one buffer is the first aliasing this runtime has,
and the TBAA tags in `emit.rs` claim an array's payload is unaliased. Decide
that before writing it, not during. `ArrayBuffer` and `DataView` wait on the
same answer, and so do the ES2026 base64 and hex pairs and the other typed
array widths.

**4. HTTP/2.** `nghttp2` is a pure byte-in, byte-out state machine with no I/O
and no event loop of its own, which is exactly the shape this loop can take. It
is MIT and it is what node uses. HTTP/3 is the same argument with quicly or
ngtcp2 and picotls, plus a UDP path in the poller.

**5. Parallelism.** The decision was yes, so this is the one that needs the rc
encoding's negative half. Shared values get atomic counts and the positive path
stays a plain increment. Which values are shared is a compiler question, not a
runtime one: something like Rust's `Send`, computed over the whole-program field
graph, and a value that crosses a thread without it is a compile error naming
the value, because a data race is the one class of bug `--rc-check` cannot find.
The bump allocator needs per-thread chunks, and `pump_once` has to stop being
re-entrant: `Promise.all`, `race` and `any` drive a nested loop today only
because they can. Measure it against a parallel map over a large array, against
rayon and against bun, not a microbenchmark.

## What holds while doing any of it

- `just ready` green. Do not edit a source file or a script while it runs:
  every recipe rebuilds, so a half-finished edit fails a run you were relying on
  and it reads as a regression.
- An unhandled construct is a compile error naming it.
- `--rc-check` both ways, and `--stats` flat in the iteration count. `test.sh`
  runs every file in `examples/leaks/` at two sizes, so a new leak is caught by
  adding the case rather than by remembering to measure.
- `benchmarks/micro/run.sh` holds `await` at 16 ms, `spawn` at 3 and `timers`
  at 2, and `benchmarks/run.sh` does not move. `benchmarks/server/run.sh` holds
  the server. Check `uptime` first; all three are worthless above a load
  average of three, and the server one is the worst of them for it.

## Traps that have already cost a day

- Build with `Copy` and let `rc.rs` prove the moves. Hand-writing
  `Operand::Move` leaves the source dropped as well.
- `RValue::ToBits` on a counted value makes the conversion its last read, so
  the release lands before whatever the bits were handed to takes its own
  reference. Pass the pointer to the call instead.
- Inside `rc::insert`, `insert_edge_drops` runs before `place_after_call`.
  The second interposes blocks, and the first measures liveness over the graph
  as it was; the other order hides every edge whose target was just created,
  and values live across a throwing call are then released only on the way back.
- `convert` and `emit.rs::coerce` fall through silently on a pair they do not
  know, keeping the original type rather than asserting.
- A synthesised class has to mark its base polymorphic itself; the pass that
  does it walks only the classes the program declares.
- `ts_array_new` takes the element size first, not a capacity.
- The `tsc` half of the conformance gate is only real if `@types/node`
  resolves. Without it tsc stops at `TS2688`, says nothing about the file, and
  that counts as a pass.
- A runtime helper that keeps a closure has to take a reference on it; the
  convention is that a helper borrows its arguments. `ts_set_timeout` is the
  one to copy. Copying the `TsClosureRef` out by value takes the environment
  without counting it and the release pass then frees it underneath.
- A promise is given the counting pair for what it will settle with when it is
  created, so a helper that settles with a different type than the one its
  factory named releases through the wrong destructor.
- Measuring a server needs a client that can saturate it. `oha` cannot on one
  machine: it burns 147% of a core keeping a server at 74% of one, and every
  server then measures the same. `benchmarks/server/load.c` pipelines for that
  reason.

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
      `setjmp`, so a throw releases the frames it passes through. The
      personality is this project's own, because a catch-all matches no type:
      a hello world reached libstdc++ for that one function and is 42,616 bytes
      with it against 17,824 without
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
- [x] AN. `JSON.parse`, which answers `unknown`: the six shapes a value from
      outside the program can have, held as the same tagged pointer a sum is
      and narrowed by `typeof`, `Array.isArray` or a comparison with `null`.
      The reader is one pass over the bytes with the containers on an explicit
      stack rather than the C one, a string with no escape in it is a view over
      the document rather than a copy, and a name is interned so a page of
      records reads its seven names once rather than once a row. Numbers go
      through Eisel-Lemire, so `strtod` and the locale it reads its decimal
      point from are off every path that matters. On a page of records:
      219 ms against bun's 219, node's 324 and `serde_json`'s 463; a document
      of readings 699 against 735, 823 and 917. `JSON.stringify` of one is the
      only walk the compiler cannot emit, two of the six shapes being made of
      it, so the runtime walks that one over the same explicit stack
- [x] AO. The rest of `Map` and `Set`. `new Map([["a", 1]])` and
      `new Set(other)` read their entries where they are written, so a literal
      never builds the array of tuples it looks like, and the element types
      come from the entries where no type argument says. `size` and `forEach`
      are table lines rather than the two hand-written lookups they were, and
      the seven set operations the 2025 standard adds are built, including the
      part of them that is observable and easy to miss: `intersection` walks
      whichever of the two sets is smaller, so its answer is in the shorter
      one's order. A small table now keeps its entries and its index inside
      itself, which is the same bytes the two allocations reserved anyway and
      one call rather than three: a page of records parsed 15 per cent faster
      for it
- [x] AP. A request body on node's own surface, which is what a program
      written for `createServer` reads: `req.on("data")` and `req.on("end")`,
      delivered after the request listener has returned rather than during it,
      over the message `serve` already buffered. There is one HTTP core and
      this is a surface on it: `TsMessage` is what a `Request`, a `Response`,
      an `IncomingMessage` and a `ServerResponse` all are, one `render` writes
      every answer, and the bytes a `data` event hands over come out of the
      same helper `request.bytes()` reads. `benchmarks/todo/run.sh` is the
      whole layer on one path — a route, a body, a parse, a store and a
      document back — at 469 thousand requests a second against axum's 346,
      bun's 248 and node's 186, and 1.58 million against 656, 260 and 218 when
      the client pipelines. The p50 is 132 microseconds against axum's 183 and
      node's 336, and the server holds 7.9 MB where bun holds 114 and node 140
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
- [x] AN. Every typed array width, and the three conversions each one has. A
      width decides how a load widens the payload and how a store narrows a
      value back, which is a sign extension, a wraparound, a rounding that
      clamps or a float either way. `fptosi` was already wrong for the last of
      those and no width narrow enough had reached it: it is poison outside an
      `i64`, so `2 ** 63 + 2 ** 11` into a `Uint16Array` stored 0 against
      node's 2048, and the reduction is modulo 2^64 now. The whole of
      `%TypedArray%.prototype` sits on one surface, `Self` and `Elem` making
      one line serve all of them
- [x] AO. `ArrayBuffer`, the views over it, and the aliasing decision behind
      them. `elem_tbaa` keyed an alias set on the payload's type, so two views
      of different widths over one buffer were told they could not overlap;
      the metadata is a tree in which siblings are NoAlias, so every access
      through a view shares one set instead. The buffer is resizable and
      transferable, and it patches its live views rather than the views
      polling it, which puts the whole cost on `resize` and keeps `a[i]` one
      load and a GEP. `DataView` is the same view under a surface that carries
      no width, and `subarray` and BYOB are what the decision unblocked
- [x] AP. `bigint`, as sign and magnitude over 32-bit limbs, with the
      `BigInt64Array` pair on top of it. Every operator is a call, the value
      being a heap object of no fixed width. It found two rules in the release
      pass that assumed a payload holds what is stored into it, which a typed
      array does not: both leaked one value per element
- [x] AQ. The ES2026 base64 and hex pairs, on a prototype chain. They are
      `Uint8Array`'s and not every width's, so a lookup tries a receiver's own
      surface before the one it shares, which is the chain the specification
      has. Node's `Buffer` is the third level of it and is a `Prim` rather
      than a type: a byte array by every runtime measure, under a surface of
      its own and with seven encodings no two of which agree
- [x] AR. WebAssembly, compiled rather than interpreted. The bytes are on disk
      when the compiler runs, so the type section says what every export takes
      and answers and each function becomes an LLVM function: `m.add(1, 2)` is
      a direct call to a native symbol and nothing of the module survives to
      run time. The operand stack is a compile-time list of SSA names and the
      structured control flow becomes slots that `mem2reg` turns into the phis
      it always was. Linear memory is the `ArrayBuffer` that already existed,
      so a program reaches into it with the views it already has and
      `memory.grow` is a `transfer`, which detaches the old buffer exactly as
      node's does. A trap is a `WebAssembly.RuntimeError` through the same
      unwinder a `throw` uses, so an ordinary `try` takes one. The whole of
      wasm 2.0 is built, plus tail calls and extended constant expressions;
      the vector proposal is LLVM's own vectors, one bitcast and one
      instruction per opcode. `wasi_snapshot_preview1` is complete, and the
      preopens table is the sandbox: a path that climbs out of one is refused
      rather than followed. Against node the boundary is eleven times faster
      and a cold run twice, and a hot loop is a tie, which is the honest
      answer: an optimiser and a warm JIT reach the same code
- [x] AS. The rest of the WebAssembly standard, and a decoder that says what it
      read. Exception handling as `try_table`, `throw` and `throw_ref`: a wasm
      exception goes through the unwinder a TypeScript `throw` already uses, so
      a pad is a switch on the tag and what the clause list does not name is
      raised again rather than swallowed, which is what keeps a trap
      uncatchable. `resume` out of a `catch` clause was the trap: the
      personality counts one as a handler in the search phase, and a
      `catch_all` that had decided not to take a trap took it anyway. An
      `exnref` has no destructor, so the frame that caught one owns it. Multiple
      memories and a 64-bit address space, which are two shapes of the same
      refactor: every memory instruction names its memory and every address is
      the width that memory declared. Every instruction now checks the types it
      pops, which turned a module an engine refuses from something this
      miscompiled into an error naming the byte, and found a wrong row in this
      compiler's own conversion table on the way. `tsllvm wasm <file>` prints a
      module, because a fixture checked in as bytes is otherwise a wall of them
      and a refusal names an offset
- [x] AT. The node surface a command-line program is written against, in full
      rather than in the pieces that a first example happened to need.
      `node:os` is every member node has, including `cpus()` and `userInfo()`,
      which answer records the runtime lays out and the compiler counts, and
      `os.constants` under its three namespaces, whose numbers are the
      platform's and say so per platform rather than being one list that is
      right on one of them. `node:path` is node's own algorithms transcribed:
      `join("/a", "b", "../c")` was `/a/b/../c` here and is `/a/c`,
      `resolve("a", "b")` never reached the working directory, and
      `basename(p, ".txt")` had its suffix declared and dropped. The whole of
      `process`: `hrtime` and its `bigint`, `memoryUsage`, `cpuUsage`,
      `resourceUsage`, `nextTick`, `kill`, `umask`, the identity members and
      `exitCode`, which `main` reads back only in a program that sets one.
      `node:fs`'s synchronous half, every function of it, reporting through
      node's own error table rather than `strerror`'s: the same missing file
      used to read differently depending on which half of `fs` a program
      called. `node:readline` and `node:readline/promises`, where a line is a
      promise and the end of the input is a question about it, which is the
      pair `for await` already walks; a descriptor no poller will take is read
      on the loop instead, because `prog < input.txt` is how a test feeds one.
      `node:module`'s two answerable members, from the same list `import` is
      resolved against. Measured against both engines rather than assumed:
      `benchmarks/micro/nodepath.ts` 34 ms against bun's 72 and node's 133,
      `readline` 8 against 55 and 28, `nodeproc` 10 against 14 and 90,
      `nodefs` 19 against 28 and 42, the last of those being three quarters
      system time and so as close to the floor as any of the three can get
- [x] AU. `queueMicrotask` and `process.nextTick` on the queues they belong to.
      The first was a timer of zero milliseconds, so it ran after every promise
      reaction and after every timer already armed:
      `queueMicrotask(a); Promise.resolve().then(b)` printed `b` then `a` where
      node prints `a` then `b`. The ready queue is this loop's microtask queue,
      so a callback joins the reactions in the order it was queued, and the
      tick queue is drained ahead of it to exhaustion, a tick queued from a
      tick included
- [x] AV. `interface B extends A`, at any depth, over several bases, and with a
      base declared below the interface that extends it. The base's names come
      first and in its own order, which is what `Object.keys` and
      `JSON.stringify` print; a name declared again has to be the same type,
      one layout having one slot for a name. Every typed array's statics with
      it (`from`, `of` and `BYTES_PER_ELEMENT`), and the two forms of
      building one from values, `new Int32Array([...])` and `set([...])`, which
      convert at the receiving width rather than moving bytes

- [x] AW. The type system a real library needs, measured against
      `~/Workspace/clap-ts`, which went from 68 errors to 15. `unknown` holds
      any array and any record: the tag says which of the two shapes it is and
      the container carries the word that says what its slots hold, so a
      `string | number | boolean | string[]` becomes one by renumbering tags
      rather than by walking anything, which is nine of `validation.ts`'s ten
      errors. A value satisfies a structural type by having its methods, as a
      witness carrying the value and the table of those methods bound to it,
      which is what `process.stdout` reaching an `OutputSink` is and what
      `sink === process.stdout` still answers true through. `true` and `false`
      are types, so `a && b` contributes the half of `a` that decided it and
      `(!short && long) || plain` reads `string | undefined`. `styleText` is
      node's whole surface, the aliases and the hex colours included. Seven
      smaller gaps: a record spread answers a record, an empty array literal
      and a bare `new Map()` take their type from the position, a layout that
      begins with another is one of it, a path through a global narrows,
      `filter(Boolean)` is the truth of the element, and `x as T` allows the
      widening an assignment already makes.

      Four latent divergences came out of it, each now pinned against node.
      A tagged value compared with one of its members emitted an `icmp`
      between a pointer and an `i1`, and where the types lined up it compared
      a fresh cell's address, so `u === "a"` was false for every string.
      Truthiness of one was a test on the word rather than on the member, so
      `false`, `0` and `""` inside a union were all true. `NaN` was true, an
      unordered compare answering that it is not zero. And the condition of an
      `if`, a `while`, a `do` and a `for` went to the terminator as it was, so
      `if (s)` on a `string | undefined` emitted `br i1` against a pointer and
      would not assemble

- [x] AX. A command-line program written against `~/Workspace/clap-ts`
      compiles, runs, and answers what bun answers byte for byte.
      `examples/todo.ts` there is a todo list with nested subcommands and an
      alias, a required positional, typed options with defaults, an enum with
      allowed values, a repeated option, one backed by an environment
      variable, a comma-delimited list, a counted flag and a conflict pair.
      Thirty-six invocations agree with bun on stdout, stderr, exit status and
      the JSON file the program writes; `todo list` runs in 785 microseconds
      against bun's 12 milliseconds and node's 25, which is half a millisecond
      over the cost of starting `/bin/true`.

      The library went from 11 type errors to none and then through eleven
      refusals in the MIR builder. Four of what those turned up were wrong
      answers rather than gaps, and each is the same shape: something handed
      back a reference it had not taken. `styleText` answered with the text
      unchanged when the stream is not a terminal and returned it borrowed, so
      a help heading printed as whatever was written over it next. A layout
      that begins with another had its pointer reused where the shared fields
      were merely assignable rather than the same thing at run time, so a slot
      declared `Record<string, ArgDef>` held a run of fields and `ts_map_drop`
      freed something that was never a map. A body whose declared return
      admits the absence may fall off the end and was still terminated with
      `unreachable`, so the last `if` of one ran whichever arm the optimiser
      folded it into. And `await` of a promise that may not be there read one
      that was never allocated.

      What the checker grew for it, in order of what each unblocked.
      `<const T>` keeps the literal types a value was written with and reads
      each entry at its constraint. A callee is specialised on the layout it
      was handed, which is the answer a whole-program compiler has where a
      per-call one has to copy. The spread operator follows tsc's own rule,
      that a spread argument is either a tuple or goes to a rest parameter. A
      switch that names every value its discriminant can take needs no
      `default`. `a === "x" || a === "y"` proves the union on the branch that
      took it. And assignability is decided coinductively, so a layout that
      holds itself has an answer

- [x] AY. What a class costs, measured and then removed. `benchmarks/dispatch/`
      is ten programs and the first numbers this area has had; every one of
      them now beats bun and node, and four of them did not before. Dispatch
      asked whether a class has any subclass rather than whether one overrides
      the method being called, so an inherited method went through the vtable:
      it asks per member now, and a super chain four deep has no virtual call
      in it. Every release of a polymorphic class went through the vtable, not
      only the last one, so a borrowed receiver's decrement was an indirect
      call that spilled the accumulator around it every iteration; the count is
      decremented at the release site and the vtable gained a finaliser slot
      for what is left. And a virtual call was assumed to unwind, which made it
      an `invoke` and blocked everything after it: the implementations feed the
      unwinding fixpoint now, and a call with two or three of them becomes a
      compare and direct calls that inline. On `poly.ts` LLVM folds both arms
      into one multiply. Then the counting was all that was left, so
      `mark_element_borrows` stopped giving up at the first call: what decides
      whether a borrow survives one is the container, not the callee, and an
      array this body made and never let out cannot be reached by anything.
      639 ms to 84 on a method call, 180 to 82 on allocation, 106 to 18 on the
      super chain, 115 to 26 on `instanceof`, against bun's 125, 82, 57 and 49.
      `NEXT-CLASSES.md` carries the survey behind it and what an open world
      would cost, which is all of that back

- [x] AZ. An optional property is a property only once something writes one.
      A layout has a slot for `x?: number` either way and `Object.keys` read
      the layout, so `{ y: 2 }` answered `["x","y"]` where node answers `["y"]`
      and the printer said `{ x: undefined, y: 2 }`. A structural layout with
      one now carries a word of presence bits after its fields, so no index the
      MIR names moves and a layout with nothing optional pays nothing; a class
      has none, a declared field being an own property in JavaScript whether or
      not the constructor assigned it. `delete` clears the bit, which is the
      first time it has removed anything here, and a spread carries the
      source's word rather than its slots. Three smaller divergences went with
      it. `{ __proto__: v }` was an own property where it sets the prototype
      and is no key at all. A spread claimed its source's fields in
      alphabetical order rather than the order they enumerate, which conflicted
      with every literal that wrote the same shape out. And a runtime check
      written as `&&`, `||` or `?:` was folded by the loader and by neither the
      checker nor the builder, so the shape every polyfill bundle ships in
      reported errors where the `if` spelling compiled

- [x] BA. The class surface, filled in and pinned. Five members answered
      something other than node's and every one was silent. None is reachable
      from a program that does not use that exact member, which is what let
      them sit. A static method returning a number handed back an integer's
      bits read as a double. A `#private` field's initialiser never ran. An
      overridden getter or setter was reached through the base's. And a class
      with an `abstract` member emitted a module that would not assemble. What was missing rather
      than wrong: `abstract` at every level including accessors, `this` inside
      an arrow written in a class body, parameter properties, a field's type
      read from its initialiser, `super.v` for an accessor, `#private` methods,
      static blocks and static `#private` fields. A getter and a setter are
      vtable slots now, `VSlot` being what the table holds; a private member
      never is, a subclass being unable to reach it. `examples/conformance/class_surface.ts`
      is one line of output per thing that can be got wrong

- [x] BB. Only a class something constructs can be a receiver. Dispatch asked
      which classes declare a body and not which ones exist, so eight levels of
      overrides whose leaf is the only thing anyone builds was eight
      implementations rather than one. `benchmarks/objects/run.sh` has that at
      29 ms against node's 52 and bun's 88, from 79. Size classes are eight
      bytes apart rather than sixteen with it, because an object is a payload
      behind an eight-byte header and every common size rounded up: five
      million of them walk in 17 ms against bun's 20 and node's 56. Finer
      classes stopped two wrong sizes rounding together, so under `--rc-check`
      a block now carries the size it was asked for and the line that asked,
      and `rc-test.sh` checks the pair. That found six more decoders that
      allocate a worst case and free by what they used

- [x] BC. Generics, monomorphised. `class Box<T>` was "unknown type `T`" and a
      type argument had to be one this compiler holds as a pointer, so `id(3)`
      was refused. Both were the same question about what a type parameter
      becomes at run time, and the answer is one class and one body per set of
      arguments: `Box<number>` holds a double where `Box<string>` holds a
      pointer, and the representation fixpoint walks each instantiation under
      its own scope rather than copying the first one's answer. Three things
      were already wrong and only showed once one body was walked twice. A
      lambda written in a generic body was keyed by its syntax, so the second
      instantiation redefined the first's lifted function. A parameter property
      never demoted its field, the store being synthesised rather than walked,
      so `new BoxN(2.5)` read back 2. And what one class member proved about
      `this` was still believed by the next, which accepted a sibling returning
      `this.v` as a `string` and answered null; an assignment also cleared what
      it proved before its own right side was typed, so
      `while (c !== null) { c = c.next }` reported the null it had just ruled
      out. A static on a generic class and `instanceof` of one are refused by
      name: both are one thing in JavaScript and one per instantiation here

- [x] BD. A function called where it is not named, and a method with its
      receiver. `fs[i](x)` is the indirect call a closure in a variable already
      gets, so an element of an array of them, a property of a record and the
      answer of another call are one path. `c.m` stays a compile error and now
      says why, JavaScript handing back the method with no receiver at all;
      `c.m.bind(c)` is a closure over it and a thunk that dispatches through
      the vtable where more than one implementation is reachable. `infer` went
      with them: a conditional's pattern is matched against the checked type
      rather than compared, so `T extends (infer U)[] ? U : never` and every
      `Awaited` or `ReturnType` written by hand resolve instead of being
      refused

- [x] BE. What a data-oriented walk was paying that the machine was not.
      Measured against the same programs written in C and compiled with the
      same clang, because beating the engines says nothing about how much is
      left: an entity update loop over two million objects is 57 ms either way
      and one array per field is 8 either way, so the loops themselves are at
      the ceiling. What was not: `a[i] = v` written as a statement read the
      place back to answer with, which is a load on the store it had just made
      and, for a counted element, a retain and a release with nothing between
      them. A store into a container took a second reference where the one the
      local held was about to be released, which is the same reference going in
      and coming out. And the bump allocator handed out one-megabyte chunks,
      which is a size no kernel can back with a huge page: five million
      particles walked out of allocation order spent 30.5 million of their
      twenty million reads in the page walker, and 1.02 million with the chunks
      aligned. The last one is the fragile one: adding four lines to the chunk
      path took the whole allocator out of line at link time and cost 36% of an
      allocation loop, so every slow path that shares a function with a hot one
      is `noinline` and `cold` now. `alloc` 55 ms against 78, `field_mono` 42
      against 73, `poly` 58 against 84, `push` 25 against 39, `strbuild` 14
      against 22, and building five million objects 12 ms against 26

- [x] BF. A terminal, under a namespace this compiler owns. `tsllvm:tui` is
      seventeen helpers over a vendored termbox2, which beat termpaint by 11x
      to 34x on time and by six on the bytes a frame emits; the bytes are the
      number that decides it, being what a session over a network pays. The
      widget layer above it is TypeScript in `lib/tui/`, compiled with the
      program that imports it: `Rect`, `Constraint`, `Layout`, `Style`,
      `Span`, `Line`, `Surface`, `Terminal`, `Block`, `Paragraph`, `List`,
      `Table`, `Gauge`, `Chart`, `Canvas`, `BarChart`, `Sparkline`,
      `Scrollbar` and `Tabs`. A widget tree is monomorphic classes with
      vtables over reference counting with no collector to pause a frame, and
      the alternative was a line of `src/api/tui.rs` per widget method with a
      call boundary in the middle of the render pass. The layout solver is one
      pass rather than cassowary, which is what a terminal layout actually
      asks. A frame through the whole stack is 17.3 us and 113 bytes at
      120x40, against 9.7 us and 107 for the bare C loop underneath it. The
      vendored copy carries two patches: `tb_init` answered
      `TB_ERR_UNSUPPORTED_TERM` for any `TERM` the six built-in tables and the
      system terminfo could not resolve, and `tb_print_ex` walked codepoints
      rather than grapheme clusters, which drew `U+26A0 U+FE0F` at width 1, a
      ZWJ family at 6 and a skin tone at 4. node has no `tsllvm:tui`, so the
      gate had to be built: golden escape streams recorded on a pty, and the
      two scenes that share a first frame checked against each other so that
      what is left between them is one `present` and nothing else

- [x] BG. The rest of `Array.prototype`, and `node:tty` in full. Sixteen array
      members were a compile error naming them: `findLast`, `findLastIndex`,
      `reduceRight`, `flat`, `flatMap`, `toReversed`, `toSorted`, `toSpliced`,
      `with`, `splice`, `copyWithin`, `keys`, `values`, `entries`, `at` and
      `Array.of`, plus `new Array<T>(n)`. Three are places where an
      approximation is easy and wrong, so each has its own mechanism: `splice`
      moves the removed references into the array it answers rather than
      copying them, `with` raises where every other index in the surface
      clamps, and `copyWithin` retains the source before it overwrites so that
      a block copied over itself cannot free what it is reading. `flat` takes
      a literal depth because the depth is the result type. `node:tty`'s two
      classes are one type, both being a descriptor that is a terminal, and
      which descriptors are accepted is libuv's rule rather than `isatty`: a
      regular file and a character device that is not a terminal are refused,
      a pipe is taken and the stream then reports `isTTY: true` however untrue
      that is. `getWindowSize`, `cursorTo`, `moveCursor`, `clearLine` and
      `clearScreenDown` call the same helpers `node:readline` does, so the two
      spellings cannot come to write different escape sequences

- [x] BH. raylib, rlgl and raygui, bound whole and shaped over. 841 entry
      points: 778 generated from the three headers by
      `runtime/vendor/raylib/genshim.py`, 37 written by hand, 6 with no entry
      point behind them, 92 struct field accessors, and 27 refused by name with
      a reason each. The generator is the file to change: one parse writes the
      C wrappers, both Rust tables, the TypeScript over them and the complete
      re-export, so a member, its helper and the wrapper behind it cannot
      disagree about arity. A value struct of eight leaves or fewer is
      flattened into scalar arguments and a bigger one travels through a
      `Float64Array` window; a `Color` is one `i64` as `0xRRGGBBAA`; a struct
      holding a pointer of its own is boxed, and the boxes are remembered so
      that an interior pointer such as `model.meshes[0]` survives being passed
      to the `unload` its type names. Making raylib's 35 structs compiler
      builtins was measured and rejected: a row in `ty::BUILTINS` carries a
      `dup`/`drop` pair, which makes a `Vector2` a counted heap object, and
      `a.add(b).scale(0.5)` chains with zero allocations as a plain class
      because the escape analysis puts every intermediate on the stack

- [x] BI. The shape over all of it, and the half of it that had never been run.
      `Animation` carries the playhead rather than the model, because two
      creatures playing one walk out of step is the ordinary case, and its
      frame is a fraction: raylib interpolates between the keyframes either
      side, so a quarter second at 30 frames a second is 7.5 and an integer
      there is a compiler bug. `Mesh.build` takes raylib's own flat layout and
      refuses a length that does not match the vertex count; `drawInstanced`
      takes a `Matrix[]` and is one draw call. `gl` is rlgl's 162 entry points
      under the same shape, and its state setters submit the batch first
      because rlgl holds described-but-not-yet-drawn geometry and the driver
      applies whatever state is current when it goes out. Three bugs came out
      of writing the gate for it: a sound alias unloaded samples that belonged
      to the sound it came from, a shader that failed to link was raylib's own
      default rather than an error, and `Image.alphaClear` fills in what is
      already transparent rather than clearing anything. `golden.ts` is 193
      checks against 107, over 3D collision, model drawing, mesh generation, a
      render target under a shader, rlgl in immediate mode, a skeleton with two
      animations on it, the image chain and the audio device

- [x] BJ. `node:fs` reads and writes bytes, which it could not. Every one of
      `readFileSync`, `readFile`, `FileHandle.readFile` and the three writes
      beside them took or answered a string alone, so a program with bytes in
      hand -- an image, an archive, a model it generated -- had `openSync` and
      `writeSync` and nothing else. Node's rule is that the encoding decides:
      a `Buffer` where nothing said how to read the file and a string where
      something did, and a string or any typed array to write. One declared
      parameter cannot say either, so each member is a rule that reads what was
      written and a lowering that picks between three helpers, which is what
      `crypto`'s `update` already did for the same reason. The encodings are
      `Buffer.prototype.toString`'s, so hex, base64, latin1 and UTF-16 all read
      the way node reads them without a second implementation of any of them,
      and `{ encoding: "utf8" }` needed one new question on the `Ret` trait: a
      string written out under a key, which `written_name` could ask only for
      `name`. A read of 8 MB a hundred times is 21 ms against node's 63 as
      bytes and 38 against 66 as text, because the bytes are read into the
      array's own payload and the pass a string owes to measure its UTF-16
      length and repair what is not UTF-8 is a pass a `Buffer` does not owe.
      A write of 4 MB a hundred times went from 36 ms to 11 against node's 36,
      and that one was not about the binding at all: the sync half opened with
      `O_TRUNC` where the promise half already carried the measurement saying
      not to, so every write freed the file's pages before writing a byte and
      then allocated them all again. Overwriting in place and shortening
      afterwards only where there is anything to shorten is what the promise
      half already did, and the same loop in C is 11 ms either way it is
      written
- [x] BK. A `throw` whose handler is in the same frame does not unwind. The
      raise was 290 ns and `perf` put 40% of it in `_Unwind_RaiseException`
      and `_Unwind_Find_FDE`, which is a search for a handler this compiler
      had already found: `Term::Throw` carries the pad it would unwind into,
      so the MIR knows. What the handler reads is `tsi_exc` and `tsi_exc_ops`,
      which the raise sets before it starts looking, so the fast path is those
      two stores and a jump. The pad is written in two halves for it, because
      a `landingpad` may be entered only from an unwind edge: the pad itself,
      which takes the unwinder's exception object apart, and a `.body` label
      after it that both ways in reach, so the releases between the throw and
      the handler are the same block either way rather than a copy that could
      drift. Only a pad that stops the exception, which `pad_catches` already
      answers: a `finally` with nothing catching under it ends in a `resume`,
      and a `resume` needs the `_Unwind_Exception` a branch never allocated.
      A hundred thousand throws caught went from 28 ms to under one, and two
      million caught and read in the handler are 6 ms: 3 ns a throw against
      bun's 171 and node's 1,677, on the row where bun led.

      `await` of a rejected promise is the same question one rung down, and it
      raised because `ts_await_value` is a C frame the exception had to cross.
      The answer is a twin that reports rather than raises: it leaves the
      failure in the same two globals and writes a flag through its last
      argument, the caller tests that and branches, and one body under both
      halves is what stops the two coming to disagree about what an `await` of
      a rejection settles with. `rt::CHECKED` is the row that pairs them, so a
      second helper of that shape is a row rather than a case in the emitter,
      and `mir::fast_throw_pads` asks the same question of a call that it asks
      of a throw. A hundred thousand rejections caught went from 35 ms to
      under one, and three hundred thousand caught and read in the handler are
      3 ms against bun's 67 and node's 447, which was the last row bun led.
      `benchmarks/micro/throws.ts` and `awaitthrow.ts` are the two
- [x] BO. A generic's constraint is checked against what the call inferred.
      `f<T extends string>(x: T)` took a number and `<T extends { n: number }>`
      took a string, both of which `tsc` refuses: `src/infer/generic.rs` read a
      constraint as the answer for a parameter nothing pinned and never as a
      bound on one that was. Accepting a program `tsc` rejects is the direction
      that compiles a layout the annotation does not license, which is what
      `types.sh` says its `tsc-rejects` line is for, and
      `examples/types/g_constraint_refused.ts` is now one.

      `satisfies_bound` is the predicate and is deliberately not `compatible`.
      A body is monomorphised on the type that arrives, so a bound asks for a
      shape and never for a slot the pointer can be reused in: `string`
      satisfies `{ length: number }` and no `string` may sit in one,
      `("a" | "b")[]` satisfies `string[]` and assigning one would let a plain
      `string` be written into it, and `unknown` asks for nothing at all.
      Three rules and no more, each of them a probe that was already in
      `examples/types/` and each of them failing the hour the check was written
      against the wrong predicate. What a receiver's members are comes from
      `tc_member_of` rather than from a second copy of the rule that makes
      `length` a member of a `string` at all, which is the difference between
      one answer and two that drift
- [x] BP. `node:stream/consumers`, which is a stream drained into the value it
      holds. Six names over one drain, and TypeScript rather than a table for
      the reason `lib/test/` is: a drain is a `for await` and a concatenation,
      which is a data structure and not a syscall, and as a table it would have
      been a call boundary around a loop the compiler can see through, with the
      drain written in C for a `ReadableStream` whose `pull` calls back into
      compiled code. That is a coroutine the runtime cannot spell.

      The parameter is a *bound* and not an annotation, and that is the whole
      of why it compiles at all: a `Readable` and a `ReadableStream` are both
      `AsyncIterable` to `tsc` and neither is assignable to one here, a slot
      declared that way being released through an async generator's
      destructor. A bound has no slot, so `satisfies_bound` says yes where
      assignment says no, and both stream kinds go through the same six.

      The chunk is a string or bytes, which is node's own signature and was a
      refusal here for a while. One body could not serve both: the arm for the
      chunk type an instantiation is not gets type-checked all the same, and
      `typeof c === "string"` over the concrete type is a redundant test this
      compiler will not narrow the other arm of to the empty type. So the chunk
      is widened into a `string | Uint8Array` local before it is asked about,
      which is a real union and narrows to both, and which costs a tag in the
      pointer's low bits and no allocation. What lets a stream of either arrive
      is `satisfies_bound` being covariant in an async iterable's element, for
      the reason above: a bound has no slot. `text` concatenates a string chunk
      rather than encoding and decoding it, which is node's own order and is
      what keeps a lone surrogate one where `Buffer.from` answers U+FFFD;
      `examples/types/stream_consumers_strings.ts` is the probe
- [x] BT. A `yield` goes to what the generator declares it hands over, which it
      did not. A `return` converts to `body.ret` and a `yield` converted to
      nothing but a representation, so `yield "a"` in a `Generator<string |
      Uint8Array>` handed the pointer over untagged and the low three bits a
      sum keeps its member in read back as tag zero: every string arrived as
      bytes. `body.yields` carries the declared element and both halves convert
      to it, the `yield` itself and the `hand_over` the three `yield*`
      delegation loops share. Found by the line above rather than by a test,
      which is the argument for a library written in the language:
      `examples/conformance/generators.ts` yields both members now and
      delegates to an array of one
- [x] BU. What else a frozen binding is worth, which is more than the counting.
      `frozen_globals` proved the array cannot change in order to license the
      borrow, and the same proof answers two questions the code was still
      asking at run time: how long the array is, which the literal that made it
      said, and whether an element is the null pointer, which the element type
      said. The length becomes a constant, so a bounds check on a constant
      index folds. The load carries `!nonnull`, so the test `a[i]!` compiles to
      folds in LLVM rather than here, the local that test reads being the join
      of the element and the `undefined` the out-of-range arm answers.

      Neither is about the compare. LLVM will not hoist a load a branch guards,
      so `draw.rect(RECTS[i], colour)` four times a turn reloaded the payload
      pointer and all four elements every turn, each behind its own bounds
      check and its own `!`. Fold both and the body is straight-line, LICM
      lifts the lot, and over data the compiler cannot see through it is 220
      million instructions retired against 90 million and 38 ms against 28,
      which is to the instruction what the same frame costs with the four
      elements hoisted into locals by hand. Folding the bounds check alone
      reaches 170 million and no time at all, the null test still standing
      between the second element and the loop header.

      Over `benchmarks/micro/singleton.ts`'s own data it is not 28 ms either.
      With the loads gone the body is loop invariant, so LLVM closes five
      million turns of it into the sum they come to and the row reads 0 against
      node's 17 and bun's 17. The file says so rather than being reshaped until
      it measures something again: the checksum still has to agree with both
      engines, and a regression anywhere in the chain puts the milliseconds
      back, which makes it a better guard than a number.
      `examples/conformance/frozen_arrays.ts` is where the behaviour is
      pinned. Six of its shapes are ways of *not* being one: an element type
      that admits the absence, a store past the end, `new Array(n)`, a literal
      built from a spread, and an array shortened afterwards. The sixth is
      numbers, whose slots have no spare bit pattern for an absence, so an
      element load out of one can claim nothing either way
- [x] BQ. `AbortSignal.abort` and `AbortSignal.any`, the two statics that
      answer a signal nothing owns a controller for. `any` is a list of sources
      each holding the other end: the derived signal holds a reference to every
      source and each source names it back without one, so a source cannot be
      freed while something derived from it is alive and the back pointer is
      always to something still there. No cycle, a source knowing nothing of
      what derives from it until one says so.

      A list of its own rather than the `SigWatch` the HTTP client uses, and
      that is the standard's order rather than a convenience: an abort
      algorithm runs *before* a signal's own `abort` event and a dependent
      signal is aborted *after* it, so the two cannot share a pass. Measured
      rather than read, and the first shape got it backwards:
      `a.signal.addEventListener` beside
      `AbortSignal.any([a.signal]).addEventListener` runs the source's first
      under node and under bun, and ran the derived one's first here.

      `AbortSignal.timeout` is the third and is refused by name. Its reason is
      a `TimeoutError` reading "The operation was aborted due to timeout" under
      node and "The operation timed out." under bun, and unlike `abort` there
      is no argument a caller could settle it with: it is the disagreement
      `controller.abort()` already refuses over, one message further out of
      reach. `examples/types/abort_timeout.ts` counts it
- [x] BR. A callback `node:fs` hands a program is not a microtask. It was one,
      the callback half of `readFile` and its neighbours being the promise half
      plus a continuation and a continuation riding the queue this loop treats
      as the microtask queue. What that decides is whether the tick queue is
      drained before the next microtask: a microtask says the drain is
      part-way through, so the ticks are not looked at again until it is
      exhausted, and node's is a poll-phase callback whose ticks go first. So
      `process.nextTick` inside an `fs` callback ran after a `then` queued
      beside it and runs before it now, which is node's answer and bun's.

      One flag on the task and one helper each, `ts_spawn_reaction` for a
      promise reaction and `ts_spawn_callback` for node's callback form, so the
      runtime is told which rather than guessing from the shape. Nothing else
      moves: both still ride the ready queue in the same place, and the
      callback still runs before a timer armed beside it, which was the half
      that was already right. `examples/conformance/fs_callback_order.ts` holds
      all four against node and bun
- [x] BL. A module-level binding written once is borrowed rather than counted.
      `draw.rect(RECTS[i], colour)` reads the singleton out of a global and
      the rectangle out of another, and each was dup'd to be passed and
      dropped afterwards for a value that cannot go: the binding holds its
      reference for the whole run. `stable_globals` is the program-wide half,
      because a body on its own cannot see the assignment in another one, and
      it asks three things: one write in the program, that write in the module
      initialiser, and its block not on a cycle. The third is the one that is
      easy to miss: one assignment *written* is not one assignment *run*, and
      `for (…) g = new T()` replaces the value every turn. The other half is
      that nothing in the group may keep the value, which is
      `mark_borrowed_params`'s own walk with one difference: a copy into
      another local of the group keeps nothing, because that local is being
      borrowed too. Without that the group would be the temporary the builder
      routes every global read through, and that temporary is always copied.
      A frame making four such calls went from 48 counting operations to 20,
      which is 1.11 billion instructions retired against 545 million and 27 ms
      against 14. `benchmarks/micro/singleton.ts` is the row and `just rc` is
      the gate, the failure mode here being a free rather than a leak
- [x] BM. `setImmediate`, on a check phase of the loop's own. It was declared
      and refused, the reason being that a one-millisecond timer standing in
      for one is ordered against every other timer in the program and that
      ordering is the whole of what the name is for. So it is a queue rather
      than a timer, drained after the poll and before the next batch of
      timers, and what it took beside that queue is `Immediate` as a type of
      its own: node's `clearTimeout` leaves an immediate running and its
      `clearImmediate` leaves a timer running, which one type here would have
      accepted and quietly got wrong, and `tsc` separates them too. Three
      rules were read off node rather than out of the documentation, and each
      one is a line of `runtime/async.c`: the ticks and the microtasks are
      drained after every immediate rather than after the batch, which is what
      running one per pump gives; an immediate queued from inside one waits for
      the next turn, which is what the two halves of the queue are for; and a
      queued one holds the loop up until it is cleared or `unref`'d, which is
      the count every one of the ten places that ask whether there is work left
      now reads. `examples/conformance/immediates.ts` holds all of it against
      node and bun, and nothing in it races a timer: node's answer for that one
      depends on how long the module body took and is not the same twice
- [x] BN. `node:stream/promises`, whose `pipeline` answers the outcome. The
      callback form answers the destination, so that a program may go on
      listening to it, and this one answers a promise that resolves where the
      source ran out and the sink took everything and rejects with the source's
      own error where it did not: a different member and not a wrapper, which
      is what the two answers being different types means. One pipe underneath
      either way, and the destination is taken down on a failure either way,
      which is what makes both of them a `pipeline` rather than a `pipe`.
      `finished` is the module's other member and takes either half, so which
      helper it is comes from the argument rather than from the line. What it
      answers is node's terminal state by terminal state: a stream that ran out
      or was ended resolves, one whose read or write failed rejects with that
      failure, and one destroyed before either rejects with `Premature close`,
      which is the message both engines write. A stream *let go* before it
      finished is the same premature close, because nothing is left to settle
      the promise. Two fields beside the promise carry how it ended, so a
      `finished` asked after the fact answers what one asked before it would
      have: the promise is made only where something asks, and the outcome is
      recorded whether or not anything did
- [x] BS. An element of a module-level array is borrowed too, which is the half
      `confined` cannot answer. `mark_element_borrows` asks whether the
      container is one this body made and never let out, and a global is not:
      anything at all could pop it while the borrow is open, and `const r =
      RECTS; r.pop()` does it through a name the binding never had. So the
      question moves to the program. `frozen_globals` asks, of every local that
      may name what a binding holds, whether it is only ever mentioned in one
      of four shapes -- the load that names it, a copy of that name, an element
      read, and its length -- and takes the binding out for anything else, a
      call of any kind included. `pop` is a runtime helper, so the allowance
      `confined` makes for one cannot be made here.

      What that buys is not a wider region but no region at all. The array
      holds the element until the program ends, so the borrow crosses calls,
      joins and loops with nothing to follow it through them:
      `mark_frozen_element_borrows` is `mark_global_borrows` one level in
      rather than `mark_element_borrows` one level out, and the only other
      thing it asks is that nothing in the group keeps the value. That is what
      reaches through the diamond `a[i]!` compiles to, which a region walk
      stops at: the arm answering `undefined` is a copy like the arm answering
      the element, and a group holding one and not the other is a group the
      join undoes.

      What a body's assignments do not account for is the trap, and a
      parameter is where it bites: what arrives in one is not an assignment, so
      `function f(xs: T[]) { const a = xs[0]; xs = FROZEN; }` read every
      definition of `xs` as the frozen binding and borrowed an element of the
      caller's array. That is a free rather than a leak, and `--rc-check`
      answered a poisoned word where the field should have been. A cell and an
      interior pointer are the same gap by another route, so all four are
      refused together.

      `benchmarks/micro/singleton.ts` went from 20 counting operations to none,
      530 million instructions retired to 235 million, and 13 ms to 12 against
      node's and bun's 17. `examples/conformance/element_borrows.ts` carries
      the seven shapes that have to keep their counting, and `just rc`
      compiles it with the poison on

**1d. The timers, and the handle that makes one cancellable.** `setTimeout`
answered nothing, so a timer could be armed and never cleared and
`setInterval` could not exist at all. It answers a `Timeout` now, which is
node's own shape: a number would have to be looked up in a table the loop does
not keep. `setInterval`, `clearTimeout`, `clearInterval`, `ref`, `unref`,
`hasRef` and `refresh` are all built on it.

A repeating timer is armed again after its callback returns rather than on a
fixed grid, which is node's rule: one whose callback takes longer than the
period does not queue its next call behind itself. An `unref`'d timer still
fires if the loop is up for another reason and no longer keeps the loop up by
itself, which is the whole of what `unref` means and is a question `timers_live`
now asks per timer rather than counting them.

Printing one is refused by name. Node prints a `Timeout` as its internals,
including `_idleStart`, which is a clock reading, so no two runs of node agree
with each other about it and bun prints something else again; `console.log` says
so rather than answering a third thing.

## Not implemented

These are compile errors with a specific message, never silent divergence:

- an array whose elements are values rather than pointers. Measured before
  designing, which is what `benchmarks/objects/millions.ts`, `scattered.ts` and
  `values.ts` are: one walk over five million entities, laid out three ways.
  Pointers walked in allocation order is 18 ms, the same array in any other
  order is 90, and one array per field with no pointers in it is 7. The middle
  row is what an entity array is after a few frames of making and dropping, so
  the layout is worth an order of magnitude rather than the 2.4x the best case
  shows, and 82 MB against 187. What is not settled is whether the compiler
  should reach it on its own. The packed layout is already reachable by hand,
  and already faster here than in either engine. Inferring it costs an escape
  and identity analysis over every array, a second element ABI, and a rule for
  when `a[i]` is a place rather than a copy
- a record whose keys are known: `Record<string, T>` with a type per key. A
  layout has fixed offsets and a record is a hash table, and a mapped type over
  a record of definitions wants both, the precise type per key for the reader
  and the table for the code that walks it. `ctx.args.times` is the union a
  record read answers rather than the `number` its definition asked for, which
  is what a clap-ts program narrows at each use. Nothing is wrong at run time;
  what is missing is the precision
- `any`. `unknown` holds a string, a number, a boolean, `null`,
  any array and any record; a `Date`, a class instance or a `Map` inside one is
  a compile error naming the type, and so is an array or a record whose
  elements are one of those, `rt::any_kind` being what says a container can
  describe its own slots
- unions other than `T | null`, `T | undefined`, string literals, whole-number
  literals, and discriminated unions of object shapes. Each rejection names the
  member that made it one
- `JSON.parse`'s reviver, which is a call per name and per value with `this`
  bound to the holder. The parse itself is built
- an import cycle whose files read each other *as they run*. One that closes
  through a name reached only inside a function has an order after all and is
  built: `PlainDate.toZonedDateTime` and `ZonedDateTime.toPlainDate` name each
  other for a value, neither module body reads the other, and node and `tsc`
  both accept it. A `const` in one initialised from the other is the refusal it
  always was
- importing a value declared only in a `.d.ts`, there being no code behind it
- `delete` of a property the layout must have, there being no slot a fixed
  layout could remove. One that admits `undefined` is built: the layout keeps
  a presence bit for it and `delete` clears that
- spreading an array into a call, whose length is not known ahead of time
- `new.target`, which is the class as a value, and a class is not a value here
- decorators, `abstract`
- builtins as first-class values (`arr.map(String)`). `filter(Boolean)` is
  built, as the truth of the element rather than as a closure
- a structural type with a data member in it, satisfied by a value of another
  layout. A type every member of which was written as a method is built, as a
  witness carrying the value and its methods bound to it; one with a field
  cannot be, there being no offset in the value to read it from. Two layouts
  where one begins with the other are related, which is what a subclass and its
  base already are, and layout order is alphabetical so
  `{ finish, stderr, stdout, styles }` does not begin with `{ stderr, stdout }`
- `{ write(c: string): void }` and `{ write: (c: string) => void }` as one
  type. They are one in TypeScript and two here: the first is a set of methods
  a value satisfies and the second is a record of function-typed properties,
  which a program spreads, indexes and writes out as a literal. The interning
  key carries the difference
- a method reached through a witness whose lowering is not a runtime call
  taking the receiver and the arguments as written. `api::thunkable` is the
  test and the refusal names the type
- cycle detection, which will be a compile error rather than a collector
- `Array.prototype.sort` is `qsort`, which no libc guarantees is stable where
  the language requires it to be. glibc's is, at every size measured, and
  musl's is a smoothsort and is not. Nothing here has diverged and the fix is a
  merge sort of our own
- `async function*` and `yield*`
- regular expressions, `Symbol`, `Proxy`, `eval`
- `await using`, `using` at the top level of a module, and `for (using x of
  xs)`. `using` in a block or a function body is built and disposes at the end
  of the scope holding it, in reverse declaration order and on the throwing
  path as well as the normal one. The three above each name what to write
  instead: an explicit `await`, a block, and the declaration moved into the
  turn. `DisposableStack` and `AsyncDisposableStack` are declared and not built
- `next(v)` sending a value into a generator, and `return v` out of one
- cancelling a task, and any scope that owns its children
- a value that crosses a port and is not a `number` or a `SharedArrayBuffer`.
  A worker is a thread and shared memory works, but what a `postMessage`
  carries is eight bytes and what `workerData` carries is a shared buffer;
  anything else is a compile error naming the type, because moving a counted
  value across a thread needs the sharing analysis below
- a `tsllvm:parallel` body that calls out, throws, or is `async`. What it may
  touch is read off its own MIR. That walk stops at a call, so following the
  call graph would relax the first; the other two want an exception to have a
  way back to the thread that started the call
- the reference count encoding's negative half for every type. It is in use for
  the four pairs a parallel body can reach, which are an object, a string, an
  array and the generic path; the other seventy-five each have a dup and drop
  of their own and none of them is a value that can cross. A socket, a timer
  and a database handle are refused where they are written
- `Intl.DurationFormat` and `Intl.Locale`, the two ECMA-402 surfaces node has
  and this does not. Each is a compile error naming it, and the first says what
  it holds up: `Temporal.Duration.toLocaleString` is the one member of the nine
  `Temporal` classes that has nowhere to go. A tag is a string everywhere here,
  which is what the second would have wrapped
- `Intl.RelativeTimeFormat.prototype.formatToParts`, because node's array holds
  two object shapes: a numeric part carries a third key naming the unit and a
  literal part does not, and an array here holds one type. A record with an
  optional `unit` would print the key on the literals, where node has none.
  `Intl.DateTimeFormat.prototype.formatRangeToParts` is the other one declared
  and not built, and is the walk rather than the shape: `formatRange` already
  opens the `UFormattedDateInterval` it needs
- `Intl.Segmenter` and `Segments` in a *type* position. Both carry the
  granularity in the type, a word segment having an `isWordLike` the other two
  do not, so neither name stands for one type; the construction gives a value
  its type instead. The other seven `Intl` surfaces do resolve in an annotation
- the `iso8601` calendar, whether written as `-u-ca-iso8601` or as an option.
  CLDR gives it patterns and almost none of the names they ask for, and node
  fills those in itself rather than through ICU: its wide months are the
  Gregorian ones where ICU has none, its day of the month for a date before the
  era is the Gregorian one, and its narrow era is `B` where its long one is
  empty. bun formats it as ICU does, which is what this would, so the answer is
  to stop and say so
- a wasm module whose bytes are not known when the program is compiled.
  `WebAssembly.compile` and `WebAssembly.instantiate` over a buffer have no
  type section to read and no code to call, so they are refused by name;
  `import * as m from "./m.wasm"` is the form that works
- the wasm proposals this compiler declines by name and by byte offset: the
  garbage collector, exception handling, threads and atomics, multiple
  memories, a 64-bit address space, and relaxed SIMD, whose whole point is
  that the answer may differ between hosts

## Next, in order

Written here rather than in a file of its own. One tracker.

**The standard library, counted.** `just ledger` probes every member the engines
have by compiling a program that reaches it, and writes `es/LEDGER.md`. It is
generated rather than grepped because `src/api/` is not the whole surface:
`Array.prototype.map` and `flat` are built with no row, `Math.PI` is a constant
in `src/build/`, and a diff against the table reports all of them missing. Over
the surface enumerated from node 26.8.1 and bun 1.4.0, and written here by the
generator rather than copied:

<!-- ledger:counts -->

```
 575  built
 106  declared and refused by name
  13  refused, and not in the API table at all
 136  on a type that does not exist here
  60  known to the checker, no probe could call them
 890  members in all

ES2026    16 of 16 built
ES2027   214 of 258 built
```

Every one of those is a compile error naming the member, so nothing measured is
silently absent. `NEXT-ES2027.md` is the brief for the eleven proposals the
current edition is made of and the order to close them in.

`NEXT-GENERICS.md` is the current brief: generic classes and the one design
question under them, a type parameter that can be a number, a method as a
value, and the array-of-values layout a program walking a million entities a
frame needs. It carries what was measured rather than assumed, including that
this compiler's reference semantics already match node's.

Async generators, cancellation and structured concurrency were the first three
here and are done; `NEXT-CONCURRENCY.md` is what they left behind. Sockets, HTTP
and the request body were `NEXT-IO.md`'s stages four, five and seven and are
done too. What is left of that file is at the end of it and is not repeated
here.

`NEXT-IO.md` carries the decisions each of these rests on, as its stages 9 to
12. This is the order and the reason for it.

**0. The networking surface, in the order it was built.** `net.isIP` and its
two halves are done, in `runtime/addr.c`, which is a unit of its own because
none of it opens a descriptor. `node:dgram` is done as `dgram/promises`, on the
same watcher discipline `net.c` uses. `node:dns` is done: `lookup` through
`getaddrinfo` on a pool thread, and `resolve4`, `resolve6`, `resolveCname`,
`resolveNs`, `resolvePtr`, `resolveTxt`, `resolveMx`, `resolveSrv`,
`resolveSoa`, `reverse`, `getServers` and `setServers` through a stub resolver
in `runtime/dns.c` rather than c-ares. `lookupService` is `getnameinfo` on the same pool: an address and a port back
to a host name and a service name, with the address parsed rather than resolved
so a name there is an argument error and not a second lookup. What is left of
it is `resolveCaa` and `resolveNaptr`, whose last key is the record's own tag
so the shape is a union rather than a record, and a TCP retry for a truncated
answer.

`node:net`'s own event surface is built: `createServer`, `server.listen`,
`server.on("listening" | "connection" | "close" | "error")`, and a socket with
`on("data" | "end" | "close" | "error" | "drain")`, `write`, `end` and
`destroy`. `net.Server` and `net.Socket` are separate types from `Listener` and
`Socket` for the reason those two are separate from each other: a promise-shaped
socket is read when the program asks and an event-shaped one whenever there are
bytes, so `write` answers a promise on one and a boolean on the other and one
surface cannot say both. Mixing them is a type error rather than something the
runtime refuses at the call.

The cycle that shape makes is real and is handled without weak references. A
listener that captures its own socket, which is what every echo server in node
looks like, is a reference from the socket to itself; the listeners are
released when the socket reaches its terminal state rather than when its count
runs out, so the closures let go of it then.
`examples/leaks/net_events.ts` measures that at two sizes.

`once`, `off` and node's `addListener` and `removeListener` aliases are built,
several listeners per event run in the order they were registered, and
`net.connect` and `createConnection` answer a socket that reports through a
`connect` event. `examples/conformance/net_server.ts` is a program written
entirely against node's surface, which is why it is a conformance case rather
than an extension: bun and node run the same bytes and all three agree.

`node:dgram`'s own surface is built on the same machinery: `createSocket`,
`bind`, `send`, `close`, `address`, and `message`, `listening`, `close` and
`error` listeners. It was the second emitter, and it is the reason the listener
code is a unit of its own rather than a copy.

`runtime/emitter.c` owns the lists and every rule about them: registration
order, a `once` listener unlinked before it runs, `off` by function identity,
and a listener that removes another while the list is being walked. Three
emitters keeping their own copy of those would be three places for them to stop
agreeing. What stays with each emitter is which events it has and when they
fire, both of which are irreducibly its own: `net`'s read loop and `dgram`'s
`rinfo` are not the same code and should not be.

A name can be used inside its own initializer's callback, which is how node's
documentation writes every server it has: `const server =
http.createServer((req, res) => { ... server ... })`. Three things had to be
true. The binding's type is recorded before the initializer is typed, from the
annotation or from what the table says the call answers. The variable is held
in a cell rather than copied, because JavaScript captures the binding and the
value is not there yet. And the cell is made before the initializer runs rather
than after, which is what makes the closure's capture and the assignment the
same storage; making it afterwards was a segmentation fault rather than a wrong
answer.

`node:http`'s own server is built and is genuinely an adapter: `createServer`
registers a `request` listener, the listener is handed a message to read and a
`ServerResponse` to fill in, and the promise that `end` settles is the one
`serve`'s parking, ordering and batching already knew how to wait on. Nothing
under it is a second server.

The framing is node's, which is the part that is easy to get almost right.
`end(body)` on its own knows the length and sends a `content-length`; a `write`
before it does not, so the head is already gone by the time the length is known
and the body goes out chunked, one chunk per `write`.
`examples/extensions/http_server.ts` reads the bytes off a socket rather than
through a client, because reading it through a client would hide exactly that.

The client half is built, in `runtime/httpc.c`: a request writer, a response
parser over the picohttpparser the server already reads requests with, and a
pool keyed on scheme, host and port so a burst is one connection rather than
one each. It has two surfaces over the one implementation. `fetch` is node's
whole Web one bar what needs a type this compiler does not have, and
`http.request`, `http.get` and the `https` pair are node's own: the program is
handed a `ClientRequest`, writes into it, ends it, and is told the answer
through a `response` event.

That second one needed no general `EventEmitter`. A `ClientRequest` has two
events with known signatures, `response` and `error`, which is what
`src/api/event.rs` is for; what a general emitter waits on is an *open* set of
names, and a client does not have one.

The two write different heads and both are node's, read off it through a raw
socket: `fetch` writes the connection's fields first and folded and adds five
of its own, and `http.request` writes what the program set first and then
`Host`, `Connection` and `Content-Length` capitalised and adds nothing.

What is left is the rest of a socket's own members: `setNoDelay`,
`setKeepAlive`, `setTimeout`, `pause`, `resume`, `bytesRead` and the flags; and
`writeHead`'s second argument, which is an object of headers and wants a member
that can take one. Neither is blocked.

A general `EventEmitter` still is, and not by any of this: `emitter.c` is
exactly what a user class would use. What it waits on is the typing. Every
event here has a name known at compile time and a listener signature to go with
it, which is what makes `on` a store into a known field; `class Thing extends
EventEmitter` has an open set of names and no signature for any of them, so
what a listener is handed has no answer. Declaring the events in the type,
which is how `@types/node` has modelled it since node 20, is the shape that
would work.

Nothing on a node module is a name node does not have. `net/promises` and
`dgram/promises` are separate modules for that reason, and the one place this
slipped, a `port` property on `net.Server` where node has `address()`, is gone.

**1. What a request is still for.** `JSON.parse`, the request body, `Buffer`
and the HTTP client are built, so an API server is a program that runs here
rather than a list of things it is waiting on. What is left before Express is a
general `EventEmitter` over a declared event list and node's own stream
classes.

What the three frameworks actually stop on was measured rather than predicted,
and none of them stops on a member: Fastify wanted three modules,
`node:async_hooks`, `node:diagnostics_channel` and `node:perf_hooks`; Express
wanted four and a computed `require`; and Hono stops on its own shipped
JavaScript, whose declarations are a parallel tree that TypeScript's per-file
resolution cannot reach. `NEXT-HTTP.md` section 3a has the original numbers.

All six of those modules are built now, and the same measurement re-run at
fastify 5.12.1 and express 5.2.1 answers **one error each**, both structural:

- **Express** stops on a computed `require` in `lib/view.js`, which is what
  CommonJS conditional loading looks like and is refused by name.
- **Fastify** stops on a genuine import cycle, `@fastify/ajv-compiler`'s
  `index.js` and `standalone.js` each requiring the other. Node runs that with
  partial exports; there is no order here that runs each module once, so it is
  the refusal it always was.

Two loader rules fell out of getting there and both are corrections rather than
features. A declaration file importing another package's declarations is not a
node resolution at all: `@types/express` writes
`import * as core from "express-serve-static-core"` and means
`node_modules/@types/express-serve-static-core`, so a specifier that node
resolution answers nothing for is asked of TypeScript's algorithm instead, and
only from a `.d.ts`. And a cycle that passes through a declaration file closes
through *types* rather than through code: a `.d.ts` has no statements to run,
and the edge from a `.js` to the declaration that types it is not an import at
all. `ajv/dist/types` and `ajv/dist/compile` each name the other, which is what
stopped Fastify before the real cycle did.

A third rule joined them for `Temporal`, and it is the same correction one step
further. An import is an ordering constraint only where the file *reads* it as
it runs: a class named inside a method is reached when that method is called,
which is after every module body in the program. `body_deps` is that question
and `runs_before` asks it, so `plain.ts` and `zoned.ts` may name each other and
`ajv-compiler`'s two halves, which `require` each other at the top of a body,
may not. Two things had to come with it. The edge a cycle is broken at is the
one nothing waits for rather than the one the walk happened to close on, or the
two files come out in whichever order they were reached in; and the declaration
passes run once quietly first, because a cycle has no order that puts every
file after the ones it takes a function's signature from.

`node:querystring` is the first of those four and is built: `parse`,
`stringify`, `escape`, `unescape` and node's older `decode` and `encode` names
for the first two. It is not `URLSearchParams` under another name and the
places it differs are what a program sees: a name written twice answers an
array rather than the last value, the separator and the equals sign are
arguments, a malformed escape travels unchanged where `decodeURIComponent`
throws, and a thousand names is a limit rather than an error.

`node:string_decoder` is the second, and it is not `TextDecoder` under another
name either. Node's label set is its own and matched without case, its `latin1`
is ISO-8859-1 rather than the windows-1252 the Encoding Standard's table sends
that label to, `hex` and `base64` are encodings there where the standard has
none, and `end` drops a trailing half code unit where the standard replaces it.
So the decoders are shared, in `runtime/encoding.c`, and the surface is not:
one runtime object under three types, which is why the counting pair in
`ty::BUILTINS` is the coder's.

Five hundred random chunkings across all seven encodings agree with node except
where the answer is half a surrogate pair, which is
`examples/divergent/surrogates.ts` seen from a decoder rather than from an
index: a UTF-16 stream may end on a lead surrogate whose trail never arrives,
node hands that half back, and there is no such string here.

`node:async_hooks` is the fifth, and only `AsyncLocalStorage` and
`AsyncResource` are built. A store is a slot on the task: every task, timer and
microtask captures the context in force where it was *made* and installs it
where it runs, which is node's own rule for what a callback sees, and
`runtime/async.c` is where the capture and the install are. `run` restores the
store when its body throws, which is what makes it control flow rather than a
call: the pop is emitted twice, once on each edge out of the body. `disable()`
moves a generation counter rather than setting a flag, because node's own
wording is that a later `run` brings the storage back while the frames a
still-open one left behind stay unreadable.

The hook surface is declared and refused by name. `createHook`,
`executionAsyncId` and the two id members need a registry of live resources
that nothing else here would read, and an id that is always zero would be worse
than saying so. `AsyncResource.bind` is refused for a different reason: it
answers a *function* carrying a captured context, and a function here is a code
pointer and an environment the compiler laid out, so making one at run time
means a thunk per signature that this compiler would have to synthesise.
`runInAsyncScope` is the same context with the call written where the signature
is known, which is why that one is built.

`node:diagnostics_channel` is the sixth. A channel is a listener list under a
name and the lists are `runtime/emitter.c`'s, so registration order, `off` by
function identity and a subscriber that removes another mid-walk are rules that
already exist rather than a second copy of them. A channel carries the type of
the message it publishes, which is what node's own declarations are generic in;
`@types/node` types a subscriber's message `unknown` regardless, so the
conformance case declares `tsc-diverges` for it. `traceSync`, `tracePromise`,
`traceCallback`, `bindStore` and `runStores` are refused by name: each calls a
function with a `this` and a variadic argument list, or binds a storage a
channel has no way to name.

`node:perf_hooks` and `node:tty` are the third and fourth, and both are small.
`performance.now()` and `performance.timeOrigin` are two readings of two
clocks, monotonic and wall, taken at the same instant so that adding them is
`Date.now()`; `performance` is a global as well as a member of the module,
which is what node has. `tty.isatty` is the one member of that module which is
not a stream, and `tty.WriteStream` is already here as `process.stdout`. What
this turned up on the way is that `process.uptime()` answered a small negative
number on the first call of a program that never asked twice, the origin
having been read *after* the reading it was subtracted from.

`parse` answers a `Record<unknown>`, which is the honest reading of node's
`Dict<string | string[]>`: a program has to ask which of the two it got either
way. And what it answers is an object made without a prototype, which node
prints as `[Object: null prototype] { ... }`; the bit is on the table rather
than in the type, because nothing in a `Record`'s type says which it is, and it
is part of the opening brace rather than a prefix in front of one, because the
twenty-six characters count towards the width that decides whether the line
wraps.

**1b. WebSockets, RFC 6455, both ends.** Built, and nothing was vendored for
it: the handshake is one SHA-1 and one base64, both of which BoringSSL already
provides for `node:crypto`, and the framing is a two-byte header, a length in
one of three widths and a four-byte mask.

What the HTTP server did not have is the upgrade. A request carrying
`Upgrade: websocket` stops being an HTTP request and hands its descriptor, its
record layer and whatever was read past it to `runtime/ws.c`; the connection is
then finished with and closes nothing. `tsi_watch_adopt` is the other half of
that, a watcher over a descriptor somebody else opened.

A socket is driven the way `runtime/http2.c` drives a session: `ts_socket_read`
and `ts_socket_write` chained with `tsi_promise_continue`, so there is no
second poller and no second read loop, and `wss` is the same code with a record
layer under it that no line above the wire knows about. `https.createServer` is
what makes a `wss` server reachable, and it is `http.createServer` with a
context on it.

The event set is closed, which was checked rather than assumed: `open`,
`message`, `close`, `error`, `ping` and `pong`, and `src/api/event.rs` resolves
every one at compile time. A message is bytes and a flag saying whether the
frame was binary, which is the shape `ws` has had since version 8 and is the
one that can be typed here; the Web standard's `MessageEvent.data` is
`string | ArrayBuffer | Blob`, so `onmessage`, `addEventListener` and
`binaryType` are refused by name. Everything node's own global shares with this
one behaves the way node's does.

What the protocol requires and what a naive implementation gets wrong are both
in `examples/extensions/websocket.ts` and its reference: a client masks and a
server does not and each refuses the other's, a control frame is never
fragmented and is answered whether or not anything is listening, a text message
that is not valid UTF-8 fails the connection rather than being substituted, a
length written in other than its shortest form is a protocol error, and the end
that *started* the close handshake is the end that closes the connection while
the other waits. That last one is what puts the two `close` events in node's
order rather than the reverse.

**1b'. A WebSocket server, in the `ws` package's shape.** Built. Node has no
server at all: `http.createServer` plus an `upgrade` listener hands a program a
raw socket and leaves RFC 6455 to it, so what every WebSocket program in node
is written against is the `ws` package, and `new WebSocketServer({ port })` is
the shape it has. That name is a global here and is also what
`import { WebSocketServer } from "ws"` resolves to: `"ws"` is in `MODULES`
beside the node ones, so a program pasted out of an application compiles
without an edit.

It is an `http.Server` with a hook on its upgrade rather than a second accept
loop. Everything a connection costs is already paid there, so what the server
adds is three things. `path` decides the target it answers on, compared up to
the query against the request's target where it lies in the loop's read buffer,
which is a `memcmp` and no allocation; a handshake for another target is
answered 400 before a socket is made for it. `clients` is a `Set` of the open
sockets, and it is built the first time a program asks for one: the runtime's
own list is a pointer on each socket and one on the server, so a server that
broadcasts through a list of its own pays no hash for a connection. That is why
`ws`'s `clientTracking` option is refused rather than implemented, there being
nothing left to turn off. And `connection` is handed `(socket, request)`, which
is `ws`'s order and the reverse of `upgrade`'s.

Two of `ws`'s options are refused with the reason rather than ignored. `server`
attaches to an HTTP server the program already has, which is a second owner for
one listening descriptor; `verifyClient` is a callback that may reject a
handshake, which is a second shape for what `path` decides and runs before
there is a socket to report through.

The bind is a turn later than the constructor, which is not decoration: node's
`listen` is always asynchronous and `ws` relies on it, while a bind for a
numeric host finishes inside the call here, so `wss.on("listening", ...)` on
the line after the constructor would otherwise be registered after the event it
is waiting for.

What this turned up is a reference that was missing from `server.listen` since
`createServer` was written. `tsi_http_listening` settles the bind's promise with
the server and the promise releases it when it goes, which is right for `serve`:
the one `http_new` made travels into the promise and out again as the value the
program awaits. `listen` hands over nothing, the program already holding its
own, so the count that survived a bind was the poller's alone. A program that
let go of its server before closing it therefore freed one inside `http_shut`
and then read its `done` promise: a segfault under `--rc-check`. Every existing
example kept a closure that captured the server, which is why nothing had seen
it.

**Then the whole of `ws`'s option bag**, read off its own `doc/ws.md` and its
sources rather than guessed, because an application that sets one of these and
behaves differently here is a divergence whatever the name did.

`{ server }` takes the upgrades of a server the program already has and binds
nothing of its own, which is how an HTTP application and a WebSocket route
share a port and is the shape `ws` is used in far more often than `{ port }`;
`close()` on one of those stops taking upgrades and leaves the site up, which
is what `ws` does. **Several may attach to one server**, walked in attachment
order, the first whose `path` and `verifyClient` take the handshake getting it:
that is what `ws` reaches `noServer` and `handleUpgrade` for, and written this
way it needs no `Duplex` to pass around, which is the one thing this upgrade
path does not have.

`{ server }` takes **either server this compiler has**, which are one `TsHttp`
under two types: node's own, from `http.createServer` or `https.createServer`,
and the one `serve` answers. A handshake is taken before the handler or the
`request` listener sees it either way, so pages and sockets share a port
whichever shape was written, and a `wss://` server is `https.createServer` with
the same attachment on it.

`verifyClient` runs before there is a socket, so a handshake it refuses is a
400 and no `connection` event, and it is handed the request, which is where a
token, a cookie or an `authorization` field is read from. `handleProtocols` is
asked which of the subprotocols a client offered this server takes, where
without it the first is chosen. `maxPayload`, `maxFragments` and
`maxBufferedChunks` are the three bounds a peer is held to, with `ws`'s own
defaults and `ws`'s rule that zero turns one off; the second and third are what
answer a peer that sends a million empty continuations or dribbles a byte a
read, neither of which `maxPayload` sees. `closeTimeout` is how long the close
handshake is waited for before the connection is taken down, which is the one
way a program that closed everything still did not exit. `autoPong`,
`skipUTF8Validation`, `allowSynchronousEvents`, `clientTracking` and `backlog`
are each a flag with an effect, and `terminate`, `shouldHandle` and a plain
request answered **426 Upgrade Required** are the rest of the surface a
deployment touches.

Two of the defaults matter as much as the values, and they are the compiler's
rather than the runtime's. `ws` documents a number for each bound and a zero
that turns it off, and the two are not the same answer; the runtime cannot tell
a zero a program wrote from one nobody did, so `src/build/new.rs` supplies
`ws`'s number where nothing was written and passes a written zero through.

`perMessageDeflate` is the one that changes what goes on the wire, and it is
built over the zlib-ng that was already vendored for `node:zlib`. RFC 7692 is a
raw deflate stream per direction held open across messages: a message is
deflated, flushed, and the four bytes of empty stored block a flush ends with
are dropped, which the reader appends back before it inflates; the first frame
of a compressed message carries RSV1 and its continuations do not. What the two
ends settle is four parameters, and the pair that matters is the two "no
context takeover" flags, because keeping the window is what makes a chat room
compress well and giving it up is thirty-two kilobytes a connection back.

Measured against the real `ws` client, on a 2,600-byte message: 2,733 bytes on
the socket without it, 223 with, and 306 with both windows reset and the
server's bounded to twelve bits, which is the trade those parameters are.
`ws` negotiated, inflated and compressed against this server in both directions
without a change, and `WebSocket.extensions` answers what the two ends settled
rather than being declared and refused.

The bound on what a peer can make this process allocate travels with it.
`maxPayload` is checked on the inflated length rather than the frame, because a
kilobyte of zeroes is a few dozen bytes on the wire and whatever the sender
chose once it is inflated.

Two options stay refused with the reason rather than being ignored. `noServer`
needs `handleUpgrade`'s `Duplex`, which is the paragraph above. `WebSocket`
names a class to instantiate, and the socket here is a builtin type rather than
a class, so there is nothing to extend.

One divergence follows from a decision this runtime made before any of this. A
message past 128 KiB goes out as continuation frames here and as one frame in
`ws`, which is written down in `runtime/ws.c` and is why the send starts before
the last of it has been framed. A program that sets `maxFragments` low and
talks to this runtime's own client therefore trips a bound that `ws` talking to
`ws` would not. The default of sixteen thousand fragments is four hundred times
past what `maxPayload` allows, so nothing reaches it by accident.

**What a broadcast costs, measured against bun's own benchmark.** `bun`'s
`bench/websocket-server` is a chat room: thirty-two clients, every message
echoed to all of them, delivery confirmed per message. Its published figures
put `ws` on node at 123K messages a second and its own pub/sub `publish` at
4.17M, which is the number to beat.

On this machine, with the thirty-two clients spread over sixteen processes so
the client is not what is being measured:

| | msgs/s | server CPU | per CPU-second | peak RSS |
| --- | --- | --- | --- | --- |
| tsllvm, `for (c of clients) c.send(m)` | 22.4M | 64.7% | 34.6M | 41 MB |
| bun 1.4, `ws.publishText("room", m)` | 10.5M | 64.3% | 16.3M | 52 MB |
| `ws` 8.21.3 on node 26 | 0.48M | 66.7% | 0.72M | 120 MB |

Twice bun's throughput and twice its work per unit of processor, against bun's
*publish*, which frames a message once for the room, using the per-socket
`send` that its own chart puts twenty-six times slower than that. None of the
three saturates a core here; the client harness is the ceiling for all of them.

`perf` is what got it there and the first reading was not subtle: **83% of the
server was in `memcpy`**, and its own code was 14%. Three things, in the order
they mattered.

The parser compacted its buffer *before every frame* rather than once after the
loop, which is a move of everything still unparsed per frame and quadratic in
the frames a read carries. A room broadcasting to thirty-two clients puts
thirty-two frames in one read. It takes an offset now.

A frame was two reservations and two copies, the header half being two to
fourteen bytes: a `memcpy` of a length the compiler cannot see is a call into
the C library that costs more than the bytes it moves, which is the argument
`tsi_copy_small` already made for strings. One reservation, one small copy.

And what went out was copied into a fresh array for every write. The queue is a
`TsArray` now and goes to `ts_socket_write` as it stands, with the buffer the
last write finished with kept for the next one, so a connection settles at the
high-water mark of a batch and allocates nothing after that.

That put libc at 10% and left the reading legible, which turned up two more.
Validating a text message was calling `ws_str_utf8`, which allocates a string
and copies the message into it purely to find out whether it decodes, and then
drops it; it is a pass over the bytes now. And the step object driving a
socket's read and write was allocated and freed per operation, which is two a
message; the socket keeps the last one. Together those took another seven per
cent off the processor a message costs.

**Rooms, and one message framed once for all of them.** `publish` is not
node's and is not `ws`'s; bun has it and the reason to is arithmetic.
`wss.clients.forEach(c => c.send(m))` builds the frame once per socket, and a
server masks nothing, so those bytes are the same for every recipient.
`sock.subscribe(room)` and `wss.publish(room, message)` build them once and
answer how many the message reached, which the loop could not tell anyone.

Uncompressed that is bookkeeping and the measurement says so: four thousand
broadcasts of a four-kilobyte message to thirty-two clients cost 73 ms of
processor through `publish` and 72 ms through `send` in a loop. Framing once
saves the header and the payload is copied per socket either way.

**Compressed it is 9 ms against 256 ms**, twenty-eight times less. A room whose
sockets reset their window after every message all deflate the same input the
same way, so one pass serves the room where the loop pays a deflate per socket;
zlib-ng deflates at 84 MB/s here and copies at gigabytes. A socket that keeps
its window is framed for itself, because what it compresses against is
everything it has already been sent. bun's own figures put the same gap at
twenty-six times, for the same reason.

**1b''. Server-sent events, both ends.** Built. `text/event-stream` is a
stream of bytes with a framing on it, and both halves of that were already
here: the stream is the one a `Response` body has been since the server was
written, and the client's transport is `fetch`. What was missing was the
framing, and it is in the runtime rather than in a helper each program writes,
because there is one rule everybody gets wrong. A newline inside a `data` value
starts a second `data:` line rather than travelling as a byte, so
`"data: " + s + "\n\n"` over a message with a line break in it has written two
events, one of them malformed.

`new ServerSentEvents()` is the server half, with `send`, `retry`, `comment`,
`close`, `bufferedAmount` and a `response()` that carries the two headers the
format needs. `new EventSource(url)` is the client, and it is `fetch` with
`Accept: text/event-stream`, that parser run backwards, and a reconnect
carrying the `retry` the server sent and the `Last-Event-ID` it saw. Neither
name is node's: node has no server side at all, its `EventSource` is behind
`--experimental-eventsource` in node 26, and bun 1.4 has neither. So this was
written against the format and against the answers node's flagged client gives,
both read off a socket. Both directions were then crossed: node's own
`EventSource` reads this server's framing, and this client reads node's server
including the reconnect.

Two files rather than one, and that is not filing. The client reaches
`ts_fetch`, and `ts_fetch` is where the record layer is linked, so a program
that only serves an event stream would otherwise carry BoringSSL's SSL layer
for a client it never opens. That is 1.2 MB and it is the same argument that
keeps `runtime/httpc.c` out of `runtime/http.c`.

**The client's event set is open and the surface's is closed**, which is the
one thing here that is not the standard's. A server chooses an `event:` name
while it is running, and `src/api/event.rs` resolves a listener's parameter
types from a name it can see, so there is no signature to resolve for one of
those. Every event therefore reaches the `message` listener carrying the name
the server gave it, where node sends a named event only to
`addEventListener(name)` and an unnamed one only to `onmessage`. The
standard's `MessageEvent` holds the data, the name and the id together, and a
record parameter would have to be interned per program, so the three are three
arguments and `tsi_emit` grew a three-argument shape for it.

What this turned up is that `fetch` sent its five default headers whether or
not the program had written them, so a request asking for
`accept: text/event-stream` went out carrying that row and a second one saying
`*/*`. Node sends the program's value for each of the four that have one and
its own only where there is none, which was read off node 26 through a raw
socket rather than out of its documentation; `sec-fetch-mode` is the one it
sends either way.

**1b'''. `EventTarget`, `Event` and `CustomEvent`, and the collector work
under them.** Built. Every other emitter here has a closed set of names, so
`src/api/event.rs` resolves a listener's signature from the name at the call;
an `EventTarget` is dispatched at with names nothing knows in advance, and
that costs nothing because the standard fixes the signature instead. A
listener takes one `Event` whatever the name is, and a program that wants
more narrows with `instanceof`, which for an event is a read of the value
rather than a constant: five surfaces share one `TsEvent`, so which one it is
is a field on it.

What blocked it was the cycle, and the answer is that the collector goes
through a closure now. `src/cycle.rs` has a node for every captured
environment and one for the closure, whose edges are every environment there
is: a closure the walk can follow must have an environment it can follow, or
its release would have to let go of a reference the trial decrement had
already taken. `runtime/cycle.c` walks a target's registrations, which makes
it the second value the runtime lays out that the collector goes through, the
first being an array. A cycle through a listener was 192 bytes a turn and is
nothing. What is still out of reach is a captured variable something
*assigns* to: that is a heap cell with no layout number.

Three rules separate `addEventListener` from `on`, and all three were read
off node 26 rather than out of the specification: registering one function
twice for one name registers it once, a listener removed while a dispatch is
running is not called, and one registered while it is running is not called
either. `CustomEvent.detail` is an `unknown` where node types it `any`, which
is the same value said honestly.

**1b''''. `CompressionStream` and `DecompressionStream`.** Built, over the
zlib-ng that `node:zlib` already uses. The three format names are the three
framings a one-shot already takes, and both answer the
`TransformStream<Uint8Array, Uint8Array>` this compiler has, so `readable`,
`writable` and `pipeThrough` are the members they already were.

Two things are worth not rediscovering. The persistent stream takes a flush
from its caller, because `permessage-deflate` ends every message with
`Z_SYNC_FLUSH` and a compression stream writes `Z_NO_FLUSH` per chunk and
`Z_FINISH` once, and the bytes on the wire differ. And `runtime/stream.c`
names nothing in `runtime/zlib.c`: a transform whose steps are three function
pointers is what keeps 150 KB of zlib off every program that touches a
stream, which is the rule `net.h`'s tables already keep for the record layer.

Input that stopped short of the trailer is refused rather than answered
short, and the format has to be written out at the call: a computed one has
no decidable class, and refusing it is a compile error naming it rather than
a throw somewhere later.

**1c. Hono's own source, and what is actually left of it.** Measured rather
than predicted, and the answer is much smaller than the one `dist` gave.

Hono's npm package is `dist/*.js` with declarations in a parallel tree that
TypeScript's per-file resolution cannot reach, so against it every field and
parameter is unannotated: eight of each, a private `#` field, an empty array
literal and three computed method names. Its *source* is `.ts` with real
annotations, which is what the front end is for, and compiling that from the
GitHub repo at v4.13.5 answered **one kind of error, twenty times**: a union of
numeric literal types, `type InfoStatusCode = 100 | 101 | 102 | 103`, all of
them in `src/utils/http-status.ts`.

Those are built now. `100 | 101 | 102` is held exactly as a `number` is, and
what the set buys is which values a program may write: `999` there is the error
`tsc` reports and used to be a `number` this compiler accepted. Everything a
`number` has, a set of them has, because the values are the same eight bytes.
A boolean literal type stays `boolean` and a fractional one is refused where it
is written, membership being an equality between doubles.

What that leaves is no longer one thing. Hono's source moves on to twenty
errors of eight kinds, and every one of them is already in the list above:
`any`, `keyof` over something that is not a union, a mapped type whose keys are
not strings, and an interface named across a file boundary. The answer the
measurement was for is therefore in: it is not a resolution rule and it is not
inference over unannotated JavaScript, it is the type system's own frontier.

Two things had to be fixed to get that far and both are corrections. A cycle
that closes through *types* is not an ordering error: `import type` evaluates
nothing on the way, so it is not a constraint, and Hono's `context.ts`,
`request.ts` and `types.ts` each name the next that way. And a type that
resolves into itself used to overflow the stack rather than be refused; it is
bounded now and says so, which is what TypeScript's TS2589 is.

The bound is 64 rather than TypeScript's 100, and the reason is written down
beside it: TypeScript caches an instantiation and this does not, so the work is
exponential in the bound. Hono's types measure 0.02 seconds at 32, 0.59 at 64
and past two minutes at 100, and the answer is the same at every bound that
finishes. Raising it waits on the cache rather than on the number.

The twenty is the reader's cap and not the number. Counted with the cap lifted
and over the whole reachable set, that reading was 240 sites and is 134;
`NEXT-HONO.md` carries the table, what each wall is worth today, and the same
measurement pointed at `itty-router` and at zod, where the roots turn out to be
different ones.

**1a. Reading an array out of an `unknown` without asking it first.** The one
divergence the top type left, and the design is written rather than open. A
container already carries the word that says what its slots hold, which is what
`rt::any_kind` computes and what the narrowing checks; what is missing is the
other half, an element read that dispatches on that word and boxes rather than
loading. The cost is that every `unknown[]` read becomes a call where it is a
load today, so it needs the read to be dynamic only where the array might be
foreign, which means a type of its own for an array narrowed out of an
`unknown` rather than reusing `Array<Unknown>`. Its surface is the small one a
program actually uses on such a value: the length, the index, `map`, `join` and
the iteration, each a helper, and a member not on the list a compile error
naming it.

**2. `fetch`, which is built.** It needed a client, `URL`, streams for the body
and connection pooling, and all four are here. The surface is node's: `method`,
`headers`, `body` as a string, bytes, an `ArrayBuffer`, a `URLSearchParams` or
a stream framed as it goes, `redirect`, `duplex` and `signal`; and on the way
back `status`, `ok`, `statusText`, `url`, `redirected`, `type`, `headers`,
`text`, `bytes`, `json`, `arrayBuffer`, `body` and `clone`, with
`Response.json`, `redirect` and `error` beside them. `new Request(url, init)`
takes the same init and `fetch` of one reads what it carries, and `Headers`
grew its constructor and the three ways it is iterated.

The promise settles when the head has parsed and not when the body has, which
is node's behaviour and the whole reason `res.body` is a stream: a message
holds a *filler* rather than a connection, as a table of two functions, so the
server and the client answer the same two questions about a body that is still
arriving and neither names the other. `examples/extensions/fetch_stream.ts` is
what says the chunks arrive as they land.

`Blob` is built, and with it `blob()` on both messages and a `Blob` as a
`Response`'s body. It keeps the parts it was made from rather than one run of
them, because that is observable: `stream()` yields one chunk per part and a
slice keeps the parts it spans, so `blob.slice(0, 8)` over two parts streams as
two chunks. The type is lower-cased where every byte is one the standard allows
and empty where any is not, with no check that it is a media type at all, which
is the standard's own rule. A slice copies rather than sharing, which nothing
observable follows from, a blob being immutable, and which is what keeps
`NEXT-IO.md` stage 11's aliasing decision out of it.

What is not built is what still needs a type: `formData()` is declared and
refused by name, being a multipart encoder over a multi-map. `redirect:
"error"` is refused for a different reason, that it would need a rejection this
cannot tell from a failure. `Headers.forEach` is built: it is `entries()` with
the pair the other way round, the value first and the name second, over a
snapshot taken before the first call so a listener that changes the set walks
the set as it was.

`node:url`'s `fileURLToPath` and `pathToFileURL` are built too, and are string
work rather than a protocol: `fileURLToPath(import.meta.url)` is how an ESM
program finds a file beside itself. The three refusals are node's own and each
is a different mistake, a scheme that is not `file:`, a host this platform has
nowhere to put, and an encoded `/` that would make one path component into two.
`String(url)` answers its `href`, which is what node does and what these are
usually printed through.

**3. `subarray`, and the aliasing decision behind it.** Independent of every
one of those. Two views over one buffer is the first aliasing this runtime has,
and the TBAA tags in `emit.rs` claim an array's payload is unaliased. Decide
that before writing it, not during. `ArrayBuffer` and `DataView` wait on the
same answer, and so do the ES2026 base64 and hex pairs and the other typed
array widths.

**4. HTTP/3.** HTTP/2 is built, over nghttp2, which turned out to be exactly
the shape this loop can take: a byte-in, byte-out state machine with no I/O and
no event loop of its own. HTTP/3 is the same argument with quicly or ngtcp2 and
picotls, plus a UDP path in the poller, and it is a larger one: QUIC is its own
transport rather than a framing over the socket that is already here.

A response whose body is a stream is built, over nghttp2's deferred data
provider: nghttp2 asks for bytes whenever it has room, which is more often than
a stream has any, so the read callback defers the frame and the chunk that
arrives is what resumes it. Answering zero instead would be read as the end of
the body, which is why this used to be a 501. No `content-length` goes out and
the END_STREAM flag is what says the body is over, which is HTTP/2's own
framing rather than a chunked one.

What is left of HTTP/2 itself is the cleartext server and node's event-shaped
one, whose `stream` event carries a duplex and so waits on node's own stream
classes. Both are `Lower::Refused` in `src/api/http2.rs` carrying that reason,
which is where the list lives now: `grep -rn "Lower::Refused" src/api/` is the
inventory of what this project has decided not to build and why, and
`Lower::Todo` beside it is what nobody has got to yet.

**5. Parallelism.** Half done. A worker is a `pthread` running an entry point
this binary already has, with a loop and a bump arena of its own, and starting
one costs 0.14 ms against node's 17.9 because there is no module resolution, no
parse and no isolate. `SharedArrayBuffer` and `Atomics` are the memory both
threads read. The measurement that was asked for, a parallel map over eight
million doubles rather than a microbenchmark, is `benchmarks/threads/run.sh`.

The number it prints is now 21 ms against rayon's 20, and getting there took no
threading change at all. `tsllvm:parallel` is sixteen members over two halves.
The data-parallel one is `parMap`, `parFor`, `parReduce` and eight folds whose
step this compiler supplies; the fork-join one is `join` and `scope`, over a
work-stealing deque, and a recursive `join` is 6 ms against rayon's 6. The
callback is lifted into a thread entry point while the program compiles:
`src/build/lower/parallel.rs` writes a kernel per call site whose loop calls the
lifted lambda by name, so LLVM inlines it and vectorises the loop. The pool
behind it is persistent rather than a worker per call, and `configure` settles
its width, stack and name. The serial column moved with it, 322 ms to 162,
because `bce.rs` now knows a typed array's length where a name holds it, and the
branch that check left in the loop was what stopped the vectoriser. The worker
program is still 44 ms and is what the surface replaces.

What is left of the analysis is the coarse half. Which values are shared is a compiler question,
not a runtime one: something like Rust's `Send`, computed over the whole-program
field graph, and a value that crosses a thread without it is a compile error
naming the value, because a data race is the one class of bug `--rc-check`
cannot find. What stands in for it today is a rule about files: a module binding
in a file both a worker and start-up reach is refused by name, and one in a file
only a worker reaches is emitted `thread_local`. `pump_once` also has to stop
being re-entrant: `Promise.all`, `race` and `any` drive a nested loop today only
because they can. `NEXT-CONCURRENCY.md` has the rest.

## The crypto and protocol decisions

These settled `node:crypto`, `crypto.subtle`, `node:tls`, `node:https`,
`node:http2` and `node:zlib`, and each cost a measurement. They are here rather
than in a comment because the next change to any of those areas starts from
them.

**Trust anchors are the platform's.** Node bundles Mozilla's list at 69,632
bytes in every binary and a list that goes stale between releases;
`runtime/tls.c` reads the store the platform keeps up to date, in the order
every other native toolchain looks. It is a divergence and it is named below;
`ca` overrides it and then the two engines agree by construction.

**One entry point per algorithm family, not one dispatcher.** A switch on which
algorithm it is, is a branch the linker cannot resolve, and one arm of it
reached `EVP_parse_public_key`, which walks every key method BoringSSL has: an
AES-GCM program linked ML-KEM and ML-DSA at 929,512 bytes and links 229,448
now. The algorithm is written out at every call, so the choice belongs where
the rest of the compile-time decisions are.

**Splitting a key generator by family saves nothing, and the rest of those
splits do.** An Ed25519 program is 778,096 bytes and an RSA one 778,288,
against 61,320 for one whose only key is a secret. What costs is `EVP_PKEY` at
all: constructing one goes through the method table, and that table names every
key method BoringSSL has, which is the mechanism above arriving by another
door. The generators are still one per family, because the algorithm belongs
where every other algorithm choice is, but do not expect the 717 KB back
without an Ed25519 key that is 32 bytes rather than an `EVP_PKEY`, and then it
is not the key the other API hands out.

**Which algorithms are a run of bytes is one predicate.** `crypto::is_secret`
exists because that list was written out in three places that disagreed. A name
in two of the three was answered as a key pair by the checker and as one key by
the runtime, and the program then released a record's two pointers out of a
single key. It segfaulted where the key was dropped, several statements after
the call that was wrong. A new algorithm goes in that one predicate.

**A key is one struct under two surfaces.** `KeyObject` is a second `Ty` over
the same `TsCryptoKey` rather than a second key, the way `Hash`/`Hmac` and
`Cipher`/`Decipher` already share one: a key is an `EVP_PKEY` or a run of
bytes whichever API produced it. What differs is the surface and the names the
two APIs give an algorithm, `ed25519` against the `Ed25519` a `CryptoKey`
answers.

**A wrap is an export and an encrypt.** Both halves run in one work item rather
than as two chained promises, because nothing between them is observable and
the second would otherwise queue behind whatever the first settled in front of.
AES-KW is `AES_wrap_key` and its inverse, which is not a cipher over a message:
no iv, a whole number of eight-byte blocks in, eight bytes more out.

**Every `crypto.subtle` operation goes to the threadpool**, because node
settles a digest after the microtask queue has drained and a program that
interleaves the two can see the difference. What does not is
`createHash(a).update(b).digest()` written as one expression, which never
builds the object: `Builder::one_shot_digest` reads the chain before the
receiver is lowered and emits `EVP_Digest` instead, and two million 64-byte
digests are 153 ms against node's 713.

**zlib-ng over zlib, and its portable half over its vector one**, and neither
brotli nor zstd. The first two are measured in `runtime/vendor/NOTICE`. The
second pair were built here to be refused rather than waved off: brotli's
encoder and decoder are 963,824 bytes over 35 translation units and zstd's
583,296 over 26 plus a file of x86-64 assembly, against the 65,000 bytes
zlib-ng costs a program. Fifteen zlib-ngs and nine, for formats nothing in this
project's own path speaks.

**nghttp2 over writing HTTP/2.** MIT with no linking condition, twenty-six
plain C files, and 151,976 bytes linked. `runtime/vendor/NOTICE` again.

**A name bound twice at a module's top level is a `SyntaxError` everywhere and
was accepted here**, which is the direction the contract calls a bug: a program
that does not run in node at all compiled and ran. `var` is the exception and
only against another `var`. An overload set is not one: its signatures have no
body, node never sees them, and counting them made every overload in the corpus
an error.

## The extension decisions

These settled what a program may add to a surface this compiler laid out, which
is TypeScript's four declaration-merging forms. `NEXT-EXTEND.md` has the
measurements; these are what the next change to `src/infer/extend.rs` starts
from.

**A declaration and an assignment are one member, and both are required.**
`declare global { interface Array<T> { last(): T } }` gives the signature and
`Array.prototype.last = function () { ... }` gives the body; a call is a direct
call to a function whose first parameter is the receiver, and the assignment
emits nothing. The declaration alone is clean under `tsc --strict` and throws
`TypeError: last is not a function` under node and bun alike, so refusing it is
the program the engines refuse rather than a rule of this compiler's own.

**Four targets, one mechanism.** An instance surface, a static under
`lib.d.ts`'s `XConstructor` spelling, a global under `declare global { var x }`,
and an interface merged into a class or into another module's export. The last
of those is what middleware in node is typed with, and the first three were
each refused by a *different* message before this, which is what said they were
one thing nobody had written.

**A direct call is not faster than a prototype call and that is not the
argument.** Fifty million calls of `last()` on a three-element array: node
0.243 ns through the prototype against 0.246 free, bun 0.201 against 0.222.
Both engines inline a monomorphic prototype call. What a direct call buys is
that there is no prototype object here at all, so it is the only lowering
available rather than the fast one.

**One body per receiver, with a scope of its own.** `T` in the declaration is
the receiver's element type, so `[1,2,3].last()` and `["a"].last()` are two
signatures and two bodies, exactly as two calls to a generic function are.
`fresh_scope` per instantiation and never zero: an extension body is an
assignment rather than a `function` declaration, so no ordinary walk reaches
one and there is no first instantiation that could use the program's own node
maps. Two of them typing into one map produced `store double` on a pointer, and
the representation pass not walking the bodies at all produced `1.5e-323`,
which is the integer 3 read as a double.

**The table wins a tie and a tie is an error.** Kotlin and C# both let a member
beat an extension, which is the right precedence; whole-program compilation
goes further, because every extension is visible at once, so two files
declaring one name is a compile error naming both. A `declare global` naming a
member the table already has is a redeclaration of it and is ignored, which is
what merging an interface means and what a shipped polyfill's own `.d.ts` does.

**An extension is in effect wherever its file is in the graph.** That is what
`declare global` means to `tsc` and what a module that has run its patch means
to node, so this agrees with both. Kotlin and C# scope one to the file that
imported it, which is the better rule in the abstract and is not TypeScript's.

**A declared global is written through `globalThis` and used bare.** The write
is what registers it and has to name `globalThis`, because a bare write to an
undeclared name in a module is a `ReferenceError` in node and bun both and
`declare global` appears nowhere but a module. Every use after that is the bare
name: a method call on it, a field of it, a call through it, a write to it,
from a function, an arrow, a class method or another file. It has no symbol in
any file's scope, so `undefined`, `ident`, `ident_place`, `member_place`,
`global_name` and the builder's namespace dispatch each answer from
`ext_globals` by name; the last of those was what made `registry.push` read as
a member of a surface rather than a method on a value.

**The two halves are paired over the graph, not within a file.** Two passes
before any body is typed, so a `.d.ts` may declare what the `.js` beside it
implements, `@types/acme` may declare what `acme` implements, and the order the
files are imported in decides nothing. Both dangling directions refuse: a
declaration nothing implements is reported against the line that wrote it, even
inside `node_modules`, and an implementation nothing imports is not in the graph
at all.

**A `lib/` module may contribute to the surface.** A `declare global` and its
write inside `lib/temporal/index.ts` reach every program that names `Temporal`,
because naming it is what puts that file in the graph; a program that does not
name it has no such member. A program augmenting a `lib/` module's exported
interface works the same way round. That is the property the whole item is for:
without it the mechanism types one file and no package written against node
works.

**A guarded write is still a definition.** Every polyfill bundle that ships
guards its own, so the walk finds one inside a `||`, an `if`, a `?:` or a
sequence. What the guard decides is whether the assignment runs, and it emits
nothing either way. `"m" in X.prototype` and `"x" in globalThis` are answered
from the resolved surface rather than the table alone, so a member the program
declared two lines up reads as present.

**A number crosses this boundary as a double, both ways.** Everywhere else the
representation fixpoint settles a signature, and here it has no place to put
the receiver: `this` is not a parameter of the declaration. `(21).twice()`
printed `2.08e-322`, which is 42's bits. The closure ABI makes the same trade
for the same reason and it costs a conversion either side of a numeric
extension.

**A default in the body narrows an optional in the declaration.**
`tag(prefix?: string)` with `function (prefix = "#")` is a `string` inside the
body, which is what an overload signature and its implementation already do;
the two lists living in different files is the only new part.

**A coroutine body is the same body with its receiver in slot zero.**
`build_coroutine` and `spawner_for` take the receiver's type rather than a
class name, which is all a class method's spawner ever needed from it, so
`async function`, `function*` and `async function*` are one parameter each
rather than a third spawner.

**A member's own type parameters are read from the call.** `mapTo<U>` on an
`Array<T>` is one instantiation per element type and per `U`, the interface's
parameters coming off the receiver and the member's off the call, both in scope
while the signature resolves. `read_type_args` is the same inference a generic
method's call uses, and `ext_targets` records which instantiation a call
reached: a member with type parameters has no one signature under its name.

**A property an extension adds is computed, never stored.** The layout is
fixed, so there is no slot; what a program may add is an accessor, and
`Object.defineProperty(X.prototype, "m", { get() { ... } })` is the one shape
JavaScript has for writing one. The read is a call to the getter and the write
a call to the setter, and a getter with no setter refuses the write, which is
what a module in strict mode throws on. Swift's own extensions draw the line in
the same place and in the same words.

**A `declare global` interface naming a builtin is not a type.** Registered as
a shape it put a second `Array` in the table, and `type_ref` reads shapes
before builtins, so every `Array<number>` in the program resolved to an empty
interface. The same holds for an `interface C` standing beside a `class C`.

**A module augmentation is two things.** One adding an export asks for
something node and bun both refuse the import for, and is refused. One adding
only types is a merge into the shape the named module registered, adds nothing
at run time, and is performed after every file's own types are defined.

## The sqlite decisions

These settled `node:sqlite` and they are here rather than in a comment because
the next change to it starts from them. The define set and what each half of it
measured are in `runtime/vendor/NOTICE`, which is where a vendored library's
numbers go.

**A row is a layout, not a lookup.** A `SELECT` whose column list is written
out in the source has its arity and its names before the program runs, so
`src/api/sqlite.rs::result_columns` reads them, the row becomes a record the
compiler laid out, and the reads are a straight line of `sqlite3_column_*`
into stores at known offsets. Node builds the same row by walking
`sqlite3_column_name` and hashing a key per cell, which is 371 of the 424
nanoseconds a row costs there. Over a hundred thousand rows, `:memory:`, this
machine, ns per row:

                       insert   point get   select all
    C, this amalgamation   184        165           27
    tsllvm                 156        187           47
    node 26.8.1            398        581          424
    bun 1.4.0              374        650          137

The insert row is faster than the C beside it because the C builds its string
with `snprintf` and this builds it with `+`; the other two are slower than C
because C reads two columns into two locals and builds no object at all, which
is 22 and 20 nanoseconds of record and boxed double a row. Against the two
engines that do build one, `select all` is 2.9 times bun and 9 times node.

**The prediction is pinned, once, at `prepare`.** `ts_sqlite_pin_columns` asks
sqlite whether it agrees about the arity and every name. It has to: every read
after it is positional, so a column list this compiler read wrongly would put
one column's value under another column's name, silently. Once per statement
and never per row.

**A statement whose text cannot be read gets node's own row.** `SELECT *`, a
compound select, a computed string: each answers
`Record<string, SQLOutputValue>`, which is a hash table with the same cells
emitted into it and a `sqlite3_column_name` per cell. It is the loop node runs
for every statement, and it is written second on purpose: the laid-out row is
the claim and this is the fallback.

**`iterate` is the statement, walked, and not an array already built.** It is
its own type carrying the row, so a `for...of` over one steps sqlite where the
loop consumes it and a `break` leaves the rest of the result unread. The rows
are built the same way `all` builds them, which is what keeps the lazy half as
fast as the eager one.

**A named parameter is resolved by name and the rest fill what is left.** Node
takes `$a` and `a` for the same parameter, the bare spelling being what a
program writes because `$` and `:` need quoting in an object key, so the bare
one is tried under each prefix sqlite could have given it. What follows the
object binds to the parameters sqlite gave *no* name to, in order:
`SELECT ?, $n` with `({ n: 5 }, 7)` puts the 7 in the `?`.

**A closure sqlite calls back into needs no trampoline, because sqlite has a
slot for one.** `sqlite3_create_function_v2` takes a `void *` of its own and
`sqlite3_user_data` gives it back, so what sqlite calls is a C function in
`runtime/sqlite.c` and that function looks the closure up. Every argument and
every answer is the same five-shape cell, which is a pointer at the ABI either
way, so the call is a switch on arity and nothing else. That slot is the whole
difference between this and `ffi.registerCallback`, which hands a bare address
to a library with nowhere to put one.

**The cell encoding is handed over, once, the way `unknown`'s is.** sqlite
calls the closure, so a value has to be built where there is no emitted code
to build one, and a sum's tags are `ty::sum_slots`'s and vary with the member
list. `Flag::SQLCELL` is what makes a program that registers a callback pay
for it and every other program not.

**An aggregate's accumulator is the program's own type.** Node's
`AggregateOptions<T>` infers `T` from `start` and this reads the same thing,
which is what makes `(acc, v) => acc + v` compile at all: a column value in
its place would refuse the addition and so refuse every aggregate anyone
writes. It crosses into sqlite as one machine word, a double where it is a
number and a pointer otherwise, which is why the step has two switches rather
than one. `tsc` needs the type argument written, node's first overload taking
`T` as the whole of `SQLInputValue`, and the checker reads that where it is.

**Three ways to get a count wrong, all found by a gate and none by
`cargo build`.** `ts_obj_dup` on a `start: ""` reads the eight bytes before an
interned literal, which is a global with no allocator header: the counting
pair belongs to the type and `rc::counting_ops` is where it is written.
`elem_ops` for a `number` answers a table whose pair is null, and calling
through it is a jump to zero rather than the no-op it reads as. And
`*(void **)&bits` on a `uint64_t` is a strict-aliasing violation that behaved
at `-O1` and did not at `-O3`. `just sanitize` named the first in one run.

**The session extension, `serialize` and `backup` are the rest of it.** A
session holds the connection, sqlite keeping a bare pointer to it; `serialize`
copies out of sqlite's allocator and `deserialize` copies into it under
`FREEONCLOSE`, so the array a program holds is its own the moment either
returns. `backup` is the one member that leaves the calling thread: a page at
a time on the pool, because a whole-database copy on the loop would hold every
socket for as long as it took, and `SQLITE_THREADSAFE=2` is what allows it.

**A define that changes a header reaches every unit that includes it.** Half
of sqlite's set decides what `sqlite3.h` *declares* rather than what
`sqlite3.c` compiles: without `SQLITE_ENABLE_SESSION` there is no
`sqlite3_session` type, and `runtime/sqlite.c` does not build. `SQLITE_DEFINES`
is the one place they are written and three things read it, the amalgamation,
that file, and `abi-check`, with `runtime/tests/run.sh` reading the list out of
it with `sed`. Without `COLUMN_METADATA` there is no
`sqlite3_column_origin_name`, and what the linker then reports is that the
bitcode archive it fell through to has an unrecognised format.

**`setReturnArrays` is refused rather than unbuilt.** What a statement answers
is its *type* here, settled where it was prepared, and a call cannot change
one a program has already been compiled against. Reading a row positionally is
`Object.values` of one, and the row is laid out, so that costs nothing this
would have saved.

**`sqlite3_reset` clears the error before it can be read.** Every failure
inside a registered callback surfaced as "not an error", which is what
`sqlite3_errmsg` answers about a connection whose error state has just been
cleared. The message is taken first now.

**The cell is a union of five and not an `unknown`.** Two of node's
`SQLOutputValue` members are outside the six shapes an `unknown` names: an
`INTEGER` too large for a double comes back as a `bigint` and a `BLOB` as a
`Uint8Array`. `ty::sum_slots` gives the five distinct tags and the tag is three
bits of the pointer, so narrowing one with `typeof` is the same mask and
compare every other union here is.

**Which of `number` and `bigint` an `INTEGER` is, is a run-time question.**
`setReadBigInts` is a call a program makes after the type is settled, which is
exactly why the union names both. The flag is read once per `get` or `all` and
tested per integer cell, which is a perfectly predicted branch; reading it per
cell was the first shape and it is the same branch in a worse place.

**A row is an object with no prototype and the layout says so.**
`Shape::null_proto` is part of the interning key, as `iface` already was, so a
`SELECT`'s row and an object literal a program wrote with the same fields are
two layouts rather than one. Without that the second would print
`[Object: null prototype]` in front of something nothing gave one. It is the
brace and not a prefix, which is what node makes it: `ts_ins_pre` leaves
pending text that is joined with the entry after it, and at the top level of a
`console.log` there is no entry to join with, so the marker was written for a
row inside an array and dropped for one on its own.

**`columns()` is the one member the runtime builds.** Everything else on that
boundary is emitted, and this is not because it is not on a row's path: it is
metadata, read once, where a loop in C is smaller than five emitted calls a
column. `run`'s `{ changes, lastInsertRowid }` goes the other way and is not in
`api::record` at all, that table being what lets the *runtime* build a record
and nothing in the runtime building this one.

**`SQLITE_TRANSIENT` on every bind.** Static hands sqlite a pointer it reads
until the statement resets, and what is bound is a `TsString` whose count
belongs to the caller and is released at the end of the statement that bound
it. There is nothing here that could hold it longer, so the saving is not
available; `just rc` and `just sanitize` are the gates that would have found
it, and neither is `cargo build`.

**The statement is prepared while the program compiles, by the same sqlite
the program will link.** `sqlcheck/` compiles `runtime/vendor/sqlite/sqlite3.c`
with `sqlite_defines.rs` into the compiler, and `src/infer/sql.rs` opens a
`:memory:` connection per database the program opens, applies that program's
own `CREATE TABLE`s to it, and prepares every statement written out in the
source. A wrong table, a wrong column, a syntax error and an ambiguous column
are compile errors carrying sqlite's own message and the byte
`sqlite3_error_offset` points at, mapped back through the literal that wrote
the text. It has to be the same sqlite: an answer from a different build is not
an answer about the program that will run, which is the objection to
`libsqlite3-sys` with `bundled` before any other one. 14.0 seconds once per
object, and 2 MB on a 37.5 MB binary.

**It is a crate because the compiler forbids `unsafe`.** A `forbid` cannot be
lifted by an `allow`, and every pointer stays in `sqlcheck/sqlcheck.c`: what
crosses is a length, a small integer and bytes copied into a buffer the caller
owns. That is the division `runtime/` already makes, where C is held to its
pointers by the warning set rather than hiding them behind a Rust block.

**The schema is the program's own, and only where the program makes the
database.** `new DatabaseSync(":memory:")` bound to a plain name whose every
use is `db.member(...)`, with `CREATE` and `ALTER` applied in dependency order
and everything else read past. A file on disk may hold tables no `CREATE` in
the source mentions, and `no such table` about one of those is a compile error
about a program that runs. So a connection that escapes the shape, one told to
`deserialize` or `loadExtension`, and an `exec` whose argument was not written
out each take their database out of the set, and what is left is what a program
had before: names from the token walk where it can read them and node's record
where it cannot.

**Names for a statement the token walk cannot read is the prize, and the cell
is not.** With the schema applied `sqlite3_column_name` answers for `SELECT *`,
a compound select, a join and an unaliased expression alike, and each of those
stops being node's hash table: 237 nanoseconds a row to 70. Narrowing the cell
needs `STRICT`, which is the one thing that makes a declared type a promise
rather than a comment, and it is worth 3.0 nanoseconds a cell rather than the
11.5 that was predicted for it. `select all` against `strict all` over the same
hundred thousand rows is 52 and 47 against a C floor of 28 and 30.

**Which reader a row's field takes is part of the layout's interning key.** A
`STRICT INTEGER` and a `STRICT REAL` are both a `number` here and
`sqlite3_column_int64` on a float truncates it, so two rows with the same names
and the same types and different readers are two layouts, which is the argument
`null_proto` already makes. A side table keyed on the shape alone would have
answered one statement's readers for another statement's row, silently.

**What a call does before it binds is a field read and two predicted
branches.** The reset is for the one case that owes one, which is a walk
abandoned part way. The bindings are cleared only where the call writes fewer
parameters than the text has, node answering `null` for an unbound one rather
than what the call before left there. Both used to be a sqlite call on every
`run`.

## The ffi decisions

These settled `node:ffi`. The measurement below is the whole argument, so it
is here rather than in a comment.

**A signature written at the call is not read at run time.** `dlopen`'s
definitions object is read while compiling, each symbol becomes a field of type
`Ty::Foreign` carrying its C signature, and a call through one is an LLVM
`call` with those types on it. Over a hundred million calls of
`int addi(int, int)` out of a `-O2` shared object, ns per call:

    C, through a `dlsym` pointer     0.89
    tsllvm                           1.25
    bun:ffi                          2.14
    node:ffi                        17.61

Node is twenty times the C floor because it builds every call through libffi's
generic path, and everything that buys is a signature this compiler already
read. The loop this emits is the loop the C emits, instruction for
instruction:

    mov   %ebx,%edi              mov   %r15d,%edi
    mov   $0x1,%esi              mov   $0x1,%esi
    call  *%r12                  call  *%r14
    cltq                         cltq
    add   %rax,%r14              add   %rax,%rbx
    inc   %rbx                   inc   %r15
    cmp   $0x5f5e100,%rbx        cmp   $0x5f5e100,%r15
    jne                          jne

and `perf` counts 1,024,394,072 instructions against the C's 1,024,202,083,
which is the same billion plus a different startup. What is left between 0.89
and 1.25 is 720 million cycles against 523 million for those same
instructions, which is code placement rather than work.

**A signature this compiler cannot read is a compile error naming it.** A
computed key, a type name built at run time, a definitions object that is not
written out: each stops the build. That refusal is what makes the rest safe,
and libffi is what the alternative would have to be.

**The C type decides the machine form, not just the type.** `int32` and
`float64` are both `number` to the checker, so `Ty::Foreign` carries the C
signature rather than a `Ty::Fn`. It matters twice over: which instruction the
call is, and how the caller holds the answer. An `int32` accumulated into a
double cannot live in a register across the call, x86-64 having no
callee-saved xmm register, so the loop spilled and reloaded it every iteration
and paid a `cvtsi2sd` besides: 3.72 ns a call, for a call that was already the
right instruction. `CType::repr` is what closes that, and both call forms go
through it.

**Dropping the handle does not close the library.** Every address `dlsym`
handed over is a bare pointer into the image, held in a record that knows
nothing about the handle, so `const { functions } = dlopen(...)` drops the
handle at the destructure and a `dlclose` there unmaps the memory the first
call jumps into. It faulted. Node keeps a library loaded for as long as the
process holds it too, and `close` is the program saying it is done.

**A null address is refused whether or not `dlerror` says anything.** There is
no symbol at address zero for that to be wrong about, and the alternative is a
jump to zero several statements after the mistake with nothing naming it.

**A callback needs a thunk, and the thunks are written while compiling.** A C
callback is one word and a closure here is two, so something has to carry the
second. `node:sqlite` puts it in the `void *` its own API takes; there is no
such slot in a bare function pointer, so the thunk's identity carries it
instead: the emitter writes sixteen per signature, each knowing its own slot,
and registering takes the next free one. libffi writes one at run time and
needs memory that is both writable and executable to do it. Running out is an
error naming the count, which is the contract everywhere else here.

**A `pointer` answer is `bigint | null`.** `malloc` can fail, node's own
declaration says so, and a program that has to check gets a type that makes
it. In argument position it stays a `bigint`, an address being something the
program already has.

**Node does not deliver a pointer argument to a callback and this does.**
Under node 26.8.1 a `pointer` parameter of a registered callback arrives as
`undefined`, so `getInt32` inside one throws "The pointer must be a bigint"
and the process dies with "Callbacks cannot throw an exception". Here it
arrives as the address, so a comparator handed to `qsort` can read what it is
comparing. That is a surface exceeding node's rather than a divergence from
it, and no example may rely on it: `examples/conformance/ffi.ts` uses a
comparator that ignores its arguments, because that is what both engines
deliver.

**`registerCallback` takes its two arguments in either order.** Node's runtime
does and its declarations spell only one of them, so a program written against
the types puts the signature first and a program written against node's own
examples puts it second. Which is which is decided by what was written.

**`null` for the path is the null pointer and not the singleton.** Those are
two different addresses here, and handing the singleton over means flattening
it as a string. It is the one place `dlopen`'s argument is not a string.

## The test runner decisions

These settled `node:assert`, `node:test` and `tsllvm test`. They are here
rather than in a comment because the next change to any of them starts from
them.

**The comparison is emitted at the call and not walked at run time.** The two
argument types are known there, so `strictEqual` on two numbers is one
instruction and `deepStrictEqual` on a layout is that layout's fields in
order. `JSON.stringify` made the same decision and `json.rs` is the model for
the walk. What it buys beyond speed is reach: an `unknown` holds six shapes and
a class instance, a `Map` and a `Date` are none of them, so a comparison
written over `unknown` would have refused exactly the values a test asserts
on. The runtime keeps one function for the pair that describes itself, because
two of those six shapes are made of `unknown` and the emitted switch would have
no end.

**One deep-equality implementation.** `util.isDeepStrictEqual` is
`assert.deepStrictEqual`'s walk answering instead of throwing, reached through
the same `Lower::Custom`. Two of them is the mistake `crypto::is_secret` exists
to remember.

**`strictEqual` compares two numbers with `Object.is`.** So `NaN` is equal to
itself and `0` is not equal to `-0`, which is what node answers and not what
its documentation says. One `node -e` settled it, and the same command settled
that a custom message replaces the headline of a strict comparison while
keeping the values under it, and replaces the whole message for every other
member.

**`node:test` is TypeScript and `node:assert` is a table.** A suite is a tree
of closures, a run is a walk over it and a report is a fold of that walk: a
data structure, which is what `CLAUDE.md` says belongs under `lib/`. As a table
it would have been a line per method and a call boundary in the middle of every
assertion, and `t.assert.strictEqual` could not have been the comparison the
compiler emits from the argument types. The assertions themselves cannot be
TypeScript for the reason above: they are emitted, not called.

**Every registration is an overload pair.** `void | Promise<void>` is one type
in TypeScript and two here, so `test(name, fn)` is declared once for a body
that answers and once for one that does not. That is also what checks them: the
body is compiled per signature, so a signature its own implementation cannot
satisfy is an error rather than a promise nothing verifies. Two compiler bugs
came out of it, both fixed: an overload's first specialisation shared scope 0
with the plain body and so shared its lambda names, and a callback argument in
an overload set had no position to take its parameter types from.

**The options bag is not built**, and what stops it is not the union. A
parameter of `(() => void) | { skip: boolean }` compiles, narrows on `typeof`
and calls the function arm, which was measured rather than assumed. Two other
things stop it. An overload set compiles its body once per signature, so what
the body sees at position one is that signature's type and never the union: in
the `(name, fn)` specialisation `a` is `() => void` and reading `a.skip` off it
is an error in a branch nothing can reach. And `void | Promise<void>` is what
forces the overload pair in the first place, while a union of two function
types is a sum that is not callable, so the two cannot be folded into one
signature either.

What node also has and this does have is the top-level `skip`, `todo` and
`only`, `t.skip()` and `t.todo()` inside a body, and the `--test-concurrency`
and `--test-timeout` flags, which is every option that bag carries.
`{ skip: "a reason" }` wants `boolean | string` besides, which is a union this
does not express.

**`test.skip` and `it.only` are not built either.** Node's `test` is a function
object with properties on it, and a function is not an object here. The
top-level `skip`, `todo` and `only` are the same three registrations under the
names node also gives them.

**`mock` will not be built, and the reason is the compiler rather than the
effort.** Every function is a symbol the linker resolved and every call to one
may already have been inlined, so there is no cell holding the callee to write
a replacement into. Node can do it because a function there is a property of an
object and a call is a lookup. `MockTracker` is declared member for member and
each of them says this; passing the dependency in is the shape that works, and
it works under node too.

**`test.assert.register` will not be built either**, and for the same kind of
reason: `t.assert`'s members are the comparisons the compiler emits from the
argument types at each call, and a member added at run time has no call site
for one to be emitted at.

**`--test-timeout` is a race, not an interruption.** A body that has started
keeps running: there is no way to unwind a closure from outside it. The race
still buys what the flag is for, which is a run that finishes, and node's own
message and `cancelled` count come out of it. What it cannot see is a body
hung in a loop that yields to nothing, and the parent catches that instead: a
shard that never writes its counts is reported as a failing file.

**A shard that leaves early is a failing file, not silence.** It was silence:
the counts line never arrived, the parent summed zeros, and a `process.exit`
inside a test read exactly like a suite that passed. Node reports the file as a
failing test called by its path and exits non-zero; so does this, with the
shard's exit status beside it, which node has nowhere to put.

**Every registration awaits the body it was handed, and the promise-returning
overload is declared first.** Overload resolution takes the first candidate the
arguments fit, and an `async` arrow fits `(t) => void`: a function answering
something is assignable to one answering nothing. Declared the other way round,
every `async` body compiled under the `void` signature and the `await` had a
`void` to wait for. A test whose assertions all ran before its first `await`
still passed, so every fixture agreed with node while an assertion after one
was invisible and the run exited zero. Wrapping through a shared helper has the
same fault for the same reason and is why each registration writes its own.

**`run()` takes files, and a file has to be compiled in before the binary
starts.** The list is chosen by `tsllvm test`, at compile time. A programmatic
runner over the tree that is already registered would be buildable and would
not be node's, whose whole point is the file list.

**A refusal in a `lib/` surface is a throw rather than a compile error.** There
is no `Lower::Refused` to declare one with, the file being TypeScript rather
than a table, so each of the four above throws an `Error` carrying the same
sentence a table entry would have carried. That is the one place this project
reports a decision at run time, and it is named here because the alternative,
leaving the export off, would have said less.

**Snapshots are `JSON.stringify(value, null, 2)`, which is node's default
serialiser and not `util.inspect`.** The file format was read off one node
wrote: entries sorted by key, separated by a blank line, each
``exports[`<name> <n>`] = `<value>`;``. `examples/testrunner/snapshot.test.ts`
is checked in with the file node generated for it, so the gate compares what
this serialises against what node did rather than against itself.
`setDefaultSnapshotSerializers` is refused: the walk `JSON.stringify` uses is
emitted where the call is, so there is no per-value function to replace.

**The parallelism is processes, not threads.** Every count here is
thread-local, so a runner that ran tests on threads would have to solve that
first. One binary run once per shard costs a spawn and nothing else, because
what is being started is not an engine: 3 ms for twenty files against bun's 13
and node's 109. Inside a shard the order is node's, a suite's children running
one at a time unless something asks for more.

**A shard is a contiguous block of files, where node's `--test-shard` takes
every n-th.** Blocks are what make the sharded report identical to the
unsharded one: concatenating them is the file order a single run would have
used, so a test's own `console.log` lands where node puts it.

**Where the cuts fall comes from what the last run measured**, kept beside the
binary as one line per file. Files divide evenly by count and never by work,
and a block that costs the same as its neighbours is the whole point of having
them. A file nothing has measured is assumed to cost the average, so a new one
is not free and the first run still fans out per core. Eight files that each
wait 60 ms are 484 ms in one shard, 134 under `node --test`, and 64 here.

**And a run with nothing to divide is not divided.** A process costs about what
a small suite's tests do, so twenty of them for three milliseconds of work is
twenty spawns to save nothing. Below the floor the run is one process, which
also streams its lines as they are written rather than buffering them for a
stitch that has nothing to join.

**The report is written per file rather than per run.** Node runs each file in
a process of its own and prints what that file said before starting the next,
so a suite whose tests print reads the same under both only if the lines go out
in that order. One process running every file has to group them itself.

## The build speed decisions

A rebuild after an edit was 452 ms on a twenty-file suite, of which 1 ms was
reading, 3 checking, 12 building the intermediate form and 435 clang. These
settled where that went.

**What nothing can reach is not emitted.** `build_functions` walks declarations
and `classes_of` walks members, so a program importing one member of
`node:test` was handed the runner, the four reporters and the snapshot store as
well. They are external symbols, so nothing downstream took them out and the
backend had to codegen each one first. `mir::reachable_bodies` is a fixpoint
over `Body` operands, and over operands rather than over syntax because a
reference is as often an argument as a callee: a lifted lambda is a
`Const::FnRef` inside a `Closure`, a coroutine body is one inside the call its
spawner makes to `ts_spawn`. It kept 112 of 219 bodies on that suite and 452 ms
became 302; on `examples/gfx/tetris.ts`, which imports a library of several
thousand lines and reaches a fraction of it, 1118 became 311.

**The roots are the whole of the argument.** They are the symbols the module
names from outside a body, because the module is what the linker resolves:
`main`, every entry of every vtable, every method of every class a witness
table was made over, and the target of every closure thunk. Two of those are
deliberately wider than they need to be. `emit::module` writes a vtable for
each polymorphic class whether the program instantiates it or not, so every
slot of every table is a root; and a witness table's entries are decided by
`bound_entry` reading a shape and a receiver, so every method of a witnessed
class is one rather than the subset that file would pick. Narrowing either
means a second copy of the emitter's rules to keep in step, and the saving is
nothing: the suite above has two vtables and no witnesses. Being wrong in this
direction costs assembly time and being wrong in the other is a symbol the
module names and does not define, which is a link error.

**The program's own object is cached on the module it came from.** This is a
whole-program compiler on purpose, so there is no per-file object to cache and
this is not one. The key is the emitted module, which is the only thing the
assembly depends on, and what that buys is every rebuild whose module is
unchanged: a comment, a type annotation, a formatting pass, an edit to a body
nothing reaches. 302 ms becomes 71, which is the link and nothing else. It
costs nothing when it misses, the two clang invocations measuring the same as
the one they replaced. Content addressed, so it needs no lock: two builds
racing on one key write the same bytes.

**The archive is asked for before the objects it is made of.** It used to be
asked after, and the object cache sweeps itself hourly, so an hour of quiet
cost 16 seconds recompiling 449 units to rebuild an archive that was on disk
the whole time. The archive's name is made of the two object-cache keys and
nothing else, so it is knowable without building anything: 16,043 ms became 50.
The lock goes with it, that path no longer reaching the builder. The archives
and the unpacked runtime trees are swept too, on a week rather than an hour and
touched when used, because they are what a build answers from; unswept they had
reached 64 GB and 12 GB.

**A class nothing builds is not emitted.** The walk above prunes bodies and had
to keep every vtable entry of every polymorphic class, because `emit::module`
writes a table for each one whether the program can construct it or not and a
table names every slot. So a class is live where a reachable body has a `New`
on it, which is the only place a vtable pointer is stored: a table nothing
stores is compared against nothing, answers `instanceof` for no value, and
every method under it is dead however many other classes derive from it.
`descendants` filters to the live ones for the same reason, which also makes
the identity tests shorter. `Error` and `CancellationError` are live whenever
they exist, their instances being built by the runtime rather than by any
`New`. `one_frame.ts` draws four of thirteen widgets and carried all thirteen:
10,223 of 25,552 lines, and 31% of its build.

**Two link flags say the same thing for the binary.** The program's own object
is compiled with a section per function and per constant, so `--gc-sections`
takes it apart the way it already takes the runtime archive apart; that costs
1 to 2% of the build and is what removes a class the walk had to keep. And an
ordinary link is `--strip-all`: the symbol table is a tenth to a fifth of every
binary here and the only thing that reads one at run time is
`backtrace_symbols_fd` in `core.c`, which sits inside `#ifdef TS_RC_CHECK`.
`--rc-check` and `--sanitize` keep their symbols; everything else loses them.

**`warm` is a command and not a step.** It was on the critical path so a cold
gate would not have every process compiling the same units. The lock already
stopped that, and the archive is now asked for before the objects, so a build
that has one never reaches the lock. What was left was the cost of going first:
`warm` builds the -O1 archive and then the -O3 one, while parallel builds
asking for both overlap them. Twelve builds from an empty cache, six rounds:
22.4 seconds without it against 31.9 with.

**Optimisation is not where the time is.** `-O0`, `-O1` and `-O2` all build
within noise of each other, so the 250 ms clang spends on 891 KB of IR is
volume rather than passes. That is what rules out the two obvious answers:
choosing the reporter at compile time is 7% of the module for a change to the
public surface, and dropping `--gc-sections` gives back the whole reason a
program that imports `node:fs` is 80 bytes larger than one that does not.

**Emitting bitcode rather than text is not worth an LLVM linkage.** clang's own
`-ftime-report` on the test module puts the front end, which is the whole of
parsing the 891 KB of `.ll`, at 5.8%. Machine code generation is 61.4% and the
optimiser 32.8%; instruction selection alone is 19.8%. So the text costs about
15 ms of 250, and what would replace it is a dependency on LLVM's own API.

**What that report says is worth doing instead is compiling the pieces at
once.** The 61.4% is per-function work: the test module is 360 functions and
the largest is 11% of it, so eight chunks on a machine with cores would be
several times faster. The passes have all run by then, so the split is textual
rather than analytical, and the emitter knows which globals it made internal.
`scriptc` does exactly this, its `programShards`, which is worth reading before
starting.

**Splitting the module in two, so `lib/` compiles once, is a design change and
not a patch.** The library half is 744 KB of the 891 and does not change when a
test file does, so the prize is real. Escape analysis is not the obstacle: it
already works from summaries, `Escapes` carrying what a body keeps and
`Escapes::unknown` being the sound answer for a body it did not read. Two other
things are. `repr.rs` demotes for the whole program, `num_elem` being one
choice and a signature's parameter representations being decided over every
call site including the user's, so a separately compiled library would have to
be built at the most demoted assumption and give back what whole-program
compilation is for. And `devirt.rs` resolves a call through `method_impls` over
the whole class table, so a user subclass changes the answer inside library code
that was already compiled, which is a miscompile rather than a slow path.
Underneath both, `Ty::Shape(u32)` is an index into a vector filled by walking
the whole program, so the two halves would have to agree about numbering before
they could agree about anything else.

## Cross-compilation

**`--target` selects the compiler, because only one of the two can answer for
another platform.** The emitted module carries no target triple and no
datalayout, so it assembles for aarch64, riscv64, Mach-O and COFF without
touching anything here; BoringSSL's 123 assembly files cross-compile too,
guarding themselves and producing empty objects where they do not apply. What
clang cannot do is link, carrying one platform's headers and libc. `zig cc`
carries every platform it knows, so a target selects it and no target keeps
clang. It is not the default and is not faster: measured on the same module at
`-O1`, clang 22 assembles it in 249 ms and zig's clang 21 in 330.

**Two drivers, because `zig cc` has no C++ headers.** `ada.cpp` fails on
`#include <memory>` under it; `zig c++` is the one that has them, so a unit's
suffix picks the driver. Under a target the C++ library is libc++, which zig
carries for every platform, rather than the machine's libstdc++.

**What is built is `<arch>-linux-gnu` and `<arch>-linux-musl`, and the rest is
refused by name.** macOS wants that SDK's frameworks for the raylib units, and
Windows has no win32 arm behind the poller. Pin the glibc in a GNU triple where
the machine it will run on is older, as in `aarch64-linux-gnu.2.39`.

**musl cost two changes and neither is a musl arm.** `arc4random_buf` is a BSD
name that macOS has, glibc has had since 2.36 and musl does not declare, so
`core.c` grew `tsi_random_bytes` and its two callers lost their own copy: one
source through whichever name a platform has for it, which is `getrandom` on
every Linux either way. And `mallinfo2` is glibc's, so `process.memoryUsage`
answers `heapTotal` and `heapUsed` of zero there, which is what macOS has
always answered for the same reason. `statx` needed nothing, musl having it.

**Nothing identifies musl, and nothing needs to.** It defines no macro of its
own, which is deliberate on its part and is why `scriptc` passes itself a
define. What the two sites above ask is whether this is glibc, and `__GLIBC__`
answers that; a define naming musl would be a second way to ask one question.

**`tsllvm:gfx` is refused for every target**, its raylib units reaching the
window system's own headers, which belong to a machine rather than to a
compiler. They leave a cross build's archive entirely, and a program that
reaches one is stopped where it is still the subject rather than by a link
several hundred symbols later.

## Divergences, named

Every one of these is a place where the observable result is not node's. They
are here rather than in a comment because the contract says an approximation
that nobody wrote down is the failure mode, not the approximation.

- **An `abort` listener that throws leaves `abort()` here, and is reported
  after it returns there.** The engines run the listeners inside
  `dispatchEvent`, which swallows what one raises and reports it as an uncaught
  exception: node queues it on a tick, bun prints it at once, and under both
  `controller.abort(reason)` returns, the statement after it runs, and the
  process exits 1. Here the listeners are called from `runtime/emitter.c`
  through a function pointer, and C cannot catch what one of them raises, so
  the throw unwinds out of `abort()` and a `try` around the call takes it.
  `examples/divergent/abort_listener_throws.ts` pins it. Closing it means a
  landing pad in a frame the emitter does not have, in every emitter here, and
  a queue for what it caught; a callback the loop calls rather than the program
  already agrees, which is why `setTimeout(() => { throw ... })` does not
  appear here.
- **A module body node evaluates as a promise job drains its microtasks before
  its ticks, and this one runs the body directly and drains the ticks first.**
  A `then` queued at the top level runs ahead of a `process.nextTick` queued
  beside it there and behind it here. The scope is every ES module, which is
  every file carrying an `import` or an `export`: node loads one of those as
  ESM and evaluates it inside a job, and loads a file with neither as CommonJS,
  where the two agree with this compiler. A top-level `await` is the most
  visible case and not the boundary, which was measured with `export {};` alone
  and nothing else in the file. Inside an `async function`, in a timer callback
  and at the top of any later turn the two agree, and
  `examples/conformance/next_tick.ts` pins that half. Closing it means running
  every module body as a queued job, which moves when a program's first
  statement runs.
- **An assertion message stops at the depth `console.log` stops at.** The
  layout and the diff are node's: `ts_ins_expand` is `compact: false` and
  `sorted: true`, `runtime/assert.c` carries node's own Myers diff with its
  five-line collapse, and `maxArrayLength` is unbounded for the two sides of a
  comparison as it is there. What is still this compiler's is `depth`. Node's
  assertions inspect at 1000 and this walk is emitted from the type rather than
  discovered from the value, so a type that mentions itself would unroll
  forever; the cap is `console.log`'s 2, and a fourth level of nesting reads
  `[Object]` where node keeps going. `examples/conformance/assert.ts` holds
  every message against node word for word and `testrunner.sh` compares the
  whole failure block.
- **A failing test reports no stack and no assertion properties.** Node prints
  the stack under the message and then `actual`, `expected`, `operator` and
  `code` as an object; the spec reporter here prints the message and stops,
  and the TAP one writes `error`, `code` and `name` and not `stack`,
  `expected`, `actual` or `operator`. There are no JavaScript frames to walk
  here, every one having been compiled away, and an `AssertionError` is the
  program's own `Error` with its `name` set: the class is not a value, so
  there is nothing to hang the other four on. `testrunner.sh` normalises
  exactly this and compares everything else exactly.
- **Under the TAP reporter a test's own output is not commented out.** Node
  forwards it as a `test:stdout` event and the reporter writes `# ` in front
  of each line; here a test's `console.log` goes straight to the descriptor
  and there is no point between the two to put the prefix in. The spec
  reporter is unaffected, that one printing the output raw in both.

- **`globSync("**/*")` does not list a symbolic link's children.** A glob
  follows a link where the pattern *names* it, so `link/*` and `link/**` both
  answer what the link points at, and does not where a wildcard reached it, so
  `*/*` and `**/*.ts` do not. Node agrees on every one of those and disagrees
  with itself on `**/*` alone, which lists a link's children over the same
  paths `*/*` and `**/*.ts` refuse to. There is no rule behind that pair, so
  what is followed here is the reading that holds everywhere else. It is also
  what makes a cycle impossible: a pattern has finitely many named segments,
  and `**` never traverses a link.
- **`getPackedSettings` does not warn where `maxHeaderSize` overwrites
  `maxHeaderListSize`.** The two are one setting on the wire, id 6, and node
  packs `maxHeaderSize` over the other, which this does too: the bytes are
  identical. What node also does, and only where the two values differ, is
  print `settings.maxHeaderSize overwrite settings.maxHeaderListSize` to
  stderr through `process.emitWarning`. Reproducing that is a process warning
  channel this compiler does not have, and refusing the call instead would have
  refused `getPackedSettings(getDefaultSettings())`, which writes both with the
  same value and is node's own first example.

- **An `Intl` options bag has to be written at the call.** `new
  Intl.NumberFormat(tag, { style: "percent" })` is built and
  `new Intl.NumberFormat(tag, opts)` is a compile error naming the option it
  could not read, where node takes either. That is the same rule `fs`,
  `TextDecoder` and every other options bag here follows, and it is what the
  type is for: node negotiates the locale, resolves the options against what
  the data has and builds the state on every construction, 3.3 microseconds of
  it against 0.21 to format with the result, and reading the options where they
  are written makes all three compile-time work. The locale itself is an
  ordinary expression, a tag being something a program reads out of a header.
- **`resolvedOptions().hour` is the pattern's where node reports the request.**
  `{ hour: "numeric", hourCycle: "h24" }` in `de-DE` and `fr-FR` formats `05` in
  both engines, because the pattern the hour cycle selects is `HH`; node
  reports `numeric` all the same and this reports `2-digit`. It takes an hour
  written with no minute beside it, the locale's own pattern for the pair being
  two digits either way. Every other combination of the two agrees, over the
  22,050 option bags `NEXT-ICU.md` counts.
- **`Intl.NumberFormat` writes an astral-digit exponent that node cannot.**
  Chakma and Adlam number in code points outside the Basic Multilingual Plane,
  and node writes the exponent's digits as interleaved surrogate halves: two
  lone surrogates and a digit in the wrong place. This writes the digits. It is
  the one divergence here that is node being wrong rather than this compiler
  choosing differently, and matching it would mean emitting invalid UTF-16 on
  purpose. `examples/divergent/intl_astral_exponent.ts` holds the code points
  of both.
- **The IANA time zone database is the platform's, where node bundles its own.**
  `lib/temporal/tzif.ts` reads `/usr/share/zoneinfo`, which is RFC 8536 TZif on
  every Unix, and node reads the copy ICU carries inside its binary. The two
  agree while the machine is up to date and are 2026c here, which
  `process.versions.tz` and `/usr/share/zoneinfo/tzdata.zi` each say; they part
  wherever a zone's rules changed between the release node was built against
  and the one the machine has. This is the opposite answer to the trust store
  above and for the reason given there: a zone's rules are *output*, so the
  version has to be pinned, and what pins it is the machine rather than the
  build. A program that needs an exact set has no argument to pass, which is
  what makes this a divergence rather than a choice.
- **TLS trust anchors are the platform's, where node bundles Mozilla's.**
  Node ships the root list inside its binary, which is 69,632 bytes in every
  program and a list that goes stale between releases; `runtime/tls.c` reads
  the store the platform keeps up to date, in the order every other native
  toolchain looks for it. So a certificate can verify here and not under node,
  or the other way round, wherever the two lists differ, and a machine with no
  store at all is an error naming that rather than a connection that trusts
  nothing. A program that wants an exact set passes `ca`, and then neither list
  is consulted and the two engines agree by construction, which is what
  `examples/extensions/tls.ts` does.
- **A value in an `unknown`'s described box is printed only after it has been
  narrowed.** The box stands for every type outside the six an `unknown` names,
  and the printer is emitted from the type rather than discovered from the
  value, so there is no arm for what is inside one: `catch (e) { console.log(e) }`
  where an `Error` arrived stops with a `TypeError` naming the fix rather than
  writing it. `e instanceof Error` is what a program writes instead, and then
  the printer has a type. Node writes the class name, the fields and, for an
  error, a stack; the stack is a divergence of its own, every JavaScript frame
  here having been compiled away, so an arm that wrote the rest would still not
  be node's for the one case that reaches this most.
- **The slots of an array or a record inside an `unknown` are read only if it
  went in as one of `unknown`s.** The tag says which of the two shapes it is
  and nothing about what the slots hold, which is what lets a `string[]` cross
  into an `unknown` for the cost of an `or` and keeps the array's identity
  rather than copying it. Reading a `TsString *` slot as a tagged word answers
  whatever its low three bits are, so the container is asked first, in the
  three places a payload is walked: the narrowing, the printer and
  `JSON.stringify`. One that came from a typed value throws a `TypeError`
  naming itself, where node reads it and answers its elements.
  `examples/divergent/unknown_array.ts` is the case, and everything the tag
  alone can answer, `Array.isArray`, `typeof`, identity and a comparison with
  `undefined`, agrees with node.
- **A document nested deeper than ten thousand is refused**, as a `RangeError`,
  where node and bun read a million. The reader is iterative and could read one
  too; what cannot is letting it go again, a nested container's release being
  the member's release and so recursive. Ten thousand is four hundred times the
  deepest document anything sends and a fortieth of what the smallest stack
  here survives. A release that runs on a worklist would remove the number.
- **`JSON.parse` throws the program's own `Error` with its `name` set to
  `SyntaxError`**, there being one error class here. `e.name` and what an
  uncaught one prints are node's; `e instanceof SyntaxError` is a compile error
  naming the class. Every message, position, line and column is node's, which
  `examples/conformance/json_parse.ts` pins.
- **A record's names come out in the order they were written**, where node puts
  the ones that look like array indices first and in numeric order. That is
  V8's ordinary property order and it is observable through `console.log`,
  `Object.keys` and `JSON.stringify`.
- **An iterator helper runs where it is written, not where it is consumed.**
  A chain is one loop over the snapshot the source hands over, so `take` does
  stop the callbacks in front of it and a `filter` that rejects does keep the
  `map` after it from running: everything a chain consumed in the expression it
  was written in can see is node's, which is nearly every use there is. What
  differs is a chain stored and consumed later, `const doubled = it.map(f)`
  followed by other work and then a walk of `doubled`: the callbacks have
  already run by then, and a side effect in one is observable in the wrong
  place. `flatMap` is the other half of the same thing, being a loop per
  element rather than a step in this one, so a `take` after it stops the walk
  where node stops the callbacks. Lazily is what a runtime iterator holding a
  closure would be, and that is a call per element against no call at all.
- **A layout enumerates in its declared order, where node enumerates in the
  order the properties were actually put there.** A shape's key order is fixed
  when the layout is interned, and an optional property has a slot whether or
  not this object was given one, so `{ x?: number; y: number }` answers
  `["x", "y"]` for an object built as `{ y: 2 }` and then written to, where
  node answers `["y", "x"]`. The same shows through a spread whose sources
  disagree about which optional properties they carry. Answering node's order
  would mean each object recording the order its own properties arrived in,
  which is a second word beside the presence one and a write on every store;
  the set of names is exact either way, and so is the order for every object
  whose properties were all written where it was built.
- **`Readable.toWeb` and `Writable.toWeb` hand over the stream that was
  underneath rather than wrapping it**, so calling one twice on the same
  stream answers the same object where node answers two. That is the whole of
  what makes them free: node's shape here *is* an adapter over a web stream,
  and there is nothing to wrap. What a program can see is the identity alone,
  and only where it calls `toWeb` twice on one stream, which is already two
  consumers racing for the same chunks under node. Everything else is node's:
  the chunks, their boundaries, `done`, the cancel, and that a `Buffer` comes
  out as a `Uint8Array`.
- **A source that is piped emits no `end` and no `close` of its own.**
  `rs.pipe(ws)` and `pipeline(rs, ws, cb)` both write every byte and both end
  the destination, so `finish` and `close` there are node's; what a program
  listening on the *source* sees is nothing at all, where node writes `src end`
  and `src close`. Node interleaves the four, `src end`, `dst finish`,
  `src close`, `dst close`, and the order is what makes this a gap rather than
  a missing call: `end` belongs where the source runs out and `close` after the
  destination has finished, so emitting the pair from either end of the pipe
  gets two of the four in the wrong place. `ts_stream_pipe_to` reads the web
  stream underneath and the node-shaped `Readable` is never told, which is what
  a hook for it would change. `examples/conformance/pipeline.ts` covers the
  destination and the callback, which is what `pipeline` exists to report
  through.
- **An entry added while a collection is being walked is not visited**, where
  node visits it. `for...of` and `forEach` both read a snapshot of the keys and
  the values, which is one answer for both rather than two.
- **A `readline` interface never drops a line, where node sometimes does.**
  Node's `question` resumes the stream, so a chunk carrying two lines fires two
  `line` events and the second has no listener: the line is gone. Whether that
  happens depends on where the chunk boundary fell, so `printf 'a\nb\n' | node
  prog` loses `b` and the same two lines written a tenth of a second apart do
  not. Nothing here reads ahead of a waiter, so a program that asks twice gets
  both answers whatever the timing was. Reproducing the loss would mean
  throwing input away on a schedule nobody can predict.
- **`process.versions` carries `node` beside `tsllvm`**, and `process.version`
  is this compiler's own. This entry used to say the opposite, that
  `versions.node` was absent rather than invented, on the reasoning that a
  program asking whether it is under node deserves the truth. Measurement
  reversed it: bun answers `node: 26.3.0` beside `bun`, deno answers the same
  beside `deno`, and the field is asked whether the node API surface is present
  rather than whose binary is running. Absent sent every cross-runtime library
  past its bun, deno and node branches into the browser one, which is the
  surface supported least here. The value is the version `mise.toml` pins, so
  the claim is exactly what `conformance.sh` holds this compiler identical to,
  and `examples/conformance/versions.ts` fails if the two drift. Nothing else
  is invented: there is no `openssl`, `v8`, `uv` or `icu` here to report, and
  each becomes a key the day its library is linked.
- **A failed `fetch` says what went wrong in its message, where node says
  `fetch failed` and puts the detail on `cause`.** There is one `Error` class
  here and it has no `cause`, so the two cannot both be node's: matching the
  message is what a program reading `e.message` sees, and the detail is what a
  person debugging one needs. The message is node's and the detail is lost,
  which is the same choice `JSON.parse` made. `name` is `TypeError` either way,
  and `http.request` emits the real message because node's does too.
- **A `Response` body that arrived compressed is delivered as one chunk**,
  where node's decompressor streams it. `content-encoding` has to be inflated
  whole before any of it means anything, so the response is held until the
  body is complete and then handed over; everything a program can ask is the
  same, and what differs is that `res.body` yields once. An uncompressed body
  streams as it arrives, which `examples/extensions/fetch_stream.ts` pins.
- **`Headers.entries()`, `keys()` and `values()` answer arrays where node
  answers iterators.** The order, the folding, the comma-joining and where
  `set-cookie` sits are all node's, which is what a program can see;
  `for (const [name, value] of h.entries())` destructures either the same way.
  An entry is a two-element array rather than a tuple because a tuple is a
  layout the compiler owns and the runtime has never seen one.
- **A `WeakMap` and a `WeakSet` retain their keys**, where node's collect them.
  Nothing a program can *ask* differs: a weak table has no `size`, is not
  iterable, and answers `has` only for a key the caller is already holding, so
  a strong table gives the same answer to every question. What differs is what
  is kept: a program keyed by objects it goes on creating keeps them all.
  `src/api/weak.rs` carries the reasoning. `WeakRef` and
  `FinalizationRegistry` are the two that ask about collection itself, and
  both are refused by name rather than approximated.
- **A wasm arithmetic operation that synthesises a NaN may answer one whose
  sign differs from node's.** The specification leaves the payload and the
  sign of such a NaN unspecified, and node's is whatever the host processor
  produces: `-0.0 / 0.0` on x86 is `0xffc00000`, and the same expression
  folded at compile time is `0x7fc00000`. Both are NaN to every program that
  prints one, and matching node would mean stopping the optimiser folding
  constant float arithmetic at all. `examples/wasm/simd/main.ts` covers the
  228 vector opcodes where the answer is pinned; this is the one that is not.

## What holds while doing any of it

- `just ready` green. Do not edit a source file or a script while it runs:
  every recipe rebuilds, so a half-finished edit fails a run you were relying on
  and it reads as a regression.
- An unhandled construct is a compile error naming it.
- `--rc-check` both ways, and `--stats` flat in the iteration count. `test.sh`
  runs every file in `examples/leaks/` at two sizes, so a new leak is caught by
  adding the case rather than by remembering to measure.
- `benchmarks/micro/run.sh` holds `await` at 9 ms, `spawn` at 2 and `timers`
  at 1, and `benchmarks/run.sh` does not move. `benchmarks/server/run.sh` holds
  the server, `benchmarks/dgram/run.sh` the datagram round trip,
  `benchmarks/dns/run.sh` the resolver and `benchmarks/dispatch/run.sh` what a
  method call, a field, an allocation and an `instanceof` cost on a class.
  That last one compares its own checksums against node on every row, so a
  change that got faster by doing less work is a red row rather than a faster
  one. Check `uptime` first; all of them are
  worthless above a load average of three, and the server one is the worst of
  them for it.

  Those three numbers were 16, 3 and 2 here, 16, 3 to 4 and 1 in `NEXT-IO.md`
  and 14 and 4 in `README.md`, none of which matched what the benchmark
  printed. They are measured now rather than remembered, and a figure in prose
  that nothing re-measures goes stale in exactly this way.

## Traps that have already cost a day

- `Const::Null` is the `null` value and not a null pointer. A helper taking an
  optional pointer wants `Const::Undef`, and passing the other one hands it an
  object it reads as a thing that is there: `unwatchFile(path)` with no
  listener took nothing off the list and so stopped no watcher, silently and
  with the program then never ending. `src/build/lower/readline.rs` had already
  paid for this one.
- A typed array is not an array of slots. `ts_array_join` and everything shaped
  like it read one slot per element, which is eight bytes, and a view's element
  is its own width: sending a `Uint8Array` through one read eight bytes at a
  one-byte stride and answered five numbers for four bytes. `Float64Array` came
  out right, its width being the slot's, so a probe that tried one width proved
  nothing. `ts_bytes_join` and the `RecvWidth` argument beside it are what a
  view's elements are read through.
- The unit lists in `src/main.rs` are read by `sed` from two shell scripts,
  `runtime/tests/run.sh` and `runtime/tests/linux/run.sh`, and the second is
  skipped where the host is already Linux on glibc. Moving or renaming one of
  those arrays fails the first loudly and the second not at all.
- A vtable is emitted for a class the program can build and for no other, so
  anything that names `@vt.X` has to agree about which those are.
  `emit::module`, `descendants` and the roots the walk starts from are the
  three, and a fourth added without the others is a module that does not
  assemble.
- A reachability walk keeps only what the module names from outside a body, so
  a new thing the emitter writes by name is a new root. `emit.rs` reads
  `sig.ll_name` in three places and nowhere else: the vtable, `bound_entry`
  and `fn_thunk`. A fourth without a root beside it is a link error naming the
  symbol, which is loud, and `just testrunner` and the sweep over `examples`
  and `lib` are where it shows up.
- Myers backtracking is signed. `prev_y` is `-1` on the diagonal below the
  first, and read as an unsigned quantity that is the largest number there is,
  so the loop under it never ran and the leading run of identical lines was
  dropped from every diff.
- A mode set on the inspection walk has to be cleared on the same straight
  line. `ts_ins_expand` is turned on for the two sides of a comparison and off
  before the throw, because the throw does not come back and a `try` around a
  failing assertion would otherwise leave every later `console.log` expanded.
- `ts_obj_release` is the count and nothing else. It answers whether that was
  the last reference and leaves the freeing to the caller, which for a layout
  the compiler emitted means releasing the fields as well: an `Error` released
  that way leaks its message string and its block, a hundred and forty-four
  bytes every time a stream reports a failure. `tsi_error_ops->drop` is the
  one to call, which is how `http.c` and `httpc.c` already spell it. Five
  places had it wrong and none of them was caught by `--rc-check`, the count
  being balanced; `examples/leaks/file_streams.ts` at two sizes is what found
  it, once a case that fails an open was added to it.
- `ts_promise_settled` answers *whether* a promise settled and never which
  way, so `ts_promise_settled(p) == 2` is never true. Five callers read it as
  the state: a `tee` left both branches open when its source failed, an HTTP
  body stream that failed part way was written out with its terminating chunk
  as though it had ended, a `data` listener saw `end` where the read had
  failed, and a pipe never told its destination. `tsi_promise_state` is the
  one that answers which way, and the comment in `pipe_chunk` had already said
  so for the one caller that got it right.
- A crypto helper answering its receiver must take a reference. `ts_hash_update`
  and `ts_crypto_random_fill` both answer what they were given, and without the
  dup the caller's release frees what the caller still holds.
- BoringSSL and `cxxshim.cc` are not instrumented under `--sanitize`. A new C++
  unit goes on the same footing.
- A weak definition in an archive member does not pull that member in.
  `cxxshim.cc`'s third symbol had to be strong, and the comment there says why.
- `http.c` and `net.c` must not name anything in `tls.c`. Both are on every
  program's path and `tls.c` reaches 1.2 MB of SSL layer. `http_shut` named
  `ts_tlsctx_drop` for one commit, and a `node:zlib` program was 1,377,784
  bytes rather than 242,808. The tables of function pointers in `net.h` and on
  `TsHttp` are what keep the two apart.
- `SSL_set1_host` on an address literal matches nothing. RFC 6066 says SNI
  carries a name and never an address, and the certificate check is against the
  `iPAddress` entries: `X509_VERIFY_PARAM_set1_ip_asc` is the other call.
- A digest name BoringSSL lacks must not be approximated. No SHA-3, no BLAKE2.
  Node has them; adding one is a divergence rather than a gap.
- The compiler carries its runtime inside it. A new file under `runtime/` is
  picked up by `build.rs`; a new *kind* of file needs its extension in the
  filter. And a stale packed runtime is what a mysterious hang usually is:
  `cargo build` is what repacks it.
- A header name comparison has to fold both sides. `fold_eq` folded the stored
  name against a `want` its comment promised was lower case, which was true of
  every caller inside `http.c` and not of `Headers.get`, whose `want` is
  whatever the program wrote: `h.get("CONTENT-TYPE")` answered null.
- `process.versions` gets a key the day a library is linked and not before. A
  program reads them to decide whether a codec or a cipher is there. Node
  reports `nghttp3` and `ngtcp2` as the empty string whether or not its build
  has them, which is the same mistake the other way round.
- The C test scripts read the unit lists from `src/main.rs`. Both of them do,
  and the include list and the vendored defines with them; the one that kept
  its own copy stopped every runtime test linking the day zlib-ng arrived.
- Ask what node *answers*, not what its documentation says, before deciding a
  shape cannot be built. `getPeerCertificate` was written off as an object
  whose field set varied per algorithm; every one of its nineteen keys is an
  own key on every certificate and only the values differ, so one interned
  shape is exact. `getUnpackedSettings` went the other way: the field set is
  answerable and the key *order* is not, node assigning as it walks the
  payload. Both took one `node -e` to settle and neither was guessable.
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
- Anything keyed by `NodeId` or `SymbolId` alone is one answer for every
  instantiation of a generic body. The scoped maps are what keep them apart,
  and a read that goes to `a.ty` or `a.var_repr` directly rather than through
  `ty_at`, `var_ty_of`, `var_r` or the builder's `node_ty` gets the first
  instantiation's answer. That is a wrong type or a wrong width, not an error.
- `ts_array_new` takes the element size first, not a capacity.
- A promise keeps sixty-four bits and the `await` reads them back by the
  value's own type, so `resolve` has to pack them the way that type unpacks
  them. `new Promise<boolean>` went through `ts_resolve_f64`, whose `1.0` has a
  low bit of zero: every one of them settled `false`, whichever way it was
  resolved and however it was awaited. `examples/conformance/async_values.ts`
  covers each width now.
- Every declaration in an overload set is a `function` at the top level and
  only one of them has a body. `build_functions` skips the bodyless ones and
  `spawners_of` did not, so an `async` overload set asked for three spawners
  under one name and clang refused the module. The two walks now agree.
- A generic method's instantiations are built by `build_method_instances`, and
  an `async` one needs a spawner that `spawners_of` cannot write: that walk
  looks a member up by the name it was written under and an instance carries a
  mangled one. `build_instances` had the same note and the same three lines;
  the method half did not, so `async waitFor<T>` compiled to a body whose
  callers named a function nothing defined.
- An overload's body is compiled once per signature, and the first
  instantiation used to share scope 0 with the plain body. `build_functions`
  skips a declaration that has type parameters and builds a generic one only
  from the instantiation list, so scope 0 has nothing else in it there; a body
  with no type parameters is built from its own syntax as well. What collided
  was `lambdas`, keyed on the scope and the node: two walks registered the same
  arrow under one key and both bodies emitted a function under the surviving
  name, which clang rejects.
- Overload resolution types every argument to decide which signature fits, and
  doing that with no hint gives a lambda parameter nothing to be. `(t) => ...`
  came out taking a `number` and every member on it was an error. Each
  candidate's own parameters have to stand as the hint while that candidate is
  tried.
- A hinted return of `void | Promise<void>` is `Promise<void> | undefined`
  here, and an `async` body written into that position was given the whole
  union as what it resolves to: `Promise<Promise<void> | undefined>`, fitting
  neither signature it was written for. The hint has to be read through its
  wrapper.
- A generated entry in a directory named for the process is a new path in the
  graph every run, so a build keyed on that graph never hits. `tsllvm test`
  names the directory for the file list instead, which took its warm run from
  311 ms to 3.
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
- A walk in `infer/escape.rs` whose last arm is `_ => {}` says every construct
  it forgot carries nothing out of the frame. That is a stack address in a
  global, not a missed optimisation, and it does not show up in a test: the
  dead frame usually still holds what it held. `try`, `switch`, `do/while`, a
  labelled statement and a closure were each answered that way. The arm to
  write is the one that marks everything the subtree names.
- A coroutine's `alloca` is a slot on whichever stack resumed it, so nothing
  the escape pass proves about a body that suspends survives the `await` that
  reads it back. `const p = new C(41)` before one answered a pointer-shaped
  integer where node said 42.
- One frame object, one release of what it holds. `mark_frame_locals` marks
  every local in a copy chain, and the emitter releases a frame object's fields
  at each such local's death, so an object reached through two of them let its
  fields go twice. Passing one to a function is what makes a second local, so
  it only appeared once arguments stopped escaping: `helper(pane, y, st)` in a
  loop released `pane.r` once an iteration and again after. The owner is the
  local the `new` was assigned to; everything else is an alias that counts
  nothing and keeps the owner alive through `LocalDecl::borrows`.
- Bisect one flag at a time, and check the flag does what its name says. Two
  escape changes were tried together here, the golden scenes died, and it was
  written up as the hierarchy's fault on the strength of a flag that had
  quietly disabled a third thing. Both changes were innocent and the bug was in
  `rc.rs`. A wrong attribution is worse than no note: it is a refusal nobody
  will retry.

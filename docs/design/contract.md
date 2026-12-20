# The compatibility contract

The observable result is node's. How it is produced is ours. Those two
sentences decide every design question in this compiler, and a third makes the
second one safe: an unsupported construct is a compile error naming it, never
an approximation. This document is the contract, how the gate holds it, the
places where the observable result is deliberately not node's, each with its
reason and its fixture, and the invariants a contributor keeps because breaking
one produces a wrong answer rather than an error.

## The contract

**Behaviour is node's.** Output, property order, promise and timer ordering,
exit status. A program that behaves differently here has diverged, which is a
bug however much faster it got. `just conformance` is where that is settled:
every fixture must produce byte-identical output and the same exit status
under this compiler and under node, and must pass `tsc --strict
--noUncheckedIndexedAccess` with no errors. A program this compiler accepts
that `tsc` rejects is a bug, and so is the reverse.

**The implementation is free.** Node's internal shape is not the required
design. Its threadpool, its stream machinery and its C++ builtin boundary exist
because a JIT on one thread had no other option. Where static types,
whole-program compilation or an ahead-of-time layout reach the same answer by a
shorter route, the shorter route is taken; that is the project.

**The surface may exceed node's.** An API node does not have is allowed, and so
is a faster implementation of one it does have. A name node also has behaves
the way node's does, and a surface of this project's own goes under the
`ferrits:` prefix, whose bare spelling nothing resolves.

**An unsupported construct is a compile error naming it.** The refusal is what
makes the freedom above safe. The alternative to a divergence is stopping,
never an approximation, and a refusal is the contract working where a member
nobody declared is the contract broken. The working loop that follows is to
declare a whole surface first, including what does not exist, and then reduce
the errors: a gap is a sentence naming it rather than a member that silently is
not there, and what is left is countable.

## How it is held

`crates/gate/` is one Rust runner behind `cargo gate`, and every check the
project holds itself to is a group in it. `just check` is the inner loop, every
group with programs built at the default `-O1`, under a minute warm. `just
ready` is the same with every program built `--release`, which is what ships,
plus the container gate, and is what a commit needs. Every answer is cached by
the hash of everything it depends on, so a second run against the same
compiler is seconds and a compiler change recomputes only the programs whose
binary changed. `crates/gate/README.md` is the design, and `just --list` the groups.
`conformance` and `tsc`. `types`, each type-system construct against tsc, and
what is still refused. `rc`, every program agreeing with itself under
`--rc-check`. `leaks`, live bytes at exit flat in the turn count. `ir`, the
module through the LLVM verifier at three levels. `reproducible`, the same
source compiled twice being the same module and the same binary. Then
`testrunner`, `runtime`, `sanitize`, `tsan`, `tui`, `verify` (every benchmark
byte-identical to node), `pg`, `gfx`, `values`, `napi`, `abi`, `clippy`, `unit`
and `linux`.

A fixture under `tests/<group>/` says what it needs in `// name: value` lines,
and the names are a closed set, so a misspelling fails the file rather than
holding it to nothing. They are `stdin`, `exits`, `engines-only` (this compiler
declines it and node runs it), `not-in-conformance` (no engine can be compared
against), and `engine-lacks: node X` (node has not shipped the member). Then
`tsc-diverges: TS2345`, where tsc reports this and the code must still fire, so
a declaration cannot rot into a suppression; `ferrits-refuses: <message>`,
declined with the message pinned; `tsc-rejects: TS2322`, which tsc refuses and
this compiler must too; and `output-diverges` and `irreconcilable`. Where node cannot run a program, a
`.reference.ts` beside it is the same program in plain TypeScript with the
construct written out by hand, and the gate runs this compiler on one and node
on the other. The `tsc` half is real only where `@types/node` resolves, which
`bun install` provides and the gate checks before it counts anything.

The standard-library and node-module surfaces are held by a ledger rather than
a claim. `just ledger` probes every member node and bun have by compiling a
program that reaches it and reads the compiler's answer. The six verdicts are
`built`, `declared` (the table names it and has not built it), `undeclared`
(refused with no line behind it), `no-type`, `no-module` and `unclear`. Every
verdict but the first is a compile error naming the member, so the contract
holds across the whole surface. What no probe can see is a member accepted and
got wrong, which is `conformance`'s question and why a member built for the
first time needs a fixture beside it. [../roadmap.md](../roadmap.md) carries
the counts.

## The table is the one surface

Every method, static, global and node module is one line in
`crates/ferrits/src/api/`, carrying its signature and how it lowers, and the
checker and the builder both read it, so the two cannot disagree about arity.
There are five lowerings. `Rt` calls a runtime helper, naming its arguments by
position. `Intrinsic` is an LLVM intrinsic over doubles. `Custom` names the
function under `crates/ferrits/src/build/lower/` that lowers a member whose
lowering is control flow, and `Args` is the same written against the member's
arguments rather than the call that wrote them, which is what lets one
function lower the call, the member held as a value and a module behind an
interface ([io.md](io.md)). And `Todo` is declared and not built, with
`Refused(reason)` beside it for a member declared and not going to be built,
whose sentence is what a program is told. `just abi` holds the table against the runtime's C
surface in-process: a helper a member names must exist and take the number of
arguments the member passes it. `AGENTS.md` is the how-to for adding a member,
a surface, a `ferrits:` module or a library under `lib/`.

## Divergences, named

Every one of these is a place where the observable result is not node's, kept
because the contract says an approximation nobody wrote down is the failure
mode, not the approximation. Each names its fixture where one exists; the
fixtures under `tests/divergent/` carry `irreconcilable`, meaning no flag moves
the answer.

**The language and its values.**

- Target and feature guards select source before semantic checking through
  `Ferrits.build` or `ferrits:build`. An inactive branch still has to parse, but
  its dependencies are not loaded and its expressions are not type-checked.
  Ordinary `tsc` checks both branches. [conditional-compilation.md](conditional-compilation.md)
  describes this extension; `crates/ferrits/tests/configuration.rs` holds
  exclusion, shadowing and short-circuit effects.

- Integers beyond 2^53 are exact rather than rounded, being held in `i64`.
  `--strict-f64` disables representation selection and reproduces the double
  answer. `tests/divergent/int_edge.ts`.
- A hole in an array is zero-filled rather than empty: `a[3] = 4` on a
  one-element array prints `[ 1, 0, 0, 4 ]` where node prints two empty items;
  `a.length = 4` truncates as node's does and extends with the same zeroes;
  and `structuredClone` copies the array it was given.
  `tests/divergent/array_holes.ts`.
- Writing through a fractional index stops the program: `a[1.5] = v` puts a
  property named "1.5" on the array in JavaScript and there are no string-keyed
  properties on an array here. Reading through one diverges from nothing.
  `tests/divergent/fractional_store.ts`.
- A string is UTF-8, so a surrogate pair cannot be cut in half: `.length` and
  indexing are UTF-16 code units, as node's are, but `slice` and `charAt`
  through the middle of a pair answer nothing where node hands the half back,
  a pattern without `u` that matches one unit of a pair matches the pair, and
  a `StringDecoder` fed half a pair answers U+FFFD.
  `tests/divergent/surrogates.ts`. An unpaired surrogate a program writes,
  reads out of JSON or builds with `fromCharCode` is kept, as WTF-8, and
  written back the way node writes it. `tests/conformance/json_surrogates.ts`.
  Two halves that meet, by concatenation, a join, `repeat`, padding or a
  replacement, are the one code point they spell, and where a string becomes
  bytes, in a file, a buffer, a hash or the console, a lone half is U+FFFD.
  `tests/conformance/surrogate_seams.ts`.
- A builtin function taken as a value is the arrow that calls it, one for each
  place it is written, so `const a = Math.floor, b = Math.floor` are two
  functions and `a === b` is `false` where node says `true`. Comparing the
  names themselves is refused by name. `Object.is` has a value of its own and
  is one function. `tests/divergent/builtin_function_identity.ts`.
- The check behind `x!` is where the assertion is written; node returns
  `undefined` from the read and throws off the next use.
  `tests/divergent/null_assertion_unused.ts`.
- A method a class's own body writes over on `this` is held in a slot of the
  instance that no walk over its fields lists: `Object.keys`, a spread and
  the printer leave out the property node lists once it is written. Every
  lookup of the name, a call, a read as a value and a call through an
  interface, finds it. `tests/conformance/instance_replaces_method.ts`.
- A class downcast, `base as Derived`, is checked where it is written, the
  test `instanceof` makes: a value of another class would be read at the
  wrong offsets. Calling a method the value lacks throws in node too, one step
  later; reading a field it lacks answers `undefined` there and throws here.
  `tests/conformance/class_downcast.ts` and
  `tests/divergent/class_downcast_wrong.ts`. An interface asserted to a
  class that has its members is the same test, made on the object behind
  it, and `(x as any).m()` is that assertion to the class that has `m`: a
  value of another class stops at the assertion, where node throws
  `x.m is not a function` at the call.
  `tests/conformance/any_member_call.ts` and
  `tests/divergent/interface_downcast_wrong.ts`.
- An assertion through a container is checked where it is written too.
  `xs as string[]` over a `(string | undefined)[]` asks each slot, and
  `p as Promise<T>` over a `Promise<T | undefined>` asks where the promise
  is awaited; a value that is not what was named stops, where node hands it
  on and throws off its first use or never. The array is the same array
  after it, so a write through either name reaches the other, except where
  its slots are held differently under the two types, a `(number |
  string)[]` read as a `string[]`, which is read into a new one.
  `tests/conformance/assert_through_containers.ts` and
  `tests/divergent/assertion_in_container.ts`. A record read out of a
  document, by the typed `JSON.parse` reader or from an `unknown`, is checked
  where each value is read instead. A property whose value is of a kind its
  type does not hold is kept, poisoned. It is listed in its place, answers
  `in`, is copied by a spread and is taken back by a store or a `delete`, as
  node's is. It stops where it is read at the type, or where every value is
  handed over at once (`Object.values`, a walk over the values,
  `JSON.stringify`, `console.log`), where node hands the document's value on.
  A value of the right kind with something wrong inside it is checked where
  its own container is. `tests/conformance/json_slot_poisoned.ts` and
  `tests/divergent/document_slot_wrong_type.ts`.
- A property with a setter and no getter, read: node answers `undefined`
  and `tsc` types the read as what the setter takes, which no value here is
  when the type has no `undefined` in it, so the read stops with a
  `TypeError`. `tests/divergent/setter_only_read.ts`.
- A property an assertion claimed and did not write reads as the zero of
  its type until it is written. `{} as Record<"a" | "b", number>` is filled a
  key at a time in every program that writes it, and the value lists the
  properties it was given in the order it was given them, as node's does.
  What differs is a read ahead of the write, `undefined` in node: a number
  has no value to spare for an absence its type does not admit, so the read
  answers `0`. `tests/divergent/claimed_property_read_early.ts`.
- A property deleted through a wider type, read through the type that
  requires it, is what it last held. A `{ count: number }` handed to a
  function taking `{ count?: number }` may have `count` deleted there, and
  the value then lists, prints and serialises without it, and reads
  `undefined` through the type that made it optional, as node's does. A read
  through the first type is `undefined` in node and the old number here, for
  the same reason as the entry above.
  `tests/divergent/deleted_through_view_read.ts`.
- A class read through an interface answers each member from its statics.
  A member its constructor's type declares and no static provides, which
  takes an assertion to write, reads `undefined` in node; here the read stops
  with a `TypeError` unless the member's type admits `undefined`.
  `tests/divergent/class_view_phantom_member.ts`.
- A call through a function value whose entry is a different shape is checked
  against the function behind it. The value is adapted into the entry the slot
  declares, and two things node does on its way into the body have no
  representation here. An argument whose tag disagrees with
  the parameter's type stops through `ts_unknown_cast`, node passing it and
  letting the body coerce. And an argument left off a parameter that has
  neither a default nor an `undefined` in its type stops through
  `ts_fn_missing_arg`, node passing `undefined`. Where the parameter has either
  it diverges from nothing. Both are the `x as T` rule one level out: reading a
  string as a double is a wrong load rather than a wrong answer.
  `tests/conformance/fn_adapter.ts` is the half that agrees. A class handed
  to a parameter declared as one under it is the same reading: `tsc` checks a
  method's parameter both ways round, so `{ handle: (d: Dog) => ... }` goes
  where `handle(a: Animal)` is declared, and the `Animal` that arrives is
  asked which class it is as `a as Dog` would ask.
  `tests/divergent/method_parameter_downcast.ts`.
- A method read off its object and called has no receiver, and a read or a
  write through `this` throws node's `TypeError` naming the property, where
  the read is. One thing differs: `JSON.stringify(this)` answers `undefined`
  in node from a method declared to answer a string, and throws here.
  `tests/conformance/method_called_off_its_object.ts` and
  `tests/divergent/method_off_object_whole_receiver.ts`.
- A function asserted to a signature it does not have is checked. One read
  out of an `unknown` is asked which signature went in, and one no
  conversion carries into the asserted type stops; one asserted where both
  signatures are known stops at the first argument that has no reading
  under the parameter it reaches. node calls the function with whatever was
  passed. `tests/divergent/function_assertion_unrelated.ts`.
- A call through an overload-set value reads its answer out of the widest of
  the set with the tag checked, so a value that is not the member the call
  matched stops. node has no set to match against and no tag to check: the
  value is whatever the body returned. `tests/conformance/overload_return.ts`.
- Symbol values have runtime identity and `typeof` answers `"symbol"`.
  Symbol-key metadata still uses reserved names; separate string and Symbol
  enumeration is incomplete. `tests/types/y_symbol.ts` covers values,
  not complete property-key behavior.
- A value enumerates in the order its properties were defined, which is
  node's order and no longer a divergence, and one limit is left of it. Where
  every value of a layout is made whole by a literal the order is the
  literal's, decided while compiling, with the declaration placing what no
  literal orders; two literals in orders that disagree are two orders, each
  value carrying which. Where the run decides it, because a property is
  written after the literal, put back after a `delete`, landed by a spread
  whose source may not have had it, or read out of a JSON document or a
  record, the layout keeps the order as a list of each value's own, a byte a
  property. A value holding properties its type does not declare keeps it as
  the record those are in. A layout of more than 255 properties that would
  need the list is refused by name.
  `tests/conformance/defined_property_order.ts`,
  `tests/conformance/declared_property_order.ts`,
  `tests/conformance/property_order_per_value.ts`,
  `tests/conformance/console_table_orders.ts`.
- A slot of one layout may hold a value of a wider one by the prefix rule.
  Printing, JSON, enumeration and a copy into a record go by the layout the
  value was made at. A spread, a rest or `Object.assign` copying one into a
  layout laid out while compiling, and `Object.values`, `Object.entries` or a
  record whose element type cannot hold the wider value's other properties,
  are refused by name where the program has such a value.
  `tests/conformance/widened_layout_walks.ts`,
  `tests/types/x_spread_widened.ts`, `tests/types/x_values_widened.ts`.
- `delete` removes nothing but an optional property's presence bit and its
  place in the order, every other property having a fixed offset, and is a
  compile error elsewhere.
- An iterator helper chain runs where it is written, as one loop over the
  snapshot the source hands over, rather than lazily where it is consumed; a
  chain stored and walked later has already run its callbacks. `flatMap` is a
  loop per element, so a `take` after it stops the walk where node stops the
  callbacks.
- A `WeakMap` and a `WeakSet` retain their keys. Nothing a program can ask
  differs, a weak table having no `size` and no iteration; what differs is what
  is kept. `WeakRef` and `FinalizationRegistry` are refused rather than
  approximated.
- An error has no JavaScript frames, so its `stack` is the header node writes
  before them and nothing after it, and an error prints as node prints one
  whose stack has no frames: `[TypeError: t]`, the class in front where it is
  not the error's name, and the fields its class adds, a `cause` and an
  aggregate's `errors` after it. `tests/divergent/error_frames.ts`. A `stack`
  the program writes is kept, read back and printed as node prints an error
  carrying it, frames included. Storing `undefined` in one, or deleting it, is
  refused by name, the header being what an error with nothing stored reads
  as. `tests/conformance/error_stack_written.ts`.
- A value in an `unknown`'s described box prints as the type it went in as,
  so `catch (e) { console.log(e) }` prints the class that was thrown; one of a
  type the printer has no walk for stops naming `e instanceof Error` as the
  fix. An array or a record of strings, numbers or booleans inside an
  `unknown` is read through the container, which says what its slots hold;
  a value stored through the wider name that the slots cannot hold throws a
  `TypeError` where node stores it
  (`tests/divergent/typed_array_store_through_unknown.ts`). An array or a
  record of objects that came from a typed value still throws one where node
  reads its elements.
  An assertion naming what it holds is not that read: `u as string[]` and
  `u as Config` build the copy an assertion already builds, and ask the
  container what each slot is on the way, so either kind answers.
- A class instance crossing a port or a `structuredClone` is copied into its
  class, where node's clone drops the prototype and `instanceof` answers false
  at the far end. `tests/divergent/clone_class.ts`.
- A record of one value type held under `Record<string, unknown>` takes
  through that name only what it holds. It is the same table under both names,
  so a store through the wider one is seen through the other, and a table of
  numbers has no slot a string fits: that store is a `TypeError` where node
  stores the string. `tests/divergent/record_wider_name_store.ts`.
- `x.constructor` is built for an object of a class nothing extends, where
  it is the class. A record's and an array's are `Object` and `Array` in
  node, which are not values here, and the class of an object whose type has
  subclasses is the object's own to say: each of those is a `TypeError` where
  it is read. `tests/divergent/constructor_of_record.ts`.
- A record holds no property under a symbol. A store by one is refused while
  compiling, so a read by one answers `undefined`, which is also what
  `globalThis[Symbol.for("...")]` answers for a name another runtime keeps
  its own state under: node's `fetch` leaves its dispatcher there and this
  one has none.
- `module.enableCompileCache` answers that the cache is off. A compiled
  program has no JavaScript to cache, and a program asks for the cache before
  it does anything else, so the call answers as node's does under
  `NODE_DISABLE_COMPILE_CACHE`: the `DISABLED` status, a message, no
  directory, and nothing written. Node without the variable answers `ENABLED`
  and the directory it made. `tests/divergent/compile_cache_off.ts`.
- A worker's file is compiled into the binary, so one handed to `new Worker`
  as a value is found among the files the program names with
  `new URL("./w.ts", import.meta.url)`. A file the program names only by a
  string it computes is not among them: the worker then fails as node's does
  for a file that is not there, `error` with `Cannot find module` and `exit`
  1, where node runs the file it found on disk. That error has no `code` and
  no `requireStack`. A `data:` URL is refused where the worker is made, as a
  URL that is not a file's is. `tests/divergent/worker_file_computed.ts`.
- `JSON.parse` read at a type, `JSON.parse(text) as Config`, builds the
  layout: a valid document that is not the type is a `TypeError` where node
  answers the mistyped value. A property the type does not declare is kept,
  with its value, where the document had it, and is there for every walk, a
  copy and a write back; `tests/conformance/document_keeps_undeclared.ts`.
  One layout keeps none: a type that is the same bytes as a record the
  runtime builds in C, which has no room for them.
- `Object.values` and `Object.entries` of such an object answer the type
  the layout's declared properties have, which is all there is to go by
  while compiling. A value the document held under a name the type does not
  declare is read as that type and stops with a `TypeError` where it is not
  one, where node answers it as it is. `Object.keys`, `for...in`, a spread,
  `JSON.stringify` and the printer have no such limit.
- A value typed `any` spread into an object whose layout is declared,
  `{ name, ...(meta as any) }`, is asked for each property the layout names,
  and so is a record or an `object` spread there. A property the layout
  names is read as its type and is a `TypeError` where it is not one, and
  what else the value holds goes with the copy as it does in node;
  `tests/conformance/record_into_declared_layout.ts`. A value that is
  neither a record, an object of a layout the program boxes nor one of the
  values that spread nothing stops.
- `doc as Manifest`, a layout asserted to one it does not go into, is the
  same object read through the asserted type, so a write through either name
  reaches the other. A member read at the asserted type that the object
  holds as something else stops with a `TypeError` there, where node hands
  the value on; read where an `unknown` is wanted it is whatever the object
  holds. A copy of the object at the asserted type, `{ ...m, dist }`, stops
  where a property that type requires is one the object has not got and
  nothing in the literal writes. `tests/conformance/layout_asserted_to_layout.ts`.
- `"k" in u` over a union or a sum of layouts asks which member the value
  is and whether that member declares `k`. A member read out of a document
  that holds `k` only past its type answers false, where node answers true:
  the test is what narrows `u`, and the member it leaves is read at its own
  offsets. Over one layout, or an `unknown`, the document's own keys answer.
- `querystring.stringify`, a postgres `sql(o)` fragment and
  `getPackedSettings` are written from the properties a layout declares, so
  one whose values may hold more is refused by name where it is handed to
  them. An object handed to an N-API function crosses with the properties
  its type declares and no others.
- `JSON.parse` throws the program's one `Error` with `name` set to
  `SyntaxError`, and a document nested deeper than ten thousand is refused as a
  `RangeError` where node reads a million: the reader is iterative and the
  release is not.
- An assertion message stops at the depth `console.log` stops at, 2, where
  node inspects at 1000, because the walk is emitted from the type and a type
  that mentions itself would unroll forever. A failing test reports no stack
  and no assertion properties, there being no JavaScript frames to walk, and
  under the TAP reporter a test's own output is not commented out.
- A failed `fetch` carries the socket layer's error as its `cause` where the
  connection could not be opened and a bare `bad port` where the Fetch
  Standard refuses the port; a failure after the connection opened has no
  `cause`, where node's undici names one of its own.
- An `unknown` read at an object type holding something else, a record or a
  class instance, is a copy, so a write through it does not reach the object
  that went in, where node's assertion changes nothing and the write lands.
  The copy of a record has every property the record had; the copy of a
  class instance or of an object of another layout has the ones the type
  names. An object of a declared layout asserted to a plain record,
  `m as Record<string, unknown>`, is a copy the same way, holding every
  property the object has; asserted to a record with members named beside
  it, it is the same object. An array of a sum, `(string | number)[]`, put
  in an `unknown` is a copy of `unknown`s the same way, its slots holding the
  sum's own tags (`tests/divergent/sum_array_widened_copy.ts`). `u as object`
  on a primitive stops, as every assertion to a type the value is not does.
- A promise rejects with whatever it is handed, and a reason is read as an
  `Error` where `tsc`'s `any` is read for a member: a `catch` handler that
  reads one off its parameter, `Promise.any`'s `errors` and an `allSettled`
  outcome's `reason`. A reason that is not an `Error` reaching one of those is
  the checked narrowing's `TypeError`, where node reads `undefined`; a handler
  that only prints or passes its reason on takes it as the value it is.
- A system error is an `ErrnoException` under the name `Error`, so
  `e.constructor === Error` is false for one, and a failed `listen` sets
  `errno` before `code` where node sets `code` first. Asserting a plain
  `Error` as `NodeJS.ErrnoException` throws, as every assertion to a class
  the value is not does, where node reads `undefined` off it.

**Ordering.**

- An `abort` listener that throws leaves `abort()` here, where the engines
  swallow it inside `dispatchEvent` and report it as an uncaught exception
  after the call returns. Listeners are called from `runtime/emitter.c` through
  a function pointer, and C cannot catch what one raises.
  `tests/divergent/abort_listener_throws.ts`.
- A worker that throws something other than an `Error`, with a listener on
  its `error` event, stops the program where node hands the listener the
  value as it is: a listener here takes an `Error`, which is what
  `@types/node` declares it takes.
- A module body runs directly and drains its ticks before its microtasks,
  where node evaluates an ES module inside a promise job and drains microtasks
  first. The scope is the top level of a file carrying `import` or `export`;
  inside any function, timer or later turn the two agree.
  `tests/conformance/next_tick.ts` pins the half that agrees.
- `throwIfAborted()` additionally says the signal governs the running task, so
  cancellation is observed at every later suspension point, which is opt-in.
  `tests/divergent/cancellation.ts`.
- Which of two message ports on one loop is drained first is FIFO across
  ports here and batched per port in node; the far end of a closed channel
  gets no turn of its own.

**Networking and streams.**

- TLS trust anchors are the platform's, where node bundles Mozilla's 69,632
  bytes in every binary. A certificate can verify here and not under node
  wherever the two lists differ; `ca` overrides both and then the engines agree
  by construction. `tests/conformance/tls.ts`.
- The resolver's server list is the one place node and bun disagree with each
  other, so there is no answer that matches both. `tests/divergent/dns_servers.ts`.
- A `Response` body that arrived compressed is delivered as one chunk, having
  to be inflated whole before any of it means anything.
- `Headers.entries()`, `keys()` and `values()` answer arrays where node answers
  iterators; the order, the folding and where `set-cookie` sits are node's.
- In the init of a `fetch` or a `Request`, `dispatcher` is undici's agent for
  the request, and requests here go out through one client. One that is
  `undefined` or `null` is no dispatcher under node either and is read past.
  One written where it cannot be absent is a compile error naming it. One
  that turns out to be set as the program runs stops it with a `TypeError`
  naming it, where node sends the request through the agent.
- Made from another, a `Request` carries the input's own `signal`, where node
  gives it one that follows the input's: `aborted` and `reason` agree and
  `===` does not. One whose body is a stream, or is still arriving, cannot be
  the input of another, and an init held in a value cannot bring a stream as
  its body: each is a `TypeError` where it is met, node taking both.
- Where an init is written out at the call it is read while compiling and its
  helpers cannot raise, so three checks the standard makes are made only for an init
  held in a value. They are a method that is no token or is `CONNECT`,
  `TRACE` or `TRACK`, a `GET` or a `HEAD` given a body, and a header whose
  name or value is no header. Such a header's value also keeps the white
  space round it. `new Request`
  keeps the URL it was given as written, where node parses and serialises it.
- `Readable.toWeb` and `Writable.toWeb` hand over the stream that was
  underneath rather than wrapping it, so calling one twice answers the same
  object.
- A source that is piped emits no `end` and no `close` of its own; the
  destination's `finish` and `close` are node's.
- A `readline` interface never drops a line, where node's `question` resumes
  the stream and a chunk carrying two lines loses the second.
- `getPackedSettings` writes node's bytes and does not print the warning node
  prints where `maxHeaderSize` overwrites `maxHeaderListSize`, a process
  warning channel this compiler does not have.
- `globSync` under `withFileTypes` leaves out an entry that went away while
  the tree was being walked, where node's array holds `null` in its place. A
  pattern whose regular expression will not compile is a `SyntaxError` carrying
  this engine's reason rather than V8's.
- `process.versions` carries `node` beside `ferrits`, because bun and deno do
  the same and the field is asked whether the node API surface is present.
  `process.version` is that node version too, as theirs is: it is what a
  package's `engines` range is tested against.
  Nothing else is invented; a key appears the day its library is linked.
- `process.report.getReport()` answers seventeen keys of the header, the ones
  that are facts about the machine and the process, in node's order, and none
  of the ten sections after it. A member it leaves out is a compile error
  naming it, read directly or named by the type the report is asserted to;
  the whole value still prints, enumerates and stringifies as the part it is.
  `glibcVersionCompiler` is the glibc this runtime was compiled against, as
  node's is the one node was. `tests/conformance/process_report.ts`.
- `process.getActiveResourcesInfo()` names timers and immediates, counted as
  node counts them, and not node's requests and handles: a file operation in
  flight, a socket, a server, a child process, and the standard streams, which
  node lists as `PipeWrap` or `TTYWrap` once one has been written to. Nothing
  here records those in the order they were made, which is the order node
  answers them in. `tests/conformance/active_resources.ts`.
- Web Audio is held to Chrome, node having none (`docs/design/audio.md`).
  Where Chrome and the standard disagree the program sees Chrome's answer: an
  `AudioBuffer`'s samples are shared with a node playing them, so an array
  from `getChannelData` stays attached after `start()` and a write to it is
  heard, where the standard acquires the content and detaches it; and an
  offline context's destination takes a new `channelCount`, where the
  standard throws `InvalidStateError`; a cycle with no `DelayNode` in it
  sounds, its back edge reading the quantum before, where the standard
  mutes it; and a `WaveShaperNode`'s `curve` is a fresh copy on every read.
  A resampled `decodeAudioData` is Chrome 155's: 152 and 153 resample with
  Blink's own resampler and differ in the last few dozen outputs, and 154
  differs where the source index lands on an exact integer.
- `navigator.userAgent` is `ferrits/<version>` where node's is `Node.js/26`,
  as bun and deno name themselves there. `language`, `languages`, `platform` and
  `hardwareConcurrency` are node's, derived the way node derives them.

**Intl and time.**

- An `Intl` options bag has to be written at the call, which is what makes it
  a compile-time skeleton; `new Intl.NumberFormat(tag, opts)` is a compile
  error naming the option it could not read.
- `resolvedOptions().hour` is the pattern's (`2-digit`) where node reports the
  request (`numeric`) for an hour written with no minute in `de-DE` and
  `fr-FR`.
- The IANA time zone database is the platform's, where node bundles its own
  through ICU; the two agree while the machine is up to date.

**WebAssembly.** A NaN an arithmetic operation synthesises may carry a sign
node's does not, the specification leaving it open and matching node meaning
no constant folding of float arithmetic.

**Under `--target wasm32-wasip1`**, where the machine the program describes is
the host's and a module has none of it ([wasm.md](wasm.md)):

- `os.platform()` is `wasi`, `os.arch()` is `wasm32`, and the release,
  hostname, home directory, load and memory figures are empty or zero.
- `chmod` and its siblings are accepted and change nothing, there being no
  mode to set; a `stat` answers a mode without permission bits.
- `util.getSystemErrorMap` walks wasi-libc's errno numbering, not Linux's, so
  the names are the same and the numbers are not.
- A symlink to an absolute path is refused by the sandbox with `EPERM`, and
  `statfs` with `ENOSYS`.
- Local time is UTC unless `TZ` names a zone and the host has handed
  `/usr/share/zoneinfo` in; the gate does both.
- `process.getuid()` and its three siblings answer zero, and the setters
  throw `ENOSYS`.
- `Atomics.wait` with a timeout sleeps it out and answers `timed-out`, there
  being no second thread to notify it; `wasm32-wasip1-threads` has one and
  answers what node answers.
- `ferrits:parallel`'s pool is one wide under `wasm32-wasip1-threads` unless
  `FERRITS_PAR_THREADS` says otherwise, WASI having no way to ask how many
  processors there are and wasi-libc answering one.

**Under `--target wasm32-browser`**, where `fetch` is the page's own and the
browser's rules are the page's ([wasm.md](wasm.md)):

- `redirect: "manual"` answers what a browser answers, an opaque redirect
  with status 0 and no headers, where node answers the 3xx itself. A page
  cannot see a redirect it did not follow.
- A cross-origin request is the browser's to allow, so a fetch that would
  have connected natively fails with `fetch failed`, the browser's reason
  going to the console; node names some of those reasons itself, a GET
  with a body among them. A browser also keeps `set-cookie` out of a
  response's headers. A relative URL, which every other target refuses,
  resolves against the page.
- `ferrits:dom` hands the same node over as a new handle each time, so
  `===` on two handles to one node is false; `isSameNode` is the answer.
  A program's exception thrown inside a listener the program itself
  dispatched synchronously is swallowed by the browser's `dispatchEvent`,
  as it is for any listener there.
- `WebSocket` is the page's own socket under the runtime's object
  (`runtime/ws_web.c`). `ping()` and `pong()` throw `InvalidStateError`
  by name, a browser answering pings itself and giving a page no control
  frame; `terminate()` is the browser's `close`, so the code reported is
  the page's rather than 1006; a close code outside 1000 and 3000 to 4999
  is the browser's `InvalidAccessError` where the native unit sends it; and
  a URL that is not `ws:` or `wss:` resolves against the page, as `fetch`'s
  does, where the native unit throws `SyntaxError`. What `ws`'s third
  argument says about certificates and deflate is read and left, both
  being the browser's.
- The time zone database, the file system and the sockets are the page's,
  which is the list above under preview 1 with the page's own reasons; a
  fixture that needs one carries `engine-lacks: browser`.

**Under `--target wasm32-wasip2` and `wasm32-wasip3`**, which have sockets and
two things the socket layer of the host has not:

- `dns.lookupService` rejects with `getnameinfo EAI_FAIL` for every address,
  `wasi:sockets` resolving a name to addresses and never an address to a
  name; node answers `localhost` for `127.0.0.1`.
- `socket.setBroadcast` on a datagram socket changes nothing, wasi-libc
  declaring no `SO_BROADCAST`, where node sets it.

## Invariants a contributor keeps

Each of these produced a wrong answer, a leak or a double free rather than an
error when it was broken, which is why it is written down.

**A wider layout in a narrower slot.** A layout is released at the size and
the field list its *static* type has, and shape-to-shape assignability is
width subtyping: a layout that begins with another is one of them. The two did
not hold together, and this was the open one:

```ts
interface A { a: string }
interface B extends A { z: string }
const b: B = { a: "AYE", z: "ZED" };
const list: A[] = [b];
```

`ferrits run --rc-check` answered `block was allocated as 24 bytes (object) and
is being freed as 16`, and the fields past the prefix were never dropped. A
class in the same position was always safe, because a polymorphic one carries
a vtable whose slot zero is its exact release; a shape has no such word, and
giving it one would have been eight bytes on every object. What it has instead
is the header it already carries: the `kind` word holds a layout number in
bits 8 to 27 for a member of a discriminated union, and now for every layout
on either side of a widening the relation licensed. `Analysis::widened` is
that record, written by the one prefix rule in `relation.rs` and closed over
layouts that are the same under another index, and `emit.rs` reads it twice:
`kind_word` writes the number at allocation, and a release through the
narrower layout reads it back and runs the release it names, exactly as a
union's does. Nothing outside a widened pair pays for either.
`tests/conformance/layout_widened_release.ts` is the program above with a
third layout and a field slot, under the `rc` group. The relation is still
the only place the rule is written; a second reader of the field lists that
does not record would reopen this.

The same slot is why nothing kept after a layout's fields is read at the
slot's own offsets. Which properties a value has, the order it has them in
and the record of what its type does not declare all sit past the fields, so
they are somewhere else in the wider layout, and a store of an optional
property through the narrower type wrote its presence bit into one of the
wider value's fields. `mark_present` in `emit.rs` now switches on the header
as the release does, `delete`, `in` and the record's reads go through
`each_widened` and `rest_of`, and
`tests/conformance/optional_write_through_wider.ts` is the program that
died. A new word after the fields needs the same treatment at every reader.

**The MIR and reference counting.** `Const::Null` is the `null` value and not a
null pointer; a helper taking an optional pointer wants `Const::Undef`. Build
with `Operand::Copy` and let `own::count` prove the moves, since a hand-written
`Move` leaves the source dropped as well. `RValue::ToBits` on a counted value
makes the conversion its last read, so the release lands before whatever the
bits were handed to takes its own reference; pass the pointer. Inside
`own::count`, `edge_drops` runs before `place_after`, because the
second interposes blocks and the first measures liveness over the graph as it
was. One frame object has one release of what it holds: the owner is the local
the `new` was assigned to and every other local in the copy chain is an alias
that counts nothing. A walk in `own::storage` whose last arm answers nothing
says every construct it forgot holds nothing, so a forgotten one carries
something out of the frame unseen, which is a
stack address in a global; the arm to write marks everything the subtree
names. A coroutine's `alloca` is a slot on whichever stack resumed it, so
nothing the escape pass proves about a body that suspends survives an `await`.

**Generic bodies.** Anything keyed by `NodeId` or `SymbolId` alone is one
answer for every instantiation; reads go through `ty_at`, `var_ty_of`, `var_r`
and the builder's `node_ty`. Every declaration in an overload set is a
`function` at the top level and only one has a body, so `build_functions` and
`spawners_of` have to agree about skipping the bodyless ones, and a generic
method's async instances need the spawner `build_method_instances` writes.

**Classes and the emitter.** A vtable is emitted for a class the program can
build and for no other, so `emit::module`, `descendants` and the roots of the
reachability walk must agree about which those are; a fourth reader added
without the others is a module that does not assemble. The walk keeps only what
the module names from outside a body, so a new thing the emitter writes by
name is a new root, and `emit.rs` reads `sig.ll_name` in exactly three places.
A synthesised class marks its base polymorphic itself. `convert` and
`emit.rs::coerce` fall through silently on a pair they do not know, so a new
type pair needs its arm.

**The runtime.** A helper borrows its arguments, so one that keeps a closure
takes a reference on it (`ts_set_timeout` is the one to copy), and one that
answers its receiver takes a reference before answering. `ts_obj_release` is
the count and nothing else; releasing a layout the compiler emitted means
releasing its fields, which is `tsi_error_ops->drop` for an `Error`.
`ts_promise_settled` answers whether and never which way; `tsi_promise_state`
answers which. A promise is given the counting pair for what it will settle
with when it is created. `ts_array_new` takes the element size first, not a
capacity. A typed array is not an array of slots, so a helper walking elements
takes a `RecvWidth`. A mode set on the inspection walk is cleared on the same
straight line, because a throw does not come back. `http.c` and `net.c` must
not name anything in `tls.c`, which is 1.2 MB of SSL layer, and the tables of
function pointers in `net.h` are what keep them apart. A digest BoringSSL lacks
is not approximated. `SSL_set1_host` on an address literal matches nothing;
`X509_VERIFY_PARAM_set1_ip_asc` is the call. A header name comparison folds
both sides.

**The build.** The compiler carries its runtime and `lib/` inside it, packed by
`crates/ferrits/build.rs`, so a change to a `.c` or a `.ts` under either needs
`cargo build`, and a stale packed runtime is what a mysterious hang usually is.
A new unit is a line in `RUNTIME_UNITS` in `crates/ferrits/src/runtime/units.rs`.
A generated entry in a directory named for the process is a new path every
run, so a build keyed on that graph never hits. Measure at `--release` on a
quiet machine, with `perf stat -e cycles,instructions` rather than a stopwatch
where three worktrees share the box, and bisect one flag at a time: two escape
changes tried together were once blamed for a bug in `rc.rs`, and a wrong
attribution is a refusal nobody will retry. Ask what node answers, not what its
documentation says, before deciding a shape cannot be built; `getPeerCertificate`
and `getUnpackedSettings` each took one `node -e` to settle and neither was
guessable.

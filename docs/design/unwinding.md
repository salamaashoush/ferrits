# Exceptions and unwinding

A `throw` has to carry a value out through every frame between it and the
`catch`, and each of those frames may be holding a counted value whose release
sits after the call that never returns. Unwinding here is table driven, the
way clang, gcc, rustc and swiftc all do it: `invoke` and landing pads, DWARF
call frame information, and a personality routine the unwinder asks about each
frame on the way out. Nothing is written before a call and there is no handler
stack, so a `try` that never throws costs nothing. The one decision the rest
of this area rests on is that JavaScript's `catch` takes everything. There is
no type to match, so the personality is 216 lines of this project's own
(`runtime/personality.c`) rather than C++'s, a handler in the same frame as
its `throw` is reached by a branch rather than by the unwinder, and a rejected
promise is reported through a flag rather than raised across a C frame.

## The shape of a throw

The MIR is where the shape is decided and `crates/ferrits/src/emit.rs` writes
it out. `Term::Call { unwind }` is an `invoke`, `Term::Throw { unwind }` is a
call to `ts_throw` that either leaves the frame or unwinds into its own pad,
`Term::Await { unwind }` is a call that may raise because awaiting a rejected
promise throws, and `Term::Resume` is a `resume`. Every block a terminator
names as its unwind edge is a landing pad and opens with
`landingpad { ptr, i32 }`: `cleanup` where the frame only releases what it
held and lets the exception carry on, `catch ptr null` where a `catch` takes
it. The pair the pad is handed is stored into one `alloca` in the entry block,
`%eh.slot`, so a `resume` in another block can hand it back without threading
an SSA value through the graph. `Block::catches` marks a handler, and
`mir::pad_catches` follows the chain of release blocks the counting pass
interposed to answer whether a given pad stops the exception or only cleans
up.

The raise is `ts_throw` in `runtime/except.c`. It allocates an
`_Unwind_Exception` whose class word is `FERRITS\0\0`, which is not C++'s and
so is foreign to any C++ personality, and calls `_Unwind_RaiseException`. The
header comes from `aligned_alloc(16, ...)` rather than from the bump
allocator: the Itanium ABI requires it double-word aligned, the bump
allocator hands out eight-aligned payloads, and a throw is rare enough that a
`malloc` a time costs nothing where a rule every other allocation would have
to keep for the sake of this one would not. If `_Unwind_RaiseException`
returns, phase one found no catch-all anywhere on the stack. That no longer
happens on a thread running the program's own code, because every such thread
holds one; the path is kept for a thread that does not, and it prints what was
thrown and exits 1.

**An uncaught throw has a handler to reach.** Node unwinds the stack before it
reports, so a `finally` on the way out prints first. Reporting from the
throwing frame, having found no handler, skipped every pad between, so that
`finally` never ran and neither did a release. The program's entry now holds
one catch-all on a native target wherever anything can unwind into it, as it
always did under WebAssembly, `main` being a wrapper around the body the MIR
built, and each turn of the loop runs
under `tsi_guard`, a function the emitter writes with a landing pad because C
cannot, which the runtime reaches through `tsi_guarded` and calls straight
through where a program has not defined it. What either catches goes to
`tsi_uncaught`, which is a rule per thread: the main thread's prints it and
exits 1, a worker's hands it to its parent's `error` event and stops
(`tests/exit_status/uncaught_finally.ts`, `tests/modules/workererror`). A C
frame between the loop and a callback lets go of what it took through
`tsi_protect`, which runs a body and then a cleanup whether the body returned
or a throw passed through it, so the emitter's snapshot of a listener list, an
immediate's async context and a timer's re-arming happen either way. It is
emitted, like `tsi_guard`, rather than written as a C `cleanup` attribute,
because clang gives C `__gcc_personality_v0` and under WebAssembly's exceptions
a pad of that personality ran its cleanup twice and swallowed the throw: a
timer that threw printed nothing and the program went on to its next timer.
The emitted pad is the program's own personality on both targets.

What is printed is `name: message` for an `Error`, and the value for anything
else, a thrown string being its text. Which values are an `Error` is the
emitter's to say, by the counting operations a class deriving from it was
thrown with and by the id an `unknown` boxes one under, since a rethrow out of
`catch (e)` throws the `unknown`. Reading a thrown string at an `Error`'s
offsets had been a read past its end.

The thrown value never lives in the header. It travels in two thread-locals,
`tsi_exc` and `tsi_exc_ops`, the value and the element operations that count
it, set before the search begins and read back by whichever handler wins. An
exception carries no tag. An `unknown` is a word the compiler lays out and the
runtime only borrows one, so `ts_exc_unknown_of` builds the tagged value at the
`catch` from the operations, which know which of the six shapes the value is. Building it there rather than at the `throw` means a throw nobody catches
pays nothing and the runtime's own raises need no boxing at every site. The
operations travel at all because a rejected promise hands the same value to
every `await` of it and each one takes ownership. `catch (e)` gives the
reference `ts_throw` handed over to a local, and the release pass drops it when
the local dies. `catch { }` binds nothing, so `ts_discard_exc` drops it
instead. Without that, every caught exception leaked the value it carried, 128
bytes a throw, and invisible to `--rc-check` because no count went wrong, only
one that never came back down.

The two thread-locals are per thread because `ferrits:parallel` makes two
threads raising at once ordinary rather than exotic: a body that throws throws
on every slice that reaches the same element, and two plain globals would have
left one thread reading the other's value.

A catch pad's first act is `ts_exc_release`, which calls
`_Unwind_DeleteException` directly. libc++abi's own bookkeeping is
deliberately not involved: `__cxa_begin_catch` held across a handler body
calls `std::terminate` as soon as that body raises again, and
`catch (e) { throw e }` does exactly that. `runtime/probes/nested_foreign_catch.sh`
is the measurement, and its `paired` variant still exits 134 with
`terminate called without an active exception` on Linux, the same finding the
macOS port made first.

The runtime is compiled `-fexceptions`. C has no exceptions, so clang would
otherwise mark every function in it `nounwind`, and under LTO that is fatal
rather than untidy: `ts_throw` inlines into its caller, the caller inherits
the claim, and LLVM deletes the unwind edge of every `invoke` reaching it,
which deletes the cleanup pads and the releases in them. The flag says what is
true, that an exception passes through the runtime.

There is one `Error` class. A program that uses `Error` without declaring one
gets a synthesised class whose constructor `emit.rs` writes out directly, and
the compiler tells the runtime where `message` and `name` sit through
`ts_set_error_layout` once at startup, because subclassing `Error` makes it
polymorphic and moves the message one slot along past the vtable pointer.
Node's other error classes are this class with `name` set: `JSON.parse`
throws one named `SyntaxError`, `fetch` rejects with one named `TypeError`,
a wasm trap is one named `RuntimeError`, and a disposal that throws over an
exception already in flight is one named `SuppressedError`. `e.name`,
`e.message` and what an uncaught one prints are node's, and
`e instanceof SyntaxError` is a compile error naming the class, which is the
contract rather than a gap.

## Which frames get a pad

Only a frame that owns a counted value across a call that can throw needs a
landing pad, and that is decidable only after the counting pass has run. So
the builder records an unwind edge on every call: inside a `try` it is the
handler, and outside one it is the body's fallback pad, made on first use and
ending in a `Resume`. `crates/ferrits/src/build/plumb.rs::unwind_target` is
where that is answered, and recording the edge costs nothing when the answer
turns out to be nothing. Recording it outside a `try` at all is what stopped
the leak: a throw past a frame holding a string and an array across the call
used to strand both, 192 bytes a throw without bound, and
`tests/leaks/throw_across_frames.ts` is the shape.

`rc::insert` then places drops. `insert_edge_drops` runs before
`place_after_call`, and the order is load-bearing. The second interposes
blocks and the first measures liveness over the graph as it was. The other way
round hides every edge whose target was just created, so a value live across a
throwing call is released only on the way back. Where an edge has
something to drop, the pass interposes a block of its own and that block
becomes the edge's target; an edge still pointing straight at the fallback pad
released nothing. `own::unwind::finish_unwind_edges` (`crates/ferrits/src/own/unwind.rs`) reads
that back. It deletes every bare edge into a fallback pad that is neither a
handler nor holds a drop, and fuses a call with no edge left back into its
block so it stops being a terminator. It empties every block nothing reaches
any more, so a stranded `Resume` does not ask for a landing pad value the
function no longer has. And it gives a pad its own way in wherever an ordinary
branch also reaches it, because LLVM requires that a `landingpad` block be
entered only by unwinding. Nested `finally` bodies can already share a handler
this way before counting, so the driver also splits those entrances before
the first structural verification. Neither normalization prunes cleanup edges
before their releases have been computed. `crates/ferrits/src/verify.rs` checks
the invariant before and after counting. The result is that a function with nothing to lose emits exactly the IR
it emitted before unwinding existed, keeps `nounwind`, and keeps the
optimisation that comes with it. Pads are numbered in `BTreeSet` order because
a `HashSet` walks in an order that varies per process, and two pads in one
body numbered either way round made the same source compile to two
different-looking modules.

Twenty thousand throws past a frame holding a string and an array end with 240
bytes live under `--stats`, where the `longjmp` this replaced ended with
3.8 MB. `just leaks` is the gate: every program under `tests/leaks/` is built
with `--stats` and run at 500 and 1,000 turns, and the two `live=` figures have
to agree. `throw_across_frames.ts`, `caught_and_discarded.ts`,
`await_that_throws.ts`, `using_disposal.ts` and `wasm_exceptions.ts` are the
ones about exceptions, and each was written after a leak it now pins. `just rc`
compiles every program a second time with `--rc-check`, which traps on a count
that goes wrong, and `just sanitize` runs the examples under the address and
UB sanitisers; a mistake in this area is a use-after-free rather than a wrong
number, which is why those two are the gates and `cargo build` is not.

`using` sits directly on top of this. A disposal is one more thing that has to
happen on the landing pad in a fixed order relative to the releases, on the
throwing path as well as the normal one, and `ts_suppress` in `except.c` is
what a disposal that throws while an exception is already in flight makes of
the two. `tests/conformance/using_disposal.ts` holds it against node.

## The `nounwind` fixpoint

`nounwind` on a function an exception passes through is a miscompile rather
than a missed optimisation: LLVM deletes the unwind edge of any `invoke` whose
callee cannot unwind, and deleting it takes the cleanup pad and its releases
with it. So the claim has to be accurate, and accuracy is a fixpoint over the
call graph, `mir::unwinding_bodies`: a body unwinds if it throws, ends a block
in a `Resume`, awaits, calls a runtime helper that unwinds, or calls anything
that does. A runtime helper unwinds unless its row in `crates/ferrits/src/rt/`
carries `NOUNWIND` or `NORETURN`. A call through a closure or through a
witness is assumed to unwind, because the callee is not known and being wrong
in that direction only costs optimisation. A call through a vtable is not that
case: `Infer::method_impls` answers every implementation a slot can reach, so
they join the fixpoint like direct calls and a hierarchy whose methods do not
throw keeps `nounwind`. That matters more than it sounds, because an `invoke`
cannot be speculated into direct calls, and assuming the worst there cost the
whole of the emitter's devirtualisation. A C function reached through
`node:ffi` does not unwind: it has no personality routine and nothing on the
other side of it throws anything this program could catch.

Two kinds of function are outside the MIR and still throw, and they enter the
fixpoint as seeds so that it carries them up the call graph like anything else.
A WebAssembly export's wrapper traps, and a Node-API addon's wrapper throws;
without the seed the caller of either keeps `nounwind` and LLVM deletes the
landing pad of the `try` around it along with the releases on it. A module
instantiation or an addon's registration runs before the program's first
statement and can throw there, so the entry body inherits the seed.

The attribute sets say the rest. `#0 = { nounwind mustprogress }` is every
function nothing can leave. `#1 = { mustprogress uwtable }` is a function an
exception can leave, whether or not it has a pad of its own. `uwtable` is not
optional: without it LLVM emits no unwind information for the function at all,
and a table-driven unwinder walking a frame it has no table for finds nothing
and reports the throw as uncaught. A function with a pad adds
`personality ptr @tsi_personality`. Across every example at the time the
personality was replaced, the claim was already accurate enough that it cost
nothing to make honest:

```
functions   1,550
nounwind    1,221    78.8%
unwinds       329    21.2%
with pads     245    15.8%
```

`benchmarks/run.sh` at `RUNS=7` is where the cost of the lost `nounwind`
would show, and its rows did not move.

## The personality is the project's own

The unwinder asks a personality routine about each frame on the way out, and
the routine reads that frame's language-specific data area (the LSDA, in
`.gcc_except_table`) to answer. C++'s `__gxx_personality_v0` carries a type
match: a `catch (Foo &)` compares the thrown type against a table, walks base
classes, adjusts the pointer for a virtual base and answers an exception
specification. JavaScript's `catch` takes everything, so `emit.rs` writes
`catch ptr null`, there is no type to match, no type table to read and no
pointer to adjust, and what is left is decoding the call-site table. That is
the whole of `runtime/personality.c`: 216 lines including the comments, with
the DWARF exception-header encodings read through `memcpy` because the table
is a byte stream and nothing in it is aligned.

Two things make it smaller still, and both would be easy to undo by accident.
**The selector is never read.** `landing_pad` extracts field zero of the
`{ ptr, i32 }` and stores the pair, and `resume` hands the pair back; nothing
anywhere looks at the `i32`. So the filter value only has to say *whether*
this frame handles, never which clause did, and phase two sets it to 1 or 0
rather than recovering a filter index. Anything that started reading the
selector would break, and `emit.rs` is where that would change. **The
exception class is not read.** C++'s personality checks it to decide whether a
type can be matched at all; nothing is matched here, so an exception raised by
a foreign library unwinds through these frames and is taken by a `catch`
exactly as one of ours is.

Phase one answers `_URC_HANDLER_FOUND` for a call site whose action is a
`catch` clause and `_URC_CONTINUE_UNWIND` for a bare cleanup, a frame with no
table, or a call site with no pad. Phase two installs the context for both
kinds of pad the same way, the exception object in the first return-data
register and the selector in the second, and the pad itself knows whether it
resumes or handles. A forced unwind, from `pthread_cancel` or a
`longjmp_unwind`, runs cleanups and skips every catch pad, because entering one
would swallow a cancellation that is not ours to answer; nothing here starts
one, which makes that a guard rather than a path. The call-site table is
sorted by start address, so the first range past the faulting address ends the
walk. `_Unwind_GetIPInfo` rather than `_Unwind_GetIP`: a return address points
at the instruction after the call, which for a call in the last range of a
region lands one past the end of the table, so the address is stepped back by
one except where the unwinder says it is the faulting instruction itself.

`runtime/probes/foreign_unwind.sh` is the probe that settled the part that
made either personality safe: a foreign exception class runs C++ cleanup pads
and is taken by a C++ catch-all, so a catch-all needs no LSDA type match. It
should be re-run on any platform before that is trusted there. The C++
personality was then the shipped one for a time, and this project's own
replaced it for size rather than necessity.

`runtime/probes/nested_foreign_catch.sh` decides the catch pad's shape. It
builds four variants of the same three-frame program in LLVM IR, one frame
with a cleanup and two with catch-alls where the inner handler raises again,
and runs each. It hardcoded `-lc++abi`, which is where `__gxx_personality_v0`
lives on macOS and which nobody installs on Linux, so the probe that decided
the catch pad had not run since the Linux port and exited 1 every time. It
picks the library by platform now, and carries a fourth variant, `ours`, which
is the same pad under `tsi_personality`, compiled from `runtime/personality.c`
so a change there is measured here. All four run:

```
paired     exit 134   terminate called without an active exception   NOT OK
adjacent   exit 0     cleanup ran, caught 1, caught 2, 0 headers live
own        exit 0     the same
ours       exit 0     the same, under this project's personality
```

`paired` is `__cxa_begin_catch` held across the handler body, as C++ does it.
`own` frees the header in the runtime with no C++ ABI bookkeeping and is what
`emit.rs` writes.

## What libstdc++ was there for, read out of a binary

Everything in this section and the next was measured on Linux x86-64 with
clang 22.1.8 and gcc-libs 16.2.1, 32 cores, load average between 1.8 and 2.3.
Every size is the byte count of the file the compiler wrote, and every time is
a median.

Going in, the guess was that the C++ standard library is the exception
unwinder. Read with `nm` and `ldd`, that is wrong twice over. **The unwinder
is not C++.** `_Unwind_RaiseException` and its siblings are undefined in every
binary this compiler writes and resolve to `libgcc_s.so.1`, which clang links
against anyway:

```
$ nm -u hello | grep _Unwind | wc -l
11
$ ldd hello
    linux-vdso.so.1  libm.so.6  libgcc_s.so.1  libc.so.6
```

There was no `libstdc++.so` in that list either: an earlier change had linked
it statically, having measured the dynamic load at 285 microseconds of
relocation before `main`, which for a command-line program whose whole run is
under a millisecond was most of the run.

**libstdc++ was there for one function.** `__gxx_personality_v0` was the only
symbol the emitted IR named. The other forty `__cxa_*` symbols in a hello world
were archive members dragged in behind the personality, `eh_personality.o`
reaching `terminate`, `__cxa_throw` and `eh_alloc.o`, not calls anything made.
**And `dtoa.cpp` was asking for it too, which is what made it universal.** The
linker says so when asked:

```
$ clang ... -Wl,-y,__gxx_personality_v0
dtoa.cpp.o (symbol from plugin): reference to __gxx_personality_v0
libstdc++.a(eh_personality.o): definition of __gxx_personality_v0
libstdc++.a(eh_personality.o): reference to _ZSt9terminatev
libstdc++.a(eh_throw.o): definition of __cxa_throw
libstdc++.a(eh_alloc.o): reference to __gxx_personality_v0
```

`runtime/dtoa.cpp` is thirty lines over Dragonbox and neither allocates nor
throws, but compiled as C++ under `-flto` it names a personality anyway, and
`text.c` calls it for every number a program prints. So even a program with no
`try` in it reached libstdc++, through the one file that turns a double into
digits.

The fix was therefore two lines of build configuration rather than one: the
landing pads name `tsi_personality`, and the C++ units that cannot throw are
compiled `-fno-exceptions`. `crates/ferrits/src/runtime/units.rs` keeps the
list: of the five C++ units (`ada`, fdlibm's `ieee754.cc`, `dtoa.cpp`,
`math.cpp` and `cxxshim.cc`), `CXX_THROWS` names `ada` alone, because it
builds `std::string` and a failed allocation there throws. Dragonbox and
fdlibm are arithmetic over doubles that allocate nothing, so the flag says
what is already true of them.

The baseline, before anything changed:

```
console.log("Hello, World!")        42,616 bytes
examples/hello.ts                   63,704
examples/exceptions.ts              63,968
examples/bench.ts                   46,984
tests/conformance/url.ts         1,049,456
```

Startup, 500 interleaved runs per binary, median, against the fork and exec
floor measured in the same interleave:

```
/usr/bin/true          135.0 us
hello world            192.8 us      57.8 us above the floor
```

Throw and catch, median of 7 runs, 200,000 throws crossing four frames that
each hold a counted value:

```
throw      67 ms     335 ns a throw
rethrow   198 ms     990 ns a `catch (e) { throw e }` chain, two deep
```

### What it cost, and what it saved

Every example the repository had at the time, compiled twice and run against
node: 147 programs, byte-identical output and exit status both ways.

```
n=147
saved in total   2,959,864 bytes   18.1%
mean saved          20,135 bytes
most saved          24,736 bytes   examples/bench.ts
least saved         11,664 bytes   tests/leaks/node_buffer.ts
```

```
                                       before      after
hello world                            42,616     17,824
examples/exceptions.ts                 63,968     43,968
C++ symbols in a hello world               41          0
startup above the floor               57.8 us    36.2 us
throw, 200,000 across four frames       67 ms      63 ms
rethrow, two deep                      198 ms     173 ms
```

Being faster was not the point, and it is worth one sentence: the C++
personality checks the exception class and prepares to match a type on every
frame it is asked about, and this one does not.

### The options that lost

**Keeping the C++ standard library and linking it statically.** This was the
state of the world and it is not nothing: static linking removed the 285
microseconds of dynamic load. Left over were 24,792 bytes and 21.6
microseconds in every binary, for one function, which is what the change
above collected.

**LLVM's own libunwind.** It provides `_Unwind_*`, which `libgcc_s` already
provides, which is already linked, and which is not C++. Swapping one unwinder
for another buys nothing and costs a vendored dependency and a second platform
matrix; there is no measurement to take because the thing it would replace is
not the thing that costs anything. `libc++` and `libc++abi` are also not
installed on a stock Linux machine, which is the reason the driver reaches for
libstdc++ there.

**A return-based error path, so nothing unwinds.** The only option that would
also remove `libgcc_s`, and the one with a real argument behind it, so it got
real numbers. Its upside is smaller than it looks. What unwinding costs in a
binary is the tables, and in `examples/exceptions.ts` those were 1,304 bytes
of `.eh_frame`, 212 of `.eh_frame_hdr` and 56 bytes of `.gcc_except_table`
out of 43,968; a plain C program that cannot unwind at all still carries 100
bytes of `.eh_frame`. The whole apparatus of landing pads costs 56 bytes in a
throw-heavy program. And on the path that does not throw, which is the path a
program spends all its time on, a checked return costs nothing measurable:
four frames each testing a discriminant against four that cannot fail, 200
million iterations, seven runs, 2.92 ns a call chain against 2.91. So it does
not lose on speed. It loses on what it puts on the runtime: at the time, 100
throw sites across 22 of the 36 runtime files, and 869 `ts_` helpers whose
signatures would each grow a status, every one checked by `just abi` and named
by an `Rt` lowering in `crates/ferrits/src/api/`. Rewriting the entire runtime
ABI to recover 56 bytes of table and one shared library that costs nothing to
load, because everything else already loads it, was rejected: the cost is the
whole surface and the benefit is a rounding error. A hybrid, return-based for
the common failures and unwinding for the rest, loses harder: it keeps both
mechanisms, so it keeps the personality, so it saves none of the 24,792 bytes,
and unwinding already costs nothing when nothing throws, so making it rarer
buys nothing either.

### What changes for a foreign frame

The case that decides any personality is an exception crossing a frame
belonging to code this compiler did not write. Nothing breaks, and the reason
is the contract rather than luck: a catch-all never matches a type, so a
foreign exception is taken exactly as one of ours is. What does change is
narrower and worth naming. A C++ exception thrown by `ada` and caught by a
`try` in TypeScript is caught, and its destructor chain is not run, because
this personality enters a catch pad without `__cxa_begin_catch`. That was
already true under the C++ personality for the same reason, and it is what
`nested_foreign_catch.sh` chose deliberately. Nothing in `ada`'s C surface lets
an exception escape into a caller's frame, so no such program exists. A
forced unwind runs cleanups and is not caught, where `__gxx_personality_v0`
would do the same.

`ada` is the whole of the C++ that remains, and it is a different size of
problem: `tests/conformance/url.ts` was 1,049,456 bytes against the hello
world's 42,616. With the personality replaced a program that mentions a URL
still pays it, and linking that program with the project's personality saved
2,488 bytes, which is 0.24%: once `ada` is in, the personality was free. On
Linux `-lstdc++` is on the link line statically, on macOS and under a zig
cross target it is `-lc++`, and the linker's dead stripping means a program
that never reaches a member of it links none of it, which is how a hello world
and `examples/exceptions.ts` both come out with no C++ symbol in them. Whether
a 723 KB C++ URL parser is the right way to answer `new URL(...)` is a
separate question with a separate argument: it was chosen for matching node by
construction rather than for speed, having lost to bun's parser at 271
nanoseconds against 205, and nothing in this area bears on it.

### On what it has run

The personality has run and been measured on Linux x86-64 only. Three things want a run on arm64 before it is
believed there: `__builtin_eh_return_data_regno(0)` and `(1)` answer `x0` and
`x1` rather than `rax` and `rdx`, `_Unwind_SetIP` meets pointer
authentication, and the Darwin half of `nested_foreign_catch.sh`'s library
selection, `-lc++abi`, is the half that has not run since it was written. The
LSDA format itself is the same on both.

## A throw caught in the same frame does not unwind

A raise was 290 ns, and `perf` put 40% of it in `_Unwind_RaiseException` and
`_Unwind_Find_FDE`, which is a search for a handler this compiler had already
found: `Term::Throw` carries the pad it would unwind into, so the MIR knows.
What the handler reads is `tsi_exc` and `tsi_exc_ops`, which the raise sets
before it starts looking, so a throw whose handler is in the same frame is two
stores and a jump. `mir::fast_throw_pads` is the set of pads reached that way,
and `emit.rs` writes a `store` to each thread-local and a `br` instead of the
`invoke`.

Only a pad that stops the exception qualifies, which is what `pad_catches`
already answers. A `finally` with nothing catching under it ends in a `resume`,
and a `resume` needs the `_Unwind_Exception` the raise allocated, which a
branch never made. The answer there stays the raise. The pad is
written in two halves for it, because a `landingpad` may be entered only from
an unwind edge. First the pad itself, which takes the unwinder's exception
object apart and frees the header. Then a `.body` label after it that both ways
in reach, so the releases between the throw and the handler are the same block
either way rather than a copy that could drift.

One more thing was needed for the fold to happen. While `tsi_exc` and
`tsi_exc_ops` were plain globals, LLVM forwarded the two stores into the
handler's read and folded the switch in `ts_exc_unknown_of` away; it will not
forward a store through a thread-local, and they had to become thread-locals
the moment two threads could raise at once. So at a direct throw the emitter
writes the handler out inline once, with the value and its operations in hand
(`exc_known`), following `mir::fast_chain` up to and including the first block
that does anything, and passes the pair to `ts_exc_unknown_of` as constant
arguments so the switch folds again. Everything after that block is shared,
both ways in branching to the same place, which bounds the copy to one block
per throw site however long the `catch` body is; a `throw` inside the handler
takes the shared edge, so nothing nests.

A hundred thousand throws caught went from 28 ms to under one, and two million
caught and read in the handler are 6 ms: 3 ns a throw against bun's 171 and
node's 1,677, on the row where bun had led. `benchmarks/micro/throws.ts` is the
program and `benchmarks/micro/run.sh` the measurement.

## An awaited rejection is the same question one rung down

`await` of a rejected promise raised because `ts_await_value` is a C frame the
exception had to cross, and `perf` put the same 40% of the call in
`_Unwind_RaiseException` and `_Unwind_Find_FDE`, searching for a handler the
compiler had already found because `Term::Await` carries the pad too. The
answer is a twin that reports rather than raises. `ts_await_value_or` leaves
the failure in the same two thread-locals and writes a flag through its last
argument; the caller tests the flag and branches to the pad's `.body` half.
The raising `ts_await_value` is written as a call to the checked one followed
by `ts_throw`, one body under both halves, so the two cannot come to disagree
about what an `await` of a rejection settles with.

`rt::CHECKED` in `crates/ferrits/src/rt/mod.rs` is the row that pairs them,
and a row there is a promise about the helper: its only failure is a raise it
performs as its last act, and it leaves the frame in the same state either
way. `mir::fast_throw_pads` asks the same question of a `Term::Call` to a
helper with a twin that it asks of a throw, and `Emitter::checked_call` writes
the flag's slot as an `alloca` in the entry block so a loop pays no allocation
for it. A second helper of that shape is a row rather than a case in the
emitter.

A hundred thousand rejections caught went from 35 ms to under one, and three
hundred thousand caught and read in the handler are 3 ms against bun's 67 and
node's 447, which was the last row bun led. `benchmarks/micro/awaitthrow.ts`
is the program.

## How a coroutine frame is unwound

The unwinder could not finish until coroutines stopped owning stacks. A task
used to be stackful: `makecontext` gave each one 128 KB and a hand-written
`ts_switch` swapped into it, which is why every `await` saved and restored a
`setjmp` handler chain per task. A DWARF unwinder walks the machine stack
through call frame information, and a `makecontext` stack does not chain back
to the scheduler, so an exception raised inside a task had nowhere to go. It
was also the second leak: a stackful coroutine cost a stack, two context
switches per `await` and a `malloc` for the task, three allocations and 120
bytes an await, all of it leaked because nothing counted the frame,
`benchmarks/micro/await.ts` ending with about 120 MB live under `--stats`. On
one million awaits of a resolved promise that was 140 ms against bun's 20 and
node's 35, and 29 ms against 5 and 10 to start a task and await it.

An async function is a state machine now, which is what
[concurrency](concurrency.md) describes: `crates/ferrits/src/coro.rs` splits
the body at every `await`, the locals live across one are spilled into a heap
frame, and resuming is an ordinary call into a function that switches on an
integer. What this area needs from it is that the frame is a counted object
with typed slots (`FrameSlot` carries the type and not only the width), so a
dropped task releases the values it was holding across the `await` that parked
it, and `tests/leaks/await_that_throws.ts` pins what a coroutine still holds
when an `await` throws. The spill is an ordinary field store, so the counting
pass sees it as one; that is why `coro::split` runs before `rc::insert`.
`ts_switch`, the stack pool, `TS_STACK_SIZE` and the per-task handler chain
all went, and the handler chain is not coming back: the tables carry it, and
there is no separate stack to carry it for.

Once a task is a chain of ordinary calls, an exception raised in one walks out
through ordinary frames and the cleanup pads release what those frames held.
What is left is the boundary. The scheduler is not on the stack and has no way
to receive an exception: `enter` calls the body from the event loop, which has
no handler. So every coroutine is two functions. `coro::guard` renames the body
`<name>.inner` and writes a guard under the name the scheduler was handed,
which calls the body under one catch-all that calls `ts_task_reject_current`:
that settles the task's promise with what `tsi_exc` holds and returns. The
value is read from the thread-local rather than passed, so nothing counted
appears in the pad; the reference the `throw` handed over travels on into the
promise, and whoever awaits it takes ownership in turn.

The body itself is then an ordinary one. Its fallback pad is a `Resume`, a
`try`/`finally` with no `catch` re-raises into the guard's frame as it would
into a caller's, phase one finds the guard's handler through it, and
`rc::prune_unwind_edges` drops every unwind edge that releases nothing, as it
does in any body. That last is what the split is for. A body that was its own
catch-all made every call in it an `invoke`, and a value live across an
`invoke` is one LLVM's register allocator will not split around it: a loop
whose only call was the cold fallback beside a devirtualised one kept its
accumulator in memory for every iteration, four times slower than the same
loop outside an `async` function. The body is `noinline`, or LLVM would put
it back inside the guard and make every call an `invoke` again. The program's
own top level has the same shape for the same reason: `main` holds the
catch-all and calls the body `noinline`.

The `take` block after an `await`, the one that reads the value out once the
promise has settled, is a `Term::Call` to `ts_await_value` carrying the unwind
edge the `Term::Await` had. That is how a rejection inside an `async` body
reaches the `catch` around it, and how it reaches the checked twin above where
that `catch` is in the same frame. A module's top level can `await` with no
coroutine to park, so `ts_await` drives the loop until the promise settles and
raises through the same `ts_await_value`. A rejection nobody handles is
reported between turns as `Uncaught (in promise) Error: ...` with exit status
1, which is node's.

One trap in the boundary is worth keeping as a rule. A promise carries its
value as raw bits, so anything packing one has to widen an integer to a double
first, or the value arrives as its own bit pattern: `await f(3)` printed
`3e-323` rather than `6` until the emitter learned that the only thing
reaching the fallback arm is a number held as an integer.
`tests/conformance/async_values.ts` pins every shape a body can return.

## An exception that crosses a thread

A `ferrits:parallel` body may throw, and an exception raised on a pool thread
has no handler above it and would leave the thread rather than the call. So
`crates/ferrits/src/build/lower/parallel.rs` writes a landing pad into every
kernel and every thunk, and the pad calls `ts_par_caught`, which moves the
pair out of the thread-locals into a per-thread slot; `ts_par_run`,
`ts_par_join` and `ts_par_scope_close` raise it again on the thread that
started the call, once every slice is in. It crosses as a move and needs no
count either thread can touch, because one thread made it, nobody else reads
it, and the wait at the end of the call is a happens-before. Which error a
call raises is the program's rather than the schedule's: the lowest slice's,
`join`'s left half's, a scope's earliest task's. [threads](threads.md) has the
rest.

A worker thread is a `pthread` running an entry point this binary already has,
and its entry and every turn of its loop run under the same catch-all. An
uncaught throw there is copied into the program's `Error` layout on the
worker's own thread, a builtin subclass by its name and a program's own as an
`Error` carrying its name, which is what node's copy is, and it reaches the
parent's `error` listener just ahead of `exit` with code 1; with no listener
the parent fails as an uncaught exception of its own would.

## WebAssembly through the same unwinder

A wasm function is an LLVM function `crates/ferrits/src/wasm/emit.rs` writes
directly, outside the MIR, and its exceptions go through the unwinder a
TypeScript `throw` uses rather than a mechanism of their own. A trap is
`ts_wasm_trap`, which is `tsi_throw_named("RuntimeError", ...)`, so it is an
`Error` whose `name` is `RuntimeError`, which is what node's
`WebAssembly.RuntimeError` prints, and an ordinary `try` around the call takes
it. Inside a wasm function a trap stays a plain `call`
rather than an `invoke`, because it is not catchable there and the personality
walks straight past the frame. Every export's wrapper is a seed in the
`nounwind` fixpoint, since without it the caller of an export keeps `nounwind`
and LLVM deletes the landing pad of the `try` around it. Wasm functions take
attribute sets of their own, `#2 = { nounwind }` and `#3 = { uwtable }`,
neither claiming `mustprogress`: a `loop` with no exit is a legal wasm program
that has to keep looping, and that attribute is a licence to delete one.

A `try_table` is a landing pad and a switch on the tag. Every call inside one
is an `invoke` naming its pad, the pad is `landingpad { ptr, i32 } catch ptr
null` because the personality has no notion of a wasm tag to select on, and
the pad reads the tag out of `tsi_exc` and switches on the clause list. What
the clause list does not name is raised again by `ts_wasm_resume`, which is
`ts_throw` of the same pair, rather than by `resume`. That is a consequence of
the personality: it counts a `catch` clause as a handler in the search phase,
so resuming out of one leaves the two phases disagreeing about which frame
handles, and a `catch_all` that had decided not to take a trap took it anyway.
Raising again is the shape `catch (e) { throw e }` already has, one allocation
on a path a program takes when something has already gone wrong, and it is
what keeps a trap uncatchable from inside wasm. An export of a module that
declares tags gets a boundary pad as well: a wasm exception nothing in the
module caught would otherwise cross into TypeScript as a `TsWasmExn` and be
read at an `Error`'s offsets, so the wrapper converts it to an `Error` named
`WebAssembly.Exception` carrying the tag, and passes a trap through.
[wasm](wasm.md) has the rest of the standard.

## What is left

The personality has not run on arm64 or on macOS since it was written; the
three things that want checking there are named above.

A worker that throws something other than an `Error`, with a listener on its
`error` event, stops the program: node hands the listener the value as it is,
and a listener here takes an `Error`.

An `abort` listener that throws leaves `abort()` here and a `try` around the
call takes it, where the engines swallow it inside `dispatchEvent` and report
it afterwards. The listeners are called from `runtime/emitter.c` through a
function pointer, and C cannot catch what one of them raises; closing it means
a landing pad in a frame the emitter does not have. `tests/divergent/abort_listener_throws.ts`
pins it and [contract](contract.md) lists it.

`--test-timeout` is a race rather than an interruption: a body that has
started keeps running, because there is no way to unwind a closure from
outside it.

`Error.captureStackTrace` and `Error.prototype.toString` are declared and not
built; `String(e)` is built and answers `name: message`. `Error.stackTraceLimit`,
`Error.prepareStackTrace` and `Error.appendStackTrace` are refused as V8's own
rather than any edition of ECMAScript: they shape a stack of JavaScript
frames, and there are none here, every one having been compiled away. `e.stack`
and `e.cause` are compile errors naming the property, and `new Error(msg,
{ cause })` is a compile error on the arity.

`SuppressedError`'s `error` and `suppressed` are declared and not built: they
are own properties of the instance, and the one `Error` class has no slots for
them. `await using` is refused because it suspends where its scope exits, so
every path out of one would become a state the coroutine has to carry.

`Generator.prototype.throw`, sending an exception into a suspended generator,
is not declared, and neither is `process.on("uncaughtException")`.

# The C++ standard library, and what was actually left of it

**Done, for the half that was reachable.** `runtime/personality.c` is the
routine the landing pads name, and a program that does not mention a URL now
links no C++ at all. The other half is `ada`, which is 1.0 MB and is not an
unwinding problem. The measurements and the design are below.

Everything here was measured on Linux x86-64, clang 22.1.8, gcc-libs 16.2.1,
32 cores, load average between 1.8 and 2.3. Every size is the byte count of
the file the compiler wrote, and every time is a median.

## What it was for, read out of a binary rather than out of the source

Going in, the guess was that libc++ is the exception unwinder. Read with `nm`
and `ldd`, that is wrong twice over.

**The unwinder is not C++.** `_Unwind_RaiseException` and its ten siblings are
*undefined* in every binary this compiler writes and resolve to
`libgcc_s.so.1`, which clang links against anyway. Nothing about dropping the
C++ standard library touches them.

```
$ nm -u hello | grep _Unwind | wc -l
11
$ ldd hello
    linux-vdso.so.1  libm.so.6  libgcc_s.so.1  libc.so.6
```

There is no `libstdc++.so` in that list: `bdbe4c4` already made it static, and
that is where the 250 microseconds of startup it used to cost went.

**libstdc++ was there for one function.** `__gxx_personality_v0` is the only
symbol the emitted IR named. `emit.rs` does not call `__cxa_begin_catch` or
`__cxa_end_catch`; `nested_foreign_catch.sh` pushed it to the `own` variant
years ago, so `ts_exc_release` calls `_Unwind_DeleteException` directly. The
other forty `__cxa_*` symbols in a hello world are archive members dragged in
behind the personality, not calls anything makes.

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

`dtoa.cpp` is thirty lines over Dragonbox and it neither allocates nor throws,
but compiled as C++ under `-flto` it names a personality anyway, and `text.c`
calls it for every number a program prints. So even a program with no `try` in
it reached libstdc++, through the one file that turns a double into digits.

The fix is therefore two lines of build configuration rather than one.

## The baseline, before anything changed

| | bytes |
| --- | --- |
| `console.log("Hello, World!")` | 42,616 |
| `examples/hello.ts` | 63,704 |
| `examples/exceptions.ts` | 63,968 |
| `examples/bench.ts` | 46,984 |
| `examples/conformance/url.ts` | 1,049,456 |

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

`benchmarks/run.sh` at `RUNS=7` is in `benchmarks/` and did not move; the
rows are reproduced at the end.

## What replaced it

A personality routine of this project's own, in `runtime/personality.c`, 216
lines including the comments.

Its size comes from the contract rather than from cleverness. `__gxx_personality_v0`
carries a type match: a `catch (Foo &)` compares the thrown type against a
table, walks base classes, adjusts the pointer for a virtual base and answers
an exception specification. JavaScript's `catch` takes everything, so
`emit.rs` writes `catch ptr null`, there is no type to match and no table to
read. What is left is decoding the call-site table.

One thing makes it smaller still, and it is worth writing down because it
would be easy to undo. **The selector is never read.** `landing_pad` extracts
field zero of the `{ ptr, i32 }` and stores the pair; `resume` hands the pair
back. Nothing anywhere looks at the `i32`. So the filter value only has to say
*whether* this frame handles, never which clause did, which is why phase two
does not recover it.

### The cost

Every example the repository has, compiled twice and run against node: 147
programs, byte-identical output and exit status both ways.

```
n=147
saved in total   2,959,864 bytes   18.1%
mean saved          20,135 bytes
most saved          24,736 bytes   examples/bench.ts
least saved         11,664 bytes   examples/leaks/node_buffer.ts
```

The two that are not in that set are `examples/conformance/url.ts` and
`examples/leaks/url.ts`, which still need the C++ standard library. That is
`ada`, and it is section 5.

| | before | after |
| --- | --- | --- |
| hello world | 42,616 | 17,824 |
| `examples/exceptions.ts` | 63,968 | 43,968 |
| C++ symbols in a hello world | 41 | 0 |
| startup above the floor | 57.8 us | 36.2 us |
| throw, 200,000 across four frames | 67 ms | 63 ms |
| rethrow, two deep | 198 ms | 173 ms |

Being faster was not the point, and it is worth one sentence of
explanation: the C++ personality checks the exception class and prepares to
match a type on every frame it is asked about, and this one does not.

## The options that lost, and the number that lost them

**Keeping libc++ and linking it statically.** This was the state of the world,
and it is not nothing: `bdbe4c4` measured the dynamic load at 285 microseconds
before `main` and static linking removed it. Left over are 24,792 bytes
and 21.6 microseconds in every binary, for one function. That is what the
change above collects.

**LLVM's own libunwind.** It provides `_Unwind_*`, which `libgcc_s` already
provides, which is already linked, and which is not C++. Swapping one
unwinder for another buys nothing and costs a vendored dependency and a second
platform matrix. Rejected on those grounds; there is no measurement to take
because the thing it would replace is not the thing that costs anything. Worth
noting the packaging: `libc++` and `libc++abi` are not installed on this
machine at all, which is the reason `main.rs` reaches for libstdc++ on Linux.

**A return-based error path, so nothing unwinds.** This is the only option that
would also remove `libgcc_s`, and it is the one with a real argument behind it,
so it gets real numbers.

Its upside is smaller than it looks. What unwinding costs in a binary today is
the tables, and in `examples/exceptions.ts` those are 1,304 bytes of
`.eh_frame`, 212 of `.eh_frame_hdr` and **56 bytes of `.gcc_except_table`** out
of 43,968. A plain C program that cannot unwind at all still carries 100 bytes
of `.eh_frame`. The whole apparatus of landing pads costs 56 bytes in a
throw-heavy program.

The `nounwind` cost is the other half, and it is already minimal because the
compiler only marks what can actually throw. Across every example:

```
functions   1,550
nounwind    1,221    78.8%
unwinds       329    21.2%
with pads     245    15.8%
```

And on the path that does not throw, which is the path a program spends all of
its time on, a checked return costs nothing measurable. Four frames, each
testing a discriminant, against four that cannot fail, 200 million iterations,
seven runs:

```
checked  2.92 ns per call chain
plain    2.91 ns per call chain
```

So it does not lose on speed. It loses on what it puts on you: **100 throw
sites across 22 of the 36 runtime files, and 869 `ts_` helpers whose signatures
would each grow a status**, every one of them checked by `abi-check` and named
by an `Rt` lowering in `src/api/`. Rewriting the entire runtime ABI recovers to
recover 56 bytes of table and one shared library that costs nothing to load
because everything else already loads it. Rejected: the cost is the whole
surface and the benefit is a rounding error.

A hybrid, return-based for the common failures and unwinding for the rest,
loses harder. It keeps both mechanisms, so it keeps the personality, so it
saves none of the 24,792 bytes. Unwinding already costs nothing when nothing
throws, so making it rarer buys nothing either.

## What breaks, which is the foreign frame

The case that decides this is an exception crossing a frame belonging to code
this compiler did not write.

Nothing breaks, and the reason is the contract rather than luck. A catch-all
never matches a type, so a foreign exception is taken exactly as one of ours
is, and `personality.c` does not read the exception class at all, on purpose.

`runtime/probes/nested_foreign_catch.sh` is where that is now measured, and
fixing it to say so found it broken. It hardcoded `-lc++abi`, which is where
`__gxx_personality_v0` lives on macOS and which nobody installs on Linux, so
the probe that decided the catch pad had not run since the Linux port and
exited 1 every time. It now picks the library the way `runtime/tests/run.sh`
does, and carries a fourth variant, `ours`, which is the same pad under
`tsi_personality`. All four run:

```
paired     exit 134   terminate called without an active exception   NOT OK
adjacent   exit 0     cleanup ran, caught 1, caught 2, 0 headers live
own        exit 0     the same
ours       exit 0     the same, under this project's personality
```

`paired` failing on Linux is the original finding reproducing on a second
platform: `__cxa_begin_catch` held across a handler body calls
`std::terminate` as soon as that body raises again, which
`catch (e) { throw e }` does constantly.

What does change is narrower and worth naming:

- **A C++ exception thrown by `ada` and caught by a `try` in TypeScript** is
  caught, and its destructor chain is not run, because this personality enters
  a catch pad without `__cxa_begin_catch`. That was already true before this
  change, for the same reason, and it is what `nested_foreign_catch.sh` chose
  deliberately: pairing the `__cxa_*` calls made `catch (e) { throw e }` call
  `std::terminate`. Nothing in `ada`'s C surface lets an exception escape into
  a caller's frame, so no such program exists today.
- **A forced unwind**, from `pthread_cancel` or `longjmp_unwind`, now runs
  cleanups and is not caught, where `__gxx_personality_v0` would do the same.
  This is handled explicitly rather than by accident. Nothing here starts one.
- **Anything that reads the landing pad selector** would break, because phase
  two sets it to 1 or 0 rather than to a filter index. Nothing does, and
  `emit.rs` is where that would change.

## What has not been run, and on what

Linux x86-64 only. This project is developed on macOS, and `justfile`'s `linux`
recipe exists because the platform nobody is sitting on is the one that rots.
Here it is the other way round, so what wants a run on a Mac before it is
believed:

- `personality.c` on arm64, where `__builtin_eh_return_data_regno(0)` and `(1)`
  are `x0` and `x1` rather than `rax` and `rdx`, and where `_Unwind_SetIP`
  meets pointer authentication. The LSDA format itself is the same.
- `nested_foreign_catch.sh`, which now selects `-lc++abi` on Darwin and
  `-lstdc++` elsewhere. The Darwin half of that selection is the half that has
  not run since it was written, which is exactly the failure this commit found
  in the other direction.
- `-lc++` rather than `-lstdc++`: macOS ships libc++ either way, so the link
  line is unchanged there and only `ada` should still reach it.

## What is left, and it is not the unwinder

`ada` is the whole of the remaining C++, and it is a different size of problem:

```
examples/conformance/url.ts   1,049,456 bytes
hello world                      42,616 bytes
```

Using `URL` costs about 1.0 MB, and with the personality replaced a program
still pays it: linking the same program with our own personality and
libstdc++ still on the line for `ada` saves 2,488 bytes, which is 0.24%. Once
`ada` is in, the personality was free.

So "can libc++ go" has two answers. For the 145 examples that do not mention a
URL it has gone, measured. For the two that do, the question is not about
exceptions at all: it is whether a 723 KB C++ URL parser is the right way to
answer `new URL(...)`, and `3e0509f` already recorded that it was chosen for
matching node by construction rather than for speed, having lost on speed to
bun's parser at 271 nanoseconds against 205. That is a separate piece of work
with a separate argument, and nothing in this one bears on it.

## The rows, unchanged

`RUNS=7`, medians, on the same machine as everything above.

```
benchmark                tsllvm  tsllvm+fm    node     bun
loop_overhead                 0          0      26      19
array_write                   3          3       4       4
array_read                    3          2       7       7
fibonacci                   161        159     537     388
math_intensive               37         18      37      38
object_create                 0          0       8       5
string_concat                 0          0       7       1
method_calls                  0          0       6       3
nested_loops                  2          2       8      10
prime_sieve                   1          1       4       4
binary_trees                  0          0       8       5
factorial                    43         43     280      56
closure                       0          0     147      26
mandelbrot                   13         12      14      14
matrix_multiply              14         14      21      16
loop_data_dependent         110        110     111     111
```

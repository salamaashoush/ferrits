# Prompt: what the calling convention costs, and the array we still grow

Paste this as the next task. Everything the last two rounds asked for has
landed, so the numbers those prompts were written against are gone. What
follows is what the measurements say now.

---

Work in `/Users/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green, and anything new gets
   an example that matches bun, node and `tsc --strict`.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence. The last silent one is written down in
   `examples/divergent/array_holes.ts`; do not add another.
3. `--rc-check` and `rc-test.sh` both ways. The first piece below is inside the
   reference counting pass, where a mistake is a use-after-free rather than a
   wrong number, so that gate is the whole safety story.
4. Measure against bun and node, not only against the previous commit.
   `benchmarks/micro/run.sh` and `benchmarks/run.sh` have the columns, and both
   are worthless on a loaded machine: check `uptime` first and expect a load
   average under three.

## Where this stands

`benchmarks/micro/`, inner-loop milliseconds, lower is better, at a load
average of 2.5, against **node 26.8.1**, which is the version `mise.toml` pins.
`was` is the same machine before any of this:

```
case        tsllvm     bun    node     was
chain            3      32     178     178     map/filter/reduce with `x % 3`
manual           3       9      35     180     the same loop written by hand
nomod            1      51     252      13     map/filter/reduce, no modulo
heavy            3       9     123       3     map then reduce
rw               6      29      82      14     read and write one array
fields           9      27      32      54     read and write a field in a loop
push            54      78     170      71     twenty million pushes
twoarr           7      16      15      30     b[i] = a[i] * 2
await           16      20      27       -     a million awaits of a settled promise
spawn            3       5       8       -     spawning a task per turn
timers           2       2       4       -     twenty thousand timers created
readfile        60     126     106       -     a hundred reads of 8 MB
readmany        95     118     116       -     two thousand reads of 2 KB
writefile       61      64     134       -     a hundred writes of 4 MB
```

**The file rows were measured against node 22 before and the margin was much
larger, which was node's version rather than anything here.** node 26 reads the
same eight megabytes in 106 ms where 22 took 200, and the two thousand small
reads in 116 where 22 took 175. Our own figures moved by a millisecond or two
across the same period, so what changed is entirely the engine on the other
side of the column. Any comparison in this repository written before the pin
in `mise.toml` should be read as being against a slower node than the one the
gate now uses.

`twoarr` is the one row where node is now ahead, by two milliseconds on a
fifteen millisecond loop. It was 17 against 4 against node 22.

Nothing here is behind bun, and one row is behind node by two milliseconds.
`twoarr` was the last one section 2 explained, which was not what that section
used to say; node has since caught up on it.

The server has a table of its own, in `benchmarks/server/run.sh`, and it is not
in the same units: a server does nothing on its own, so the number comes from a
load generator on the outside rather than from the program's own clock. At the
same load average, plaintext, thirty-two connections:

```
server        req/s d=1   req/s d=16    p99 ms      CPU per request
tsllvm            52248       841690     0.727            1.11 us
node:http         49789        66556     1.188           16.26 us
Bun.serve         49000         6945     1.323          157.95 us
a bare C server   53140       848107        --            0.92 us
```

Read `NEXT-IO.md`'s Stage 5 before drawing anything from it. Two things there
decide what the columns mean: `d=1` is bounded by the loopback on one machine
and cannot separate servers that reach it, and `d=16` is where bun's lack of
pipelining shows rather than its speed. The last row is a hand-written C server
that only parses and copies a constant, and it is the only honest ceiling in
the table.

What landed, in the order it mattered:

- **Integer array elements.** `Analysis::num_elem` is a whole-program choice
  between `i64` and `double` for a `number` in an array's payload. `number[]`
  is one type, so two arrays cannot disagree and the choice cannot belong to an
  allocation site.
- **Fused callbacks built in place.** A fused chain builds the callback's body
  where the call would have gone, which removes the closure, the call, and the
  widening the closure ABI imposes on every number crossing it.
- **The move rule.** `mir.rs` said the builder emits `Copy` everywhere and
  `rc.rs` promotes, and the pass never did. Every `x = y` took an increment and
  a release that cancelled.
- **Element borrows.** `const p = ps[i]` names an object the array already
  holds, so it is not counted while the run it lives in has no call and no
  store through an index in it.
- **Searching sinks and a wider purity gate.** `some`, `every`, `find` and
  `findIndex` fuse with an early exit, and a callback may call anything that
  answers from its arguments and leaves nothing behind.
- **Three bounds facts.** A store at the index a loop already bounds cannot
  grow that array, so it skips `ts_array_ensure`. A store at that index into
  some other array cannot grow it either, once a test outside the loop says the
  array is long enough. And a call in a loop body can shrink the array that
  bounds it, so the fact refuses a body with one.

## 1. The calling convention costs a tail call

Numeric tail recursion is already a loop, for free: nothing is emitted after
the call, so LLVM's TailCallElim turns it into one. A thirty-million-deep
`walk(n - 1, acc + (n % 7))` runs in 32 ms with no self-call left in the asm,
where node throws `RangeError: Maximum call stack size exceeded`.

A counted argument stops it dead:

```llvm
%t14 = tail call ptr @ts.build(i64 %t7, ptr %t9)
tail call void @ts_str_drop(ptr %t9)      ; the caller's release, after the call
```

The convention is that the caller holds each argument for the duration and
releases it afterwards, so a recursive call with a string or an array
accumulator is not in tail position and blows the stack at a couple of hundred
thousand frames.

**The work.** Perceus's answer is an owned parameter: an argument that dies at
the call is handed over rather than lent, and the callee releases it. Then
nothing follows the call and TRE fires. `rc.rs::produces_owned` already
describes the borrowing convention in one place and `last_read_move` already
finds the dying read, so the question is what the callee has to do differently
and how a function called both ways is compiled. The same change removes a
release from every call site whose argument dies there, not only the recursive
ones.

## 2. `twoarr`, and the pages the allocator did not give us

**Done, and the answer was not the vectoriser.** `b[i] = a[i] * 2` over twenty
million elements: 8 ms against bun's 18 and node's 18, down from 22.

The note this replaces said LLVM declined to vectorise the copy and the
remaining gap was width. It does vectorise it, and has for a while: the body is
`ldp q0, q1` / `add.2d` / `stp q0, q1`, four vectors of two elements a turn.
That was never the problem, which is why nothing tried against the cost model
moved the number.

What it was: **growing a large allocation does not copy it.** The old pages are
remapped into the new block and the copy of each one is deferred until it is
written. A fill loop only ever writes the region that was just added, so the
carried prefix stays shared, and it is whatever touches the array *next* that
pays, one fault per page, in the middle of a loop that should have been
bandwidth-bound.

The measurement that settles it, in plain C on two arrays of twenty million
`int64_t`, timing only the copy loop:

```
grown by realloc doubling                 39 ms
   the same, one byte per page touched first   17 ms, and 6 ms to touch them
allocated once at the final size          18 ms
allocated once with the same 67% slack    13 ms
```

So it is neither the loop nor the slack: it is which pages the process owns.
`claim_pages` in `collections.c` walks the carried prefix a byte per page after
a large growth, which settles it in one sweep. Measured against the same
benchmark with the threshold raised out of reach, `push` and `rw` do not move,
because the pages they claim are ones their own loops were about to fault in
anyway.

This was found chasing bun, which beat every C formulation of the loop until
the allocation was taken out of the comparison. It is worth remembering as a
shape: a number that no codegen change moves is often not about the code.

**Do not go back to growing `b` in the preheader.** It is the obvious shortcut
and it is observably wrong: a loop that breaks, throws, or never runs would
leave `b` longer than JavaScript leaves it. The test costs one comparison
outside the loop and the slow copy is the program as it was.

## 3. Fusion covers two adapters and seven sinks

```
adapters   map, filter
sinks      reduce, forEach, some, every, find, findIndex, and collecting
```

In value order:

**More adapters.** `slice`, `flat`, `flatMap`, `concat`, `entries`, `keys`,
`values` and the ES2023 `toSorted`, `toReversed`, `toSpliced` and `with`.
`join`, `includes` and `indexOf` are sinks. `sort` is not an adapter and never
fuses, but its comparator is devirtualised and could be specialised into
`ts_array_sort` instead of passed as a pointer.

**A user function is pure when its body is.** `pure_call` today knows about
`Math`, `Number` and the string methods, and nothing else. The whole-program
view makes the general question answerable, and it wants a summary computed to
a fixed point over the call graph, the same one that owned parameters and the
cycle checker both want.

Widening the gate widens `inline_callback` too, and that one only takes a body
that is a single expression or a single `return`. A callback with real
statements in it either goes back to being called, or the builder grows a way
to graft a block.

**Iterator helpers, which are lazy by specification.** The ES2025 helpers on
`Iterator.prototype` are lazy, so implementing them as one fused loop is not an
optimisation, it is the semantics, and it needs no purity gate at all. They
also compose with `Map.keys()` and `Set.values()`, which today build a dense
snapshot array and then walk it. `Ty::Iter` already exists.

## Where the representation fixpoint gives up

`num_elem` is one bit for the whole program, so any one of these costs every
array its integer payload. When a benchmark is unexpectedly slow, count the
remainders first: `tsllvm emit --unchecked-index f.ts | grep -c frem`. Then
look for one of these.

- a fractional literal in an array, or `a[i] = 0.5`, or `a[i] /= 2`
- `map` whose callback is not provably integral, including any callback named
  rather than written at the call site, since nothing can see its body
- a literal past 2^53, where a double no longer names every integer
- `sort` with a comparator, which reads the payload through the closure ABI
- snapshotting a `Map`, a `Set` or an iterator that holds numbers, because the
  runtime fills those arrays from raw eight-byte slots
- `Object.values` over a layout with a number field

`examples/conformance/int_arrays.ts` is the file that must keep its integer
payload, and `float_arrays.ts` is where each of the above is pinned against a
real engine. If a change makes `int_arrays.ts` emit an `frem`, something
started demoting that should not.

## Traps

**A missed demotion is a wrong answer, not a slow one.** Two guards make it a
compile error instead: `build.rs::elem_convert` refuses to round a double into
an integer element, and `runtime_array` refuses to hand back an array the
runtime filled with doubles while the program holds them as integers. Anything
new that writes a payload or snapshots one goes through those.

**An element borrow is only good for a straight run.** `mark_element_borrows`
drops the count on `const p = ps[i]` because the array's own reference keeps
the object there. A call or a store through an index in the borrow's live range
takes that away, and so does storing, passing or returning the borrow itself.
`examples/conformance/element_borrows.ts` is six ways of taking the element
away, compiled with the poison on.

**A split loop is two lowerings of one body.** `for_stmt` emits the body twice
when `Analysis::loop_guards` names an array, and the two copies must stay the
same program: the only difference is `Builder::no_grow`, which is what the
store consults. Anything that makes a lowering depend on state carried between
statements has to be reset the same way for both copies.
`examples/conformance/loop_guards.ts` is thirteen shapes, including the ones
that must not be guarded at all, and it is checked in both index modes.

**The closure ABI is doubles and cannot change.** A function value carries no
representation in its type, so two closures reaching one indirect call have to
agree. What makes an integer callback parameter sound is `feed_callback`: the
one caller is a loop the compiler wrote, and it proves the double arriving is
integral before `build_lambda_body` narrows it on entry.

**A chain's `filter` changes the index the next callback sees.** After a filter
has dropped something the index is the position in the filtered sequence, and
that is what `findIndex` answers with. `fused_chain` carries a counter per link
past the first, and the searching sinks carry their own.
`examples/conformance/chains.ts` has the case, and the impure chain that must
not fuse at all.

**`inlinable_shape` and `inlinable_callback` are the same question asked
twice.** `fused_chain` skips building a closure for a callback it means to
build in place, and then expects that build to succeed. They share one function
so they cannot disagree; keep it that way.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that `boxed` does not mean "a
cell", and that `emit.rs::coerce` asserts rather than falling through.

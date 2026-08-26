# Prompt: reference counting is what is left in the hot loop

Paste this as the next task. The previous round's first piece is done and the
second is half done; what follows says which half, and what the numbers now
say is worth an afternoon.

---

Work in `/Users/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green, and anything new gets
   an example that matches bun, node and `tsc --strict`.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence.
3. `--rc-check` and `rc-test.sh` both ways. This round's work is inside the
   reference counting pass, where a mistake is a use-after-free rather than a
   wrong number, so that gate is the whole safety story.
4. Measure against bun and node, not only against the previous commit.
   `benchmarks/micro/run.sh` and `benchmarks/run.sh` have the columns, and both
   are worthless on a loaded machine: check `uptime` first.

## Where this stands

`benchmarks/micro/`, inner-loop milliseconds, lower is better, taken at a load
average under five:

```
case        tsllvm     bun    node     was
chain            3      31     176     178     map/filter/reduce with `x % 3`
manual           3       9      32     180     the same loop written by hand
nomod            2      45     249      13     map/filter/reduce, no modulo
heavy            3       9     128       3     map then reduce
rw               6      28      41      14     read and write one array
push            52      75     141      71     twenty million pushes
fields          55      27      34      54     read and write a field in a loop
twoarr          29      15      17      30     b[i] = a[i] * 2
```

`fields` and `twoarr` are the two that did not move, and the two sections below
are why.

Three things landed and the numbers above assume them.

- **Integer array elements.** `Analysis::num_elem` is a whole-program choice
  between `i64` and `double` for a `number` in an array's payload, demoted by
  the fixpoint that already demotes scalars. `number[]` is one type, so two
  arrays cannot disagree and the choice cannot belong to an allocation site.
  `%` on an element is `srem` rather than a call into `fmod`, which is what
  took `manual` from 180 ms to 3.
- **Fused callbacks built in place.** Fusion already refuses any callback that
  is not an inline arrow with no call and no assignment in it, so a fused chain
  now builds the body where the call would have gone. That removes the closure,
  the call, and the widening the closure ABI imposes: every number crosses that
  boundary as a double, so an integer payload was paying a conversion each way
  per element per link. `chain` went from 178 ms to 3.
- **A store at an index the loop already bounds.** `a[i] = v` called
  `ts_array_ensure` every turn, which is opaque and moves the payload, so LLVM
  reloaded the length and the data pointer after it. `bce_pass` had already
  proved which of these are in range.

Three pre-existing wrong answers were fixed on the way, because they sat in the
same code: an object literal's number fields were seeded `Int` and never
demoted, so `{ y: 2.5 }.y` was 2; `x!` forwarded its operand without reading
the box back, so `a[i]! * 2` did not compile at all; and `new Set([1, 2])`
dropped its argument and built an empty set, which is now the error it always
was.

## 1. `fields`, and it is reference counting

An array of objects, reading and writing one field per turn: 55 ms against
bun's 27. The loop body is three instructions of real work wrapped in four
function calls.

```
ldr  x22, [x8, x22, lsl #3]   ; ps[i & 63]
bl   _ts_obj_dup
bl   _ts_obj_dup
bl   _ts_obj_release
cbz  w0, ...                  ; and a conditional ts_free
ldp  x8, x25, [x22]           ; p.x, p.y
add  x8, x8, #1
str  x8, [x22]                ; p.x = p.x + 1
bl   _ts_obj_release
cbz  w0, ...                  ; and another
```

There are two separate things wrong here, and the first is much easier.

**The second increment is a copy that should have been a move.** Look at the
unoptimised IR for `const p = ps[i & 63]!`:

```
%t85 = load ptr ...        ; the element
store ptr %t85, ptr %l40
call void @ts_obj_dup(ptr %l40)
store %l40 -> %l21         ; the indexed read's temporary
store %l21 -> %l39         ; a second temporary
call void @ts_obj_dup(ptr %l39)
store %l39 -> %l13         ; p
call void @ts.drop.C.P(%l21)
```

`%l21` is dead the instant it is copied into `%l39`, so Perceus should have
made that read a move and needed no increment for it. It did not, and the
increment it emitted is paid back immediately by the release two lines later.
Find out why the pass does not see the last read: `rc.rs::produces_owned`
answers `RValue::Use(o) => o.is_move()`, so the question is which pass decides
`Copy` against `Move` and why the chain of temporaries defeats it. Halving the
traffic is worth about twenty milliseconds here and helps every loop that
touches an object.

**The first increment should not be there at all.** `p` borrows an element of
`ps`, and `ps` is alive for the whole loop, so nothing needs to hold a second
reference. `rc.rs` already has the vocabulary: `LocalDecl::borrowed` takes a
local out of the pass and `borrows` names what it points into, which is how a
slot from `push` or `Map.get` already keeps its container alive.

What makes that unsound in general is the container losing the element while
the borrow is live: `ps[j] = other` releases the old element, and `p` is then a
dangling pointer. So the elision needs the borrow's live range to contain no
store through the container, no `pop` or `shift` or `length` change, and no
call that could reach it. A first version that demands *no call at all* in the
live range is enough for this loop and for most of the shape, and it is the
version whose proof fits in a paragraph. **`--rc-check` and `rc-test.sh` are
what say it is right; run them both ways on every step.**

## 2. `twoarr`, and why it is not the same problem

`b[i] = a[i] * 2` over twenty million elements: 29 ms against node's 17. The
inner loop still calls `ts_array_ensure`, correctly: the loop is bounded by
`a.length` and the store is into `b`, and nothing proves `b` is as long as `a`.
The call is opaque and it moves the payload, so both data pointers are reloaded
every turn and the loop cannot vectorise.

This is not the alias metadata, which is correct and doing its job; the length
and both payload pointers are tagged `ts.array.header` and the elements
`ts.elem.i64`, and LLVM hoists the length fine. It is the call.

The tempting fix is to grow `b` once in the preheader and drop the per-element
check. **Do not take it without solving the observable difference**: a loop
that breaks early, or throws, would leave `b` longer than JavaScript would, and
a loop that runs zero times would leave it non-empty. Either the growth has to
be undone on those paths or the fact has to come from somewhere else, such as
proving `b.length >= a.length` at the loop's entry and re-checking nothing.

## 3. Fusion still covers two adapters and three sinks

Unchanged from the last round, and now worth more than it was, because a fused
callback costs nothing at all:

```
adapters   map, filter
sinks      reduce, forEach, and collecting into an array
```

In value order:

**More adapters and sinks.** `some`, `every`, `find`, `findIndex` are sinks that
exit early, so the fused loop needs a break rather than running to the end.
`join`, `includes` and `indexOf` are sinks too. `slice`, `flat`, `flatMap`,
`concat`, `entries`, `keys`, `values` and the ES2023 `toSorted`, `toReversed`,
`toSpliced` and `with` are adapters.

**Widen the purity gate.** Refusing every call is what keeps
`s => s.toUpperCase()` and `p => p.x + p.y` out of the fast path. A runtime
helper that is `NOUNWIND` and does no I/O is pure, and a `Flag::PURE` on the
right entries in `rt.rs` is mechanical. A call to a user function is pure when
its body is, which the whole-program view makes answerable and which wants a
summary computed to a fixed point over the call graph.

Note that widening the gate widens `inline_callback` too, and that one only
handles a callback whose body is a single expression or a single `return`. A
callback with real statements in it would have to go back to being called, or
the builder would have to grow a way to graft a block.

**Iterator helpers, which are lazy by specification.** The ES2025 helpers on
`Iterator.prototype` are lazy, so implementing them as one fused loop is not an
optimisation, it is the semantics, and it needs no purity gate at all. They
also compose with `Map.keys()` and `Set.values()`, which today build a dense
snapshot array and then walk it. `Ty::Iter` already exists.

## 4. Two divergences worth deciding about

Neither is new, and both are the silent kind rather than the loud kind.

**A hole in an array reads back as zero.** `const h: number[] = []; h[3] = 9;`
gives `h[0] === 0` here and `undefined` in every engine. The payload is dense
and JavaScript's arrays are sparse. Either this belongs in
`examples/divergent/` alongside `int_edge.ts` with the reasoning written down,
or an indexed store past the end has to be a compile error naming it. Leaving
it undocumented is the one thing that is not an option.

**Bounds-check elimination does not see through a call.**
`infer.rs::effects_expr` marks an array resized for a direct `a.pop()`, and a
call to anything else marks nothing. A closure that pops, called from a loop
bounded by `a.length`, therefore leaves the reads unchecked. It may not be
reachable: the loop test re-reads `length` every turn, and that makes the
obvious attempts terminate before they go out of range. Work out whether it is.
If it is, either widen `effects_expr` to treat an opaque call as resizing every
array in scope, or narrow the fact to loops with no calls in them.

## Where the representation fixpoint gives up

`num_elem` is one bit for the whole program, so any one of these costs every
array its integer payload. That is the price of never having to ask whether two
arrays of the same type agree. When a benchmark is unexpectedly slow, count the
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

**The closure ABI is doubles and cannot change.** A function value carries no
representation in its type, so two closures reaching one indirect call have to
agree. `emit.rs` widens every `i64` argument at the call. What makes an integer
callback parameter sound is `feed_callback`: the one caller is a loop the
compiler wrote, and it proves the double arriving is integral before
`build_lambda_body` narrows it on entry.

**A chain's `filter` changes the index the next callback sees.** After a filter
has dropped something the index is the position in the filtered sequence.
`fused_chain` carries a counter per link past the first for this reason.
`examples/conformance/chains.ts` has the case, and also the impure chain that
must not fuse at all.

**`inlinable_shape` and `inlinable_callback` are the same question asked
twice.** `fused_chain` skips building a closure for a callback it means to
build in place, and then expects that build to succeed. They share one function
so they cannot disagree; keep it that way.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that `boxed` does not mean "a
cell", and that `emit.rs::coerce` asserts rather than falling through.

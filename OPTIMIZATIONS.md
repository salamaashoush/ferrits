# What the type information buys

Every optimization here is enabled by something TypeScript's type system says
and JavaScript's semantics do not. They are listed roughly in order of how much
they are worth on the benchmark suite.

## 1. Representation selection: `number` is not always `double`

TypeScript has one numeric type and it means IEEE-754 double. Most `number`s in
real code are integers: loop counters, array indices, lengths, sizes, IDs.
Holding those as `i64` removes a `sitofp`/`fptosi` pair from every array index,
lets `getelementptr` fold the index arithmetic into the addressing mode, and
lets LLVM's induction-variable machinery recognise the loop at all.

`infer.rs` decides this with a demotion fixpoint. Every `number`-typed variable,
parameter, return value and field starts optimistic at `Int`. Anything that can
produce a non-integral value demotes its destination to `F64`:

| construct | result |
|---|---|
| integral literal, `&` `\|` `^` `<<` `>>`, `.length`, `Date.now()` | `Int` |
| `Math.floor/ceil/round/trunc/imul/sign` | `Int` |
| `+` `-` `*` `%` | `Int` if both operands are, else `F64` |
| `/`, `**`, non-integral literal, `Math.sqrt` and friends | `F64` |

Demotion propagates through assignments, arguments and returns until nothing
changes. Because demotion is monotone the fixpoint terminates; 64 rounds is the
cap and no real program has come near it.

The propagation is interprocedural, which is what makes recursion work:

```
$ tsllvm benchmarks/suite/05_fibonacci.ts --show-repr
  let N                    i64
  let result               i64
  fn  fib                  (i64) -> i64
```

`fib` is compiled as `define i64 @fib(i64)`, the same signature a Rust or C
programmer would have written by hand. That single fact is most of the gap
between 253 ms and 600 ms on `fibonacci`.

**The tradeoff, stated plainly.** Above 2^53 an `f64` cannot represent
consecutive integers and an `i64` can, so the two disagree. `examples/divergent/
int_edge.ts` is a program that exercises exactly this, and the test suite
asserts that it *does* diverge by default and that `--strict-f64` reproduces
Node's answer exactly. Every other program in the suite is bit-identical either
way. This is the same tradeoff every AOT TypeScript compiler makes; the flag is
there so it is yours to make.

## 2. Bounds-check elimination

Array element access was previously an opaque call into the runtime, which is
about the worst thing you can do to a hot loop: the optimizer cannot hoist the
length, cannot hoist the data pointer, cannot keep the accumulator in a
register, and certainly cannot vectorise.

Access is now inline IR. When the index cannot be proven in range, the check is
a compare and a branch to a `cold noreturn` block. When it can, there is no
check at all and the access is a bare `getelementptr`.

The proof obligation is discharged by a loop-shape pattern in `infer.rs`:

```ts
for (let i = 0; i < a.length; i++) { ... a[i] ... }
```

with `i` an `Int`, starting at a non-negative constant, incremented by `i++`,
never assigned in the body, and `a` neither reassigned nor resized in the body
(no `push`, `pop`, or index store that could extend it). Nested loops each get
their own fact, which is why `10_nested_loops` gets both `a[i]` and `a[j]`
unchecked.

### 2a. A typed array's length written as a name

The pattern above wants the test to be `i < a.length`, and a numeric kernel
does not write that. It writes the length once and uses it:

```ts
const N = 8_000_000;
const data = new Float64Array(N);
for (let i = 0; i < N; i++) { ...data[i]... }
```

`const data = new Float64Array(N)` says `data.length === N` for as long as
`data` exists, not only at the statement that made it. A view's length is its
buffer's; the buffer here is the view's own, made from a length rather than
handed in, so no other name in the program reaches it; and the only two things
that change a buffer's length are `resize` and `transfer`, both of which have
to be spelled through `.buffer`. So `i < N` bounds `data[i]` exactly as
`i < data.length` does, and both the read and the store lose their test.

The store matters as much as the read and was the harder half. A typed array's
store is a branch rather than a trap, JavaScript dropping one that lands
outside the view, so it survived every check the read did not and a branch out
of the loop body is on its own enough to stop the vectoriser.

Measured on `benchmarks/threads/map_serial.ts`, eight million doubles with
twenty-four `Math.sqrt` steps each, `--release` and the two binaries run
alternately:

| | before | after |
|-|--------|-------|
| serial map | 322 ms | 159 ms |
| `sqrtpd` in the loop | 0 | 24 |
| `sqrtsd` in the loop | 24 | 0 |

The same checksum either way. That is level with Rust and rayon's serial pass,
which is 158 ms on this machine and was the reason to look: LLVM vectorises the
outer loop two lanes wide with the inner one unrolled per lane, and it could
not while a branch left the body. The inner loop was already being unrolled
before this; the branches were the whole of it.

The test for `.buffer` is a substring of the file rather than a walk looking
for the member. That costs a program with a variable called `buffer` the
optimisation and cannot cost one a wrong answer, and sharpening it means a walk
that finds every route to a view's buffer including a destructuring.

`examples/conformance/typed_array_bounds.ts` pins the cases where the fact does
not hold: a bound that is a `const` and is not this array's length, a shorter
view written at the same index, a view over a buffer somebody else owns, a
bound that moves, and a function body whose facts are its own.

### 2b. A loop whose range is computed

The shape above wants the loop to start at a literal and stop at a length. A
slice does neither.

```ts
const from = Math.floor((n * slot) / W);
const to = Math.floor((n * (slot + 1)) / W);
for (let i = from; i < to; i++) { ...data[i]... }
```

Nothing about the range is provable here and nothing needs to be: `from >= 0`
and `to <= data.length` is one test outside the loop, and it makes every
`data[i]` inside in range. So the loop is emitted twice, the way the growth
guard already emits one, and `SliceGuard` is that fact.

What it needs that the growth guard does not is that the *type* of `data[i]`
stays what it was. The checker decides that once and both copies get it, so the
guard names the **accesses** rather than the arrays: `no_check` is a set of node
ids read where `no_grow` already is, the fast copy reads them without a test and
the slow copy reads them exactly as it did.

Measured on the same eight million doubles and twenty-four `Math.sqrt` steps,
with both loops in one program so the two are the same binary:

| | literal bounds | computed bounds |
|-|----------------|-----------------|
| before | 163 ms | 322 ms |
| after | 163 ms | **160 ms** |

The same checksum, and the disassembly goes from 24 `sqrtpd` to 48: both loops
vectorise now where only the first one did. The bounds branch was the whole of
it, exactly as it was for the literal shape.

**Both ends have to be plain names**, because the guard reads them again
outside the loop and an expression evaluated twice is a second effect. And the
comparison is made in each bound's own representation rather than a common one:
a `NaN` bound converted to an integer is poison, and an integer bound converted
to a double rounds above 2^53. `examples/conformance/slice_bounds.ts` pins
every way the range can fall outside, including both of those.

**It does not vectorise `benchmarks/threads/map.ts`**, and that was known before
it was written. Its kernel is a `parentPort` listener rather than a top level,
and its loop had three things in it rather than one: the bounds branch,
`@g.data` read from the module global every iteration, and an induction
variable that is a **double**.

The second turned out to be worse than a reload. `rc::stable_globals` asked
whether a binding's one assignment was in `main`, and a worker's module top
level is not `main`, so no worker binding was ever stable and no local holding
one could borrow it. Every read took a reference: an `ts_array_dup` and an
`ts_array_drop` per element of eight million. A worker's top level runs once
before anything else on that thread, exactly as `main` does, so it is an
initialiser too, and the program went from 1,244M instructions to 837M.

**The third was measured and left alone.** An `i64` counter is worth 789M
against 837M, which is 6% of the instructions and nothing at all on the clock:
the kernel is bound on `sqrt` latency rather than on instruction count, and
43 ms either way. What it would cost is soundness. `from` comes out of
`Math.floor`, whose argument here is a division and so a double, and
`Math.floor` of a double is only an `i64` if it fits one: `Math.floor(1e300)`
does not, and choosing `Repr::Int` for it would answer a wrong finite number
where the 2^53 divergence this project does document answers a rounded one.
Six percent of the instructions on a benchmark that does not move is not worth
a new class of wrong answer.

`tsllvm:parallel` reaches the same workload with none of the three, its kernel
being written by the compiler with an `i64` counter and the array in a
register, which is why that file is 21 ms and this one is 43.

## 3. Escape analysis: `new` without the heap

```ts
for (let i = 0; i < N; i++) {
  const p = new Point(i, i + 1);
  sum = sum + p.x + p.y;
}
```

`p` never leaves the iteration. `infer/escape.rs` marks a `const x = new C(...)`
as non-escaping when no use of `x` carries it out of the frame, and `emit.rs`
then gives it an `alloca` in the entry block rather than a heap allocation.
LLVM's SROA promotes the fields to registers, the object disappears entirely,
and on this benchmark the induction-variable pass then closes the whole loop
into a formula.

Nominal class types are what make this cheap. Because a `Point` is not
structurally compatible with anything else and the set of operations that can
apply to it is closed and known, what happens to it is decidable by inspection
rather than by whole-program pointer analysis.

## 3a. The same answer across a call

Every graphics, geometry and linear-algebra API is written in value style, and
none of it is a field access:

```ts
const b = a.add(new Vector2(2, 3)).scale(0.5);
```

Four allocations an iteration, and 14.8 ms against the 4.1 ms the same
arithmetic takes with no objects in it. Each of the four is a different
question and none of them is local to this line.

**The receiver and the arguments** are answered by reading the callee. Each
body is walked once for which of the references it is handed reach somewhere
that outlives the call: returned, stored into a field, put in a container,
captured, thrown, or passed on to something that does one of those. That last
one makes it a fixpoint, run optimistically until it settles, so an escape
three calls deep still arrives. A call to a body that keeps nothing consumes
its receiver and its arguments the way a field access does, so `a` stays in the
frame and so does the `new Vector2(2, 3)` written at the call, which no binding
names and which nothing but the callee can ever see.

**The result** cannot be answered that way, because `add` builds it and `add`'s
frame is gone before the caller reads it. What the analysis can see is that
every `return` in `add` is a `new Vector2(...)` and nothing else: the object
comes into existence at the point it leaves, so nothing in the body has had a
chance to keep it, and it has no opinion about where it lives. The storage is
then the caller's. Such a body is emitted a second time as
`ts.Vector2.add.out`, taking that storage as its first parameter and
constructing into it, and a call site that proved its own result frame-local
calls that one. The ordinary signature is untouched, so a call site that stores
the result, a virtual call, and an exported one all compile to exactly what
they did.

A free function is the same body without a receiver, and gets the same
treatment: `scale(add(a, b), 0.5)` written over a class is 4 ms and no
allocations too, which is the shape a binding that wraps a C API is usually
written in. So is a static, which has no receiver either.

**What counts as building the answer** is wider than one `new`, because a
library of more than two methods is not written that way:

- a branch, `return this.x > k ? new V(k) : new V(this.x)`, where each arm
  builds into the storage the caller offered and the branch is the callee's
- a hand-off, `sub(o) { return this.add(o.neg()) }`, where the storage is
  passed straight through to the body that does build. That makes freshness
  recursive, so it is settled in the same fixpoint the receiver question is,
  starting from nothing proved rather than everything assumed
- an answer that may be absent, `T | undefined`, where the variant answers
  whether it wrote and the caller ends up holding the storage or `undefined`.
  Only where the class owns nothing: a local that is sometimes an object is not
  one the release walk can read fields out of, and where there are no fields to
  release the question does not arise

**A getter is a call and is read like one.** `p.area` used to put `p` on the
heap, because reading through an accessor is not reading a field. Its body is
summarised like any other, so a getter that does not keep its receiver leaves
the object where it was, and one that does still moves it.

**A lambda has a frame of its own.** The bodies are taken from the semantic
node table rather than by walking the declarations, so an arrow, a function
expression and a function nested inside another are each a scope this asks the
question of. Reached the other way they were syntax the enclosing walk had to
be conservative about, and nothing inside one was ever placed: `pts.map(p =>
p.add(q).x)` allocated twice an element and now allocates nothing. The
enclosing walk stays conservative about them, which is the other half of the
same question: a local of *its* named inside a body that may outlive it has
left.

`benchmarks/values/written.ts` is all of that in one loop, and it runs in the
same 4 ms as the arithmetic with no objects in it, against 42 ms under node.

`benchmarks/values/` is the three programs: the chain, the same arithmetic with
one object and no methods, and the same arithmetic with no class at all. All
three now run in 4 ms and ask the runtime for nothing, which `just values`
asserts from the runtime's own counter rather than from a timing.

**One object, one release of what it holds.** A frame object is named by more
than one local as soon as it is passed to anything, and the release of its
fields was placed per local rather than per object, so two of them let the same
fields go twice. Nothing reached it before, because an argument always escaped
and the object was on the heap; the first program to find it was
`helper(pane, y, st)` in a loop, which released `pane.r` once an iteration and
again after. The local the `new` was assigned to owns the object and every
other is an alias: it counts nothing and keeps the owner alive through
`LocalDecl::borrows`. It goes wrong as a count that drifts negative rather than
as a crash, so `just rc` is the only gate that sees it.

**What is not covered.** Each of these is a body that still allocates. One
whose answer is not built where it leaves, which is `return this`, a cached
value, or anything read back out of a container. A member that is overridden,
where which body runs is the object's answer rather than the type's; a
hierarchy on its own is not the obstacle, and a member with one implementation
is called directly here for the same reason `exact_impl` calls it directly. A
class in a hierarchy as the *storage for an answer*. A generic class or
function, whose instantiations are bodies under names the summary is not filed
under. A `...rest`, which packs what it is handed into an array. An absent
answer spelled `| null`, or one whose class owns a counted field. And a body
that suspends, whose locals are a heap frame that an `alloca` is not.

**The mutating builder is the one worth naming.** `Paragraph.of(t)
.withWrap(true).render(a)` is how every widget in `lib/tui` is written, and
each `withX` ends `return this`. Handing the receiver back is not keeping it,
so the chain belongs in the frame. Saying that alone is not enough: it was
tried, and it needs the answer's liveness tied to the receiver's the way an
alias is above. Both halves were reverted because the bug they were blamed for
turned out to be the one fixed above, and neither has been re-measured since.

**One thing that looks like a gap and is not.** `acc = acc.add(x)` in a loop
keeps its answer on the heap, and it has to: the storage the caller would offer
is the local the receiver is read out of, so the callee would be writing the
object it is reading. Nothing about the analysis is stopping it, and nothing
should.

**Three shapes were wrong before this** and are worth naming, because the walk
that missed them looked exhaustive and was not. A `try`, a `switch`, a
`do/while` and a labelled statement were each unvisited, so a value assigned to
a global inside one was never seen leaving. A closure capturing a candidate was
unvisited for the same reason. And a coroutine's `alloca` does not survive the
suspension that reads it back, so `const p = new C(41)` before an `await`
answered whatever the resuming stack held. The walk now names every statement
and expression form it models and takes the conservative answer for the rest,
which is what makes adding a case to it safe.

## 3b. What was tried instead

**Telling LLVM that `ts_alloc` is an allocator.** `allockind`, `allocsize` and
a `noalias` return, so its own dead-allocation elimination and alias analysis
would apply. Measured: no change, and the reason is structural rather than a
missing attribute. The object is handed to `ts_obj_release`, an opaque call, so
it is captured and neither dead-store elimination nor heap-to-stack promotion
will touch it; the latter lives in the Attributor and is not in the default
pipeline either. `allocsize` is also a lie here, the header being written four
bytes below the pointer the call answers with.

**Partial escape analysis**, as GraalVM does it: an object that escapes on one
path is still scalar-replaced on the others and materialised at the branch that
needs it. It is the stronger answer and it is the one to reach for next, but it
is a materialisation point per branch and a state per path through the body,
and none of that is needed for anything above, where an object either escapes
or does not. What it would add is the value stored away on one path and only
read on the others, which is answered here by putting it on the heap for both.

**Scalar replacement**, splitting the object into its fields rather than
placing it: this is what LLVM's SROA already does to the `alloca`, once the
`alloca` is there. Doing it in the compiler would be doing it twice.

**Fusing the chain**, rewriting `a.add(b).scale(k)` into one expression with no
intermediate. It covers exactly the methods whose body is a single expression
and misses every one with a branch or a local in it, and it has to be decided
per call site while `Analysis::stack_new` is keyed by the syntax node, so one
method inlined at two call sites would need one answer for both. The
out-parameter puts the decision where it belongs, at the call.

**Making `Vector2` and the rest of a graphics API compiler-known types**, as
rows in `ty::BUILTINS`. Every row there carries a `dup`/`drop` pair, which is
to say a refcounted heap object, which is the thing being removed here. A plain
class already reaches scalar speed.

## 4. Type-based alias analysis from the class hierarchy

Two accesses tagged with different TBAA nodes are promised never to alias. The
TypeScript type system hands that promise over for free: a `number[]` payload
buffer, an array header, a `%TsString`, and each `class` field are separate
allocations of unrelated types, and no expression in the subset can produce a
pointer that is two of those at once. So each gets its own node:

```llvm
!1 = !{!"ts.array.header", !0}
!3 = !{!"ts.elem.double", !0}
!5 = !{!"ts.field.Point.x", !0}
```

This is what lets LICM hoist an array's length and data pointer out of a loop
that also writes elements. Without it, every store to `a[i]` might have clobbered
`a`'s own header, so the header had to be reloaded every iteration.

## 5. Top-level bindings are not module globals

A top-level `let` that no function body ever mentions has no reason to be a
module global; it becomes an `alloca` in `main`. This sounds cosmetic and is
not. A global is visible to every call, so a loop containing any call the
optimizer cannot see through, including the cold bounds-check failure path, had
to spill the accumulator to memory on every iteration. `17_loop_data_dependent`
went from 286 ms to 193 ms on this change alone.

`infer.rs` records which top-level symbols are referenced from inside a function
body; only those keep module scope.

## 6. Rope strings

`s = s + "x"` in a loop is quadratic with flat strings, because every step
copies the whole prefix. A `TsString` is now either flat or an unflattened
concatenation of two others, so a concatenation is O(1) and the copy is paid
once, when the bytes are actually needed. `.length` never needs the bytes.
Flattening is iterative, because a string built by repeated appending has
unbounded depth.

`08_string_concat` went from 347 ms to under 1 ms. This is what V8's ConsString
and JSC's rope strings do, for the same reason.

## 7. Bump allocation, on pages the kernel can translate cheaply

Object allocation has no business calling `malloc`: it is a pointer bump inside
a chunk, with a segregated free list over the chunks so a released block comes
straight back. Arrays still use `malloc`/`realloc` because they are resized,
which an arena cannot do.

The chunk is two megabytes and two-megabyte aligned, which is what lets the
kernel back it with one page rather than five hundred and twelve. That is not a
memory decision, it is a translation one, and it only shows once the heap is
larger than the TLB reaches: five million particles walked in an order that is
not the order they were allocated in spent 30.5 million of its twenty million
reads in the page walker. With the chunks aligned it is 1.02 million, and the
walk is 83 ms against 90. A one-megabyte chunk can never be a huge page
whatever the system is set to, so the size is the whole of it.

## 7a. What the allocator costs is whether it inlines

The hot path of `raw_alloc` is a load and a store, and of `ts_array_push_slot`
a compare and a bump. Both are inlined into every allocation site by the
link-time pass, and whether they still are is decided by how big the function
is: the slow path they carry counts against them even though it never runs.

Adding four lines to the chunk path took the whole allocator out of line and
cost `benchmarks/dispatch/alloc.ts` a call and nineteen instructions an object,
which was 36% of it. Moving the slow paths behind `__attribute__((noinline,
cold))` put it back, and doing the same for `grow_to` took building an array of
five million objects from 26 ms to 12. `ts_str_drop`, `ts_str_flatten` and
`ts_array_drop` are split the same way: the count that does not reach zero and
the pointer a flat string already has are what nearly every call is, and both
are now three instructions in the caller rather than a call into a switch.
`strbuild` is 14 ms against 22 for that reason alone.

**This is fragile and it is worth checking.** `objdump -d exe | grep -c 'call.*ts_array_push_slot'`
answering anything but zero means a slow path grew.

## 7b. A store hands over the reference it was given

`c[i] = p` used to retain `p`, because the container is about to hold it, and
release it again when `p` died at the end of the block. That is the same
reference going in and coming out. Where every read of `p` after the store is a
field of it, the container keeps the object alive across all of them, so
neither is written.

Three conditions, and each one is a way the pair stops being a pair. `p` has to
own what it hands over: a borrow does not, and `a[i] = a[i]` would then leave
the slot holding what the old value's release had just freed. Nothing in
between may call, a call being an unwind edge where the frame releases what it
holds. And the old occupant is still released after the store, which is what
makes `c[i] = p` safe where `p` is already what `c[i]` holds.

`alloc` is 55 ms against 63, `poly` 58 against 67 and `field_mono` 42 against
73. `examples/conformance/store_ownership.ts` is one case per way of breaking
it.

## 7c. An assignment written as a statement answers with nothing

JavaScript says `a[i] = v` answers `v`, and the place is where that answer is
read from. Written as a statement nobody reads it, and reading it anyway is a
load sitting on the store that had just been made, which is a dependency a loop
cannot hide. For a counted element it is also a retain and a release with
nothing between them. `field_mono` is 46 ms against 73 on this alone.

## 8. `--fast-math`, opt-in

`reassoc nsz contract arcp` on floating point operations. This lets LLVM
reassociate reduction chains (so `sum += a[i]` vectorises) and fuse
multiply-adds into FMA. It changes results in the last ulp, so it is off by
default and the default output stays bit-identical to Node.

Perry documents the same flag and the same reasoning, including the observation
that Apple Clang contracts to FMA by default while Rust and LLVM's own defaults
do not. `tsllvm` sits in the no-contract cluster unless you ask otherwise.

## Where the ceiling is

Measured against the same programs written in C and compiled with the same
clang, because beating the engines says nothing about how much is left.

| | tsllvm | clang C |
|---|---|---|
| an entity update loop over two million objects, twenty passes | 57 ms | 56 ms |
| one array per field, five million elements, four passes | 8 ms | 8 ms |
| `fib(40)` | 159 ms | 155 ms |
| `new` in a loop with a ring and a release | 55 ms | 38 ms |

The first three are parity. `fib` is worth stating plainly: gcc does it in 63 ms
because it unrolls the recursion, and clang does not, so this is the compiler's
ceiling rather than ours. What is left in the fourth is the bounds check on
`ring[i & 63]`, which reloads the length and the payload pointer every turn
because the growth path is a call the optimiser cannot rule out.

## What is still on the table

- Element representation selection: `number[]` is always `double[]`. Choosing
  `i64[]` per array needs unification across aliasing arrays, not just the
  one-directional demotion used for scalars.
- Bounds-check hoisting by loop versioning, for `a[i]` in a loop bounded by
  something other than `a.length`, and for indices like `x[i & 63]` whose range
  is known. `Analysis::loop_guards` already splits a loop in two for the growth
  question, so the shape exists.
- The array of values: an array whose elements are objects, held inline. The
  numbers that decide it are in `NEXT-GENERICS.md`, and what the layout is worth
  is in `benchmarks/objects/`.
- `tsi_utf8_measure` is 99% of reading a large file, and `json.c` already shows
  what a vector type does for a byte scan.

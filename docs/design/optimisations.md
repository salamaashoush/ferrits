# What the types buy

Every optimisation here is enabled by something TypeScript's type system says
and JavaScript's semantics do not: that a `number` is an integer, that an index
is in range, that an object never leaves the frame that made it, that two
pointers cannot name the same memory. The one decision under all of them is
that each fact is proved while compiling, over the whole program, and where it
cannot be proved the check or the allocation stays. Nothing here approximates:
a fact the compiler could not settle costs a compare, a call or a heap object,
never a wrong answer. The one place that is not true is written down as a
divergence and has a flag, and it is the first section below.

They are listed roughly in the order of what they are worth on the benchmark
suite. Every number carries the program it came from; the harness is
`just bench`, which measures instructions retired against a saved baseline,
and each `benchmarks/<dir>/run.sh` prints the milliseconds a program's own
clock reports. Every number is a `--release` build unless it says otherwise.
The counting half of the story, Perceus over the MIR, is in
[refcount.md](refcount.md); this document covers the places it meets the
optimiser.

## Structural numeric fields

Structural records keep a uniform floating representation for numeric fields.
That representation is established before the inference fixpoint, not only when
the final layouts are written. Otherwise a read through an interface can retain
an integer annotation and truncate a fractional value stored in a double field.
`structural_number_repr.ts` holds wrappers, aliases, nullable/nested records and
captured writes to the same values. Class fields retain their separate
representation analysis.

## BigInt arithmetic

Literal values that fit the target's immediate BigInt representation are lowered
through `ts_bigint_from_i64` with a constant argument. Release builds can fold
that conversion into the value itself. Larger literals retain their persistent
slots, so evaluating one repeatedly does not allocate a new value each time.
The cutoff follows pointer width, including the narrower WebAssembly target.
`tests/conformance/bigint_literal_width.ts` checks radices, separators and both
targets' representation boundaries.

Both 64-bit constructors test the immediate range before allocating. Values
outside that range go directly into a signed magnitude, without a second
immediate-range test and release path. This also avoids allocating and discarding
an object when loading a small value from `BigUint64Array`.

`BigInt.asIntN` and `asUintN` read the low limbs directly for widths up to 64,
then construct the result in its canonical representation. They need no temporary
two's-complement buffer at those widths. Division of two immediate values uses
64-bit division: even the smallest immediate divided by negative one fits a signed
64-bit result. Division and remainder pack computed machine-word results directly
with their final sign, avoiding a heap magnitude that would immediately be freed
when the result fits an immediate. The multi-limb algorithm uses the same result
packing. `bigint_division_results.ts` covers signs, both target tagging boundaries,
and quotients and remainders from inputs through 600 bits.

Addition, subtraction and multiplication also pack machine-word magnitudes with
their final sign before allocating. Exact cancellation returns the immediate zero.
`bigint_arithmetic_results.ts` compares these operations with Node across both
target tagging boundaries and inputs through 600 bits, including cancellation,
carry, borrow and products that need more than 128 bits.

Bitwise operations stream two's-complement limbs directly into the result
magnitude. Operand conversion carries and result conversion carry advance in the
same pass, without temporary heap buffers. Results through 128 bits are packed
from local storage. A nonnegative AND operand bounds the result's limb count.
Wide truncation uses the same limb conversion directly in its result storage.
`bigint_bitwise.ts` checks all sign combinations, long carry chains, tagging
boundaries and truncation widths against Node.

General negative right shifts round the magnitude from the discarded
bits while producing the result, eliminating the intermediate subtraction and
addition. When a shifted magnitude has at most two limbs, its digits are computed
in local storage and passed to the canonical value constructor. An immediate
result therefore never allocates; a heap result allocates once. This depends on
the result width, regardless of the input width, sign or shift count.
Shift validation follows the effective direction: negative counts reverse it.
Large right shifts saturate to zero or negative one, and zero remains zero for
every count. Only shifts that grow a nonzero value face the allocation limit.
The limb-offset check precedes narrowing so large counts cannot wrap that offset.
Tagged counts are decoded directly; the zero-operand check is needed only when
a growing shift exceeds the limit.
`bigint_fixed_width.ts`, `bigint_shift_rounding.ts` and
`benchmarks/micro/bigintshift.ts` exercise these operations across signs and sizes.

For a constant `asIntN` or `asUintN` width from 1 through 64, the builder propagates
the required low bits through addition, subtraction, multiplication, negation and
bitwise operators. Right shifts request additional input bits; left shifts move
the required bits. MIR retains each operation's proven width, and the emitter
writes LLVM integer arithmetic with up to 128 bits of intermediate demand.
Demands above 64 bits use a full 128-bit container so LLVM can recognize signed
machine-word operands and select a widening multiply without a separate sign
correction. The enclosing demand discards the extra bits. Leaves supply their two's-complement
words through `ts_bigint_word`, so inputs may have arbitrary magnitude. Only the
final result is materialized as a BigInt. Division, dynamic shifts and larger
demands retain full evaluation because discarding their inputs would change the
answer. Operand evaluation remains left to right, including side effects and
exceptions. `bigint_truncate_arithmetic.ts` checks these rules against Node using
both signs and inputs up to 1,024 bits; `biginttruncate.ts` measures the arithmetic.

Before reference counting, small functions containing scalar operations and
statically resolved calls are inlined into direct callers. This includes wrappers
that call another function before constructing a BigInt; the exposed constructor
can then be eliminated by integer promotion. Branches and throwing calls keep
their control flow; a callee without its own handler uses the caller's unwind
edge, where reference counting subsequently releases all live locals. Functions
with their own handlers retain their calls. Allocation followed by an explicit
constructor call and throw can inline without losing constructor side effects
or the caller's cleanup. Callees are processed before callers, and only their
completed, still-small bodies become templates. An expanded wrapper that exceeds
the existing limits stays a call to its optimized body, rather than copying a
stale body whose inner calls could exhaust the caller's budget. Strongly
connected call-graph components are excluded, and
each caller has a growth budget based on its original MIR size plus two
small-body envelopes. Parameter and return copies count toward that budget.
`inline_transitive.ts` and `inline_throw_guards.ts` cover wrapper chains,
bounded arithmetic, recursive calls, allocation identity and nested cleanup.
`inline_loop_callers.ts` checks that outer callers do not recover unexpanded
inner arithmetic by copying a loop wrapper.
`bigint_nested_inline.ts` covers nested constructors, aliases, escapes, wide
inputs, exceptions and recursion. Integer promotion follows every
assignment to a BigInt local, including loop backedges and proven return
representations of direct calls. Signed width bounds propagate through
constructors, copies, arithmetic, bitwise operators and shifts. Nonnegative facts
propagate independently, allowing a nonnegative AND operand to bound the result
even when the other operand has arbitrary precision. Variable shifts use the
count's proven range to bound any leftward growth; right shifts with nonnegative
counts preserve the operand's width. Their native operation handles reversed
direction and clamps the instruction count before shifting, so LLVM never sees
an overshift. Range proofs let it remove those guards when unnecessary.
Range-proven arithmetic also stays native when its result is returned, stored
or consumed by boxed code; materialization occurs at that boundary.
`bigint_native_escape.ts` checks these consumers, zero divisors, signed overflow
and arbitrary-width fallback.
`bigint_dynamic_shift.ts` checks masked counts, negative counts, wide operands,
large shrinking shifts, snapshots and allocation-limit exceptions.
`bigint_dynamic_shift_native.ts` consumes both integer words and full BigInt
results to exercise native shifts and their materialized outputs.
Cached literals retain their signed width through 128 bits. The integer pass
reads the same parsed values as constant propagation, while uses requiring a
BigInt retain the persistent object. Constant branches and copies keep their
boxed value beside its integer words, so choosing between literals does not
allocate a replacement. Multiplication needs one less bit when either operand
is nonnegative: only two signed minima can produce the extra positive bit.
`bigint_literal_promotion.ts` checks masks, products, constant merges, escaping
values and the signed 128-bit boundary; `bigintmask.ts` measures a bounded
multiply/add/mask recurrence.
A forward interval analysis also follows BigInt values through branches and
loop backedges. Comparisons narrow each successor's ranges; growing endpoints
widen to signed powers of two, and arithmetic that may exceed signed 128 bits
loses its bound. Every reachable definition contributes to a local's storage
proof. This admits guarded induction variables without assuming that a step
cannot overshoot the guard. `bigint_guarded_loop.ts` checks changing steps,
arbitrary-width assignments, descending counters and exceptional exits.
The Number widths used at BigInt conversions include direct-call return
summaries. A proven 32-bit return therefore bounds subsequent wide BigInt
arithmetic even when the function cannot be inlined.
`bigint_number_return_width.ts` checks signed and unsigned returns, side effects,
wide products and escaping results; its code-generation test requires native
multiplication rather than a boxed runtime call.
Proven Number return widths are also published as LLVM return-range attributes
on integer-return definitions. Callers can use those bounds before inlining,
including when the callee belongs to another backend shard. Unknown/full-width
results and floating-point ABIs receive no integer range.
`number_return_ranges.ts` covers all-return bounds, mutation, captured values,
indirect calls and strict-f64 behavior.
Synchronous functions whose every BigInt return fits a signed or unsigned word
have a native integer-return body. Direct calls use that body; an original-name
pointer-return wrapper preserves function references and virtual dispatch.
Boxing occurs only on successful call edges and can disappear when the caller
consumes integer words. Mixed signed/unsigned ranges and unbounded returns retain
their pointer ABI. `bigint_word_return.ts` covers boundaries, wide inputs,
indirect calls, virtual methods, discarded results and exceptional exits.
The return summary also consumes proven arithmetic ranges, rather than only
recognizing BigInt constructors and copies. A bounded quotient can therefore
cross a call as a word without an explicit wrapping operation in the source.
BigInt parameters observed exclusively through their low 64-bit limb can also
use a native argument ABI. Every other use, parameter mutation, capture or
unsupported callable layout prevents this projection. Original-name wrappers
preserve indirect calls and extract the limb from arbitrary-width signed inputs;
direct callers extract it before calling the native body. Existing promotion
then removes redundant caller-side boxes. Constructors retain their original
identity for field-lifetime analysis. `bigint_word_arguments.ts` checks wide and
negative inputs, mixed parameter types, function references, discarded results,
constructor field replacement and exceptional exits.
BigInt-to-Number consumers also request integer promotion. Values proven to fit
signed 64 bits convert directly from their native word with one signed
integer-to-double conversion. Nonnegative constructor inputs retain their
narrower Number storage bounds, including masked and shifted values. Wider
unsigned or multiword inputs keep the canonical BigInt conversion rather than
rounding separate limbs. `bigint_number_conversion.ts` covers both native and
runtime paths, rounding boundaries, mutation and arbitrary-width inputs.
Inlining can expose global reads and field accesses while retaining their
evaluation order. `bigint_global_loop.ts` checks mutable globals and wide inputs.
Single-store globals initialized in an unconditional, acyclic prefix are
propagated into their readers before range analysis. Analyzed synchronous calls
may build tables or run local loops without hiding subsequent scalar constants.
Their transitive global reads prevent propagating a value observed before its
store. Opaque calls, recursive call graphs, handlers, suspension and branches
in the initializer remain barriers; worker bodies disable this proof. Mutable
globals retain their loads. `bigint_global_constants.ts`,
`initializer_constant_ranges.ts` and MIR unit tests cover these boundaries.
Field mutability is recorded before inlining moves constructor stores into
callers. Immutable aliases of held parameters retain the same field-borrow
lifetime proof; reassigned aliases, mutable fields, cells and suspending bodies
do not. `bigint_inline_field_borrow.ts` checks callbacks, real mutation and
escaping wide values, while its code-generation test requires retain/release
elimination only for immutable fields. Constructors retain owning field reads:
their initialization stores are exempt from the mutation summary, but can still
replace a field during construction. `constructor_field_lifetime.ts` checks
direct reads, inlined accessors and base/derived construction with heap BigInts.
A local whose definitions fit 64 bits retains one integer word, deriving its sign or zero
extension at each use so a separate high-word loop variable cannot hide that
relationship from LLVM. Wider values through signed 128 bits retain two words.
Nonnegative signed-word constants fit both signed and unsigned words. That
overlap survives copies and function returns, so merging them with unsigned
values does not force a wider representation.
Conflicting constants prevent value-specific proofs but can share a width
bound. Uninitialized reads, captured mutable cells and unbounded definitions
prevent the corresponding representation proof.

Promotion follows demand from integer-word reads and comparisons through the
operations producing their operands. Bounded comparisons use signed 128-bit
ordering with each operand's sign or zero extension, so unsigned 64-bit values
retain their order above the signed maximum. LLVM reduces these comparisons to
one word when the proven extensions permit it. The ordering result uses a
machine word independently of operand width, allowing comparisons against zero
to simplify to the original predicate. `bigint_native_comparison.ts`
checks all relational operators at signed and unsigned boundaries, wide
intermediates, and comparisons with unbounded inputs.
Native division and remainder require a proof that signed overflow cannot
occur and preserve division-by-zero exceptions through the original unwind edge.
When both operands fit signed 64 bits, division uses that machine width. A divisor
of negative one uses the wide expression so negating the minimum integer remains
exact; all other nonzero divisors cannot overflow the narrow operation.
When both operands are proven nonnegative, division and remainder retain that
fact as unsigned integer operations. Values through unsigned 64 bits use one
machine word, including values above the signed maximum; wider operands use
unsigned 128-bit arithmetic. No negative-one overflow check is needed in this
case, but the original zero-divisor exception and unwind edge remain.
Dominating branch facts are queried at the division itself; a signed local can
use unsigned division on its positive branch without changing its representation
on other paths. Proven constant branches are removed before subsequent analyses,
including exception paths whose divisor is known nonzero.
A wide dividend with a proven machine-word, nonconstant divisor retains that
divisor width in MIR. On x86-64, unsigned magnitudes use `divq`: a high word at
least as large as the divisor is first reduced with word division, preserving
the full 128-bit quotient and preventing instruction overflow. Signed operations
restore the quotient or remainder sign after exact magnitude division. Other
architectures retain LLVM's wide division. Constant divisors remain visible to
LLVM's strength reduction, including constants discovered after inlining via
`llvm.is.constant`. `bigint_word_divisor.ts` checks signs, zero, full-width
quotients and arbitrary-width source inputs; code-generation tests distinguish
the output architecture from the compiler's host.
The hardware-specific operation is retained only outside cycles or where the
division result participates in a recurrence. Independent loop divisions stay
as LLVM integer operations so the backend can vectorize surrounding arithmetic;
inline assembly would block that vectorization. `bigint_division_loops.ts`
checks independent and recurrent loops, wide inputs and zero-divisor exits.
`bigint_unsigned_division.ts` checks both word boundaries, wide intermediates,
escaping results, zero divisors and loops that change sign. The numeric
code-generation test also requires unsigned division and remainder at both
widths, so correct output alone cannot hide lost width information.
Uses requiring an ordinary BigInt materialize its canonical representation at
that use, including wide results, so escaping copies remain independent of later
assignments. Values used only as ordinary BigInts retain their storage.
`bigint_scalar.ts` exercises overflow, loops, escaping copies and exceptions.
`bigint_wrappers.ts` covers nested calls, method wrappers and exception ordering.
`bigint_wide_arithmetic.ts` covers wide intermediates, changing shifts, captured
values, signed division and remainder, and arbitrary-width inputs.
`bigint_narrow_division.ts` checks machine-width boundaries, escaping quotients,
reassignment and zero-divisor exceptions against Node.
`bigint_unsigned_merge.ts` covers the overlapping range, signed and unsigned
accumulators, and branches that genuinely require both ranges.

After bounded inlining, MIR versions small single-entry loops whose header
combines a varying predicate with a loop-invariant numeric comparison. Expanding
calls first avoids charging the inlining budget twice for cloned loop arms.
Only initialized, unboxed primitive operands with no writes in the loop can be
hoisted. Each version keeps the original locals, side effects and unwind exits;
only the boolean combination is specialized. Internal handlers, suspension,
multiple entries and large regions retain their original control flow.
`number_invariant_loop.ts` checks boundary values, mutated and captured limits,
outer variables, unusual starts, early exits and exceptions.

At `-O3`, generated modules use a 200-unit budget for LLVM's pre-link loop
unswitching. This hoists invariant Number boundary checks before early
vectorization can obscure integer reductions. The pass option belongs to
program-object compilation; runtime compilation and linking retain their own
flags. `number_loop_bounds.ts` covers fractional and nonfinite limits, early
exits, and a limit changed through a captured variable.
The same program-only pipeline enables LLVM's ordered floating-point
reductions. Independent inputs can be evaluated in vector lanes, but each
addition still consumes the previous accumulator in source order. No
reassociation or fast-math flags are added. `number_ordered_reduction.ts` checks
cancellation, signed zero, subnormals, overflow, infinities and NaNs, including
vector tails and empty loops.
When a program is split into backend modules, bounded small callees are imported
with `available_externally` linkage before LLVM optimization. This preserves
pre-link inlining and vectorization without emitting a second function or global
definition. Transitive references keep their original symbol identities; imports
have instruction and byte budgets, while explicit `alwaysinline` helpers remain
visible. Modules containing block addresses stay whole. Shard unit tests cover
transitive private dependencies, identity, import limits and aggregate signatures.
On WebAssembly, binary16 loads decode their sign, exponent and significand
before widening through binary32. Every binary16 value is exactly representable
there, including subnormals; applying the sign as bits preserves negative zero.
This avoids LLVM's vector-half legalization passing an i64 to a conversion
helper whose Wasm ABI takes i32, without disabling ordered reductions.
`float16_ordered_reduction.ts` checks all 65,536 bit patterns against DataView
and reductions spanning finite values, signed zero, infinities and NaNs.

`BigInt(number)` uses the integer constructor when representation selection has
already proved the number integral and representable in an `i64`. Booleans use
the same conversion after widening to zero or one. Floating-point inputs retain
the full finite-integer validation and arbitrary-magnitude conversion.

Constant propagation evaluates proven BigInt operands with arbitrary-precision
arithmetic in the compiler. Conflicting assignments, parameters and reads that
can precede initialization prevent a constant proof. Division by zero and invalid
number conversions remain throwing runtime operations. Folded large values use
the existing persistent literal slots. Evaluation is limited to a million bits
per value to bound compilation work; larger computations remain runtime work.
`bigint_constants.ts` checks signed arithmetic, wide values, changing loop state,
branches and side effects against Node.

## Representation selection: `number` is not always `double`

TypeScript has one numeric type and it means IEEE-754 double. Most `number`s in
real code are integers: loop counters, array indices, lengths, sizes, IDs.
Holding those as `i64` removes a `sitofp`/`fptosi` pair from every array index,
lets `getelementptr` fold the index arithmetic into the addressing mode, and
lets LLVM's induction-variable machinery recognise the loop at all.

`Math.imul` keeps integer arguments in their selected representation and shares
the bitwise operators' wrapping conversion for floating-point inputs. Both
operands are truncated to 32 bits before multiplication, so large inputs cannot
overflow the intermediate product. `math_imul.ts` checks large finite values,
fractions, nonfinite values and argument evaluation order.

Integer locals use 8-, 16- or 32-bit storage when every assignment fits that
signed or unsigned range. Bounds propagate through copies, arithmetic, masks and
explicit truncation, including loop backedges and direct function returns. Reads extend to the existing
logical representation; function signatures and aggregate layouts keep theirs.
This exposes wrapping reductions to LLVM's vectorizer instead of carrying a
masked 64-bit accumulator. `number_storage.ts` covers range boundaries, mixed
signedness, widening assignments, escaping values, captures and suspension.
Known zero and one bits also propagate through native integer limbs, masks,
constant shifts and truncations. Signed extension remains distinct from zero
extension. BigInt-to-Number conversion retains its proven signed width, allowing
subsequent integer consumers to use that proof instead of treating the converted
value as an unrestricted double. `bigint_number_division.ts` checks bounded
shifted and masked inputs with zero, negative and boundary divisors.

A `%` or `%=` the representation fixpoint below does not make an integer keeps
a floating-point result, because integer inputs can produce NaN or negative
zero. A wrapping integer conversion can discard those
distinctions. Within a basic block, exact integer operands below 2^53 allow that
conversion of division or remainder to use native integer arithmetic. Copies and
`Math.trunc` preserve the conversion fact; reassignment invalidates facts that
depend on the changed value. A zero divisor produces the conversion's zero
without executing an invalid integer division. `number_integer_conversion.ts`
checks these cases alongside fractional inputs and separately observed results.
Operands that fit signed 32 bits use 32-bit instructions. Division by negative
one uses a safe divisor and corrects the sign after widening, preserving the
positive result of `-2147483648 / -1`. Remainder branches around the instruction
for divisors zero and negative one, returning zero in both cases. This exposes
the exceptional cases to LLVM's loop vectorizer without changing the divisor
on the ordinary path. The conversion fixture also checks catch and finally
blocks around these operations.

Exact integer values held as doubles can also feed integer consumers across
branches. Constant folding runs before range analysis so constant nonzero divisors
are available to the proof. Bounds below 2^53 follow casts, copies, negation,
addition, subtraction, multiplication and remainder with a proven nonzero constant
divisor. A corresponding integer local is updated at each assignment and copied
with the value. This preserves snapshots across reassignment and leaves ordinary
floating-point reads, including negative zero, intact. Proven `BigInt(number)`
conversions then use the integer constructor. `number_exact_conversion.ts` covers
function returns, branches, snapshots and conversions that must still throw.

Finite intervals follow integer widths, casts, copies, arithmetic, absolute
values and min/max. Arithmetic endpoints round outward to powers of two,
giving cyclic definitions a finite domain. Large integer constants enclose
the bits a double cannot represent. Integer overflow and division by a range
containing zero prevent refinement. When both min/max operands are finite and
at least one excludes zero, `minimum`/`maximum` can become `minnum`/`maxnum`:
neither NaN handling nor a signed-zero tie can distinguish them. Other calls
retain the full JavaScript semantics. `math_minmax_ranges.ts` checks finite
inputs, exceptional branches, overflow, underflow, captured mutation and zero
signs; an integer cancellation test checks precision beyond 53 bits.

The existing dead-code pass removes unused scalar arithmetic and value
intrinsics after conversion lowering. Argument calls remain separate statements,
so their effects survive even when their arithmetic results are unused. Throwing
BigInt operations retain their unwind edges.

Ordering an integer against a double uses an integer boundary for the double,
including its rounding interval beyond 2^53. This lets LLVM move the boundary
calculation out of loops with invariant limits and recognize integer induction.
The runtime declarations record that the boundary and wrapping conversions
terminate without memory effects, so this motion also works before runtime LTO.
NaN, infinities and the ends of the signed 64-bit range preserve the comparison
against the integer converted to double. `number_comparison.ts` compares all four
orderings, in both operand orders, against that explicit conversion.

`crates/tsllvm/src/infer/repr.rs` decides this with a demotion fixpoint. Every
`number`-typed variable, parameter, return value and class field starts
optimistic at `Repr::Int`. Anything that can produce a non-integral value
demotes its destination to `Repr::F64`:

| construct | result |
|---|---|
| integral literal, `&` `\|` `^` `<<` `>>`, `.length`, `Date.now()` | `Int` |
| `Math.floor/ceil/round/trunc/imul/sign` | `Int` |
| `+` `-` | `Int` if both operands are, else `F64` |
| `*` | the same, where no `-0` can arise or none can be seen |
| `%` | `Int` over integers by a constant other than `0` and `-1`, where no `-0` can be seen |
| `/`, `**`, non-integral literal, `Math.sqrt` and friends | `F64` |

Negative zero is the other value an integer cannot hold. `0 * -5`, `-6 % 3`
and `-x` at zero answer `-0`, which prints as `-0`, divides into `-Infinity`
and is not `Object.is` to `0`, so each of those operators is an integer only
where the sign cannot arise or where nothing reading the result can tell. A
positive constant factor and a square cannot answer `-0` from an integer. A
comparison, a bitwise operator, a truthiness test, an index, a string
conversion and a discarded value are all blind to it, and so is either side of
a sum whose other side is an integer, `x + -0` being `x` for every `x` but
`-0`. Blindness passes down through arithmetic, since an operand's sign of zero
only ever reaches the result's. A `let` or `const` is blind while every read of
it is, which each round assumes and then checks: a read that is not blind, or
one no walk reached, marks the binding for good and costs another round. That
is JavaScriptCore's negative-zero propagation done ahead of time, without a
deoptimisation to fall back on, and it is what makes `sum += i % 1000` an
integer loop LLVM vectorises. `tests/conformance/negative_zero_arithmetic.ts`
pins each case against node; before it, `0 * -5` held in an integer printed
`0`.

Demotion propagates through assignments, arguments and returns until nothing
changes. Because demotion is monotone the fixpoint terminates; 64 rounds is the
cap and no real program has come near it. Two things run inside each round
beside the walk. Every implementation of a virtual slot is reached through one
function pointer, so `unify_virtual_reprs` makes them agree on how a `number`
is passed and returned. And a generic body is walked once per instantiation
under the scope it was typed in, because two instantiations of one declaration
may hold a number differently ([generics.md](generics.md)).

The propagation is interprocedural, which is what makes recursion work:

```
$ tsllvm build --show-repr benchmarks/suite/05_fibonacci.ts
  let N                    i64
  let result               i64
  fn  fib                  (i64) -> i64
```

`fib` is compiled as `define i64 @fib(i64)`, the same signature a Rust or C
programmer would have written by hand. That single fact is most of the gap
between 253 ms and 600 ms on `fibonacci`.

**The tradeoff, stated plainly.** Above 2^53 an `f64` cannot represent
consecutive integers and an `i64` can, so the two disagree.
`tests/divergent/int_edge.ts` is a program that exercises exactly this, and
`just conformance` asserts that it *does* diverge by default and that
`--strict-f64` reproduces node's answer exactly. Every other program in the
suite is bit-identical either way. This is the same tradeoff every AOT
TypeScript compiler makes; the flag is there so the choice is the program's.

The other side of the same soundness line is what stays a double. `from` in a
parallel kernel comes out of `Math.floor`, whose argument there is a division
and so a double, and `Math.floor` of a double is only an `i64` if it fits one:
`Math.floor(1e300)` does not. Choosing `Repr::Int` for it would answer a wrong
finite number where the 2^53 divergence this project does document answers a
rounded one. On `benchmarks/threads/map.ts` an `i64` counter was measured at
789M instructions against 837M, 6% of the instructions and nothing at all on
the clock, the kernel being bound on `sqrt` latency and 43 ms either way. Six
percent on a benchmark that does not move is not worth a new class of wrong
answer, so the counter stays a double.

### Array elements are one bit for the whole program

`Analysis::num_elem` is the choice between `i64` and `double` for a `number` in
an array's payload, and it is one choice for the program. `number[]` is one
type, so a function taking one sees every array in the program and two of them
cannot disagree. That rules out making the representation a property of the
allocation site, which would turn an ordinary assignment between two sites into
a type error. It is `Int` until the first store the fixpoint cannot prove
integral and `F64` for the rest of the compilation, so one fractional array
slows every array, which is the price of never having to ask whether two of
them agree.

Any one of these costs every array its integer payload.

- A fractional literal in an array, or `a[i] = 0.5`, or `a[i] /= 2`.
- `map` whose callback is not provably integral, including any callback named
  rather than written at the call site, since nothing can see its body.
- A literal past 2^53, where a double no longer names every integer.
- Snapshotting a `Map`, a `Set` or an iterator that holds numbers, because the
  runtime fills those arrays from raw eight-byte slots. A `for...of` or a
  `forEach` over a table is not a snapshot, as the next section says, so a
  program that only walks its sets keeps its integer arrays.
- `Object.values` over a layout with a number field.

When a benchmark is unexpectedly slow, count the remainders first:
`tsllvm build --emit llvm-ir --unchecked-index f.ts | grep -c ts_num_rem`. A
call to `ts_num_rem` is a `%` on doubles, `fmod` behind a whole-number fast
path; the same expression over integer elements is an `srem`.
`tests/conformance/int_arrays.ts` is the file that must keep its integer
payload, and `float_arrays.ts` is where each cause above is pinned against a
real engine. If a change makes `int_arrays.ts` emit a `ts_num_rem`, something
started demoting that should not.

**A missed demotion is a wrong answer, not a slow one.** Two guards make it a
compile error instead. `elem_convert` in `crates/tsllvm/src/build/expr.rs`
refuses to round a double into an integer element and names the expression,
where truncating would answer `a[0] = 0.5; a[0]` with `0`. `runtime_array`
beside it refuses to hand back an array the runtime filled with doubles while
the program holds its elements as integers. Anything new that writes a payload
or snapshots one goes through those two.

**A structural layout's number fields are doubles**, whatever the fixpoint
found for them. `finish_layouts` in `crates/tsllvm/src/infer/decl.rs` sets
every field of every `Shape` to `F64` after the fixpoint, so the fixpoint's
answer for an object literal, an interface or a record is thrown away. Two
things hold it there. The runtime fills some shapes itself, `process.cpuUsage`
and `memoryUsage` among them, and writes doubles at the offsets the layout
gives, with the lowerings that read those fields written against `F64`; and
two layouts related by the prefix rule share their leading fields' offsets,
so the shared fields would have to agree. Neither is a wall: the first is a
set of shapes the api table and the `Custom` lowerings could name, and the
second a join across the pairs the relation records. Until that is done, a
loop over records with number fields converts on every read and write, which
is what `cvttsd2si` on a field load in a profile is; a class with the same
fields keeps its integers.

**The closure ABI is doubles and cannot change.** A function value carries no
representation in its type, so two closures reaching one indirect call have to
agree. What makes an integer callback parameter sound is `feed_callback` in
`repr.rs`: the one caller is a loop the compiler wrote, and it proves the
double arriving is integral before the lambda's prologue narrows it on entry.
A callback the fixpoint cannot see, one named rather than written at the call,
gets no such proof and demotes the payload.

The same holds on the other side of that boundary, and it was not held. A
named function's integer parameter is a claim about every caller, and the
fixpoint counted only the calls that name it. Its thunk, a witness entry
over its class, `bind`, `call` and `map(f)` all hand it whatever double the
caller has, and narrowing that on the way in turned `[1.5, 2.5].map(twice)`
into `[2, 4]` with no refusal. A function read where a value is wanted, a
method read off an instance or a class, and every method a view can reach
take their numbers as doubles now (`widen_entry`, `widen_viewed_methods`).
A function only ever called by name keeps its integers, and the IR of such
a program is unchanged. `tests/conformance/fraction_through_function_value.ts`.

**It ends with the count the caller wrote**, one `i64` after the parameters and
the one thing on it that is not a double. A closure is reached through a
pointer, so the call site is the only side that knows what the program actually
passed, and two things need to know: a body with a default, which used to read
the zero the call site padded with and so was refused outright, and
`arguments`, which is what `dual` in Effect switches on. `Builder::closure_call`
is the only way to write one and `call_with` refuses a closure callee outright,
because a call that misses it puts an argument in the count's register:
`tsllvm:parallel`'s reducer was a hand-written `RValue::Call` that did exactly
that, so `verify` checks the last argument of every closure call as well. It
costs one register argument on the indirect path, which is the path that was
already paying for a pointer it could not see through; a direct call is
untouched. The runtime's own closure entries take it too, `ts_resolve_ptr` and
its four siblings being closures whose code is a C function, and the
sanitizer's function-type check is what says so when one is missed.

## A map lookup is the probe for the key the type names

`Map.get` was one runtime entry for every table, `ts_map_slot(m, kn, ks)`,
carrying both kinds of key and dispatching on the table's `key_kind` for the
hash and again for the comparison. Nothing inlined through it, and a
`Map<number, number>` with nothing dynamic in it was 2.84x bun's time on
`benchmarks/core/map_typed.ts` at 1.92x the instructions. What an engine does
here is specialise the storage by key type and inline the fast path at the
call, and that is what this is.

**The probe is chosen while compiling.** `MapKey` in
`crates/tsllvm/src/build/lower/collection.rs` is a key as the table's typed
entry points take it: an `i64`, a double, a string, a number or a string under
the tag a sum-keyed table holds that member at, or the general pair. Each
typed entry, `ts_map_slot_int` and its siblings in `runtime/collections.c`, is
the probe loop with that kind's hash and comparison written in and no test of
`key_kind`, small enough that the link-time pass puts it at the call site. A
number the program holds as an `i64` reaches the table as one; a store takes
the same route through `ts_map_set_int` and its siblings. A `Map<any, any>`,
which is what `instanceof` narrows an `unknown` to, still goes through the
general entry and `ts_map_slot_any_f64`, because the table behind that type may
be of any kind. A map whose type names either half was built with exactly
those operations, and nothing narrower ever stands in for one: the checker
refuses a `Map<number, number>` where a `Map<any, number>` is wanted, and that
refusal is the guarantee.

**The number hash is one multiply.** An integral key hashes as the integer,
which is what an `i64` key is without a conversion, and anything else as its
bits with one NaN. The mix is a fold and a multiply read from the top of the
product, since the low bits of `k * C` depend only on the low bits of `k`.
The multiply-fold over eight bytes it replaced was twenty instructions
including two 128-bit products. `runtime/tests/hash_test.c` holds the
distribution and the `-0` and NaN identities, and nothing at compile time
computes a number's hash, so nothing else has to agree with it.

**A sum-keyed table is probed by the member.** `Map<any, V>` holds a number
key as a cell under the sum's tag for numbers, and a lookup used to build the
cell it would have held, a cell allocated and freed per lookup. The number the
cell holds is copied into the entry beside it when it is added, so a probe by
a bare number compares the entry's own word under the tag, exactly as the
number-keyed probe does. The tag is a constant at the call where the type is
a sum, and found from the operations table without a loop where it is not.

**A lookup whose answer is consumed where it is read costs no count.** Two
rules in [refcount.md](refcount.md). A call to a lookup helper does not end an
element borrow, so `m.get(keys[i])` neither increments nor releases the string
the array holds. A value read out of a slot and narrowed in place borrows the
table, so `m.get(k) as number` on a `Map<K, any>` reads the number out of the
cell with no count on the cell.

**`m.get(k) ?? d` tests the slot.** Lowered apart, the lookup answers
`T | undefined` as a number's spare NaN and `??` tests for it, which the
optimiser cannot fold on the hit path because nothing tells it a stored number
is never the sentinel. `lookup_or` builds the two as one lookup whose absent
arm is `d`, for a map or a record whose values cannot be absent, and for a
cast over the lookup on a map whose values are `any`, where the narrowing is
done on the value the slot holds and an absence the cast allows is `d`. Where
the map is a `Map<any, any>`, the runtime reads the slot as a number by what
its values are, `ts_map_slot_read_number`, and answers a third spare NaN for
anything else, which is the cast's own failure.

**A walk over a `Map<any, any>` boxes by what the table holds.** The type is
what `instanceof` narrows an `unknown` to, and the table itself was made with
whatever it was made with: string keys, doubles, booleans, objects. A cursor
compiled for `any` reads a key as a tagged word, which a `TsString *` is not,
so `[...m.keys()]` answered `null` and a number key was a crash. The cursor,
the dense snapshots and the entry walk now take a `boxed` word saying which
halves the callback reads as `unknown`s, and box those by the table's own
kinds, `ts_map_iter_boxed` and `ts_map_walk_key_unknown` being the entries;
`Object.fromEntries` over one walks rather than copies. A typed table pays
nothing: the plain entries keep their signatures and the `unknown` layout
is handed over only where a boxed entry is reached.
`tests/conformance/collection_narrowed_iteration.ts`.

**A binding nothing writes keeps its narrowing.** Reading a flow-narrowed
`unknown` tested the tag again at every use, because `convert` cannot tell a
narrowed read from an `any` written where a type is wanted. A binding with no
write reference anywhere holds what its initialiser or argument made it, so
the test made where the program wrote it still holds, and the read takes the
value unguarded. A binding written anywhere keeps the test. So does one a
program's own `v is T` or `asserts v is T` narrowed, which
`Analysis::predicate_narrowed` records: `typeof`, `instanceof` and the rest
are tests the compiler wrote, and a guard the program wrote is a claim, so a
claim that is wrong has to throw at the read rather than read a number's cell
as a string. `tests/exit_status/lying_predicate.ts` is one that is wrong.

Measured with both compilers in the same rounds, `benchmarks/core`,
milliseconds of each program's own clock against bun 1.4.0:

| case | before | after | bun |
|---|---|---|---|
| map_typed | 18.2 | 3.4 | 6.2 |
| map_boxed_keys | 40.8 | 4.4 | 6.2 |
| map_boxed_values | 28.6 | 5.2 | 6.2 |
| map_dynamic | 43.2 | 6.1 | 6.3 |
| map_string_keys | 21.3 | 11.1 | 13.4 |

The same checksum in every row. What is left is `map_string_keys`, which is
bound by the cache rather than the instructions: a thousand strings each in
its own block, an index of sixteen kilobytes and entries of thirty-two, and
every lookup touching all three. A hash carried in the index word and a
narrower entry are the two things that would move it.

## A table is walked in place

`for (const [k, v] of m)` used to be three arrays: the keys, the values, and a
tuple built per entry to destructure, with every key taken twice on the way.
`for (const v of m.values())` was a snapshot and an iterator object over it,
and `forEach` was two snapshots and a loop. Each of those walked a copy, which
is also why an entry added during the walk was not visited: node visits it,
and the difference was written up as a divergence in `contract.md`.

The walk is now over the entries where they lie. `ts_map_walk_next` answers
the next live position at or after the one the loop carries, and
`ts_map_walk_kn`, `ts_map_walk_ks` and `ts_map_walk_val` are the three fields
of the entry there, each an interior pointer borrowing the table exactly as a
lookup's slot does. So what the body reads is a slot borrow: a body that only
asks questions of the key keeps no count on it, and a body that calls
anything else takes one. That is the same rule `m.get(k) as number` is under,
and the reason string questions such as `length`, `indexOf` and `startsWith`
now carry `READONLY` in the runtime table. The position rather than a pointer
is what the loop carries, so a `set` that grows the table between two turns
is a reload and an entry appended during the walk is reached, and
`ts_map_walk_open` and `ts_map_walk_close` bracket the loop so a `delete`
inside it tombstones rather than compacts. The close is a cleanup, which is
what makes a `return` from the body run it, and a pad after the body runs it
for a throw.

`for...of` over a `Map` or a `Set`, over `keys()`, `values()` or `entries()`
of one, the two `forEach`s, and the pair array `Object.entries`, `[...m]` and
a spread of `entries()` build all go through one emitter, `walk_table` in
`crates/tsllvm/src/build/lower/collection.rs`, with the binding, the callback
or the push as its body. The predicate that says a loop is one of these,
`api::map::walked`, is read by the representation pass too: a walked table
demotes nothing, because nothing is snapshotted, and what the loop binds is
the double the table holds. That is also what fixed `for (const x of set)`
over a `Set<number>` holding `0.5`, which bound an integer and read `0`; the
snapshot demoted the array element and left the binding alone. `for await`
keeps the snapshot, a walk that suspends being a different program from the
one node runs if another turn mutates the table meanwhile.

A view that is kept rather than walked, `const it = m.entries()`, is a cursor
over the same entries: `ts_map_iter_keys` and `ts_map_iter_values` are the
runtime's map cursor with a callback the builder writes once per table type
and view, `ts.iter.view.<n>`, which builds the typed element out of the
entry's three fields. The cursor counts what it has handed out, so a chain
that stops early, `it.take(2)`, seeks it back to the entry that many live
ones in, and a cursor that has run out stays done when the table grows,
which is node's rule. The same callback shape under `ts_map_iter` is what a
table inside an `unknown` was already walked with.

Measured by instructions retired on a program walking a twenty-thousand entry
map and set a hundred times each way, `w_mapiter` in the scratchpad, whole
process, bun's own start-up subtracted:

| | before | after | bun |
|---|---|---|---|
| instructions | 708 M | 356 M | 1,260 M |
| allocations, 500 turns of the leak probe | 45,508 | 12,508 | |

## Bounds-check elimination

Array element access used to be an opaque call into the runtime, which is about
the worst thing for a hot loop: the optimiser cannot hoist the length, cannot
hoist the data pointer, cannot keep the accumulator in a register, and
certainly cannot vectorise.

Access is inline IR. When the index cannot be proven in range the check is a
compare and a branch: under the default typing, where `a[i]` is `T | undefined`,
the out-of-range arm answers `undefined`, and under `--unchecked-index` it is a
branch to `ts_oob`, declared `cold noreturn`. When the index can be proven in
range there is no check at all and the access is a bare `getelementptr`.

The proof is `crates/tsllvm/src/infer/bce.rs`, which is purely syntactic and
runs before the type pass because whether `a[i]` has type `T` or
`T | undefined` depends on its answer. The shape it recognises:

```ts
for (let i = 0; i < a.length; i++) { ... a[i] ... }
```

with `i` starting at a non-negative integral literal, incremented by `i++`,
never assigned in the body, and `a` neither reassigned nor resized in the body
(no `push`, `pop`, or index store that could extend it). A call in the body
refuses the fact, because a call can reach any array the program holds and
shrink the one that bounds the loop; the exceptions are `Math`, `Number` and
the string methods, all of which answer from their arguments and leave every
receiver alone. Nested loops each get their own fact, which is why
`10_nested_loops` gets both `a[i]` and `a[j]` unchecked.

### A store at the bounded index cannot grow the array

Three facts follow from the same loop shape, and they are about the store
rather than the read. A store at the induction variable into the array that
bounds the loop cannot grow it, so the store skips `ts_array_ensure`; the
builder carries that as `no_grow`, which is what the store lowering consults.
A store at that index into some *other* array cannot grow it either, once a
test outside the loop says the array is at least as long as the bound.
`Analysis::loop_guards` records those arrays per loop, and `for_stmt` in
`crates/tsllvm/src/build/stmt.rs` emits the loop twice: one copy runs when the
guard holds and stores without the growth check, the other is the loop exactly
as written. And a call in the loop body refuses the fact, for the reason above.

A split loop is two lowerings of one body, and the two copies must stay the
same program: the only difference is `no_grow`. Anything that makes a lowering
depend on state carried between statements has to be reset the same way for
both copies. `tests/conformance/loop_guards.ts` is thirteen shapes, including
the ones that must not be guarded at all, and it is checked in both index
modes.

### A masked index is tested once

`a[i & mask]` is the ring buffer's and the hash table's read, and no loop
bound says anything about it. What does is the mask: `x & mask` for a mask
whose 32-bit form is not negative is never below zero and never past the mask,
so an array longer than the mask holds every index the loop can make. The
unswitch pass in `crates/tsllvm/src/inline/unswitch.rs` versions such a loop:
before it starts, a test that the array is there and longer than the mask
chooses a copy in which each test of that index is answered, whichever form it
took, the trap under `--unchecked-index` or the `undefined` arm otherwise.
Only a copy that cannot change the array's length is taken, which is a copy
with no call left in it: a call could reach the array. A store at the masked
index grows the array only through the call behind its own test, and that test
is answered in the copy, so `ring[i & 63] = p` is versioned with the reads.
The array is a local or a module binding the loop does not write, and the test
that it is there comes first because a function may run before the module has
made it. `benchmarks/core/array_reads.ts` went from 104.6M instructions to
58.2M and `dispatch/alloc` from 1.80G to 1.65G, and
`tests/conformance/masked_index.ts` covers a shorter array, an empty one, a
typed array, stores into both lengths, a loop that grows its array by a call
and one run before its array exists.

### A typed array's length written as a name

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
`len_facts_of` gathers the pairs over a whole body before any of it is walked,
because the top level is one body and the `const` in the third statement bounds
the loop in the tenth. A function body's facts are its own: a name a function
reads is a module binding, and the pass does not follow one to the statement
that wrote it.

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
that finds every route to a view's buffer including a destructuring, which is
more machinery than the fact is worth until something needs it.

`tests/conformance/typed_array_bounds.ts` pins the cases where the fact does
not hold: a bound that is a `const` and is not this array's length, a shorter
view written at the same index, a view over a buffer somebody else owns, a
bound that moves, and a function body whose facts are its own.

### A loop whose range is computed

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
guard already emits one, and `SliceGuard` in `crates/tsllvm/src/infer/mod.rs`
is that fact. The arrays it covers are the typed arrays whose length is under a
name, which is the fact the section above proves; an ordinary array's length
has no name the guard can test against.

What it needs that the growth guard does not is that the *type* of `data[i]`
stays what it was. The checker decides that once and both copies get it, so the
guard names the **accesses** rather than the arrays: `no_check` is a set of node
ids read where `no_grow` already is, the fast copy reads them without a test and
the slow copy reads them exactly as it did.

Measured on the same eight million doubles and twenty-four `Math.sqrt` steps,
with both loops in one program so the two are the same binary:

| | literal bounds | computed bounds |
|---|---|---|
| before | 163 ms | 322 ms |
| after | 163 ms | 160 ms |

The same checksum, and the disassembly goes from 24 `sqrtpd` to 48: both loops
vectorise now where only the first one did. The bounds branch was the whole of
it, exactly as it was for the literal shape.

**Both ends have to be plain names**, because the guard reads them again
outside the loop and an expression evaluated twice is a second effect. And the
comparison is made in each bound's own representation rather than a common one:
a `NaN` bound converted to an integer is poison, and an integer bound converted
to a double rounds above 2^53. `tests/conformance/slice_bounds.ts` pins every
way the range can fall outside, including both of those.

**It does not vectorise `benchmarks/threads/map.ts`**, and that was known before
it was written. Its kernel is a `parentPort` listener rather than a top level,
and its loop had three things in it rather than one: the bounds branch,
`@g.data` read from the module global every iteration, and an induction
variable that is a double.

The second turned out to be worse than a reload. `rc::stable_globals` asked
whether a binding's one assignment was in `main`, and a worker's module top
level is not `main`, so no worker binding was ever stable and no local holding
one could borrow it. Every read took a reference: a `ts_array_dup` and a
`ts_array_drop` per element of eight million. A worker's top level runs once
before anything else on that thread, exactly as `main` does, so it is an
initialiser too, and the program went from 1,244M instructions to 837M.

The third is the `Math.floor` soundness line in the section above, measured
and left alone. `tsllvm:parallel` reaches the same workload with none of the
three, its kernel being written by the compiler with an `i64` counter and the
array in a register, which is why that file is 21 ms and this one is 43
([threads.md](threads.md)).

## Escape analysis: `new` without the heap

```ts
for (let i = 0; i < N; i++) {
  const p = new Point(i, i + 1);
  sum = sum + p.x + p.y;
}
```

`p` never leaves the iteration. `crates/tsllvm/src/infer/escape.rs` marks a
`const x = new C(...)` as non-escaping when no use of `x` carries it out of the
frame, `Analysis::stack_new` holds the set by syntax node, and the builder then
gives the object an `alloca` in the entry block rather than a heap allocation.
LLVM's SROA promotes the fields to registers, the object disappears entirely,
and on this benchmark the induction-variable pass then closes the whole loop
into a formula.

Nominal class types are what make this cheap. Because a `Point` is not
structurally compatible with anything else and the set of operations that can
apply to it is closed and known, what happens to it is decidable by inspection
rather than by whole-program pointer analysis. The walk names every statement
and expression form it models, `try`, `switch`, `do/while`, labelled
statements and closures among them, and takes the conservative answer for the
rest, which is what makes adding a case to it safe.

### The same answer across a call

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

**An object literal is an answer built on the spot too.** `return { first,
second }` is a shape rather than a class, and the storage-taking variant
builds it into the caller's frame field by field, with the presence word
written after them. Only a literal written out in full qualifies, since a
spread or an accessor is not a literal that stores one field at a time. The frame
storage is `RValue::Object { on_stack: true }`, zeroed, on the same terms as
a frame object of a class. `benchmarks/core/generic_helpers.ts` is that
shape, and it was 6.7 ms against bun's 2.7 for an object read twice and
dropped; it is 2.6 now, and its plain twin without the type parameter went
from 8.0 to the same.

**An instantiation of a generic function is a body of its own.** The
summaries used to leave a generic declaration out, its instantiations being
bodies under names the declaration's summary is not filed under. Each
`FnInstance` is now a callable under the name the call sites resolve to,
walked under the scope the checker typed it in, so `pair<number>` is read
for what it does with numbers and `pair<string>` for what it does with
strings, and a call the checker resolved to one reads that one's summary
through `call_target`. The `.out` variant of an instance is emitted beside
it exactly as a plain function's is.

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

**A body that suspends is excluded.** A coroutine's locals are a heap frame and
an `alloca` does not survive the suspension that reads it back, so
`const p = new C(41)` before an `await` stays on the heap
([concurrency.md](concurrency.md)).

**A rest array the callee only reads is the caller's frame.** `...rest` packs
what a call is handed into an array, and `add(i, undefined, 1.25, 2.5)` built
one on the heap per call for a body that reads it once:
`benchmarks/core/rest_arguments.ts` was 15.8 ms against bun's 8.7. The rest
parameter is a candidate of the summary walk like any other argument, with
one more way out: a write through a member, an index store, an update or a
method call, because `push` and a store past the end grow a payload and a
payload in a frame cannot grow. A body that reads `arguments`, or suspends,
keeps its array on the heap too. Where the callee's summary says the array
neither leaves nor changes, the call is in `Analysis::stack_rest` and the
pack writes `RValue::Array { on_stack: true }`: the header and the payload are
`alloca`s, the header written once in the entry block with a count of zero,
which reads as persistent, so nothing counts or frees it. Only an array of
uncounted elements, since nothing releases what a frame array holds; a
`...names: string[]` stays on the heap. With the array in the frame the
callee inlines and the loop over two elements unrolls, and the row is 1.0 ms.

A rest typed as a tuple is the same site and packs `RValue::Tuple { on_stack:
true }`, an `alloca` of the tuple's layout behind a zeroed header, its
counted elements released where the local dies as a frame object's fields
are. `emit(name, ...args: Args<T, E>)` on a typed emitter is that call, once
per emit.

**`(...args: [A, B]) => R` is `(a: A, b: B) => R`.** TypeScript treats the two
as one type, and a generic `(...args: A) => void` instantiated at a tuple is
the first spelling: an emitter's typed listener list. Held as written, every
call through one built a tuple for the callee to take apart, and every
positional listener stored into it went through an adapter that did the
taking apart. `FnTy::spread_tuple_rest` holds a function *type* whose rest is
a tuple of required elements as the positional one, and a lambda whose rest
is such a tuple takes its parameters one by one and builds the tuple as its
body starts (`Lambda::spread_rest`, which an unannotated rest already used).
A tuple with an optional element stays packed, since its length is part of
what it says. A declared `function f(...args: [A, B])` keeps its packed entry
and is adapted where it is held as a value. Together with the frame tuple, a
typed `emit` went from 273 instructions to 218, against 206 for
`runtime/emitter.c`, and from 7.8 ns to 6.6 against its 7.0.

**A body that keeps its rest takes it over; the caller never copies.**
`f.apply(t, args)` used to copy `args` into a fresh heap array for every
call, which is how a call forwards its own arguments and so what every
emitter's `emit` does once per listener: a hand-written emitter ran 16.8 ns
an emit against node's 3.2. V8 forwards the caller's frame instead
(`ReduceCallOrConstructWithArrayLikeOrSpreadOfCreateArguments` in its
`js-call-reducer.cc`). Here the list is handed over as it is, with a second
reference held across the call (`ts_array_lend`), and the body on the far
side decides: one escape analysis proved neither keeps nor writes its rest
(`Analysis::rest_read_only`) reads it where it is, and every other one runs
`ts_array_own_rest` on entry, which keeps an array the caller holds alone on
the heap and copies anything else, a frame's or a lent one. A coroutine's
spawner always does, its frame outliving the call. That made the copy a
callee's cost paid only where the rest is kept, which is the cost a caller
building a fresh array had always paid; the hand-written emitter went to 7.4
ns and three listeners from 41 to 12.

**A call through a vtable slot keeps what any override keeps.** The program is
closed, so the overrides `method_impls` lists are all there are, and the
summary of the call is their join (`dispatched_summary`). Read as unknown, a
listener list with more than one instantiation made `emit`'s rest escape and
its caller allocate an array per emit.

**A closure that can reach no closure is in no cycle.** The cycle graph has one
node for every closure, so every closure was traced and every release of one
that did not reach zero offered it to the collector. A cycle through a closure
comes back to a closure, though, so one whose environment reaches none
(`Cyclic::closure_free`), in a program that gives no function a property, is
released by its count alone, as a closure the runtime builds already was.

**A call through a function value does what some body in the program does.**
`Effects` summarised one, and an `await`, as everything, so nothing read out
of a container survived a listener call uncounted. The program is closed, so
whichever body runs is one of its own, and the summary is now the union of
what every body does itself (`Effects::universe`), with a runtime helper that
runs program code contributing that code rather than everything. An array of
functions is keyed by its function type, an array at another one being a
copy, so an iterator shifting its resolvers is not an emitter's list. With
the element proven to stay where an owned array holds it
(`slot_borrow_group`, its container's own holder no longer part of the
proof), an emit calls each listener with no count taken: three listeners
went from 10.8 ns to 8.0.

**A number under a tag is held in the word where it can be.** An `unknown`,
or a sum with a `number` among its members, used to put every number in an
eight-byte cell, so a loop counter widened to `any` was an allocation and a
release per value. On a 64-bit target no pointer to user memory has the top
bit set, so a word with that bit set is an integer held inline: the value
above the tag, sixty bits of it, any integer below two to the fifty-second.
Anything else, `-0`, a fraction, `NaN`, keeps its cell, which every reader
still takes. `tsi_num_put` and `tsi_num_get` in `runtime/rt.h` are the C
half and `num_word` and `num_of_word` in the emitter the inline one; a
retain and a release ask the bit before the count, and the cycle walk never
followed a number. A 32-bit word has no bit to spare, so wasm keeps the cell.
The bump allocator's grain is eight bytes, so a cell's payload is not reliably
eight past a sixteen-byte boundary and the low bits could not carry the
distinction. A hand-written emitter's `any[]` emit went from 7.4 ns to 6.3,
three listeners from 12.3 to 9.8; reading a fractional value back out costs
two instructions more (`core/map_boxed_values`, 3%).

`benchmarks/values/written.ts` is all of that in one loop, and it runs in the
same 4 ms as the arithmetic with no objects in it, against 42 ms under node.
`benchmarks/values/` is the three programs beside it: the chain, the same
arithmetic with one object and no methods, and the same arithmetic with no
class at all. All three run in 4 ms and ask the runtime for nothing, which
`just values` asserts from the runtime's own `--stats` counter rather than from
a timing. A `grep -c 'call ptr @ts_alloc'` over the module does not read zero
for these programs, because the ordinary body of each method is still emitted
for the call sites that cannot hand storage over; nothing in these programs
reaches it, which is what the runtime count says.

**One object, one release of what it holds.** A frame object is named by more
than one local as soon as it is passed to anything, and the release of its
fields was placed per local rather than per object, so two of them let the same
fields go twice. The local the `new` was assigned to owns the object and every
other is an alias: it counts nothing and keeps the owner alive through
`LocalDecl::borrows`. It goes wrong as a count that drifts negative rather than
as a crash, so `just rc` is the only gate that sees it.

**One thing that looks like a gap and is not.** `acc = acc.add(x)` in a loop
keeps its answer on the heap, and it has to: the storage the caller would offer
is the local the receiver is read out of, so the callee would be writing the
object it is reading. Nothing about the analysis is stopping it, and nothing
should.

**A constructor that hands `this` out.** `this.mapper = new Mapper(this)` in a
constructor makes the new object reachable from something that outlives the
`new`, so neither the frame that ran `new` nor a caller's frame, through a
body that only answers fresh objects, can be where it lives. Constructors are
read for `keeps_this` like methods, under a key no call names, and a class
whose constructor chain keeps `this` is never a candidate. A body's fresh
answer is taken back after the summaries settle where the class it builds
turns out to keep `this`, since the two settle in different rounds. Before
this, a checker's inference context lived in the frame of the function that
made it while its mappers still pointed at it.
`tests/conformance/ctor_hands_out_this.ts` pins both shapes.

### What was tried instead

**Telling LLVM that `ts_alloc` is an allocator.** `allockind`, `allocsize` and
a `noalias` return, so its own dead-allocation elimination and alias analysis
would apply. Measured: no change, and the reason is structural rather than a
missing attribute. The object is handed to `ts_obj_release`, an opaque call, so
it is captured and neither dead-store elimination nor heap-to-stack promotion
will touch it; the latter lives in the Attributor and is not in the default
pipeline either. `allocsize` is also a lie here, the eight-byte header being
written in front of the pointer the call answers with.

**Partial escape analysis**, as GraalVM does it: an object that escapes on one
path is still scalar-replaced on the others and materialised at the branch that
needs it. It is the stronger answer, but it is a materialisation point per
branch and a state per path through the body, and none of that is needed for
anything above, where an object either escapes or does not. What it would add
is the value stored away on one path and only read on the others, which is
answered here by putting it on the heap for both.

**Scalar replacement** of numeric fields remains LLVM's job when placing the
object is enough. BigInt fields need an earlier step: their arithmetic has
already become runtime calls by the time LLVM's SROA sees the object. The MIR
inliner therefore exposes fields of a non-escaping, single-allocation class as
locals before integer promotion. Copies must all refer to that same allocation,
the allocation cannot lie in a cycle, and every field must be assigned before
its first read. Escaping aliases, inheritance, optional fields and unsupported
uses retain the object representation. Literal-initialized arithmetic
recurrences can then retain native words, while ordinary merges retain their
cached BigInts. `bigint_local_fields.ts` checks aliasing, multiple instances,
replacement, escaping objects, captured mutation and exceptional exits.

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

## Type-based alias analysis from the class hierarchy

Two accesses tagged with different TBAA nodes are promised never to alias. The
TypeScript type system hands that promise over for free: a `number[]` payload
buffer, an array header, a `%TsString`, and each `class` field are separate
allocations of unrelated types, and no expression in the subset can produce a
pointer that is two of those at once. So each gets its own node, written by
`tbaa` in `crates/tsllvm/src/emit.rs`:

```llvm
!1 = !{!"ts.array.header", !0}
!3 = !{!"ts.elem.double", !0}
!5 = !{!"ts.field.Point.0", !0}
```

This is what lets LICM hoist an array's length and data pointer out of a loop
that also writes elements. Without it, every store to `a[i]` might have
clobbered `a`'s own header, so the header had to be reloaded every iteration.

Two details decide the naming. A field's set is named by the class at the root
of its hierarchy and the field's index, not by the static type at the access.
A derived instance *is* a base instance, so `this.name` inside `Circle` and
`s.name` through a `Shape` are one address, and two sets there would let LLVM
reorder a write through one past a read through the other. And every access
through a typed array shares one set, `ts.elem.view`, because two views over
one buffer are the same bytes read at two widths and this metadata is a tree in
which siblings never alias. That costs reordering between two typed arrays of
different widths in one loop, and nothing in the ordinary case. It is more
precise than what it replaced: `number[]` at `Repr::F64` and `Float64Array`
both answered `ts.elem.double` and now do not, an `ArrayBuffer` never being
constructible over an ordinary array's payload.

## Top-level bindings are not module globals

A top-level `let` that no function body ever mentions has no reason to be a
module global; it becomes an `alloca` in `main`. This sounds cosmetic and is
not. A global is visible to every call, so a loop containing any call the
optimiser cannot see through, including the cold bounds-check failure path, had
to spill the accumulator to memory on every iteration. `17_loop_data_dependent`
went from 286 ms to 193 ms on this change alone.

`Analysis::captured` is the set of top-level symbols some function body reads
or writes; only those keep module scope. The ones that do can still be cheap to
read: `rc::stable_globals` names the module bindings assigned once, in the
initialiser, off any cycle, and a local that reads one borrows it rather than
counting it. A worker's top level counts as an initialiser for this, which is
the 1,244M to 837M above.

**A stable binding is read once per body.** A loop that reads one and also
makes a call reloaded it every turn, the call being free to have stored to
it as far as LLVM can tell, and reloaded the array's payload pointer behind
it. `rc::hoist_stable_loads` puts the one load in the entry block and a copy
where each read was, which holds because nothing but the initialiser can
run while the initialiser's store is still ahead: `main` and a worker's top
level are never re-entered. Not the initialiser itself, then, and not a
coroutine, whose entry is not one point; `f(); const g = [1]` with an
`await` inside `f` reads `g` after the store, and a read hoisted to where
`f` began would answer null. `tests/conformance/global_reads_across_init.ts`
is that program, with a generator beside it. Where the binding is frozen as
well, `apply_frozen_facts` marks every local naming it and the emitter keeps
the payload pointer in a slot of the body's own, written beside the read at
entry, so an index through the array is one load off it rather than two off
a header. `benchmarks/core/closure_calls.ts` retires 454.7M instructions
against 482.7M for it, and `any_calls.ts` 123.1M against 132.7M.

Neither is something LLVM's own metadata could have said. `!invariant.load`
promises the location holds one value at every point it is dereferenceable,
and a binding's slot holds null until its store; `llvm.invariant.start` is
read by LICM through the pointer's own use list, which it declines to walk
for a global. So the fact is applied where it is known, in the MIR.

**The fallback of a call through `any` is cold.** The thunk such a call goes
through tests each function type the program boxes and calls it directly,
and hands anything else to a body that adapts or throws. With that body an
ordinary callee, the register allocator of a loop around the call spilled
the loop's accumulator across every path, so `sum +=` was a store and a
reload a turn; `Body::cold` names it and the spill sits behind the cold call
alone. `any_calls.ts` went from 2.7 ms to 1.9 on the attribute alone,
against bun's 1.9, and to 1.5 with the read above.

**Loop alignment is a lottery, and is not a lever.** The 3.6 ms
`closure_calls.ts` measured against bun's 3.3 before the read above was
placement: the same seventeen instructions run in 98.7M cycles with the loop
aligned to a 64-byte line and 127.5M straddling one. Aligning every loop
moves the straddle rather than removing it, `any_calls.ts` losing 16% under
either 32 or 64 while `closure_calls.ts` gained 29% under 64 and nothing
under 32, so no build flag is set for it. Fewer instructions and a shorter
chain are what hold up; `perf stat -e cycles,instructions` on a pinned core
is how the two are told apart.

## Rope strings

`s = s + "x"` in a loop is quadratic with flat strings, because every step
copies the whole prefix. A `TsString` is either flat or an unflattened
concatenation of two others (with a view and a small inline form beside them),
so a concatenation is O(1) and the copy is paid once, when the bytes are
actually needed. `.length` never needs the bytes. Flattening and release are
both iterative along the left spine, because a string built by repeated
appending has unbounded depth and `split()` chains views; right children of a
rope are shallow and recurse.

`08_string_concat` went from 347 ms to under 1 ms. This is what V8's ConsString
and JSC's rope strings do, for the same reason.

### Indexing a string that is not ASCII

The bytes are UTF-8 and a program indexes in UTF-16 units, so for a string
that is not ASCII every `charCodeAt`, `slice` and `indexOf` is a conversion
between the two. A thread-local cursor serves a loop over one string in order
and nothing else, and it is off for a string other threads can see. A compiled
checker's scanner reading a source file shared with its parse threads walked
the file from its first byte on every index, and turning `indexOf`'s byte
answer back into units did the same: 25 times the instructions of checking
`lib.dom.d.ts`.

A long string that is not ASCII now carries, in the `left` slot only views and
ropes use, a table of where every 64th unit starts. An index is one load and at
most 64 units of walking, and a byte offset back to units is a binary search
over the same table. It is built the first time it is wanted, by whichever
thread asks, and published with a compare-and-swap; a published string has it
built before `publish` makes it persistent, since nothing may write to one
after. A cut through a surrogate pair keeps the lone half, as node does, which
the old byte-range slicing did not. `tests/conformance/string_units_non_ascii.ts`.

## Chain fusion

`a.map(f).filter(g).reduce(h, 0)` is three loops and two arrays nobody ever
sees. `crates/tsllvm/src/build/fuse.rs` builds the whole chain as one loop:
each adapter is a step inside the body rather than a loop of its own, a
`filter` that rejects jumps to the increment, and no intermediate array is
built, so a chain over ten million elements allocates once instead of three
times.

The adapters are `map` and `filter`; over an iterator, `take` and `drop` too.
The sinks are collecting into an array, `reduce`, `forEach`, and the four
searching sinks `some`, `every`, `find` and `findIndex`, which stop at the
first element the callback answers for and so need a way out of the loop rather
than running to the end; an iterator's `toArray` is the collecting sink written
out. One adapter and a collecting sink is already one loop, so a chain fuses
from two loops up.

**Fusing is only sound if the callbacks cannot observe one another**, because
unfused runs every `f` before any `g` and fused interleaves them. `pure_lambda`
decides that, deliberately narrowly: an inline arrow or function whose body
only reads and computes. A call inside it could do anything and an assignment
could be seen by the next adapter, so both rule it out, with one list of
exceptions in `pure_call`. Everything in `Math` but `random`, everything in
`Number`, and every method on `String.prototype` and `Number.prototype`
answers from its arguments and leaves its receiver alone. Allocating is not an
effect here, because no callback can observe another's allocation; reading the
clock or the random source is, since interleaving changes which value each
callback is handed. The receiver's type is what decides a call, because the
name alone says nothing: `push` on an array mutates and `padStart` on a string
does not. `tests/conformance/chains.ts` has the impure chain that must not
fuse at all.

**A fused callback is built where the call would have gone.** A callback whose
body is a single expression or a single `return` has its parameters bound to
the loop's own locals and its expression built in place. That removes the
closure, the call, and the widening the closure ABI would otherwise impose on
every element: a number crosses that boundary as a double, so an integer
payload would pay a conversion each way per element per link. `inlinable_shape`
is the one function that decides this, and `fused_chain` skips building a
closure for a callback it means to build in place and then expects that build
to succeed. The two share the one function so they cannot disagree. A
parameter the callback shares with a closure of its own lives in a cell, and
there is no cell here to share, so such a callback is called rather than built.

**A `filter` changes the index the next callback sees.** After a filter has
dropped something the index is the position in the filtered sequence, and that
is what `findIndex` answers with. `fused_chain` carries a counter per link past
the first, and the searching sinks carry their own.

**An iterator helper is lazy by specification**, so over an iterator the fused
loop is the semantics and not an optimisation over them. A chain over one fuses
whatever its callbacks do, with no two-loop minimum and no purity test, because
fusing is what makes `take` stop the callbacks in front of it, rather than a
rearrangement a callback could notice. The walk is over the dense snapshot
`ts_iter_rest` hands back, and the iterator itself is kept: where the chain
stops is where the iterator's own cursor belongs, so `it.take(2)` on four
elements leaves two, which `tests/conformance/iterators.ts` pins. `take` and
`drop` take their count once, before the loop, where node evaluates it too, and
a `NaN` or negative count is the specification's `RangeError` before the walk
starts.

What fusion and integer elements bought, measured by `benchmarks/micro/run.sh`
at a load average of 2.5 against node 26.8.1, the version `mise.toml` pins;
`was` is the same machine before any of this, inner-loop milliseconds, lower is
better:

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

The file rows were measured against node 22 before and the margin was much
larger, which was node's version rather than anything here: node 26 reads the
same eight megabytes in 106 ms where 22 took 200, and the two thousand small
reads in 116 where 22 took 175. Any comparison in this repository written
before the pin in `mise.toml` should be read as being against a slower node
than the one the gate now uses. The server's own table is in [io.md](io.md);
it is not in these units.

## A generator runs in the loop that made it

`for (const v of count(n))` over a `function*` is a frame, a generator object
and, every turn, `ts_gen_next` calling the body through a pointer, the body's
`ts_gen_yield` finding its generator through thread-local state and
`ts_gen_value` reading back the bits: four calls LLVM cannot see through, for
what C writes as one loop. `crates/tsllvm/src/generators.rs` copies the body
into the function that drives it instead. Each `yield` stores its value and
jumps into the loop body; the loop coming round again jumps through a switch
on which `yield` it was to the code after it. The frame, the object and the
calls are gone, and the two loops are one LLVM can optimise as it would the C.
`benchmarks/micro/genints.ts` went from 157M instructions to 27M, and from
13 ms to 5 ms against bun's 9.

It runs before inlining, which would take the ramp apart, before the split,
which would leave a state machine with nothing to copy, and before counting,
so what the body holds across a `yield` is an ordinary local live across the
loop body and released where it dies. It takes only what nothing can tell
apart. The generator object is read by one loop and nothing else, so a
generator stepped by hand keeps its object. The body has no `try`: breaking
out of a loop closes the generator, which runs a `finally`, and a copy with no
object has nothing to close. The body reads its frame for its arguments and
for nothing else, so a method, a closure and anything with `arguments` keep
theirs. A throw inside the body leaves by the edge the loop's `next()` had.
`tests/conformance/generator_in_place.ts` has each of those beside the shapes
that copy: several `yield`s, an early `return`, strings, objects and closures
handed out, a captured counter, a `break`, a throw from either side, nesting
and a loop inside an `async` body.

## A sort inlines the comparator written at the call

`a.sort((x, y) => x.score - y.score)` went through `qsort`, a call through a
pointer to `cmp_closure` which made a call through a pointer to the lambda,
at nine nanoseconds a comparison. The comparator is nearly always a lambda
written at the call, whose code the emitter names, so the call site hands
that address beside the closure it built for the environment.
`ts_array_sort_by` is a merge sort marked `always_inline`. The link-time pass
puts the sort at the call site, the comparison becomes a call to a known
function, and LLVM inlines that too. Insertion sort orders runs of sixteen
and a bottom-up merge over a scratch buffer joins them, which is the stable
sort the standard requires. A comparator that is a value rather than a lambda
calls the closure's own code, and a boolean payload, being a byte, takes the
general sort. Two hundred thousand numbers and two hundred thousand records
sorted five times each went from 222 ms to 139 against bun's 261.

An integer payload now survives a sort as well. `cmp_closure` used to hand
the raw payload to a comparator whose ABI is doubles, so a comparator demoted
every array in the program; both sorts convert an `i64` element to the
double the closure takes.

## The calling convention, and what it costs a tail call

An argument is borrowed: the caller holds it for the whole call and its own
release lands where the call returns, so the callee needs no reference of its
own unless it keeps the value somewhere that outlives the call. That is
`rc::mark_borrowed_params`, and before it every counted parameter was
incremented on entry: on `09_method_calls`, ten million calls to a one-line
method, that was 15 ms against 0. The move rule is the other half: a value read
for the last time is moved into whatever consumes it, so `x = y` no longer
takes an increment and a release that cancel ([refcount.md](refcount.md)).

Numeric tail recursion is a loop, for free: nothing is emitted after the call,
so LLVM's TailCallElim turns it into one. A thirty-million-deep
`walk(n - 1, acc + (n % 7))` runs in 32 ms with no self-call left in the
assembly, where node throws `RangeError: Maximum call stack size exceeded`.

A counted argument stops it dead:

```llvm
%t14 = tail call ptr @ts.build(i64 %t7, ptr %t9)
tail call void @ts_str_drop(ptr %t9)      ; the caller's release, after the call
```

Because the caller releases afterwards, a recursive call with a string or an
array accumulator is not in tail position and blows the stack at a couple of
hundred thousand frames. Perceus's answer is an owned parameter: an argument
that dies at the call is handed over rather than lent, and the callee releases
it. Then nothing follows the call and the elimination fires, and the same
change removes a release from every call site whose argument dies there, not
only the recursive ones. `produces_owned` describes the borrowing convention in
one place and `last_read_move` finds the dying read; what is not built is the
callee's side and how a function called both ways is compiled. It is in the
closing section.

### A store hands over the reference it was given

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

`benchmarks/dispatch/alloc.ts` is 55 ms against 63, `poly` 58 against 67 and
`field_mono` 42 against 73. `tests/conformance/store_ownership.ts` is one case
per way of breaking it.

### An assignment written as a statement answers with nothing

JavaScript says `a[i] = v` answers `v`, and the place is where that answer is
read from. Written as a statement nobody reads it, and reading it anyway is a
load sitting on the store that had just been made, which is a dependency a loop
cannot hide. For a counted element it is also a retain and a release with
nothing between them. `field_mono` is 46 ms against 73 on this alone.

### An element borrowed for a straight run

`const p = ps[i]` reads a pointer the array already holds. Counting it costs an
increment and a release per turn of the loop around it and buys nothing while
the array is alive and still holds that element, so `rc::mark_element_borrows`
drops the count. What makes that false is the array losing the element while
the borrow is live, which is a store through an index or any call, since a call
may pop, splice or reassign; and so does storing, passing or returning the
borrow itself. The rule therefore asks for a straight run of statements in one
block with neither in it, which is narrow on purpose: it is the shape a hot
loop has and the shape whose proof is one sentence. `--rc-check` poisons a
freed block, so a borrow that outlived its element traps rather than reading
rubbish, and `tests/conformance/element_borrows.ts` is six ways of taking the
element away, compiled with the poison on.

## A call that never happens does not cost the loop around it

`devirt.rs` turns a call through a closure whose type at most three lambdas
in the program make into a test of the code pointer against each and a direct
call to the one it is, which LLVM then inlines, with the indirect call kept
behind the tests for a value that came from anywhere else. Three and not one
because a named function passed where a lambda of the same signature also
goes is the ordinary case, and one test too few left every call indirect: a
loop over such calls ran 19 ms, and 2.5 with the second test. That fallback is marked `unlikely` and the branch to
it weighted against it, and what the weight buys is where the spill goes: a
`number` accumulator is a double, every XMM register is clobbered by a call,
and with the weight the allocator spills it around the fallback alone rather
than keeping it in memory for every iteration.

It could only do that for a `call`. A value live across an `invoke` is one
LLVM's register allocator will not split around it, and two things made every
call an `invoke`: the program's top level inlined into `main`, whose
catch-all then covered it, and a coroutine body that was its own catch-all.
Both are now a frame of their own under a caller holding the catch-all, which
[unwinding.md](unwinding.md) has. `benchmarks/core/closure_calls.ts` went from
10.9 ms to 2.5 against bun's 3.3, `any_calls` from 6.5 to 1.5 against 1.9,
and the same loop inside an `async` function from 10.9 to 2.6.

A `try` inside the loop brings the invoke back, and with it the same range:
the double is live into the pad, and a value live across an invoke and into
its pad is in one place on both edges, which with no callee-saved XMM
register is the stack, everywhere the value lives. Unswitching the
devirtualised call gave the fast path a loop of its own and it still paid a
store and a reload a turn. `rc::pin_handler_doubles` hands the pad each such
double through a stack slot it reads with a volatile load, written right
before each call that can reach it, so the value is no longer live into the
pad and the allocator splits it; a call that cannot unwind loses its edge
first, or LLVM hoists the two stores above the branch and into the fast loop.
A loop over an opaque closure inside a `try` went from 22 ms to 6 against
bun's 8, and `tests/conformance/catch_reads_loop_doubles.ts` holds that each
handler reads the value the call threw at.

## A capture nothing writes is a copy

A variable a closure captures lives in a heap cell the closure and the frame
share, because an assignment on either side has to be seen by the other. The
test used to be whether the binding was *declared* mutable, so every `let` and
every parameter went into a cell, and `offset(value)` returning
`n => n + value` allocated a cell per closure and read `value` two loads deep
on every call. The test is now whether anything in the file writes the binding
after its declaration, `symbol_is_mutated` in oxc's scoping, which a `const`,
a `let` nobody reassigns and a parameter nobody reassigns all answer no to; a
capture inside the binding's own initialiser still takes a cell, the closure
being made before the value exists. `benchmarks/core/closure_calls.ts` went
from 3.6 ms to 2.6 against bun's 3.3, and
`tests/conformance/closure_captures.ts` pins both halves, the copies and the
shared cells.

The representation pass had a hole beside it: a call whose callee is itself a
call, `offset(0.25)(1)`, had the inner call's arguments visited by nothing, so
`0.25` was built as the integer zero. `rp_args` now walks any callee that is
an expression, the same fixture holding the answer.

## Bump allocation, on pages the kernel can translate cheaply

Object allocation has no business calling `malloc`: it is a pointer bump inside
a chunk, with a segregated free list over the chunks so a released block comes
straight back, in `runtime/core.c`. Recycling through a per-size-class list
keeps allocation at a load and a store on the hot path, which is what Perceus's
reuse analysis needs: freeing a value and immediately allocating one the same
size has to hit the same address. The classes are eight bytes apart rather
than sixteen, because a block is a payload behind an eight-byte header, so the
common object sizes land one word past a multiple of sixteen and every one of
them used to round up. What that costs is the stride, and a walk over millions
of objects is bound by how many of them share a cache line. Sizes above 1024
bytes go to `malloc` so a large buffer can be returned to the OS rather than
pinning a chunk, and arrays use `malloc`/`realloc` throughout because they are
resized, which an arena cannot do.

The chunk is two megabytes and two-megabyte aligned, which is what lets the
kernel back it with one page rather than five hundred and twelve. That is not a
memory decision, it is a translation one, and it only shows once the heap is
larger than the TLB reaches: five million particles walked in an order that is
not the order they were allocated in spent 30.5 million of its twenty million
reads in the page walker. With the chunks aligned it is 1.02 million, and the
walk is 83 ms against 90. A one-megabyte chunk can never be a huge page
whatever the system is set to, so the size is the whole of it. `bump_chunk`
asks with `madvise(MADV_HUGEPAGE)` only where `transparent_hugepage/enabled`
is `madvise`, which is where the advice decides it. At `always` the kernel has
already decided, and advising there is not free: the advice changes what a
fault does when no huge page is to hand, and under the default `defrag` of
`madvise` it stops and compacts. tsc-ts checking its own source on thirty-two
threads spent 0.6 s of system time in those stalls against 0.17 s unadvised,
165 ms of wall clock against 130. Nothing in a chunk is touched until it is
written, so the reservation is address space rather than memory.

The arena is per thread, because a worker runs this program's own compiled code
and two threads bumping one pointer is a torn allocation with no lock to stop
it. What that costs is the addressing mode: a `%fs:`-prefixed load does not
take the level-one cache's fast path, and `raw_alloc` does two or three of
them. Measured on `benchmarks/micro/await.ts` at twenty million awaits, against
the same binary with a file-scope arena and a file-scope loop, with
`perf stat -e cycles` rather than a stopwatch because three worktrees share the
machine: 1,543 million cycles against 1,567, which is 1.6% for the pair, on
1.2% fewer instructions. That is the price of there being a second thread at
all and it is charged to every program.

### What the allocator costs is whether it inlines

The hot path of `raw_alloc` is a load and a store, and of `ts_array_push_slot`
a compare and a bump. Both are inlined into every allocation site by the
link-time pass, and whether they still are is decided by how big the function
is: the slow path they carry counts against them even though it never runs.

Adding four lines to the chunk path took the whole allocator out of line and
cost `benchmarks/dispatch/alloc.ts` a call and nineteen instructions an object,
which was 36% of it. Moving the slow paths behind
`__attribute__((noinline, cold))` put it back, and doing the same for `grow_to`
in `runtime/collections.c` took building an array of five million objects from
26 ms to 12. `ts_str_drop`, `ts_str_flatten` and `ts_array_drop` are split the
same way: the count that does not reach zero and the pointer a flat string
already has are what nearly every call is, and both are three instructions in
the caller rather than a call into a switch. `tsi_bytes` is the flatten test
made the caller's, and it took a tenth off writing a document, where the
writer asks it once per string and the answer is always yes.
`benchmarks/micro/strbuild.ts` is 14 ms against 22 for that reason alone.

This is fragile and it is worth checking:
`objdump -d exe | grep -c 'call.*ts_array_push_slot'` answering anything but
zero means a slow path grew.

### Growing a large array does not copy it

`b[i] = a[i] * 2` over twenty million elements is 8 ms against bun's 18 and
node's 18, down from 22, and the answer was not the vectoriser. LLVM does
vectorise the copy and had for a while: the body is `ldp q0, q1` / `add.2d` /
`stp q0, q1`, four vectors of two elements a turn. That was never the problem,
which is why nothing tried against the cost model moved the number.

What it was: growing a large allocation does not copy it. The old pages are
remapped into the new block and the copy of each one is deferred until it is
written. A fill loop only ever writes the region that was just added, so the
carried prefix stays shared, and it is whatever touches the array *next* that
pays, one fault per page, in the middle of a loop that should have been
bandwidth-bound.

The measurement that settles it, in plain C on two arrays of twenty million
`int64_t`, timing only the copy loop:

```
grown by realloc doubling                       39 ms
   the same, one byte per page touched first    17 ms, and 6 ms to touch them
allocated once at the final size                18 ms
allocated once with the same 67% slack          13 ms
```

So it is neither the loop nor the slack: it is which pages the process owns.
`claim_pages` in `runtime/collections.c` walks the carried prefix a byte per
page after a growth of a megabyte or more, which settles it in one sweep; a
small block is copied inside the allocator's own heap and has no pages of its
own to take. Measured against the same benchmark with the threshold raised out
of reach, `push` and `rw` do not move, because the pages they claim are ones
their own loops were about to fault in anyway. The `memset` of the new region
in `grow_to` looks like waste for a push, which overwrites its slot straight
away, but taking it out measured slower: it faults the new pages in one
sequential sweep instead of one at a time under the fill loop.

This was found chasing bun, which beat every C formulation of the loop until
the allocation was taken out of the comparison. A number that no codegen change
moves is often not about the code.

Growing `b` in the loop's preheader is the obvious shortcut and it is
observably wrong: a loop that breaks, throws, or never runs would leave `b`
longer than JavaScript leaves it. The guard above costs one comparison outside
the loop and the slow copy is the program as it was.

## `--fast-math`, opt-in

`reassoc nsz contract arcp` on floating point operations. This lets LLVM
reassociate reduction chains (so `sum += a[i]` vectorises) and fuse
multiply-adds into FMA. It changes results in the last ulp, so it is off by
default and the default output stays bit-identical to node.

Perry documents the same flag and the same reasoning, including the observation
that Apple Clang contracts to FMA by default while Rust and LLVM's own defaults
do not. `tsllvm` sits in the no-contract cluster unless asked otherwise.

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

## What is left

Each of these was checked against the compiler at the time of writing, with a
probe program where the table could not answer.

**Owned parameters.** A tail call whose argument is counted still blows the
stack: `build(n - 1, acc + "x")` segfaults at 300,000 frames, and the IR shows
`ts_str_drop` after the `invoke`. The callee's side of the owned convention,
and how a function called both ways is compiled, is the work; `--rc-check` and
`just rc` are the whole safety story for it, a mistake there being a
use-after-free rather than a wrong number.

**Bounds checks the loop shape does not reach.** `ring[i & 63]` is checked
every turn, though the mask bounds it. An ordinary array bounded by a name,
`for (let i = 0; i < N; i++) a[i]` with `a` a `number[]`, is checked, because
`push` can change a `number[]`'s length where a view's cannot. And a computed
range over an ordinary array is checked, `SliceGuard` reaching only the typed
arrays whose length is under a name. `Analysis::loop_guards` already splits a
loop in two, so the shape exists for all three.

**More of the chain.** `slice`, `flat`, `flatMap`, `concat`, `entries`,
`keys`, `values`, `toSorted`, `toReversed`, `toSpliced` and `with` are built as
members and are not adapters, so a chain through one is a copy in the middle;
`join`, `includes` and `indexOf` are not sinks. A callback named rather than
written at the call does not fuse, because `pure_call` knows `Math`, `Number`
and the string and number methods and nothing else; a user function pure
because its body is wants a summary computed to a fixed point over the call
graph, the same one owned parameters want. A callback with real statements in
it is called rather than built, `inline_callback` taking a single expression or
a single `return`.

**Escape analysis's remaining bodies.** Each of these is a body that still
allocates, and a probe with `--stats` confirms each. A mutating builder,
`Paragraph.of(t).withWrap(true).render(a)` with each `withX` ending
`return this`, which is how every widget in `lib/@tsllvm/tui` is written;
handing the receiver back is not keeping it, so the chain belongs in the frame,
and what it needs is the answer's liveness tied to the receiver's the way an
alias is above. An absent answer spelled `| null`, or one whose class owns a
counted field. A member that is overridden, where
which body runs is the object's answer rather than the type's; a member with
one implementation is called directly here for the same reason `exact_impl`
calls it directly ([classes.md](classes.md)). A class in a hierarchy as the
storage for an answer. A generic class, and a generic method, whose
instantiations are still bodies under names the summary is not filed under
where a generic function's now are. A `...rest` of counted elements, or one
handed on to a method, where the number case is in the frame above. And
partial escape analysis, which is the stronger answer for the value stored
away on one path and read on the others.

**The array of values.** An array whose elements are objects, held inline
rather than as pointers. `benchmarks/objects/` measures what the layout is
worth, 2.4x at best and an order of magnitude in the shape a game loop is in,
and [generics.md](generics.md) has the table and what reaching it on its own
would cost.

**The instruction set is `x86-64-v2`.** The first x86-64 has no `roundsd`,
so `Math.trunc`, `Math.floor` and `Math.ceil` there are calls into libm, and
a call spills every live double around it. `benchmarks/micro/temporal.ts`
runs eight of them per date in `lib/global/temporal/iso.ts`: 968M cycles at
that baseline, 824M at `v2`, 802M at `v3`, with every core row unchanged to
the instruction. `v2` is the default, from `Toolchain::arch_flags`: it is
every x86 since 2009 and what bun's binary is built for. `v3` is not, because
the low-end Intel parts sold until 2021 cannot run it, and because LLVM's
generic `v3` cost model vectorised the integer matrix multiply of
`benchmarks/suite/16_matrix_multiply.ts` with an emulated 64-bit multiply
and hand-gathered loads, 11% slower. `native` is not, because a binary built
here is not only for here, and under the tuning clang 22 carries for this
machine it measured slower than `v2` anyway, `objects/scattered.ts` by a
fifth. The runtime cannot answer this for a lower baseline: a word
round-trip inlined in place of the intrinsic measured 1,168M, the chain
being longer than libm's routine. What is left of the idea is
multiversioning the few runtime loops where AVX2 pays, so one binary still
runs everywhere and takes the wider body where it exists.

**`tsi_utf8_measure`** is 99% of reading a large file. It scans ASCII thirty-two
bytes at a time through four `uint64_t` words; `runtime/json.c` already shows
what a `vector_size(16)` type does for a byte scan, and that is what is left.

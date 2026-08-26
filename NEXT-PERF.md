# Prompt: stop doing integer arithmetic in floating point, and fuse the rest of the chain

Paste this as the next task. It is two independent pieces of work; the first is
worth far more than the second.

---

Work in `/Users/sashoush/Workspace/tsllvm`.

## Non-negotiable, in priority order

1. `./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh`,
   `./runtime/tests/run.sh` and `./rc-test.sh` stay green, and anything new gets
   an example that matches bun, node and `tsc --strict`.
2. A construct that is not handled is a compile error naming it, never a silent
   divergence. That matters more here than usual: both pieces of work change
   what a number *is* and when a callback *runs*, and both can be wrong in ways
   that produce a plausible answer.
3. `--rc-check` and `rc-test.sh` both ways.
4. Measure against bun and node, not only against the previous commit.
   `benchmarks/run.sh` has the columns.

## Where this stands

Three things landed recently and the numbers below assume them:

- **Alias metadata** (`emit.rs::tbaa`, `elem_tbaa`, `field_tbaa`). A loop that
  reads and writes the same array went from 260 ms to 16 ms, because LLVM can
  now hoist the array's length and payload pointer instead of reloading them.
- **Direct calls to known closures** (`src/devirt.rs`, `Callee::Lambda`). A
  callback whose lambda the pass can trace is called directly and inlines. A
  four-million element `map` then `reduce` went from 9 ms to 6 ms.
- **Chain fusion** (`build.rs::fusable`, `adapter_of`, `pure_lambda`,
  `fused_chain`). `a.map(f).filter(g).reduce(h, 0)` is one loop with no
  intermediate arrays: 215 ms and 247 MB became 193 ms and 134 MB, which is
  exactly what the same loop written by hand costs.

## 1. Array elements are always doubles, and that is most of the gap to bun

`infer.rs` line 4315:

```rust
fn elem_repr(_t: &Ty) -> Repr {
    Repr::F64
}
```

Every element of every `number[]` is stored as a double, whatever the
representation fixpoint proved about the values going into it. Scalars get
`Repr::Int` when they are provably integral; array elements never do.

What that costs, same chain over ten million elements, changing only the filter:

```
filter                tsllvm     bun
x % 3 === 0            193 ms    38 ms
x > 5                   14 ms    70 ms
```

Without a modulo we are five times faster than bun. With one we are five times
slower, and the whole difference is a single instruction: `%` on doubles is
`frem`, which on arm64 is a call into libm's `fmod`. Ten million calls. The same
loop written by hand costs the same 193 ms, so this is nothing to do with
fusion. JavaScriptCore stores those elements as int32 and uses an integer
remainder.

**The work.** Extend the demotion fixpoint over array element types, exactly as
it already runs over variables. An array whose elements are provably integral
holds `i64`, and then `%` is `srem`, `+` and `*` are integer with `nsw`, and the
loop is a candidate for vectorisation it can never be in floating point.

Most of the machinery exists:

- `RValue::Array { elem, elem_repr, items }` already carries the representation
  and `emit.rs` already lays the payload out with `Ty::layout(repr)`.
- `builtins::elem_kind(t, int_repr)` already returns `K_I64 = 4` when told to,
  and the runtime already honours it: see `elem_to_str` and `cmp_default` in
  `runtime.c`, which have the `K_I64` case.
- `infer.rs` has `demote_var`, `var_r` and the `changed` flag the fixpoint runs
  on. An element representation is the same shape of problem: start at `Int`,
  demote to `F64` on the first write that cannot be proved integral.

**Every write site has to demote, and missing one is a wrong answer rather than
a slow one.** The sites to walk: an array literal's elements, `push`, `unshift`,
the slot `pop` and `shift` hand back, `fill`, a store through `Place::Index`.
Then `ts_array_ensure`'s zero fill, `map`'s output when the callback returns a
non-integral number, `concat` and `slice` inheriting from a source, and
`ts_map_values` handing back a numeric map's values. `a[i] = 0.5` into an array
the fixpoint called integral has to be caught at compile time rather than
truncated at run time.

**Two arrays of the same type must agree.** `Ty::Array(Num)` is one type, so a
function taking `number[]` sees both. Either the representation is part of the
type, which means `Ty` changes and so does every place that compares types, or
it is a whole-program property of each *allocation site* and a value crossing
between two sites with different representations is a compile error. The loader
now compiles every file into one module, so whole-program is available. Decide
this before writing anything, because it decides everything else.

**Do not lose `-0` and `NaN`.** `infer.rs` already keeps negation in floating
point for exactly this reason, and the same care applies to a division that
happens to have an integral result. `2 / 4` is `0.5`; `4 / 2` is integral but
`/` in JavaScript is never integer division.

Related and worth doing in the same pass, because they share the machinery:
typed arrays from stage 4 of `NEXT-ES2026.md`. `Int32Array` and `Float32Array`
give the programmer an explicit narrow element type, which is the only way to
get 32-bit lanes and therefore twice the vector width. The representation
fixpoint gets integers; typed arrays get the widths.

## 2. Fusion covers two adapters and three sinks

`build.rs::fusable` fuses:

```
adapters   map, filter
sinks      reduce, forEach, and collecting into an array
```

and only when every callback passes `pure_lambda`, which today means an inline
arrow or function whose body contains **no calls at all** and no assignments.
The gate exists because unfused runs every `f` before any `g` while fused
interleaves them, so a callback with an effect would see a different order.
`examples/conformance/chains.ts` pins both behaviours, including a chain that is
deliberately impure and must not fuse.

Three directions, in value order:

**Widen the purity gate.** Refusing every call is what keeps
`s => s.toUpperCase()` and `p => p.x + p.y` out of the fast path, and those are
ordinary. A runtime helper that is `NOUNWIND` and does no I/O is pure; there are
about a hundred entries in `rt.rs` and a `Flag::PURE` on the right ones is a
mechanical change. A call to a user function is pure when its body is, which the
whole-program view makes answerable and which wants a summary computed to a
fixed point over the call graph, the same one that borrowed parameters and the
cycle checker both want.

**More adapters and sinks.** `some`, `every`, `find`, `findIndex` are sinks that
exit early, so the fused loop needs a break rather than running to the end.
`join`, `includes` and `indexOf` are sinks too. `slice`, `flat`, `flatMap`,
`concat`, `entries`, `keys`, `values` and the ES2023 `toSorted`, `toReversed`,
`toSpliced` and `with` are adapters. `sort` is not an adapter and never fuses,
but its comparator is now devirtualised and could be specialised into
`ts_array_sort` instead of passed as a pointer.

**Iterator helpers, which are lazy by specification.** The ES2025 helpers on
`Iterator.prototype` (`map`, `filter`, `take`, `drop`, `flatMap`, `reduce`,
`toArray`, `forEach`, `some`, `every`, `find`) are lazy, so implementing them as
one fused loop is not an optimisation, it is the *semantics*, and it needs no
purity gate at all: interleaving is what the specification says happens. They
also compose with `Map.keys()` and `Set.values()`, which today produce a dense
snapshot array and then walk it. Implementing them properly would make
`m.values().map(f).filter(g).reduce(h)` allocate nothing, where the array
version has to allocate the source. `Ty::Iter` already exists. This is the piece
that makes the functional style genuinely free rather than free-when-fused.

## 3. Two more gaps, with numbers but no diagnosis

`benchmarks/micro/run.sh`, inner-loop milliseconds, lower is better:

```
case        tsllvm     bun    node
heavy            3      14     195     map then reduce, arithmetic callback
nomod           14      68     389     map/filter/reduce, no modulo
rw              15      75     122     read and write one array
push            75     112     226     twenty million pushes
twoarr          34      25      18     b[i] = a[i] * 2
fields          57      33      36     read and write a field in a loop
chain          195      48     227     the nomod chain, with `x % 3 === 0`
manual         193      13      53     the same loop written by hand
```

Four of those we win outright, two by five times. `chain` and `manual` are piece
one above: both are `fmod` and nothing else, and `manual` at fifteen times bun is
the clearest statement of how much that one instruction costs.

The last two are unexplained and worth someone's afternoon:

- **`fields`, 57 against 33.** An array of objects, reading and writing a field
  per turn. The alias metadata should have made this hoistable and it improved
  it from 104, but a gap remains.
- **`twoarr`, 34 against node's 18.** Copying one array into another, which is
  pure memory bandwidth: 480 MB of traffic in 34 ms is about 14 GB/s where node
  gets 26 GB/s. That smells like node vectorising a loop we do not. Check
  whether `-O3` produces vector instructions for it, and if not, why: the
  element type being a double halves the lane count before anything else does.

## How to measure

`benchmarks/micro/` holds all eight, each printing its own inner-loop
milliseconds on the first line so process start-up is not in the number, and its
checksum on the second so a faster wrong answer is caught. `run.sh` runs them
against bun and node and checks the checksum against node.

Judge a change on that plus `RUNS=7 ./benchmarks/run.sh`. The vendored suite
missed all three of the wins listed above, because none of its loops has the
shape that exercises them, so treat it as a regression check rather than a
measurement.

## Traps

**A chain's `filter` changes the index the next callback sees.** After a filter
has dropped something, the index is the position in the *filtered* sequence, not
the source. `fused_chain` carries a counter per link past the first for this
reason, and the first link uses the source index because every element reaches
it. `examples/conformance/chains.ts` has the case.

**`frem` is a libcall and `srem` is an instruction.** Any benchmark using `%` on
`number` is measuring `fmod` and nothing else until piece one lands.

**The representation fixpoint starts at `Int` and demotes.** `build.rs::var_repr`
defaults to `Int`, which is where it starts. Defaulting the other way is not
merely slower: it turns `02_loop_overhead` from 0 ms into a hundred million
float iterations.

**A pointer that is two alias sets is a miscompile, not a slowdown.** The class
field sets are named by the *root* of the hierarchy, because a derived instance
is a base instance and `this.name` inside `Circle` is the same address as
`s.name` through `Shape`. Anything new that adds a set has to answer the same
question. `emit.rs::field_tbaa` is the one place.

**Everything in `NEXT.md`'s trap list still applies**, in particular that an
interior pointer keeps its container alive, that `boxed` does not mean "a cell",
and that `emit.rs::coerce` asserts rather than falling through.

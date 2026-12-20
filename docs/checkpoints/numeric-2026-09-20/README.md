# Numeric optimization checkpoint, 2026-09-20

Numeric optimization is paused at this checkpoint, not complete. The next
objective is the [shared graphics foundation](../../plans/graphics-foundation.md).
The checkpoint is scoped to ferrits; Saladin's TypeScript foundation and Rust
comparison examples remain uncommitted in its own repository.

## What is preserved

General Number and bounded BigInt lowering, return and argument range
propagation, range-proven branch pruning, bottom-up bounded inlining, ordered
floating-point reductions, array borrowing and frame lifetime fixes. Runtime
work includes exact BigInt-to-Number conversion and native wide division.
The compiler does not recognize Saladin or its benchmarks, and the arithmetic
changes introduce no fast-math flags.

`@ferrits/math` is the single typed math package: integer algorithms,
fixed-point formats, scalars, vectors, quaternions, matrices, colors, packed
transforms and geometry. Graphics imports it directly; the old graphics math
module and compatibility re-exports are gone. This is not a claim that every
useful math algorithm is implemented or that every library workload beats Rust.

The [private LLVM patch](../../../toolchains/llvm/README.md) preserves division
loop preheaders and adds exact small-vector integer division/remainder lowering
with matching costs. It is opt-in through `FERRITS_CLANG`, not a replacement for
the system compiler. Its README records the pinned source, build steps,
independent arithmetic oracle and remaining upstream test failures.

Conditional package exports now use the compiler's resolver in the API ledger.
A vendored Oxc dependency fix distinguishes blocked exports from unmatched
conditions, with Node differential regressions. This does not implement a
parallel module resolver in the compiler or ledger.

## Recorded measurements

The four JSON files are unmodified copies of the original paired-sample
reports. Acceptance is the harness's strict comparison, with no tolerance.
These reports come from different source/toolchain snapshots as noted below;
they are not a single final-state benchmark run.

- [Numbers](numbers.json): 10/10 pass, 1,000,000 iterations. Source:
  `saladin/target/ts/numbers-ybzsou3y/performance.json`. Latest numeric frontend
  with the private vector-division backend. Rust/TS milliseconds: i32 division
  1.094/0.766, remainder 1.092/0.766, f64 round 2.310/1.678. All other cases
  and raw samples are in the report.
- [Operators](operators.json): 6/12 pass, 1,000,000 iterations. Source:
  `saladin/target/ts/operators-ypza14cd/performance.json`, same backend as
  numbers. Remaining strict misses, Rust/TS milliseconds: u64 add 1.747/1.751,
  u64 remainder 1.987/1.989, bitwise 1.623/1.626, left shift 1.379/1.380,
  unsigned right shift 1.377/1.379, signed right shift 1.599/1.601.
- [Math](math.json): 3/6 pass, 1,000,000 iterations. Source:
  `saladin/target/ts/math-fkssof92/performance.json`. Latest numeric frontend
  with the older preheader-only LLVM patch, not retested on the vector-division
  backend. Remaining Rust/TS milliseconds: integer square root 16.829/20.469,
  vectors 28.837/44.926, hash 5.787/5.794.
- [Library](library.json): 1/5 pass, 100,000 iterations, nine paired samples.
  Source: `target/bench/math/prepared-nd55853t/timing-01h93bym/performance.json`.
  Earlier frontend and preheader-only backend. Remaining Rust/TS nanoseconds:
  integer square root 1963885/2504613, gcd 32171664/50921334, vector3
  74550/206109, transformPoints3 11142081/14067153. Matrix passes.

The last numbers/operators compiler executable was a Cargo debug build; the
programs it produced used `--release`, matching Rust's x86-64-v2 target and
fat LTO. Compiler build profile is not generated-program optimization level.

Candidate Clang SHA256:
`b08aae5ba08cb859f7e9b0cba9b0a6adbf8e9292bccd55f02c9c5e64a692c1f7`.
Candidate LLVMgold SHA256:
`0f4fef86fa1e1e50a48227d457052d05d8a9b954081c198facc99d3b815b8fd3`.
Older preheader-only Clang SHA256:
`a3d60eeb6b37d6774cf1efd41d86d847fb5f2989401e389774e8b2b76da238fb`.

## Verification provenance

The earlier broad gate at `target/gate/math-inline.ZVPaqz/all-ready.json`
recorded 2,181 passes, 22 skips and two failures across 2,205 checks. It predates
the final remainder lowering, range branch pruning and resolver changes.
The failures were `http_server_events.ts` and `extensions/http_server.ts`
under the Node 26.9 upgrade, being handled separately. They are not waived.
Saladin correctness passed at `saladin/target/ts/ready-ioot49lt`.

The final expanded gate at
`target/gate/numeric-checkpoint.3E2vEt/final-ready.json` used compiler
`d749b069dc9a5122`: **3,281 passed, 42 skipped, two failed**, exit 1.
[verification.json](verification.json) preserves the command, per-group counts
and failure details. Only the two separately handled HTTP failures remain.
An earlier expanded run, `all-ready.json`, also exposed seven TS2769 diagnostics
in `typed_array_constructors.ts`. Its JavaScript runtime cases deliberately
include explicit undefined and mixed Number/BigInt typed arrays. With approval,
the fixture now pins TS2769 using the project's `tsc-diverges` directive.
The executable test body is byte-identical to the earlier fixture; every
runtime assertion and Node comparison remains in place. The final typing,
conformance, RC, sanitizer and browser checks for that fixture pass.

All RC, browser, ABI, IR, workspace unit, runtime, graphics, leak and sanitizer
checks passed apart from their reported skips. Release build and Clippy passed.
Resolver tests cover 46 Node comparisons plus compiler rejection; all four
ledger tests passed and the regenerated 8,550-row ledger checks cleanly.
Saladin correctness passed again at `saladin/target/ts/ready-4f2gnbdc`.
The final gate uses system Clang and the configured browser wasi-sdk, not the
optional private LLVM backend. No performance measurements were rerun.

## Unchanged Saladin comparison inputs

SHA256, relative to the Saladin repository:

```text
9f9bd206689157947b6676a38ad3ff6c1575d1a3abe275f917a65d045c609455  ts/math_bench.py
1f40259545e7aece0aa0bf4f9568f1a16a53bd2ea277f4d32c360c45a5960fec  ts/ready.py
42149c0008b504de606d2573e12bafd2552c1c33a09a41d678835e96c365d697  ts/bench/math.ts
8e06b078b9aba9f1ec0b25b654a23f2930f0886d08880c64aaf030e8e1bea56c  ts/bench/numbers.ts
91079dac6f2ce82c6076967b9d15dc6e84b34d111cc2ae77eaa04017b4450415  ts/bench/operators.ts
1d4ab59747f6e01dc9985b8e4d3eb0f100c8c893d8395b74878909e74aa44a7d  crates/sim/examples/ts_math_bench.rs
b55a7f2c2ab91e4621e0b847b2cf87711731518ee6f6f957714868e18a87a53e  crates/sim/examples/ts_numbers_bench.rs
83329c72330c85cf94a35260131d18044de7f941295560ea9fd873a0293f6826  crates/sim/examples/ts_operators_bench.rs
```

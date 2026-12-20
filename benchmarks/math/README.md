# Math library against Rust

This suite supplements existing benchmarks without changing their acceptance.
It calls canonical `@ferrits/math` APIs and compares exact outputs with Node and
equivalent Rust implementations. No external Rust or Python dependencies are needed.

Prepare on an x86-64 host, using the already-built release compiler:

```sh
python3 benchmarks/math/run.py prepare
```

This type-checks, builds both binaries for x86-64-v2 with fat LTO, and checks
four count/seed combinations per case. It does not collect timings. Node reads
the package's TypeScript source through its `ferrits` export condition, avoiding
stale generated JavaScript. `FERRITS` overrides the compiler executable;
`FERRITS_CLANG` and `FERRITS_CACHE_DIR` retain their normal compiler meanings.

After all builds and tests are idle, use the printed artifact directory:

```sh
python3 benchmarks/math/run.py time --artifacts target/bench/math/prepared-EXAMPLE --cpu 0
```

Timing never rebuilds. It rejects changed source files or prepared binaries,
alternates Rust/TypeScript order in each pair, discards two warmup pairs and
archives every raw sample, command, checksum and process output. Acceptance is
strictly `median(ferrits) <= median(Rust)`, with no tolerance or rounded comparison.
Nine measured pairs are the default. Times are integer nanoseconds; floats are
compared by their exact binary64 bits. `check --artifacts ...` reruns correctness
without building or reading a clock.

Workloads:

- `integer_sqrt`: runtime u128 corpus through `integerSqrt` and Rust `u128::isqrt`.
- `gcd`: the BigInt Euclidean API and the same Euclidean loop over Rust u128.
- `vector3`: chained value-returning scale/add/dot operations over f64 components.
- `matrix`: the library's composition order and identical four-term f64 equations;
  every returned coefficient contributes to an ordered checksum.
- `transform_points3`: 64 packed Float64 points per iteration, separate preallocated
  input/output buffers, identical affine equations, and consumption of every output.

Each process generates the same 1,024-entry runtime-seeded corpus before its clock
starts. Iteration count and seed are runtime arguments. Input creation, formatting
and float-bit extraction are excluded from timing; result reductions are included
identically. BigInt results use an explicitly wrapping u64 checksum in both engines.

Vector and matrix results have value semantics in the measured code: identity is
not observed and temporary allocation may be eliminated. Rust therefore returns
ordinary structs, not artificially heap-allocated boxes. Packed outputs are
allocated once on both sides. No volatile accesses, asymmetric optimization barriers,
fast-math flags or approximate comparisons are used. GCD inputs are unsigned u128,
not a claim about arbitrary-width or negative-argument performance.

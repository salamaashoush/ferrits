# Cumulative ECMAScript implementation progress

The target is cumulative support through ES2027, including historical
exclusions. ES2026 is published; ES2027 is tracked against the pinned draft.
[The design](design/ecmascript.md) records provenance and architectural
requirements. This is an open work inventory, not a conformance claim.

## Executable evidence

The initial sample ran eleven separate TypeScript programs with Node 26.8.1
and the release compiler from `4ef64e19dd7b6f413288228aa3ed61e2dbe407ff`.
All eleven executed under Node. Eight were refused by the compiler, two
executed with incorrect output, and one agreed. Sources and full output were
recorded under `/tmp/ferrits-es2026-inventory-8_5mqzya/`.

- `Symbol("k")` with `typeof` agrees. `runtime/symbol.c` and the canonical
  Symbol API implement values, identity, descriptions and the registry.
  `tests/types/y_symbol.ts` and `tests/conformance/well_known_symbols.ts`
  are existing coverage. Claims that Symbol has no representation are stale;
  property-key behavior still requires a separate assessment.
- `new Proxy({x:1}, {get(t,k){return 2;}}).x` is refused. The owner is the
  Proxy API and constructor inference; traps need shared internal property
  operations and descriptor invariants.
- `eval("1 + 2")` is undefined to inference. General eval needs runtime code
  execution and lexical environments, including direct and indirect forms.
- `class A { constructor() { console.log(new.target === A); } } new A();`
  is refused in `infer/expr.rs`. Constructor identity must propagate through
  inheritance, super calls and lexical arrow captures.
- A generator resuming `const n = yield 1` through `next(7)` is refused.
  `infer`, `ty.rs`, `coro.rs`, lowering and `runtime/async.c` need the resume
  type and value through the existing suspension mechanism.
- A generator's `return 7` is refused even with `Generator<number, number,
  void>`. The same owners need completion values distinct from yielded values,
  including delegation and abrupt completion.
- `JSON.parse("1", (key: string, value: unknown) => 2)` is refused by
  `build/lower/json.rs`. `runtime/json.c` owns parsing; holder mutations,
  deletion, postorder traversal and source context remain unimplemented.
- `new WeakRef({x:1}).deref()` is refused by constructor inference. Collection
  and job-lifetime retention belong to `runtime/core.c`, `runtime/cycle.c`
  and the loop.
- `new FinalizationRegistry((v: number) => {}).register({}, 1)` is refused.
  Registry ownership, unregister tokens and scheduled cleanup share those
  collector and loop requirements.
- A record populated in order `z`, `10`, `2` prints those keys in insertion
  order, including JSON output. Node prints `2`, `10`, `z`. The shared record
  enumeration change passes `tests/conformance/property_order.ts` on native,
  browser and Wasm targets.
- A fixed object with keys `4294967295`, `z`, `4294967294`,
  `9007199254740991`, `2` incorrectly sorts the large numeric strings ahead
  of `z`. The compiler's index predicate now excludes values at or above
  4294967295; `property_order.ts` exercises the boundary.

The property-order regression also covers the deletion/reinsertion scenario
in Test262's `test/built-ins/Object/keys/return-order.js`, expressed as typed
records with independent assertions. This is adapted coverage, not execution
of the complete Test262 harness or its test count.

## Accounting still required

An additional ES2027 execution probe found that `using` swallowed a body
throwing undefined. The corrected disposal control flow distinguishes a throw
from normal completion without inspecting its value. The regression also
found that disposal during return, break or continue could enter its own
handler and dispose twice; cleanup now uses the enclosing unwind depth.
`tests/conformance/using_undefined.ts` covers both failures. The current
SuppressedError implementation synthesizes an Error subclass and constructs
its payload fields through MIR. Its focused native conformance and TypeScript
checks pass in `/tmp/ferrits-suppressed-third.log`. The next focused run passed
11 checks across native, real browser, Wasm, RC, sanitizers and TypeScript;
its log is `/tmp/ferrits-suppressed-focused.log`. The regression also exposed an unrelated tagged-value identity
bug in `assert.strictEqual`, now routed through the shared comparison helper.
Its dedicated fixture passed the same 11 target and ownership checks in
`/tmp/ferrits-assert-unknown-focused.log`. These runs used compiler `c02c3bf771`;
later constructor-value and class-layout changes still require verification.

`tests/conformance/class_property_order.ts` exposes missing class property
presence: an uninitialized optional field exists, a `declare` field does not,
and deletion must remove the former. Class presence storage and deletion now
pass the focused native, browser, Wasm, RC, sanitizer and TypeScript checks
recorded in `/tmp/ferrits-class-presence-focused.log`. Later changes restrict
presence metadata to observed class families. None of these changes is covered
by the earlier full gate result below.

The ledger enumerates engine-visible members and compile probes. It does not
prove algorithms, early errors or complete syntax. The ES2026 reviver-context
probe now asks about a requirement absent from its sixteen added member names.
The numeric-separator probe used invalid `0x_ff`; it now uses `0xff_ff`.
No implementation was needed for that classification correction.

Regeneration reports 711 built of 952 ECMAScript availability probes,
including 16/17 assigned to ES2026 and 237/269 assigned to ES2027.
These are not normative conformance denominators. Seven resource-management
properties and `Date.prototype.toTemporalInstant` were incorrectly assigned
to the older library group; the corrected assignments change edition counts
without implementing those members. Temporal is included from its separate
stage-4 specification, pending integration into the pinned ES2027 draft.

Unresolved inventory work includes lexical and early-error coverage, module
instantiation and evaluation, property descriptors and prototypes, coercion
and equality, sparse arrays and string surrogates, iterator closing and lazy
helpers, promise resolution and scheduling, and standard-library algorithms.
The named contract divergences remain acceptance gaps unless outside ECMA-262.
Web and Node host APIs are regression scope rather than edition requirements;
Intl belongs to ECMA-402. ES2027 draft additions need algorithm-level coverage
as well as member availability. None of these categories has a complete
Test262 denominator yet.

## Verification

`FERRITS_HEADLESS=1 just ready` exited zero: 5,934 passed, 69 skipped,
6,003 checks across 26 groups, in 2m25s. The compiler fingerprint is
`d84a7dcc30914ffd`. The full log and per-check JSON are
`/tmp/ferrits-es2027-ready-final.log` and
`/tmp/ferrits-es2027-ready-final.json`.

All 32 checks selecting the three new regression files passed. The full run
includes native and real browser execution, Wasm, ownership, leaks,
sanitizers, thread sanitizer, runtime, IR, ABI and core performance. Direct
`-O0` execution of both semantic fixtures also matched Node on native and
Chromium, as did browser release execution with ownership checks.

The skips are explicit: 20 engines-only fixtures in each of RC and sanitize;
24 wasi-threads checks without a compatible Wasmtime 37 through 44;
two reproducibility fixtures refused under unchecked indexing; one Bun
unsettled-await case; one browser standard-input case; and the duplicate
Linux container check on a Linux/glibc host. No new regression was skipped.

The first full run exposed four gate failures. Three PTY golden checks
inherited `NO_COLOR=1` despite requiring truecolor. Node reproduced the same
failure; the shared PTY setup now removes color overrides. An OS comparison
reused a native result from before this boot. Native and engine execution
keys now include host context. Both reproductions pass without changing
assertions, and the final full run covers the fixes.

Leak and commit-message lint passed. Prose lint retained findings already
present in the previous documents and generated lists, plus a cadence
advisory on the new design document, reviewed as reference prose.

The diagnostic Test262 runner enumerates 53,582 test files and 102,926
variants from the pinned checkout, excluding filenames containing `_FIXTURE`.
It includes staging and ECMA-402 without treating them as edition requirements.
A focused numeric run attempted 301 variants; all failed compilation, including
unannotated parameters in the upstream assertion harness. Its report is
`/tmp/ferrits-test262-numeric.json`.

The unfiltered run was stopped at the user's request before completion. Its
log is `/tmp/ferrits-test262-full.log`; it produced no completed JSON report.
Eight compiler processes were stuck on inheritance cycles reached while
checking catch bindings. The existing inheritance diagnostic could not finish
because `derives_from` walked the cycle indefinitely. The walk is now bounded,
and `tests/types/t_class_cycle_catch.ts` retains the regression. This fix has
not been rebuilt or executed since the stop request.

Test262 is never included by default. `cargo gate ready --test262 PATH`
explicitly opts in; `cargo gate test262 PATH` runs only the diagnostic corpus.
There are no certified Test262 passes. Script environments, host bindings and
negative-error phase/type reporting remain incomplete.

## Requested stopping point

The user requested a local commit and push, then explicitly stopped further
Test262 runs. No further test runs were started. The latest function-identity
and inheritance-cycle fixes, and the explicit Test262 flag, remain unverified.
The last completed release rebuild is logged in
`/tmp/ferrits-same-value-optional-build.log`. Subsequent native execution exposed
function identity differences between argument adapters; the shared comparison
and Map hashing changes address that failure but have not been rebuilt.

The new Test262 runner initially passed four unit tests. Raw-module handling
and the later opt-in flag changed after that run. No final `just ready` was
run on this stopping-point tree. Earlier full-gate results below apply only
to their recorded compiler state. The ledger also needs regeneration after
the unverified compiler changes; its committed counts are the earlier probe
results, not evidence for the new work.

## Performance

The existing five JSON workloads ran for five interleaved rounds against
the preserved starting compiler, Node and Bun. The result is
`/tmp/ferrits-es2027-json-final-bench.json`; the comparison compiler is
`/tmp/ferrits-es2026-baseline-qg6s31mg/ferrits`.

Parser instruction counts are unchanged at the reported precision. Correct
property ordering increases round-trip instructions from 10,401,079,173 to
10,850,266,164 (4.32%), and repeated unknown-value serialization from
3,826,381,696 to 3,941,234,910 (3.00%). The ordered-slot cache reduced the
initial serialization overhead without adding a word to Map or changing
insertion. Native timings were noisy and do not establish a speed improvement.
The final core performance gate passed its instruction and timing-ratio
limits against the repository baseline.

The same five workloads ran in real Chromium through `wasm32-browser` release
builds, alternating the starting and current compilers for five rounds on two
CPUs. The corpus was generated by the existing `benchmarks/json/dump.ts`;
embedding those bytes replaced file loading, leaving the timed loops intact.
Every run's checksum matched Node. Median milliseconds were:

```
workload          starting  current
parse_api              340      346
parse_num              869      871
parse_text             274      262
roundtrip              518      530
write_unknown          219      204
```

Round trips were 2.32% slower at the median. Serialization samples ranged
from 201 to 321 ms before and 198 to 215 ms after, so the lower median does
not establish a speed improvement. Sources, measurements and checksums are
under `/tmp/ferrits-es2027-browser-bench-lk2kc52v/`; the run log is
`/tmp/ferrits-es2027-browser-bench.log`. These measurements cover these JSON
workloads on this machine, not every browser workload.

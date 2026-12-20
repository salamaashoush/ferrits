# Conditional compilation

Target-aware source selection uses one compilation context. The target
descriptor lives in `target.rs`; `compilation.rs` resolves project
features and evaluates configuration expressions. Loading, checking and
lowering read the graph's immutable context.

## Public surface

Use ordinary TypeScript expressions over a compiler-owned module or its
equivalent `Ferrits.build` namespace:

```ts
import { target, feature } from "ferrits:build";

if (target.environment === "browser") {
  const { installInput } = await import("./platform/browser.ts");
  installInput();
} else {
  const { installInput } = await import("./platform/desktop.ts");
  installInput();
}

if (feature("physics")) {
  const { startPhysics } = await import("./physics.ts");
  startPhysics();
}
```

The global spelling reads the same configuration:

```ts
if (Ferrits.build.target.environment === "browser") {
  const { installInput } = await import("./platform/browser.ts");
  installInput();
}

if (Ferrits.build.feature("physics")) {
  const { startPhysics } = await import("./physics.ts");
  startPhysics();
}
```

`Ferrits.build.target` aliases the module's `target` namespace, and
`Ferrits.build.feature` aliases its `feature` query. Neither spelling gets its
own member declarations, target values, feature validation or lowering.
The syntax resolver identifies the same API-table entry before evaluation.
Type declarations for both spellings share the module types in
`lib/types/build.d.ts`. TypeScript projects can include that declaration file
for editor support. `Ferrits` is a compiler-owned global namespace. A local binding named
`Ferrits` shadows it normally. Configuration lives under `build`, leaving the
root available for other services without mixing runtime APIs with build
inputs. Existing `import.meta` properties are unrelated to configuration.

The module makes dependencies explicit and supports renamed imports; the global
allows a query without introducing a local binding. Both use ordinary `if`,
`&&`, `||`, `!` and conditional expressions. These expression forms compose
predicates without a separate `all`, `any` or `not` DSL. Decorators cannot
cover imports and arbitrary statements in TypeScript, and a preprocessor
would create syntax ordinary TypeScript tools cannot parse. Package export
conditions complement expression guards by selecting whole implementations
behind a common import.

`target` is a namespace of immutable values, not an allocated object or a
runtime platform detector. Named imports, renamed imports and namespace
imports retain their normal TypeScript meanings. The compiler recognizes
the binding behind a name, not its spelling. A parameter called `target`,
a local `process`, or another module exporting `feature` is ordinary code.

The target describes the output: architecture, operating system, execution
environment, ABI, vendor, pointer width and byte order. Architecture uses
target names such as `x86_64`, `aarch64` and `wasm32`. Operating system and
environment are separate: a browser and a WASI runner are different hosts
for Wasm. An x86 laptop running a browser does not make its Wasm program
an x86 program. Browser is selected explicitly, never inferred from Wasm
alone or from the availability of a JavaScript global.

Target configuration is not browser capability detection. A browser target
cannot establish whether a particular page has WebGPU, permits shared memory,
or has a gamepad connected. Such checks remain runtime API queries. A feature
enabling a renderer includes its implementation; it does not prove that the
device running the program supports that renderer.

`process.platform` and `process.arch` keep their existing Node-compatible
spellings, but derive them from the same target description. For Wasm,
the current runtime's spellings are `wasi` and `wasm32`; `target.environment`
distinguishes a browser from a WASI host without changing that contract.
`os.platform()` and `os.arch()` must agree with those properties.

Build mode and application features are compile-time inputs too. Features
are declared in `ferrits.toml`, can enable other declared features, and have
an explicit default set. Command-line selection can add features or disable
the defaults. Duplicate selections are harmless, dependency cycles terminate,
and unknown names are errors both in configuration and at a source query.
Their resolved set is sorted before hashing.

```toml
[features]
default = ["physics"]
physics = []
multiplayer = ["physics"]
```

```sh
ferrits run game.ts
ferrits build --target wasm32-browser --features multiplayer game.ts
ferrits build --no-default-features game.ts
```

`Ferrits.build.debug` and the module's `debug` export are true without
`--release`. `target.threads` describes the target's thread support: native
builds and threaded WASI enable it, while the current browser target does not.
`ferrits test` resolves project settings from its first discovered test file,
not its generated cache entry; a test invocation belongs to one project.
The configuration file participates in dependency watching, and effective
configuration and backend settings separate cached test executables.

## CPU instruction features

`target.hasFeature("avx2")` and `Ferrits.build.target.hasFeature("avx2")`
query the instruction features enabled for the output. The argument must be
one string literal. Unknown backend feature names are errors. These queries
select source at `-O0` and emit constants, with no runtime CPU detection.

```sh
ferrits build --target-cpu=x86-64-v3 game.ts
ferrits build --target-features=+avx2,-fma game.ts
ferrits build --target=wasm32-browser --target-features=-simd128 game.ts
ferrits config --target=wasm32-browser game.ts
```

The corresponding project settings are:

```toml
[build]
target-cpu = "x86-64-v2"
target-features = ["+avx2", "-fma"]
```

The CPU option replaces the project's CPU selection. Feature switches are
ordered: project switches precede CLI switches, and the backend resolves
implications and conflicts. Project `cflags` precede these settings; CLI
`--cflag` overrides follow them. Use backend feature names such as `avx2`,
`sse4.2`, `neon`, or `simd128`, rather than application feature names.
`native` deliberately specializes for the machine running the selected backend.
Its effective CPU and feature switches become explicit backend flags so object
caches cannot reuse another machine's native instruction requirements. CPU
names use LLVM spellings; the cross-compilation driver receives Zig's equivalent
identifier spelling.

The compiler asks its selected Clang driver to emit a small LLVM module with
the same architecture flags used for the runtime and program. Its function's
`target-cpu` and `target-features` attributes supply the effective values,
including implied features. Unknown query names are validated using that
backend's target attribute diagnostics. Results are cached within the
compilation. The flags and target participate in cache identity; the backend
already keys compiled objects by its executable and flags. CPU queries and
`config` need the target toolchain installed. A check with no CPU queries or
CPU settings retains its existing ability to run without a Wasm SDK.

The final Wasm optimizer receives the same enabled proposals. Disabling SIMD
therefore affects source selection, Clang code generation, and Binaryen.
Instruction flags cannot supply runtime services: enabling Wasm atomics does
not provide browser worker support, and disabling a proposal required by the
runtime can make the backend refuse the build.

These values describe the binary's requirements, not the capabilities of the
machine or browser that eventually runs it. See the
[Clang target options](https://clang.llvm.org/docs/CommandGuide/clang.html).

## Package features

`[dependencies]` annotates installed packages with compiler feature requests.
Keys are the package specifiers used by imports, including npm aliases and
scoped names. Versions, paths, installation and workspace links remain in
`package.json` and the package manager's lockfile. Every edge participating in
compiler feature resolution is declared here; ordinary packages without these
annotations retain their existing import behavior.

```toml
[features]
default = ["renderer"]
renderer = ["dep:@acme/renderer"]
high-quality = ["@acme/renderer?/high-quality"]
networking = ["acme-network/tls"]

[dependencies]
"@acme/renderer" = { optional = true, default-features = false }
acme-network = { features = ["json"] }
acme-browser = { environments = ["browser"] }

[dev-dependencies]
acme-network = { features = ["test-support"] }
```

Each package declares its own features and dependency annotations in its own
`ferrits.toml`. A query reads the source file's package, never the application's
feature set. Packages using feature queries must be reachable through these
annotations, including intervening feature-aware packages. A missing package
configuration produces a diagnostic rather than inheriting application features.

Resolution follows Cargo's additive feature rules:

- Normal dependencies are active; optional ones require activation.
- `dep:name` activates an optional dependency. Without any explicit `dep:name`
  reference, an optional dependency supplies an implicit feature of its name,
  including a scoped npm name.
- `name/feature` activates the dependency and forwards a feature request.
  `name?/feature` forwards only if another request activates the dependency.
- Requests from all active edges to the same canonical package directory are
  united. Distinct installed versions remain independent; aliases and workspace
  links resolving to the same directory share one set.
- An edge enables its dependency's `default` feature unless it specifies
  `default-features = false`. Another edge can still enable those defaults.
  `--no-default-features` controls only the root package's default request.
- `environments` restricts an edge to `native`, `browser`, or `wasi`. Inactive
  edges neither resolve packages nor contribute features.
- Root `dev-dependencies` contribute during `ferrits test`. Dependencies' own
  development dependencies do not contribute to the application's graph.

`--features` accepts comma-separated or whitespace-separated names and direct
dependency forwarding, such as `--features=@acme/renderer/high-quality`.
`--all-features` enables every root feature, including `default`, even alongside
`--no-default-features`. Unknown selections are errors. Importing an inactive
annotated dependency is an error; put that import inside its feature guard.

The resolver finishes the feature graph to a fixed point before scanning
source dependencies. A late diamond edge can therefore enable a feature
without leaving an earlier package checked under a different configuration.
Cycles terminate because requests only add to finite sets. Package metadata
uses the existing resolver and install-on-miss path; reading metadata does not
require a package to export its root or its `package.json`. Source imports
still obey package exports and the target's conditions.

`ferrits config [build options] entry.ts` prints JSON containing the effective
target, CPU and instruction features, build mode, package feature sets, and
resolved dependency edges. Package manifests and compiler configuration files
participate in test caching and watching, including creation of a previously
absent compiler configuration file.

These rules follow the [Cargo feature model](https://doc.rust-lang.org/cargo/reference/features.html).
This compiler has no procedural macro or build-script compilation context;
those Cargo contexts do not create a second feature graph here.

## One configuration, one evaluator

Resolve configuration before loading the entry's dependencies. One immutable
compilation context owns the normalized target and resolved feature set.
The graph carries that context through checking and code generation. The
toolchain, layouts, public constants, conditional module discovery and cache
identity all derive their answers from it. No thread-local current target,
environment-variable lookup, or host `cfg!` belongs in those readers.

Host configuration is consulted only to resolve an omitted target. Explicit
target aliases normalize once. Unsupported targets are diagnosed rather
than assigned the host's layout. A build for a 32-bit target cannot inherit
eight-byte pointers because the compiler happens to run on a 64-bit machine.

The existing API table remains the authority for the public surface and
lowering. Configuration-backed properties resolve through that table. The
loader does not acquire a second list of property names and values that
could disagree with what the emitted program reads.

The configuration is resolved through these boundaries:

1. The driver combines the invocation, project configuration and supported
   toolchain description into one immutable context.
2. Source bindings and `Ferrits.build` accesses resolve to canonical API members.
3. The evaluator reads those members from the context and determines which
   branches and module dependencies are active.
4. Checking and lowering consume the same context and selection rules.
5. Object and link caches incorporate the effective configuration alongside
   their existing compiler, source and backend inputs.

There is no separate configuration state for the module and global forms. Adding
a target field must extend its canonical declaration and descriptor, with
both public spellings receiving the change through ordinary resolution.

One expression evaluator handles literals, configuration properties,
feature queries, comparisons, parentheses, negation, short-circuit boolean
operators and conditional expressions. It uses each file's semantic binding
identities. The loader, checker and builder ask that evaluator rather than
implementing three versions of constant propagation.

Unknown is distinct from false. `sideEffect() && false` is not a constant
condition: dropping it would drop the call. Neither mutable variables nor
arbitrary functions become configuration inputs. Local constant aliases may
be folded only where initialization and dominance are established; a
forward reference or a captured binding must not lose temporal-dead-zone
behavior. Renaming a direct import needs no such inference. Configuration propagation
through local variable aliases, re-exported facades and user functions is not
implemented; use a direct builtin import or `Ferrits.build` for source guards.

General compile-time execution is outside this mechanism. It does not run
user JavaScript, inspect arbitrary files, or make network requests while
deciding a condition.

## What exclusion means

For a condition known at compile time, only the selected branch contributes
value dependencies, receives semantic checking, or reaches generated code.
A literal import inside the discarded branch is not resolved, read or
compiled. This must hold at every optimization level, including `-O0`, and
must not depend on LLVM removing an unsupported call later.

The containing TypeScript file still has to parse. Configuration is not a
text preprocessor. Top-level static imports remain unconditional; putting
their uses behind a condition does not make their side effects optional.
Conditional module selection uses imports inside the selected branch, as
the existing loader already supports.

This follows the exclusion property of Rust's
[`#[cfg]`](https://doc.rust-lang.org/reference/conditional-compilation.html).
Rust's `cfg!` merely produces a boolean and still requires both branches to
type-check. Here recognized configuration conditions explicitly select
source before checking, while retaining TypeScript expression syntax.
Editors running ordinary `tsc` can still inspect both branches; declaration
files describe the API without pretending that `tsc` performs this compiler's
source selection.

Package `exports` selection must receive the same environment. Keep `ferrits`
and `source` conditions, add `browser` for browser builds, and retain `node`
for the Node-compatible native and WASI environments. Code and declaration
resolution use the same environment conditions, with `types` added only to
the declaration resolver. Package-authored key order still determines which
matching export wins. Do not add implicit filename suffixes or rewrite
unconditional imports behind the author's back.

## Cache and failure behavior

The effective target, build mode and resolved features participate in build
identity, even when two configurations happen to load the same files.
Changing a feature cannot reuse a binary from another configuration.
Equivalent target aliases and reordered feature selections have the same
semantic identity. Backend flags still participate in object and link keys.

Diagnostics distinguish an unknown target, an unknown configuration member,
an undeclared feature and a query that requires a compile-time argument.
Unsupported constructs in the selected branch retain their existing named
refusals. Disabled branches do not suppress configuration-file errors.

## Acceptance checks

The original regression must show `wasm32` and `wasi` in a browser build
made on Linux, with the browser environment selected and no Linux-only
dependency loaded. Native Linux, native macOS when available, both supported
Linux ABIs, browser, WASI previews and threaded WASI need descriptor coverage.

Compiler-level fixtures must also cover:

- Renamed and namespace imports, shadowed names, and unrelated lookalike APIs.
- Equivalent module and `Ferrits.build` queries, including identical errors,
  excluded dependencies and emitted constants.
- Selected branches with unavailable modules in the inactive branch.
- Literal values used as ordinary data, agreeing with conditions and runtime OS queries.
- Short-circuit side effects, unknown conditions and mutable bindings.
- Feature defaults, implications, cycles, unknown names and deterministic ordering.
- Package `browser`/`node` conditions and matching declaration selection.
- Sequential compilations for different targets without configuration leakage.
- Cache reuse within a configuration and separation across configurations.
- No target-query calls, allocations or inactive imports in emitted code at `-O0`.

The compiler should provide the source-selection foundation Rust provides,
while reporting unsupported targets and backend settings by name.

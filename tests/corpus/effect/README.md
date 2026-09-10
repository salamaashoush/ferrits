# Effect execution corpus

Ten deterministic programs cover function utilities, composition, typed failures and recovery,
generators, services and layers, bounded concurrency and fiber joins, resource
cleanup on success and failure, interruption after acquisition, Schema decoding,
and stream transformations. Interruption waits for an explicit signal before
interrupting the child, so the test does not depend on scheduling delays.

The reference is Effect 4.0.0-rc.112, source checkout commit `9bbe1a5`, with Node
26.8.1. All ten programs pass the checked-in expected outputs under Node and
pass TypeScript with the options in `tsconfig.json`. Index checking follows the
Effect source project's setting; it does not enable `noUncheckedIndexedAccess`.

Use the Effect **source checkout** for native compilation. From this directory,
link `node_modules/effect` to its `packages/effect` directory (install the
checkout's own dependencies first). The local checkout used during development
is `/home/sashoush/Workspace/vendor/effect`. The dependency version in
`package.json` records the reference version; the native source corpus should
not silently switch to a different published build or checkout.

From the compiler repository root:

```sh
node node_modules/typescript/bin/tsc -p tests/corpus/effect/tsconfig.json
node tests/corpus/effect/run.mjs --reference-only
node tests/corpus/effect/run.mjs
node tests/corpus/effect/run.mjs --sanitize
```

The runner defaults to `target/release/tsllvm`; `--compiler /path/to/tsllvm`
selects another build. Native runs enable reference-count checks. A test passes
only when Node and native execution both exit successfully with exactly the
expected stdout and no stderr. Each failing run writes its full result to a
separate temporary log. A crash, timeout, mismatch, or compilation error fails
the run; there are no expected native failures or skip exceptions.

The current native result is **1/10 pass**. `functions.ts` exercises `pipe`,
`flow`, and `dual` with direct, curried, predicate, and fallback-arity calls. It
also passes with reference-count checks and the address and undefined-behavior
sanitizers. The other nine programs fail compilation, including prototype-chain
operations, mixed index signatures and named properties, and class intersections.
The broader Effect goal remains unfinished. This corpus runs separately from
the dependency-free `just ready` gate so a green compiler gate cannot be mistaken
for successful Effect execution.

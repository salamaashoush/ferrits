# Effect execution corpus

Nine deterministic programs cover composition, typed failures and recovery,
generators, services and layers, bounded concurrency and fiber joins, resource
cleanup on success and failure, interruption after acquisition, Schema decoding,
and stream transformations. Interruption waits for an explicit signal before
interrupting the child, so the test does not depend on scheduling delays.

The reference is Effect 4.0.0-rc.112, source checkout commit `9bbe1a5`, with Node
26.8.1. All nine programs pass the checked-in expected outputs under Node and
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

Current verified native baseline at compiler `12015110`: **0/9 pass**, all
blocked by compilation errors in the declarations every program reaches through
`effect`'s index, 67 sites in 17 files, and `docs/design/types.md` says which.
The broader Effect goal is unfinished. This corpus runs separately from the
dependency-free `just ready` gate so a green compiler gate cannot be mistaken
for successful Effect execution.

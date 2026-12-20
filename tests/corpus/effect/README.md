# Effect execution corpus

Ten deterministic programs cover function utilities, composition, typed failures and recovery,
generators, services and layers, bounded concurrency and fiber joins, resource
cleanup on success and failure, interruption after acquisition, Schema decoding,
and stream transformations. Interruption waits for an explicit signal before
interrupting the child, so the test does not depend on scheduling delays.

The reference is Effect 4.2.1, the release tagged `effect@4.2.1`, source checkout
commit `97bb35b0d`, with Node 26.10.0. All ten programs pass the checked-in expected outputs under Node and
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

The runner defaults to `target/release/ferrits`; `--compiler /path/to/ferrits`
selects another build. Native runs enable reference-count checks. A test passes
only when Node and native execution both exit successfully with exactly the
expected stdout and no stderr. Each failing run writes its full result to a
separate temporary log. A crash, timeout, mismatch, or compilation error fails
the run; there are no expected native failures or skip exceptions.

The current native result is **0/10 pass**. `functions.ts`, which exercises
`pipe`, `flow` and `dual` and nothing else, compiles and stops as the module
`Pipeable.ts` initialises: `Class` is `function PipeableBase() {}` with its
`prototype` assigned, returned `as any` and typed `new () => Pipeable`. A
plain function read as a constructor is a signature it was not built with, and
since `7587a06e` that read is checked where it crosses rather than taken on
trust, so every program that imports Effect stops there. It passed before
only because the read was unchecked. A constructor function with a prototype
is what Effect's own classes extend (`Data`, `Schema`, `Request`), so the
prototype model is the first thing in the way at run time. The other nine fail
compilation first, on a class's constructor rest parameter and an indexed
access over a union.
The broader Effect goal remains unfinished. This corpus runs separately from
the dependency-free `just ready` gate so a green compiler gate cannot be mistaken
for successful Effect execution.

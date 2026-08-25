# Status

`./test.sh`, `./conformance.sh` and `./benchmarks/verify.sh` all pass.

- [x] A. Closures and function types (lambda lifting, boxed captured cells)
- [x] B. Object literals, interfaces, `null`/`undefined`, `try`/`catch`/`throw`
- [x] C. Standard library: String, Array, Map, Set, iterators
- [x] D. Node surface: process, fs, path; real CLI apps
- [x] E. Promises, async/await, coroutine scheduler, timers
- [x] F. Strict TypeScript conformance (`noUncheckedIndexedAccess` by default)
- [x] G. Optional chaining, `try`/`finally`, default parameters, destructuring
- [x] H. Tuples, class inheritance with vtables, getters and setters

## Not implemented

These are compile errors with a specific message, never silent divergence:

- `any` / `unknown`, generics, and general union types
- regular expressions, generators, `Symbol`, `Proxy`, `eval`
- `JSON.parse` / `JSON.stringify`
- multi-file `import` of your own modules (only `node:` builtins resolve)
- decorators, `abstract`, `static` members, private `#fields`
- builtins as first-class values (`arr.map(String)`)
- a garbage collector: memory is bump-allocated and never freed

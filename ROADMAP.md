# Status

`./test.sh`, `./conformance.sh`, `./benchmarks/verify.sh` and `./rc-test.sh`
all pass. Everything compiles through the MIR, with reference counting always
on; the direct-from-AST path is gone.

- [x] A. Closures and function types (lambda lifting, boxed captured cells)
- [x] B. Object literals, interfaces, `null`/`undefined`, `try`/`catch`/`throw`
- [x] C. Standard library: String, Array, Map, Set, iterators
- [x] D. Node surface: process, fs, path; real CLI apps
- [x] E. Promises, async/await, coroutine scheduler, timers
- [x] F. Strict TypeScript conformance (`noUncheckedIndexedAccess` by default)
- [x] G. Optional chaining, `try`/`finally`, default parameters, destructuring
- [x] H. Tuples, class inheritance with vtables, getters and setters
- [x] I. A mid-level representation, and Perceus reference counting over it
- [x] J. A count on every heap value: strings, arrays, iterators, maps, sets,
      classes, objects, tuples, closures, environments, cells and boxes

## Not implemented

These are compile errors with a specific message, never silent divergence:

- `any` / `unknown`, generics, and general union types
- regular expressions, generators, `Symbol`, `Proxy`, `eval`
- `JSON.parse` / `JSON.stringify`
- multi-file `import` of your own modules (only `node:` builtins resolve)
- decorators, `abstract`, `static` members, private `#fields`
- builtins as first-class values (`arr.map(String)`)
- cycle detection, which will be a compile error rather than a collector
- releasing what a `throw` skips on its way to a handler in another frame
- counting a coroutine frame, so a parked async function releases what it held

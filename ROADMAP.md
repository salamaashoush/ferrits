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
- [x] K. Modules: `import` and `export` in every form, relative paths,
      `node_modules` and `package.json`, one MIR module for the whole program
- [x] L. `typeof`, `void`, `in`, the comma operator, `&&=`, `||=`, `??=`,
      `for...in`, and the property order those and `Object.keys` agree on
- [x] M. `enum`, static class members, `#private` fields, rest parameters
- [x] N. `instanceof` and the narrowing it buys, tagged templates, tuple
      spread, class expressions

## Not implemented

These are compile errors with a specific message, never silent divergence:

- `any` / `unknown`, generics, and general union types
- regular expressions, generators, `Symbol`, `Proxy`, `eval`
- `JSON.parse` / `JSON.stringify`
- import cycles, which have no evaluation order that runs each module once
- importing a value declared only in a `.d.ts`, there being no code behind it
- `delete`, there being no property a fixed layout could remove
- spreading an array into a call, whose length is not known ahead of time
- `new.target`, which is the class as a value, and a class is not a value here
- decorators, `abstract`
- builtins as first-class values (`arr.map(String)`)
- cycle detection, which will be a compile error rather than a collector
- releasing what a `throw` skips on its way to a handler in another frame
- counting a coroutine frame, so a parked async function releases what it held

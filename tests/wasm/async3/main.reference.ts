// The same program written out by hand: each of the five checks in `x.wasm`
// writes its letter, and node has no host for a WASI 0.3 component to hand
// it to. `main.ts` beside this hosts the component through this compiler's
// reader, and `just conformance` holds the two to the same output.
console.log("ABCDE");
console.log("after the component");

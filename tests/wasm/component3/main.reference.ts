// The same program written out by hand: `hi.wasm` writes one line to its
// standard output through a `stream<u8>` and returns, and node has no host
// for a WASI 0.3 component to hand it to. `main.ts` beside this hosts the
// component through this compiler's reader, and `just conformance` holds the
// two to the same output.
console.log("hi from a 0.3 component");
console.log("after the component");

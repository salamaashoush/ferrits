// A WebAssembly module, compiled rather than interpreted.
//
// The bytes are on disk when `ferrits build` runs, so the type section says
// what every export takes and answers and each function becomes an LLVM
// function of its own. `m.add(1, 2)` is a direct call to native code: nothing
// of the module survives to run time, and there is no engine to warm up.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, so
// `import * as m from "./compute.wasm"` gives it a namespace with no exports
// on it. node's answer is the reference, and this file matches it exactly.
import * as m from "./compute.wasm";

const n = (x: number): string => String(x);
const b = (x: bigint): string => String(x);

console.log(`add ${n(m.add(2, 3))} ${n(m.add(-5, 5))} ${n(m.add(2147483647, 1))}`);
console.log(`fib ${n(m.fib(0))} ${n(m.fib(1))} ${n(m.fib(10))} ${n(m.fib(30))}`);
console.log(`triangle ${b(m.triangle(0))} ${b(m.triangle(5))} ${b(m.triangle(100000))}`);
console.log(`mix64 ${b(m.mix64(1n))} ${b(m.mix64(-1n))} ${b(m.mix64(1234567890123n))}`);
console.log(`pick ${n(m.pick(0))} ${n(m.pick(1))} ${n(m.pick(2))} ${n(m.pick(9))}`);
console.log(`folded ${n(m.folded(2.5, -1.25))} ${n(m.folded(-0.5, 0.5))}`);
console.log(`squaref32 ${n(m.squaref32(1.1))} ${n(m.squaref32(2))}`);
console.log(`indirect ${n(m.via(0, 41))} ${n(m.via(1, 21))}`);
console.log(`globals ${n(m.bump())} ${n(m.bump())} ${n(m.getRatio())} ${n(m.counter)}`);

// A tail call replaces the frame rather than pushing one, so two million turns
// of this run in the stack one turn needs.
console.log(`countdown ${b(m.countdown(2000000, 0n))}`);

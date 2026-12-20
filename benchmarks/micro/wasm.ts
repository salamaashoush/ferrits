// A wasm module compiled rather than interpreted, against the engines that
// JIT one.
//
//   ./target/release/ferrits build benchmarks/micro/wasm.ts -o /tmp/w && /tmp/w
//   node benchmarks/micro/wasm.mjs
//   bun  benchmarks/micro/wasm.mjs
//
// `wasm.mjs` beside this is the same measurement written the way an engine can
// run it, because bun does not implement the WebAssembly ESM integration.
//
// Three shapes, because they answer differently. `boundary` is a call and
// nothing else, which is what an ahead-of-time module wins outright: the call
// is a direct one to a native symbol where an engine crosses a trampoline.
// `collatz` is a hot loop with no memory in it, where a warm JIT reaches the
// same code an optimiser does and the honest answer is a tie. `hash` reads
// bytes, so every turn pays the bounds check an engine avoids with a guard
// page.
import * as w from "./wasm.wasm";

const p = 1024;
const bytes = new Uint8Array(w.memory.buffer, p, 65536);
for (let i = 0; i < bytes.length; i++) bytes[i] = (i * 31) % 255;

let t = Date.now();
let acc = 0;
for (let i = 0; i < 20000000; i++) acc = w.tiny(acc, i);
console.log("boundary:" + (Date.now() - t));

t = Date.now();
const c = w.collatz(400000);
console.log("collatz:" + (Date.now() - t));

t = Date.now();
const h = w.hash(p, 65536, 400);
console.log("hash:" + (Date.now() - t));

console.log("check:" + acc + " " + c + " " + h);

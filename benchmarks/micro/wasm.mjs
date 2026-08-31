// The same measurement as `wasm.ts`, written the way an engine can run it:
// the bytes are read, compiled and instantiated when the program starts.
import fs from "node:fs";

const bytes0 = fs.readFileSync(new URL("./wasm.wasm", import.meta.url));
const w = new WebAssembly.Instance(new WebAssembly.Module(bytes0)).exports;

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

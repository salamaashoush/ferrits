// Two million small digests, which is where the boundary shows and the
// compression function does not: 64 bytes is one block plus padding, so almost
// all of the time is what the engine does around the call.
import { hash } from "node:crypto";
const small = new Uint8Array(64);
small.fill(0x61);
// A warmup, so a JIT is measured warm and this compiler is measured the same.
for (let i = 0; i < 100000; i++) hash("sha256", small);
const start = Date.now();
let sink = 0;
for (let i = 0; i < 2000000; i++) sink += hash("sha256", small).length;
console.log("hash_small:" + (Date.now() - start));
console.log("check:" + sink);

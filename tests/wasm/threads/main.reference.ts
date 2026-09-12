// What `main.ts` prints, for node: the module beside it spawns threads
// through `wasi.thread-spawn`, which node's `node:wasi` does not implement,
// so the sums are written out here and `just conformance` holds the two
// together.
let total = 0;
for (let round = 0; round < 16; round++) total += (64 * 65) / 2;
console.log("total " + total);

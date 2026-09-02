// The mirror of `readbytes.ts`: the same buffer written over and over, as
// bytes rather than as text.
//
// `writefile.ts` holds a reference to a string across the call and writes its
// bytes where they already are. This does the same for a typed array, which is
// the shape a program that built its own bytes has: the array is what the
// program holds, the descriptor takes the same memory, and nothing is
// converted at either end. Node copies a Buffer into its own write path.
import { writeFileSync } from "node:fs";

const path = "/tmp/tsllvm-writebytes-bench.bin";

// A little over 4 MB, filled once here rather than inside the loop.
const payload = new Uint8Array(4 * 1024 * 1024);
for (let i = 0; i < payload.length; i++) payload[i] = i & 255;

// A hundred, for the reason `readfile.ts` gives.
const N = 100;
const start = Date.now();
for (let i = 0; i < N; i++) writeFileSync(path, payload);
console.log("writebytes:" + (Date.now() - start));
console.log("check:" + payload.length * N);

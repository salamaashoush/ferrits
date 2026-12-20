// Writing the same large buffer over and over, which is the mirror of
// `readfile.ts` and has the same question behind it: how many times the bytes
// are moved between the string and the descriptor.
//
// Node copies the string into a Buffer and writes that. This runtime holds a
// reference to the string across the call and writes its bytes where they
// already are, so nothing is moved at all.
import { writeFile } from "node:fs/promises";

const path = "/tmp/ferrits-writefile-bench.txt";

let block = "";
for (let i = 0; i < 512; i++) block += "the quick brown fox jumps over it\n";
let all = "";
// A little over 4 MB, flattened once here rather than inside the loop.
for (let i = 0; i < 240; i++) all += block;
const payload = all.length > 0 ? all : "";

// A hundred, for the reason `readfile.ts` gives: a short burst measures the
// core it was scheduled on rather than the work.
const N = 100;
const start = Date.now();
for (let i = 0; i < N; i++) await writeFile(path, payload);
console.log("writefile:" + (Date.now() - start));
console.log("check:" + payload.length * N);

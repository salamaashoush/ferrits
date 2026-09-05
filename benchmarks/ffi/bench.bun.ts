// bun's own surface. Comparing bun through a `node:ffi` it does not have would
// measure an emulation rather than bun.
import { dlopen, FFIType } from "bun:ffi";
const { symbols: { addi } } = dlopen(process.argv[process.argv.length - 1], {
  addi: { args: [FFIType.i32, FFIType.i32], returns: FFIType.i32 },
});
const N = 100000000;
for (let w = 0; w < 3; w++) { let warm = 0; for (let i = 0; i < 1000000; i++) warm += addi(i, 1); }
const t = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += addi(i, 1);
console.log("ffi_addi:" + (Date.now() - t));
console.log("check:" + s);

// A hundred million calls of `int addi(int, int)` out of a `-O2` shared object
// opened at run time, which is the smallest foreign call there is: two
// arguments in registers, one add, one return. What it measures is the
// boundary and nothing else.
//
// `benchmarks/ffi/run.sh` prints the C `dlsym` loop beside it, and that column
// is the point. The signature is written out here, so it is known before the
// program runs and the call is the instruction the C loop emits; node reads
// the same signature through libffi at every call.
import { dlopen } from "node:ffi";

const path = process.argv[process.argv.length - 1];
if (path === undefined) throw new Error("usage: bench <library>");
const { functions } = dlopen(path, {
  addi: { arguments: ["i32", "i32"], return: "i32" },
});

const N = 100000000;
// A warmup, so a JIT is measured warm and this compiler is measured the same.
for (let w = 0; w < 3; w++) {
  let warm = 0;
  for (let i = 0; i < 1000000; i++) warm += functions.addi(i, 1);
}
const t = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += functions.addi(i, 1);
console.log("ffi_addi:" + (Date.now() - t));
console.log("check:" + s);

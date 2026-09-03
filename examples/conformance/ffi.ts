// `node:ffi`, and the place where this compiler's whole argument is one
// instruction rather than a paragraph.
//
// A signature written out at the call is known before the program runs, so a
// foreign call is an LLVM `call` with the C types on it. Node reads the same
// signature at every call through libffi, which is 15.19 ns a call there
// against a C `dlsym` loop's 1.27; the loop this emits is the eight
// instructions that loop is, measured at 1.11 to 1.27.
//
// A signature this compiler cannot read is a compile error naming it. That is
// what makes the rest safe: there is no cif here to fall back to, and an
// approximation is the thing the contract refuses.
//
// The library is `null`, which is the running image: every symbol below is
// libc's, so this needs nothing built beside it.
//
// The type names are the ones node's own declarations know. Its runtime also
// takes `float32` and `float64`, and this compiler takes both too, but
// `@types/node` lists only `float`, `f32`, `double` and `f64`, and a program
// this compiler accepts that `tsc` rejects is a bug in the same way the
// reverse is.
import { dlopen } from "node:ffi";

const { lib, functions } = dlopen(null, {
  abs: { arguments: ["int32"], return: "int32" },
  llabs: { arguments: ["int64"], return: "int64" },
  fabs: { arguments: ["double"], return: "double" },
  isalpha: { arguments: ["int32"], return: "int32" },
});

console.log(functions.abs(-5), functions.abs(0), functions.abs(7));

// A 64-bit integer crosses as a `bigint`, which is node's own rule and not a
// choice here: no double holds this value and rounding it would be a wrong
// answer rather than a slow one.
console.log(functions.llabs(-9007199254740993n));
console.log(functions.llabs(9223372036854775807n));

// A double goes through the floating-point registers, and the same `number`
// that would have been an integer above is one here.
console.log(functions.fabs(-1.5), functions.fabs(2.25));

// An `int32` answer used as a boolean, which is what most of libc's
// predicates are: what crosses is the number and the program does the test.
console.log(functions.isalpha(97) !== 0, functions.isalpha(48) !== 0);

// A loop, so the shape the disassembly was read off is the shape this runs.
let total = 0;
for (let i = -1000; i < 1000; i++) total += functions.abs(i);
console.log("sum of |i| over [-1000, 1000):", total);

lib.close();

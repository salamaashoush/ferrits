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
import {
  DynamicLibrary,
  dlopen,
  exportString,
  getInt32,
  getUint8,
  setUint8,
  toBuffer,
  toString,
} from "node:ffi";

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

// The handle on its own, which is `dlopen` without the definitions: the
// symbols are resolved by name afterwards and the signature is read at each
// of those calls instead.
const image = new DynamicLibrary(null);
const c = image.getFunctions({
  malloc: { arguments: ["u64"], return: "pointer" },
  free: { arguments: ["pointer"], return: "void" },
  strlen: { arguments: ["pointer"], return: "u64" },
  qsort: { arguments: ["pointer", "u64", "u64", "pointer"], return: "void" },
});
const one = image.getFunction("abs", { arguments: ["i32"], return: "i32" });
console.log("one at a time:", one(-11));
console.log("an address is a bigint:", typeof image.getSymbol("abs"));

// Reading and writing through an address. A `pointer` crosses as a `bigint`
// and this is what it points at; nothing here checks anything and node checks
// nothing either, the address having come from C.
// A `pointer` answer is `bigint | null`, because `malloc` can fail: node's own
// declaration says so and a program that has to check gets a type that makes
// it.
const at = c.malloc(32n);
if (at === null) throw new Error("out of memory");
exportString("hello", at, 32);
console.log("strlen agrees:", c.strlen(at));
console.log("read back:", toString(at));
setUint8(at, 0, 74);
console.log("after a write:", toString(at), "first byte", getUint8(at, 0));
console.log("the same four bytes as an i32:", getInt32(at, 0));
console.log("copied out:", toBuffer(at, 5).length);

// A TypeScript closure C calls. There is no `void *` on this side of the
// boundary for the environment, so the thunk's own identity carries it: the
// compiler writes a fixed set per signature, each knowing its slot, and
// registering takes the next free one. libffi writes one at run time instead
// and needs memory that is both writable and executable to do it.
let comparisons = 0;
// The signature first, which is the order node's own declarations spell. Its
// runtime takes either, so this does too.
const compare = image.registerCallback(
  { arguments: ["pointer", "pointer"], return: "i32" },
  (): number => {
    comparisons++;
    return 0;
  },
);
c.qsort(at, 4n, 4n, compare);
console.log("the comparator ran:", comparisons > 0);
image.unregisterCallback(compare);
c.free(at);
image.close();

lib.close();

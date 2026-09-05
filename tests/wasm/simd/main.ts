// The vector proposal, as LLVM's own vectors.
//
// A `v128` is `<16 x i8>` and each instruction reads it at the lane shape its
// name gives, so `i8x16.add` is one `add` and `f32x4.div` is one `fdiv`. A
// target that has the instruction gets the instruction; a target that does not
// gets the expansion its backend writes, which is what an interpreter would
// have had to write by hand.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, so
// `import * as m from "./simd.wasm"` gives it a namespace with no exports.
import * as m from "./simd.wasm";

const n = (x: number): string => String(x);

console.log(`lanes ${n(m.lanes(1, 2, 3, 4))} ${n(m.lanes(-1, 0, 1000, -1000))}`);
console.log(`lanes ${n(m.lanes(2147483647, -2147483648, 0, 7))}`);
console.log(`fsum ${n(m.fsum(1.5, 2.5))} ${n(m.fsum(-3, 0.25))} ${n(m.fsum(9, 3))}`);
console.log(`shuffled ${n(m.shuffled(0))} ${n(m.shuffled(3))} ${n(m.shuffled(-1))}`);

const b = new Uint8Array(m.memory.buffer);
for (let i = 0; i < 16; i++) b[i] = (i * 17) % 251;
console.log(`bytes16 ${n(m.bytes16(0))}`);
let out = "";
for (let i = 0; i < 16; i++) out += `${n(b[i] ?? -1)} `;
console.log(`after ${out.trim()}`);

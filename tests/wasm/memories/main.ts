// Two memories in one module, one of them addressed with sixty-four bits.
//
// A module may have more than one linear memory, and each is an `ArrayBuffer`
// of its own with its own views. The second one here is a memory64: its
// addresses are `i64` rather than `i32`, so every operand naming one is a
// `bigint` on this side and the bounds check has to reckon with a sum that can
// wrap, which the 32-bit one cannot.
//
// `memory.copy` between two memories is the thing one memory could not
// express, and it is what the proposal is for.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, so
// `import * as m from "./memories.wasm"` gives it a namespace with no exports.
import * as m from "./memories.wasm";

const n = (x: number): string => String(x);
const b = (x: bigint): string => String(x);

console.log(`data ${n(m.read0(0))} ${n(m.read1(0n))} ${n(m.read0(4))} ${n(m.read1(4n))}`);

const first = new Uint8Array(m.small.buffer, 0, 16);
const second = new Uint8Array(m.wide.buffer, 0, 17);
const d = new TextDecoder();
console.log(`views ${d.decode(first)} | ${d.decode(second)}`);

m.write0(64, 0x01020304);
m.write1(64n, 0x05060708);
console.log(`writes ${n(m.peek0(64))} ${n(m.peek1(64n))} ${n(m.read0(64))} ${n(m.read1(64n))}`);

console.log(`pages ${n(m.pages0())} ${b(m.pages1())}`);
console.log(`grow ${n(m.grow0(1))} ${n(m.pages0())} ${b(m.grow1(2n))} ${b(m.pages1())}`);
console.log(`limits ${n(m.grow0(4))} ${b(m.grow1(9n))}`);

m.copyInto(200n, 0, 16);
console.log(`across ${n(m.read1(200n))} ${n(m.read1(203n))}`);
m.fillWide(300n, 88, 4n);
console.log(`fill ${n(m.read1(300n))} ${n(m.read1(303n))} ${n(m.read1(304n))}`);

function trap(label: string, f: () => void): void {
  try { f(); console.log(`${label} no trap`); }
  catch (e) { const x = e as Error; console.log(`${label} ${x.name}: ${x.message}`); }
}
trap("wide past the end", () => { m.peek1(1n << 40n); });
// An address that would wrap the sum a 32-bit memory cannot reach.
trap("wide wrapped", () => { m.peek1(0xfffffffffffffff0n); });
trap("small past the end", () => { m.peek0(1 << 30); });

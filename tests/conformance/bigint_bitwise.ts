import { strictEqual } from "node:assert";

const values: bigint[] = [0n, 1n, -1n, 255n, -255n];
for (const bits of [29n, 30n, 31n, 32n, 61n, 62n, 63n, 64n, 95n, 96n, 127n, 128n, 129n, 256n, 600n]) {
  const bound = 1n << bits;
  for (const delta of [-1n, 0n, 1n]) values.push(bound + delta, -bound - delta);
}
for (const a of values) {
  for (const b of values) {
    const and = a & b;
    const or = a | b;
    const xor = a ^ b;
    strictEqual(and | xor, or);
    strictEqual(xor ^ b, a);
    strictEqual(~and, ~a | ~b);
    strictEqual(~or, ~a & ~b);
    console.log(and, or, xor);
  }
  for (const bits of [0, 1, 29, 30, 31, 32, 61, 62, 63, 64, 65, 95, 96, 127, 128, 129, 256, 601, 1024]) {
    const mask = (1n << BigInt(bits)) - 1n;
    strictEqual(BigInt.asUintN(bits, a), a & mask);
    console.log(BigInt.asIntN(bits, a), BigInt.asUintN(bits, a));
  }
}

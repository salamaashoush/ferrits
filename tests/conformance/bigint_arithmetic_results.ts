import { strictEqual } from "node:assert";

const values: bigint[] = [0n, 1n, -1n];
for (const bits of [29n, 30n, 31n, 32n, 61n, 62n, 63n, 64n, 127n, 128n, 129n, 256n, 600n]) {
  const bound = 1n << bits;
  for (const delta of [-1n, 0n, 1n]) values.push(bound + delta, -bound - delta);
}
for (const a of values) {
  for (const b of values) {
    const sum = a + b;
    const difference = a - b;
    const product = a * b;
    strictEqual(sum - b, a);
    strictEqual(difference + b, a);
    if (b !== 0n) strictEqual(product / b, a);
    console.log(sum, difference, product);
  }
  strictEqual(new Map<bigint, number>([[a - a, 7]]).get(0n), 7);
}

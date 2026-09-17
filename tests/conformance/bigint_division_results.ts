import { strictEqual } from "node:assert";

const values: bigint[] = [0n, 1n, -1n];
for (const bits of [29n, 30n, 31n, 32n, 61n, 62n, 63n, 64n, 95n, 96n, 127n, 128n, 129n, 256n, 600n]) {
  const bound = 1n << bits;
  for (const delta of [-1n, 0n, 1n]) {
    values.push(bound + delta, -bound - delta);
  }
}
for (const a of values) {
  for (const b of values) {
    if (b === 0n) continue;
    const q = a / b;
    const r = a % b;
    strictEqual(q * b + r, a);
    strictEqual(r === 0n || (r < 0n) === (a < 0n), true);
    const magnitude = r < 0n ? -r : r;
    strictEqual(magnitude < (b < 0n ? -b : b), true);
    console.log(q, r);
  }
}

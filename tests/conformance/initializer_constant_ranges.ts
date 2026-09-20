import { strictEqual } from "node:assert";

function makeTable(): Uint8Array {
  const result = new Uint8Array(64);
  for (let i = 0; i < result.length; i++) result[i] = (i * i + 17) & 255;
  return result;
}

const table = makeTable();
const ZERO = 0n;
const THREE = 3n;

function positiveQuotient(input: bigint): bigint {
  const value = BigInt.asIntN(64, input);
  if (value <= ZERO) return ZERO;
  return value / THREE;
}

const calls = [positiveQuotient];
for (const input of [0n, 1n, -1n, 31n, 9223372036854775807n, 1n << 200n]) {
  const bounded = BigInt.asIntN(64, input);
  strictEqual(calls[0]!(input), bounded <= 0n ? 0n : bounded / 3n);
}
for (let i = 0; i < table.length; i++) strictEqual(table[i], (i * i + 17) & 255);
console.log("initializer constant ranges");

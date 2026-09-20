import { strictEqual } from "node:assert";

function remainder(a: number, b: number): number { return ((a | 0) % (b | 0)) | 0; }

function wideRemainder(a: bigint, b: bigint): number {
  const x = Number(BigInt.asIntN(52, a));
  const y = Number(BigInt.asIntN(52, b));
  return (x % y) | 0;
}

function observed(a: number, b: number): number { return a % b; }

let checked = 0;
const values = [-2147483648, -2147483647, -65537, -257, -2, -1, -0, 0,
  1, 2, 257, 65537, 2147483647, 2147483648, 4294967295, 1.5, NaN, Infinity, -Infinity];
for (const a of values) {
  for (const b of values) {
    const x = BigInt(a | 0), y = BigInt(b | 0);
    strictEqual(remainder(a, b), y === 0n ? 0 : Number(x % y));
    checked++;
  }
}
const wideValues = [-(1n << 51n), -2147483648n, -1n, 0n, 1n,
  2147483647n, (1n << 51n) - 1n, 1n << 250n];
for (const a of wideValues) {
  for (const b of wideValues) {
    const x = BigInt.asIntN(52, a), y = BigInt.asIntN(52, b);
    strictEqual(wideRemainder(a, b), y === 0n ? 0 : Number(BigInt.asIntN(32, x % y)));
    checked++;
  }
}
strictEqual(Object.is(observed(-4, 2), -0), true);
strictEqual(Object.is(observed(-0, 1), -0), true);
strictEqual(Number.isNaN(observed(1, 0)), true);
strictEqual(Number.isNaN(observed(Infinity, 3)), true);
console.log("number remainder selection", checked);

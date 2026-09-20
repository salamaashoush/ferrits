import { strictEqual } from "node:assert";

function shifted(value: bigint, divisor: number): number {
  return (Number(BigInt.asUintN(64, value) >> 41n) / (divisor | 0)) | 0;
}

function masked(value: bigint, divisor: number): number {
  return (Number(value & 0x7fffffn) % (divisor | 0)) | 0;
}

const values = [0n, 1n, -1n, 1n << 63n, (1n << 64n) - 1n, -(1n << 100n) + 7n];
const divisors = [0, 1, -1, 3, -7, 2147483647, -2147483648];
for (const value of values) {
  for (const divisor of divisors) {
    const numerator = Number(BigInt.asUintN(64, value) >> 41n);
    const residue = Number(value & 0x7fffffn);
    const quotient = shifted(value, divisor);
    const remainder = masked(value, divisor);
    strictEqual(quotient, (numerator / divisor) | 0);
    strictEqual(remainder, (residue % divisor) | 0);
    console.log(quotient, remainder);
  }
}

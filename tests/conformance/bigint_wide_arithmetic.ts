import { strictEqual } from "node:assert";

function divide(a: bigint, b: bigint): bigint {
  const lhs = BigInt.asIntN(64, a) << 32n;
  const rhs = BigInt.asIntN(64, b);
  const quotient = lhs / rhs;
  const remainder = lhs % rhs;
  strictEqual(quotient * rhs + remainder, lhs);
  console.log(quotient, remainder);
  return BigInt.asIntN(64, quotient);
}

function operations(a: bigint, b: bigint): bigint {
  const x = BigInt.asIntN(64, a);
  const y = BigInt.asUintN(64, b);
  const sum = (x << 33n) + y;
  const difference = (x << 33n) - y;
  const product = x * BigInt.asIntN(32, b);
  const shifted = sum >> 17n;
  console.log(sum, difference, product, shifted);
  return BigInt.asIntN(64, sum ^ difference ^ product ^ shifted);
}

const values: bigint[] = [0n, 1n, -1n];
for (const bits of [31n, 32n, 61n, 62n, 63n, 64n, 127n, 128n, 600n]) {
  const bound = 1n << bits;
  for (const delta of [-1n, 0n, 1n]) values.push(bound + delta, -bound - delta);
}
for (const a of values) {
  for (const b of values) {
    console.log(operations(a, b));
    if (BigInt.asIntN(64, b) !== 0n) console.log(divide(a, b));
  }
}

let effects = "";
function operand(value: number): bigint {
  effects += String(value);
  return BigInt(value);
}
try {
  divide(operand(3), operand(0));
} catch (error) {
  strictEqual(error instanceof RangeError, true);
  console.log(String(error));
} finally {
  effects += "done";
}
strictEqual(effects, "30done");

function remainder(a: bigint, b: bigint): bigint {
  const value = BigInt.asIntN(64, a) << 64n;
  const divisor = BigInt.asIntN(64, b);
  return BigInt.asIntN(64, value % divisor);
}
strictEqual(remainder(-9223372036854775808n, -1n), 0n);

function unbounded(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, (a << 32n) / b);
}
console.log(unbounded((1n << 600n) + 123n, (1n << 599n) + 7n));

function changingShift(value: bigint, small: boolean): bigint {
  let shift = 32n;
  if (small) shift = 1n;
  return BigInt.asIntN(64, (BigInt.asIntN(64, value) << shift) / 3n);
}
console.log(changingShift(123456789n, false), changingShift(123456789n, true));

function captured(): bigint {
  let value = 123n;
  const change = (): void => { value = (1n << 200n) + 987n; };
  change();
  return BigInt.asIntN(64, value / 7n);
}
console.log(captured());

import { strictEqual } from "node:assert";

let calls = 0;

function signed64(value: bigint): number {
  calls++;
  return Number(BigInt.asIntN(64, value));
}

function unsigned63(value: bigint): number {
  calls++;
  return Number(BigInt.asUintN(63, value));
}

function unsigned64(value: bigint): number {
  calls++;
  return Number(BigInt.asUintN(64, value));
}

function signed128(value: bigint): number {
  calls++;
  return Number(BigInt.asIntN(128, value));
}

function arbitrary(value: bigint): number {
  calls++;
  return Number(value);
}

function shifted(value: bigint): number {
  calls++;
  const bounded = BigInt.asUintN(64, value);
  const alias = bounded;
  return Number(alias >> 56n);
}

function masked(value: bigint): number {
  calls++;
  return Number(value & 9223372036854775807n);
}

function mutation(value: bigint, replace: boolean): number {
  let result = BigInt.asIntN(64, value);
  if (replace) result = value;
  return Number(result);
}

function captured(value: bigint): number {
  let result = BigInt.asIntN(64, value);
  function replace(): void { result = value; }
  replace();
  return Number(result);
}

const width = Number(process.argv[2] ?? "211");
const huge = (1n << BigInt(width)) + (1n << BigInt(width - 54)) + 1n;
const values = [
  0n, 1n, -1n,
  (1n << 53n) - 1n, 1n << 53n, (1n << 53n) + 1n,
  (1n << 53n) + 3n, -((1n << 53n) + 3n),
  (1n << 62n) - 1n, 1n << 62n, -(1n << 62n),
  (1n << 63n) - 1n, 1n << 63n, -(1n << 63n), -(1n << 63n) - 1n,
  (1n << 64n) - 1n, 1n << 64n, -(1n << 64n),
  (1n << 127n) - 1n, 1n << 127n, -(1n << 127n),
  (1n << 126n) + (1n << 73n) - 1n, (1n << 126n) + (1n << 73n),
  (1n << 126n) + (1n << 73n) + 1n,
  (1n << 128n) - 1n, 1n << 128n, huge, -huge,
  (1n << 1024n) - (1n << 970n), 1n << 1024n, -(1n << 1024n),
];
const functions: ((value: bigint) => number)[] = [signed64, unsigned63, unsigned64, signed128, arbitrary, shifted, masked];
for (const value of values) {
  const expected = [
    Number(BigInt.asIntN(64, value)), Number(BigInt.asUintN(63, value)),
    Number(BigInt.asUintN(64, value)), Number(BigInt.asIntN(128, value)), Number(value),
    Number(BigInt.asUintN(64, value) >> 56n), Number(value & 9223372036854775807n),
  ];
  for (let i = 0; i < functions.length; i++) {
    const actual = functions[i]!(value);
    strictEqual(actual, expected[i]);
    if (value === 0n) strictEqual(Object.is(actual, -0), false);
    console.log(i, actual);
  }
  strictEqual(mutation(value, false), expected[0]);
  strictEqual(mutation(value, true), expected[4]);
  strictEqual(captured(value), expected[4]);
}
strictEqual(calls, values.length * functions.length);
console.log("bigint number conversions", calls);

const aboveTie = (1n << 126n) + (1n << 73n) + 1n;
strictEqual(signed128(aboveTie), 8.507059173023463e37);
strictEqual(arbitrary(aboveTie), 8.507059173023463e37);
strictEqual(signed128(-aboveTie), -8.507059173023463e37);
strictEqual(arbitrary(-aboveTie), -8.507059173023463e37);

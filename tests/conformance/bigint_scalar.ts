import { strictEqual, throws } from "node:assert";

function add(a: bigint, b: bigint): bigint { return BigInt.asIntN(64, a + b); }
function product(a: bigint, b: bigint): bigint { return BigInt.asIntN(64, (a * b) >> 17n); }
function wrap(value: bigint): bigint { return BigInt.asUintN(64, value); }
function observe(value: bigint): string { return value.toString(); }
function fromNumber(value: number): bigint { return BigInt.asIntN(64, BigInt(value)); }
function divided(value: bigint, divisor: bigint): bigint { return BigInt.asIntN(64, (value << 32n) / divisor); }

for (const start of [0n, 1n, -1n, 9223372036854775807n, -9223372036854775808n]) {
  let value = BigInt.asIntN(64, start);
  const history: bigint[] = [];
  for (let i = 0; i < 20; i++) {
    value = add(product(value, -987654321n), BigInt(i));
    if (i % 3 === 0) history.push(value);
  }
  console.log(start, value, history.join(","), observe(value));
}
let signed = BigInt.asIntN(64, -9223372036854775808n);
let unsigned = wrap(-1n);
for (let i = 0; i < 10; i++) {
  signed = BigInt.asIntN(64, signed - 1n);
  unsigned = wrap(unsigned + 7n);
  console.log(signed, unsigned, BigInt.asIntN(64, (signed * unsigned) >> 32n));
}
let mixed = BigInt.asIntN(64, -1n);
for (let i = 0; i < 6; i++) {
  mixed = i % 2 === 0 ? wrap(-1n) : BigInt.asIntN(64, -1n);
  console.log(mixed, BigInt.asIntN(64, mixed >> 32n));
}
let unbounded = 1n;
for (let i = 0; i < 6; i++) {
  unbounded *= 1234567890123456789n;
  console.log(add(unbounded, signed));
}
const held = [signed, unsigned];
const copied = signed;
signed = add(signed, 7n);
strictEqual(held[0], copied);
strictEqual(signed, add(copied, 7n));
throws(() => { console.log(add(1n / BigInt(0), signed)); }, /zero/);
let preserved = BigInt.asIntN(64, -9223372036854775808n);
try { preserved = fromNumber(1.5); } catch {
  strictEqual(preserved, -9223372036854775808n);
}
strictEqual(preserved, -9223372036854775808n);
throws(() => { fromNumber(Number.NaN); }, /cannot be converted/);
strictEqual(add(fromNumber(123), 4n), 127n);
for (let i = 0; i < 5; i++) {
  throws(() => { divided(9223372036854775807n, 0n); }, /zero/);
  strictEqual(divided(9223372036854775807n, 4294967296n), 9223372036854775807n);
}
console.log("bounded arithmetic preserves escaped values");

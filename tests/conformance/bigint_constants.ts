import { strictEqual, throws } from "node:assert";

const a = 0x123456789abcdef0123456789abcdefn;
const b = 0b110101101011101010110101101n;
const negative = -a;
console.log(a + b, a - b, a * b, a / b, a % b);
console.log(negative + b, negative - b, negative * b, negative / b, negative % b);
console.log(a & b, negative | b, negative ^ b, ~negative);
console.log(a << 127n, negative >> 97n, negative << -97n, b >> -41n);
console.log(BigInt.asIntN(64, a / b), BigInt.asUintN(64, negative / b));
console.log(BigInt.asIntN(17, (a * b) >> 39n), BigInt.asUintN(7, ~a));
console.log(BigInt(2 ** 100), BigInt(-0), BigInt(true), BigInt(false));
function choose(on: boolean): bigint {
  let value = 129n;
  if (on) value = -257n;
  return BigInt.asIntN(8, value);
}
strictEqual(choose(true), -1n);
strictEqual(choose(false), -127n);
let evolving = 1n;
for (let i = 0; i < 10; i++) {
  evolving = (evolving << 5n) + BigInt(i);
  console.log(evolving);
}
let effects = 0;
function input(): bigint { effects++; return 7n; }
strictEqual(BigInt.asIntN(64, input() * 3n), 21n);
strictEqual(effects, 1);
throws(() => { console.log(a / 0n); }, /zero/);
throws(() => { console.log(a % 0n); }, /zero/);
throws(() => { console.log(BigInt(1.25)); }, /cannot be converted/);
console.log("constant arithmetic preserves branches and effects");

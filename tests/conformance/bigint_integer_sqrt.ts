import { integerSqrt } from "../../lib/@ferrits/math/index.ts";

let checks = 0;
let checksum = 0n;
function check(n: bigint): void {
  const a = integerSqrt(n);
  if (a < 0n || a * a > n || (a + 1n) * (a + 1n) <= n) {
    throw new Error("integerSqrt failed: " + n.toString() + " -> " + a.toString());
  }
  checks += 1;
  checksum = BigInt.asUintN(64, checksum ^ a);
}

for (let n = 0n; n < 65536n; n += 1n) check(n);
for (let bit = 0n; bit <= 4096n; bit += 1n) {
  const n = 1n << bit;
  check(n - 1n);
  check(n);
  check(n + 1n);
}
let state = 0x243f6a8885a308d3n;
function random64(): bigint {
  state = BigInt.asUintN(64, state ^ (state << 13n));
  state = BigInt.asUintN(64, state ^ (state >> 7n));
  state = BigInt.asUintN(64, state ^ (state << 17n));
  return state;
}
for (let i = 0; i < 100000; ++i) {
  check((random64() << 64n) | random64());
  const a = random64();
  const square = a * a;
  check(square - 1n);
  check(square);
  check(square + 1n);
}
for (let i = 0; i < 2000; ++i) {
  let a = 0n;
  for (let limb = 0; limb < 1 + i % 32; ++limb) a = (a << 64n) | random64();
  const square = a * a;
  check(square - 1n);
  check(square);
  check(square + 1n);
}
let rejected = false;
try { integerSqrt(-1n); } catch (error) { rejected = error instanceof RangeError; }
if (!rejected) throw new Error("negative input did not throw RangeError");
console.log("integerSqrt verification passed", checks, checksum.toString());

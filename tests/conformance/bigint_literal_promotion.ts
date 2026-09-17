function masks(input: bigint): void {
  const value = BigInt.asIntN(64, input);
  const narrow = value & 0x7fff_ffff_ffff_ffffn;
  const wide = (value << 63n) & 0x7fff_ffff_ffff_ffff_ffff_ffff_ffff_ffffn;
  const shifted = value >> ((BigInt.asUintN(64, input) & 0x7fffffffffffffffn) << 64n);
  console.log(BigInt.asUintN(64, narrow), narrow);
  console.log(BigInt.asUintN(64, wide), wide);
  console.log(BigInt.asIntN(64, shifted), shifted);
  const negative = -170141183460469231731687303715884105728n;
  const remainder = negative % (BigInt.asIntN(64, input) | 1n);
  console.log(BigInt.asIntN(64, remainder), remainder, negative);
}

function merging(input: bigint, choose: boolean): void {
  let mask = 0x7fffffffffffffffn;
  if (choose) mask = 0xffffffffffffffffn;
  const result = BigInt.asIntN(64, input) & mask;
  console.log(BigInt.asUintN(64, result), result, mask);
  mask += input;
  console.log(BigInt.asUintN(64, mask), mask);
}

function unbounded(input: bigint): void {
  const mask = 0xffffffffffffffffffffffffffffffffn;
  const result = input & mask;
  console.log(BigInt.asUintN(64, result), result, mask);
}

function products(a: bigint, b: bigint): void {
  const x = BigInt.asUintN(64, a) & 0x7fffffffffffffffn;
  const y = BigInt.asIntN(64, b);
  const product = x * y + 1n;
  const signedProduct = BigInt.asIntN(64, a) * y;
  console.log(BigInt.asIntN(64, product), product);
  console.log(BigInt.asIntN(64, signedProduct), signedProduct);
}

function cachedBranch(input: bigint, choose: boolean): void {
  let mask = 0x7fffffffffffffffn;
  if (choose) mask = 0xffffffffffffffffn;
  const copy = mask;
  const result = BigInt.asIntN(64, input) & copy;
  console.log(BigInt.asUintN(64, result), result, mask, copy);
}

for (const value of [0n, 1n, -1n, 0x7fffffffffffffffn, -9223372036854775808n,
  0xffffffffffffffffn, (1n << 300n) + 37n, -(1n << 300n) - 37n]) {
  masks(value);
  merging(value, true);
  merging(value, false);
  unbounded(value);
  cachedBranch(value, true);
  cachedBranch(value, false);
  for (const other of [0n, 1n, -1n, 0x7fffffffffffffffn, -9223372036854775808n]) products(value, other);
}

let state = 123456789n;
let sum = 0n;
for (let i = 0; i < 1000; i++) {
  state = (state * 6364136223846793005n + 1442695040888963407n) & 0x7fffffffffffffffn;
  sum = BigInt.asUintN(64, sum + (state >> ((state >> 32n) & 7n)));
}
console.log(state, sum);

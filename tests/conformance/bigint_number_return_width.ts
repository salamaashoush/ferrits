let state = 17;

function unsigned(seed: number): number {
  const result = Math.imul(state ^ seed, 1664525) >>> 0;
  state = result;
  return result;
}

function signed(seed: number): number {
  const result = Math.imul(state ^ seed, 1103515245);
  state = result;
  return result;
}

function product(seed: number): bigint {
  const a = BigInt(unsigned(seed));
  const b = BigInt(signed(seed));
  const value = (a * b) << 32n;
  console.log(value, value < 0n);
  return BigInt.asUintN(64, value);
}

for (const seed of [0, 1, -1, 17, 2147483647, -2147483648, 4294967295]) {
  console.log(product(seed));
}

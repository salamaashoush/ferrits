function independent(seed: bigint, divisor: bigint, count: number): bigint {
  const a = BigInt.asUintN(64, seed);
  const b = BigInt.asUintN(64, divisor);
  let sum = 0n;
  for (let i = 0; i < count; i++) {
    const value = BigInt.asUintN(64, a + BigInt(i));
    sum = BigInt.asUintN(64, sum + (value << 32n) / b);
  }
  return BigInt.asUintN(64, sum);
}

function recurrent(seed: bigint, divisor: bigint, count: number): bigint {
  const scaled = BigInt.asUintN(64, seed) << 32n;
  let value = BigInt.asUintN(64, divisor);
  for (let i = 0; i < count; i++) {
    value = BigInt.asUintN(64, (value + scaled / value) >> 1n);
  }
  return BigInt.asUintN(64, value);
}

const functions = [independent, recurrent];
const width = BigInt(process.argv[2] ?? "211");
for (const seed of [0n, 1n, -1n, 1n << 63n, (1n << 64n) - 1n, (1n << width) + 73n]) {
  for (const divisor of [0n, 1n, -1n, 1n << 32n, (1n << 64n) - 1n]) {
    for (const count of [0, 1, 5, 17]) {
      for (let i = 0; i < functions.length; i++) {
        try { console.log(i, seed, divisor, count, functions[i]!(seed, divisor, count)); }
        catch (error) { console.log(i, seed, divisor, count, error instanceof RangeError); }
      }
    }
  }
}

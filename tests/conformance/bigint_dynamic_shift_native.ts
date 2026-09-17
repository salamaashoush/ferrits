function signed(a: bigint, b: bigint): void {
  const value = BigInt.asIntN(64, a);
  const count = (BigInt.asUintN(64, b) & 31n) - 16n;
  const left = value << count, right = value >> count;
  console.log(BigInt.asUintN(64, left), left, BigInt.asUintN(64, right), right);
}

function boundary(a: bigint, b: bigint): void {
  const value = BigInt.asIntN(64, a);
  const count = BigInt.asUintN(1, b) === 0n ? -64n : 63n;
  const shifted = value >> count;
  console.log(BigInt.asUintN(64, shifted), shifted, shifted - 1n, shifted + 1n);
}

function large(a: bigint, b: bigint): void {
  const u = BigInt.asUintN(64, a), s = BigInt.asIntN(64, a);
  const count = BigInt.asUintN(64, b);
  const right = u >> count, signedRight = s >> count;
  console.log(BigInt.asUintN(64, right), right, BigInt.asIntN(64, signedRight), signedRight);
  const wideCount = (BigInt.asUintN(64, b) & 0x7fffffffffffffffn) << 64n;
  const wideResult = s >> wideCount;
  console.log(BigInt.asIntN(64, wideResult), wideResult);
  const twoWordCount = (BigInt.asUintN(64, b) & 31n) << 96n;
  const twoWordResult = s >> twoWordCount;
  console.log(BigInt.asIntN(64, twoWordResult), twoWordResult);
}

for (const value of [-(1n << 300n) - 1n, -(1n << 63n), -1n, 0n, 1n,
  (1n << 63n) - 1n, (1n << 64n) - 1n, (1n << 300n) + 1n]) {
  for (const count of [0n, 1n, 15n, 16n, 31n, 63n, 127n, 128n,
    1n << 32n, (1n << 64n) - 1n, 1n << 128n]) {
    signed(value, count);
    boundary(value, count);
    large(value, count);
  }
}

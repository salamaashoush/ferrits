function masked(a: bigint, b: bigint): void {
  const u = BigInt.asUintN(64, a), s = BigInt.asIntN(64, a);
  const count = BigInt.asUintN(64, b) & 63n;
  console.log(BigInt.asUintN(64, u << count), u >> count, s >> count,
    BigInt.asIntN(64, s << count));
  const high = (s << 64n) | BigInt.asUintN(64, b);
  console.log(high >> count);
}

function signed(a: bigint, b: bigint): void {
  const value = BigInt.asIntN(64, a);
  const count = (BigInt.asUintN(64, b) & 31n) - 16n;
  const left = value << count, right = value >> count;
  let later = count;
  const snapshot = value >> later;
  later = 128n;
  console.log(left, right, snapshot, value >> later);
}

function large(a: bigint, b: bigint): void {
  const count = BigInt.asUintN(64, b);
  console.log(BigInt.asUintN(64, a) >> count, BigInt.asIntN(64, a) >> count,
    a >> b, a << -b, 0n << b, 0n >> -b);
}

function boundary(a: bigint, b: bigint): void {
  const value = BigInt.asIntN(64, a);
  const count = BigInt.asUintN(1, b) === 0n ? -64n : 63n;
  const shifted = value >> count;
  console.log(shifted, shifted - 1n, shifted + 1n, value << count);
}

const values = [-(1n << 300n) - 1n, -(1n << 127n), -(1n << 64n) - 1n,
  -(1n << 63n), -257n, -1n, 0n, 1n, 257n, (1n << 63n) - 1n,
  1n << 63n, (1n << 64n) - 1n, (1n << 300n) + 1n];
for (const value of values) {
  for (const count of [0n, 1n, 15n, 16n, 31n, 32n, 63n, 64n, 127n, -1n, -17n]) {
    masked(value, count);
    signed(value, count);
    boundary(value, count);
  }
  for (const count of [127n, 128n, 129n, 1024n, 1000000001n, 1n << 32n,
    1n << 63n, (1n << 64n) - 1n, 1n << 64n, 1n << 128n]) {
    large(value, count);
  }
}

for (const count of [1n << 64n, 1n << 128n]) {
  try { console.log(1n << count); } catch (error) { console.log(error instanceof RangeError); }
  try { console.log(-1n >> -count); } catch (error) { console.log(error instanceof RangeError); }
}

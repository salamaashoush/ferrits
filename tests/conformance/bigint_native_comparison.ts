function narrow(a: bigint, b: bigint): void {
  const u = BigInt.asUintN(64, a), v = BigInt.asUintN(64, b);
  const s = BigInt.asIntN(64, a), t = BigInt.asIntN(64, b);
  console.log(u < v, u <= v, u === v, u !== v, u >= v, u > v,
    s < t, s <= t, s === t, s !== t, s >= t, s > t,
    s < v, s <= v, s === v, s !== v, s >= v, s > v,
    u < t, u <= t, u === t, u !== t, u >= t, u > t);
}

function wide(a: bigint, b: bigint): void {
  const x = (BigInt.asIntN(63, a) << 64n) + BigInt.asUintN(64, b);
  const y = (BigInt.asIntN(63, b) << 64n) + BigInt.asUintN(64, a);
  console.log(x < y, x <= y, x === y, x !== y, x >= y, x > y);
  const before = x < y;
  let value = x;
  value += 1n;
  console.log(before, value > x, x < a, y >= b);
}

function words(a: bigint, b: bigint): void {
  const x = (BigInt.asIntN(64, a) << 64n) | BigInt.asUintN(64, b);
  const y = (BigInt.asIntN(64, b) << 64n) | BigInt.asUintN(64, a);
  console.log(x < y, x <= y, x === y, x !== y, x >= y, x > y);
}

const values = [-(1n << 130n), -(1n << 127n), -(1n << 64n) - 1n,
  -(1n << 63n), -(1n << 62n), -1n, 0n, 1n, (1n << 62n) - 1n,
  (1n << 63n) - 1n, 1n << 63n, (1n << 64n) - 1n, 1n << 64n, 1n << 130n];
for (const a of values) {
  for (const b of values) {
    narrow(a, b);
    wide(a, b);
    words(a, b);
  }
}

console.log(BigInt.asUintN(64, -1n) > BigInt.asIntN(64, -1n),
  (BigInt.asIntN(63, -4n) << 64n) < (BigInt.asIntN(63, -3n) << 64n));

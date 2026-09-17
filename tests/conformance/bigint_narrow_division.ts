const values = [0n, 1n, -1n, 2n, -2n, 3n, -3n,
  -(1n << 63n), (1n << 63n) - 1n, -(1n << 62n), 1n << 62n,
  (1n << 160n) + 7n, -(1n << 160n) - 7n];
for (const input of values) {
  for (const divisor of values) {
    let a = BigInt.asIntN(64, input);
    const b = BigInt.asIntN(64, divisor);
    try {
      const q = a / b;
      const r = a % b;
      console.log(a, b, q, r, BigInt.asIntN(64, q), BigInt.asIntN(64, r));
      a = BigInt.asIntN(64, a / b);
      console.log("assigned", a);
    } catch (error) {
      console.log("error", error instanceof RangeError);
    }
  }
}

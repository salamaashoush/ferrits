const inputs = [0n, 1n, -1n, 2n, -2n, 3n, -3n, 1n << 31n, 1n << 32n,
  (1n << 63n) - 1n, 1n << 63n, -(1n << 63n), (1n << 64n) - 1n,
  (1n << 200n) + 17n, -(1n << 200n) - 17n];

function signed(input: bigint, denominator: bigint): void {
  const a = (BigInt.asIntN(64, input) << 63n) + 31n;
  const b = BigInt.asIntN(64, denominator);
  try {
    const q = a / b;
    const r = a % b;
    console.log(q, r, BigInt.asIntN(64, q), BigInt.asIntN(64, r));
    if (q * b + r !== a) throw new Error("signed division identity");
  } catch (error) {
    if (b !== 0n || !(error instanceof RangeError)) throw error;
    console.log("zero");
  }
}

function unsigned(input: bigint, denominator: bigint): void {
  const a = (BigInt.asUintN(64, input) << 63n) + 31n;
  const b = BigInt.asUintN(64, denominator);
  try {
    const q = a / b;
    const r = a % b;
    console.log(q, r, BigInt.asUintN(64, q), BigInt.asUintN(64, r));
    if (q * b + r !== a || r >= b) throw new Error("unsigned division identity");
  } catch (error) {
    if (b !== 0n || !(error instanceof RangeError)) throw error;
    console.log("zero");
  }
}

for (const a of inputs) for (const b of inputs) {
  signed(a, b);
  unsigned(a, b);
}

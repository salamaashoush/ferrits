const inputs = [0n, 1n, 2n, 3n, -1n, -3n, (1n << 31n) - 1n,
  1n << 32n, (1n << 63n) - 1n, 1n << 63n, (1n << 64n) - 1n,
  (1n << 127n) - 1n, (1n << 256n) + 17n];

function divide(input: bigint, denominator: bigint): void {
  const a = BigInt.asUintN(64, input);
  const b = BigInt.asUintN(64, denominator);
  try {
    const quotient = a / b;
    const remainder = a % b;
    console.log(quotient, remainder, BigInt.asUintN(64, quotient), BigInt.asIntN(64, remainder));
    if (quotient * b + remainder !== a || remainder >= b) throw new Error("division identity");
  } catch (error) {
    if (b !== 0n || !(error instanceof RangeError)) throw error;
    console.log("zero");
  }
}

function wide(input: bigint, denominator: bigint): void {
  const a = (BigInt.asUintN(64, input) << 48n) + 17n;
  const b = BigInt.asUintN(64, denominator);
  if (b === 0n) return;
  const quotient = a / b;
  const remainder = a % b;
  console.log(quotient, remainder, BigInt.asUintN(64, quotient), BigInt.asUintN(64, remainder));
  if (quotient * b + remainder !== a || remainder >= b) throw new Error("wide identity");
}

function mixed(input: bigint, denominator: bigint): void {
  let a = BigInt.asUintN(64, input);
  let sum = 0n;
  const b = BigInt.asIntN(64, denominator);
  if (b === 0n) return;
  for (let i = 0; i < 4; i++) {
    sum = BigInt.asIntN(64, sum + a / b + a % b);
    a = -a;
  }
  console.log(sum, a);
}

function wideDenominator(input: bigint, denominator: bigint): void {
  const a = (BigInt.asUintN(64, input) << 48n) + 17n;
  const b = (BigInt.asUintN(64, denominator) << 32n) + 1n;
  const quotient = a / b;
  const remainder = a % b;
  console.log(quotient, remainder, BigInt.asUintN(64, quotient), BigInt.asUintN(64, remainder));
  if (quotient * b + remainder !== a || remainder >= b) throw new Error("wide divisor identity");
}

for (const a of inputs) for (const b of inputs) {
  divide(a, b);
  wide(a, b);
  mixed(a, b);
  wideDenominator(a, b);
}

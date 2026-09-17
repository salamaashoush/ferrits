function initial(choice: number): bigint {
  if (choice === 0) return 0n;
  if (choice === 1) return 7n;
  return (1n << 63n) - 1n;
}

function accumulate(values: bigint[], choice: number): bigint {
  let sum = initial(choice);
  for (const value of values) sum = BigInt.asUintN(64, sum + value);
  return sum;
}

function signed(values: bigint[], choice: number): bigint {
  let sum = initial(choice);
  for (const value of values) sum = BigInt.asIntN(64, sum + value);
  return sum;
}

function mixed(values: bigint[], choice: number): bigint {
  let sum = initial(choice);
  for (const value of values) {
    sum = value < 0n ? BigInt.asIntN(64, value) : BigInt.asUintN(64, value);
  }
  return sum;
}

const cases = [[], [1n], [-1n], [1n << 63n], [(1n << 64n) - 1n],
  [1n << 160n, -17n], [-1n, 1n << 63n], [1n << 63n, -1n]];
for (let choice = 0; choice < 3; choice++) {
  for (const values of cases) {
    const u = accumulate(values, choice);
    const s = signed(values, choice);
    const m = mixed(values, choice);
    console.log(u, BigInt.asUintN(64, u * u), u >> 64n);
    console.log(s, BigInt.asUintN(64, s * s), s >> 64n);
    console.log(m, BigInt.asUintN(64, m * m), m >> 64n);
  }
}

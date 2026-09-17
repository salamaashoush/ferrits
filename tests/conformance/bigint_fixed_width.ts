const values = [0n, 1n, -1n, 1073741823n, 1073741824n, -1073741824n,
  -1073741825n, 4611686018427387903n, 4611686018427387904n,
  -4611686018427387904n, -4611686018427387905n, 9223372036854775807n,
  -9223372036854775808n, 9223372036854775808n, -9223372036854775809n,
  18446744073709551615n, 18446744073709551616n, -18446744073709551616n,
  (1n << 130n) + (1n << 63n) + 7n, -((1n << 130n) + (1n << 63n) + 7n)];
for (let bits = 0; bits <= 130; bits++) {
  for (const value of values) {
    console.log(`${bits} ${value} ${BigInt.asIntN(bits, value)} ${BigInt.asUintN(bits, value)}`);
  }
}
const signed = new BigInt64Array(values);
const unsigned = new BigUint64Array(values);
const view = new DataView(new ArrayBuffer(8));
for (let i = 0; i < values.length; i++) {
  view.setBigInt64(0, values[i]!, true);
  console.log(`${signed[i]} ${unsigned[i]} ${view.getBigInt64(0, true)} ${view.getBigUint64(0, true)}`);
}

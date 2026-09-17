const values = [0n, 1n, 31n, 1_073_741_823n, 1_073_741_824n,
  0x3fff_ffffn, 0o7777777777n, 0b111111111111111111111111111111n,
  4611686018427387903n, 4611686018427387904n, 18446744073709551615n,
  123456789012345678901234567890n];
for (const value of values) {
  console.log(`${value} ${-value} ${value / 7n} ${value % 7n} ${value * 31n}`);
}
let sum = 0n;
for (let i = 0; i < 1000; i++) sum += 31n;
console.log(`${sum}`);

const values: bigint[] = [];
for (let bits = 64; bits <= 512; bits *= 2) {
  for (let low = 0; low < 16; low++) {
    const value = (1n << BigInt(bits)) + BigInt(low);
    values.push(value, -value);
  }
}
const shifts = [0n, 1n, 17n, 31n, 32n, 33n, 63n, 64n, 129n, 256n, 513n];
const start = Date.now();
let sum = 0n;
for (let i = 0; i < 100000; i++) {
  sum += values[i % values.length]! >> shifts[i % shifts.length]!;
}
console.log("bigintshift:" + (Date.now() - start));
console.log("check:" + sum);

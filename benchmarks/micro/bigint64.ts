// A `BigInt64Array`, whose element is a counted value: every read builds one
// and every write consumes one, where every other width moves a register.
const N = 400000;
const a = new BigInt64Array(N);
const start = Date.now();
for (let i = 0; i < N; i++) { a[i] = BigInt(i) * 1000000007n; }
let sum = 0n;
for (let i = 0; i < N; i++) { sum = (sum + a[i]!) % 65536n; }
console.log("bigint64:" + (Date.now() - start));
console.log("check:" + sum);

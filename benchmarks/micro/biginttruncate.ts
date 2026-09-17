const count = 1000000;
let a = 0x123456789abcdefn;
let b = -0xfedcba987654321n;
const start = Date.now();
for (let i = 0; i < count; i++) {
  a = BigInt.asIntN(64, (a * 6364136223846793005n + b) >> 17n);
  b = BigInt.asIntN(63, (b ^ a) * 1442695040888963407n);
}
console.log("biginttruncate:" + (Date.now() - start));
console.log("check:" + (a ^ b));

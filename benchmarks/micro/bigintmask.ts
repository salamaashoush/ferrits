const start = Date.now();
let state = 123456789n;
let sum = 0n;
for (let i = 0; i < 2000000; i++) {
  state = (state * 6364136223846793005n + 1442695040888963407n) & 0x7fffffffffffffffn;
  sum = BigInt.asUintN(64, sum + (state >> ((state >> 32n) & 7n)));
}
console.log("bigintmask:" + (Date.now() - start));
console.log("check:" + sum);

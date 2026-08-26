const N = 10000000;
const a: number[] = [];
for (let i = 0; i < N; i++) a.push(i);
const start = Date.now();
const s = a.map((x) => x * 2).filter((x) => x > 5).reduce((p, q) => p + q, 0);
console.log("nomod:" + (Date.now() - start));
console.log("check:" + s);

const N = 4000000;
const a: number[] = [];
for (let i = 0; i < N; i++) a.push(i);
const start = Date.now();
const s = a.map((x) => x * 1.5 + 2.25).reduce((p, q) => p + q * 0.5, 0);
console.log("heavy:" + (Date.now() - start));
console.log("check:" + s);

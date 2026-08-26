const N = 10000000;
const a: number[] = [];
for (let i = 0; i < N; i++) a.push(i);
const start = Date.now();
let s = 0;
for (let i = 0; i < a.length; i++) { const x = a[i]! * 2; if (x % 3 === 0) s += x; }
console.log("manual:" + (Date.now() - start));
console.log("check:" + s);

// every push may grow the array, so len and data have to be reread each turn:
// the case where the header's own layout is on the hot path
const N = 20000000;
const start = Date.now();
const a: number[] = [];
for (let i = 0; i < N; i++) a.push(i);
let s = 0;
for (let i = 0; i < a.length; i++) s += a[i]!;
console.log("push:" + (Date.now() - start));
console.log("check:" + s);

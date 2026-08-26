// read and write the same array in one loop: the case where the header
// reload cannot be hoisted without alias information
const N = 20000000;
const a: number[] = [];
for (let i = 0; i < N; i++) a.push(i);
const start = Date.now();
for (let i = 1; i < a.length; i++) { a[i] = a[i]! + a[i - 1]!; }
console.log("rw:" + (Date.now() - start));
console.log("check:" + a[N - 1]!);

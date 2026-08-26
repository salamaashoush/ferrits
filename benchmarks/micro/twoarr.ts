// two arrays, one written and one read: LLVM must prove the store to b
// cannot clobber a's header
const N = 20000000;
const a: number[] = []; const b: number[] = [];
for (let i = 0; i < N; i++) { a.push(i); b.push(0); }
const start = Date.now();
for (let i = 0; i < a.length; i++) { b[i] = a[i]! * 2; }
console.log("twoarr:" + (Date.now() - start));
console.log("check:" + b[N - 1]!);

// The byte path every socket, stream and encoder is on: a write loop and a
// read loop over a `Uint8Array`. Nothing here is a method call, so what it
// measures is the element load and store and the bounds test around them.
const N = 20000000;
const a = new Uint8Array(N);
const start = Date.now();
for (let i = 0; i < N; i++) { a[i] = i & 0xff; }
let sum = 0;
for (let i = 0; i < N; i++) { sum = (sum + a[i]!) & 0xffff; }
console.log("bytes:" + (Date.now() - start));
console.log("check:" + sum);

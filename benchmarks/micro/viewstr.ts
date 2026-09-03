// A typed array read as a string, which is `${view}` and what
// `%TypedArray%.prototype.toString` is.
//
// It used to go through the join an ordinary array uses, which reads one slot
// per element: a slot is eight bytes and a view's element is its own width, so
// the answer was wrong as well as slow. `ts_bytes_join` reads the width.
const N = 200000;
const v = new Uint8Array(64);
for (let i = 0; i < 64; i++) v[i] = i * 3;
const start = Date.now();
let total = 0;
for (let i = 0; i < N; i++) total = (total + String(v).length) % 1000003;
console.log("viewstr:" + (Date.now() - start));
console.log("check:" + total);

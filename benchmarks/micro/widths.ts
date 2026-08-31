// The two widths whose element is not a byte: an `Int32Array`, whose store
// truncates and whose load sign-extends, and a `Float64Array`, whose element
// is a double at both ends and so reaches representation selection.
const N = 8000000;
const ints = new Int32Array(N);
const reals = new Float64Array(N);
const start = Date.now();
for (let i = 0; i < N; i++) { ints[i] = i - 4000000; }
for (let i = 0; i < N; i++) { reals[i] = ints[i]! * 0.5; }
let acc = 0;
for (let i = 0; i < N; i++) { acc += reals[i]!; }
console.log("widths:" + (Date.now() - start));
console.log("check:" + acc);

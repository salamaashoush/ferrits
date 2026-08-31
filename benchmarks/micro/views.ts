// Two views of different widths over one buffer, which is the case the alias
// metadata had to stop denying: a write through the wide one is visible
// through the narrow one, so nothing may be reordered across the pair.
const N = 4000000;
const buf = new ArrayBuffer(N * 4);
const wide = new Uint32Array(buf);
const narrow = new Uint8Array(buf);
const start = Date.now();
for (let i = 0; i < N; i++) { wide[i] = i; }
let sum = 0;
for (let i = 0; i < N; i++) { sum = (sum + narrow[i * 4]!) & 0xffff; }
console.log("views:" + (Date.now() - start));
console.log("check:" + sum);

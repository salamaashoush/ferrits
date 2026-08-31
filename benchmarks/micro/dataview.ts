// `DataView`, whose access is unaligned and names its byte order, so it is a
// byte-at-a-time assembly rather than a load until the width and the flag fold
// into one.
const N = 4000000;
const dv = new DataView(new ArrayBuffer(N * 4));
const start = Date.now();
for (let i = 0; i < N; i++) { dv.setUint32(i * 4, i, true); }
let sum = 0;
for (let i = 0; i < N; i++) { sum = (sum + dv.getUint32(i * 4, true)) & 0xffff; }
console.log("dataview:" + (Date.now() - start));
console.log("check:" + sum);

// Documents the one place integer representation selection diverges from
// JavaScript. Run with --strict-f64 to reproduce the f64 answer exactly.
// Above 2^53 an f64 cannot represent consecutive integers, but an i64 can.
let x = 1;
for (let i = 0; i < 60; i++) { x = x * 2; }
const y = x + 1;
console.log("2^60      :" + x);
console.log("2^60 + 1  :" + y);
console.log("difference:" + (y - x));

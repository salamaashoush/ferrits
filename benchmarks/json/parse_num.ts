// Numbers, which is the other half of what a parser is. Every one of these is
// a fraction, so nothing takes the integer path, and the exponents are spread
// so that some fall outside the exact table and land on the slow one.
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] + "/num.json", "utf8");
const N = 300;
let sink = 0;
for (let i = 0; i < 10; i++) {
  const v = JSON.parse(text);
  if (Array.isArray(v)) sink += v.length;
}
const start = Date.now();
for (let i = 0; i < N; i++) {
  const v = JSON.parse(text);
  if (Array.isArray(v)) sink += v.length;
}
console.log("parse_num:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

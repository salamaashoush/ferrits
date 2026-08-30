// A document that is mostly strings, with the escapes and the non-ASCII a real
// one has. This is what a scan proving eight bytes at a time is for, and where
// borrowing the document's own bytes rather than copying them shows up.
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] + "/text.json", "utf8");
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
console.log("parse_text:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

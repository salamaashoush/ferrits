// `JSON.parse` of a request body, which is the size an API server actually
// reads: a page of records, about ten kilobytes, parsed once per request.
//
// The loop builds the whole tree and lets it go again every iteration, which
// is what a handler does. That is deliberate: a parser measured without the
// release is measuring half of what a server pays for one.
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] + "/api.json", "utf8");
const N = 20000;
let sink = 0;
for (let i = 0; i < 200; i++) {
  const v = JSON.parse(text);
  if (Array.isArray(v)) sink += v.length;
}
const start = Date.now();
for (let i = 0; i < N; i++) {
  const v = JSON.parse(text);
  if (Array.isArray(v)) sink += v.length;
}
console.log("parse_api:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

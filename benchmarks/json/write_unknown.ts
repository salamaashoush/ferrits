// Writing a document whose shape nothing knew: the one `JSON.stringify` the
// compiler cannot emit at the call, because two of an `unknown`'s six shapes
// are made of it. It is what an endpoint that echoes or forwards a body does.
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] + "/api.json", "utf8");
const doc = JSON.parse(text);
const N = 20000;
let sink = 0;
for (let i = 0; i < 200; i++) sink += JSON.stringify(doc).length;
const start = Date.now();
for (let i = 0; i < N; i++) sink += JSON.stringify(doc).length;
console.log("write_unknown:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

// Read a body and answer one, which is the whole of what a JSON API does per
// request. Both halves are timed together because both are on that path.
import { readFileSync } from "node:fs";

const text = readFileSync(process.argv[2] + "/api.json", "utf8");
const N = 20000;
let sink = 0;
for (let i = 0; i < 200; i++) sink += JSON.stringify(JSON.parse(text)).length;
const start = Date.now();
for (let i = 0; i < N; i++) sink += JSON.stringify(JSON.parse(text)).length;
console.log("roundtrip:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

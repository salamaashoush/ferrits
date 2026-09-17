// `JSON.parse` of the same request body, at the type the handler reads it as.
//
// `as Row[]` says what the document is while the program is being compiled, so
// the reader is emitted from `Row` and what it builds is the layout: no table
// an object, no cell a number, and nothing to narrow afterwards. The serde
// column is the derived struct here, and not `Value`, for the same reason:
// this is the program that knows the shape, on both sides.
import { readFileSync } from "node:fs";

interface Meta {
  created: string;
  weight: number;
}
interface Row {
  id: number;
  name: string;
  email: string;
  active: boolean;
  score: number;
  tags: string[];
  meta: Meta;
}

const text = readFileSync(process.argv[2] + "/api.json", "utf8");
const N = 20000;
let sink = 0;
for (let i = 0; i < 200; i++) {
  const rows = JSON.parse(text) as Row[];
  sink += rows.length;
}
const start = Date.now();
for (let i = 0; i < N; i++) {
  const rows = JSON.parse(text) as Row[];
  sink += rows.length;
}
console.log("parse_typed:" + (Date.now() - start));
console.log("check:" + sink + ":" + text.length);

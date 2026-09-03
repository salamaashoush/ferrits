// The same program for node, which is what the output is compared against.
import { createRequire } from "node:module";
const { add, shout, isEven, note, boom, describe, words, total } =
  createRequire(import.meta.url)(
  process.argv[2],
);

console.log(add(2, 3));
console.log(shout("hello addon"));
console.log(isEven(4), isEven(7));
note("from typescript");
try {
  boom();
} catch (e) {
  console.log("caught:", e.message);
}

const d = describe({ width: 3, height: 4, label: "panel" });
console.log(d.area, d.summary, d.square);
const s = describe({ width: 5, height: 5, label: "tile" });
console.log(s.area, s.summary, s.square);

const w = words("alpha beta gamma");
console.log(w.length, w.join("|"));
console.log(total([1, 2, 3, 4.5]));

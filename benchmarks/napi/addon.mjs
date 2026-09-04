// The same program for node, which is what the output is compared against.
import { createRequire } from "node:module";
const {
  add, shout, isEven, note, boom, describe, words, total, Rect,
  soon, greet, sized, nope, slowly, twice, tag,
  nextDay, bump, digits, sizes, holdOn, readBack, sizeOf, either,
} =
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
const box = new Rect(3, 4);
console.log(box.area, box.label);
console.log(box.scaled(2.5), box.nameOf("box"));

const doubled = await soon(21);
console.log(doubled);
console.log(await greet("addon"));
const sq = await sized(3);
console.log(sq.area, sq.summary, sq.square);
try {
  await nope();
} catch (e) {
  console.log("rejected:", e.message);
}
console.log(await slowly(1.5));
console.log(twice(5, (x) => x + 1));
const suffix = "!";
console.log(tag("box", (x) => x.toUpperCase() + suffix));
const day = nextDay(new Date(Date.UTC(2020, 0, 1)));
console.log(day.toISOString());
console.log(bump(9007199254740993n), digits(9007199254740993n));
const lens = sizes({ one: "a", two: "bb", three: "ccc" });
console.log(lens.one, lens.two, lens.three);
const slot = holdOn(4.5);
console.log(readBack(slot));
console.log(sizeOf("abcd"), sizeOf(Buffer.from([1, 2, 3])));
const one = either(true);
console.log(typeof one === "string" ? one.length : one);
const two = either(false);
console.log(typeof two === "string" ? two.length : two);
console.log(box.edges.length, box.edges.join("x"));

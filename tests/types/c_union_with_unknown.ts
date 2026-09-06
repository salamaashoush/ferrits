// `unknown` beside anything is `unknown`: the cell is the widest type a value
// here can have, so a union with one in it says nothing the cell does not.
// That is tsc's own simplification, and without it `string | unknown` was a
// sum of two whose `unknown` member no plain `unknown` fitted.
type Wide = string | unknown;

function show(v: Wide): string {
  return typeof v === "string" ? v : "?";
}

const s: Wide = "x";
const u: unknown = 1;

console.log(show(s), show(u), typeof (s as unknown));

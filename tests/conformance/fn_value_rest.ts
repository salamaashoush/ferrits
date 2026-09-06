// A function read as a value keeps what its declaration said about its rest
// parameter, and a call through a field packs it.
//
// The type a value gets used to be built from the parameter list alone, so
// `const f = g` on a `g(...parts: string[])` answered a type taking one
// `string[]` and `f("a", "b")` was one argument too many. The call through a
// field had the other half of it: the builder zipped the arguments against
// the parameters, so `p.f("x", "y")` passed the first where the packed array
// was wanted and the callee read one element.

function tally(...parts: Array<string>): number {
  let n = 0;
  for (const p of parts) n = n + p.length;
  return n;
}

const held = tally;
console.log(held("a", "bb", "ccc"));
console.log(held());

type Tally = (...parts: Array<string>) => number;

interface Box {
  f: Tally;
}

const box: Box = { f: tally };
console.log(box.f("x", "yy"));
console.log(box.f());

const boxes: Box[] = [{ f: tally }, { f: (...p: Array<string>) => p.length }];
for (const b of boxes) console.log(b.f("one", "two", "three"));

// A fixed parameter before the rest, through both paths.
function label(tag: string, ...rest: Array<number>): string {
  let sum = 0;
  for (const r of rest) sum = sum + r;
  return tag + ":" + sum;
}

const l = label;
console.log(l("t", 1, 2, 3));

const lbox: { f: (tag: string, ...rest: Array<number>) => string } = { f: label };
console.log(lbox.f("u", 4, 5));
console.log(lbox.f("v"));

// A lambda written at a call of a function whose parameter is only ever
// called has exactly the callers that body writes, so it may hold what they
// pass as an integer and narrow once on entry, and the call may narrow what
// every such lambda hands back. Each case below is one way that stops being
// true, and has to keep the double.

function walk(n: number, each: (at: number, step: number) => number): number {
  let i = 0;
  let total = 0;
  while (i < n) {
    const next = each(i, 1);
    total += next;
    i = next;
  }
  return total;
}
console.log(walk(10, (at, step) => at + step));
console.log(walk(10, (at, step) => at + step * 2.5));

// The body passes a fraction, so the lambda's parameter is one.
function halves(each: (x: number) => number): number {
  let s = 0;
  for (let i = 0; i < 4; i++) s += each(i / 2);
  return s;
}
console.log(halves((x) => x * 2));
console.log(halves((x) => x));

// The parameter read as a value goes where nothing here sees its callers.
const kept: ((x: number) => number)[] = [];
function stash(each: (x: number) => number): number {
  kept.push(each);
  return each(3);
}
console.log(stash((x) => x + 1));
console.log(kept[0]!(0.25));

// The function itself as a value: whoever calls it hands over any callback.
function apply(each: (x: number) => number, x: number): number {
  return each(x);
}
const viaValue = apply;
console.log(apply((x) => x * 3, 7));
console.log(viaValue((x) => x / 4, 7));

// Something other than a lambda written at the call.
function third(x: number): number {
  return x / 3;
}
console.log(apply(third, 9), apply(third, 10));

// Fewer arguments than the lambda has parameters: the missing one is
// undefined, and a default fills it.
function once(each: (a: number, b?: number) => number): number {
  return each(5);
}
console.log(once((a, b = 0.5) => a + b));

// A spread hands over whatever the array holds.
function spread(each: (a: number, b: number) => number, xs: [number, number]): number {
  return each(...xs);
}
console.log(spread((a, b) => a + b, [1.25, 2]));

// Nested: the lambda handed to the outer call hands one to the inner.
function members(n: number, each: (from: number, to: number) => number): number {
  let i = 0;
  while (i < n) {
    const end = each(i, i + 2);
    if (end < 0) return -1;
    i = end;
  }
  return i;
}
console.log(members(9, (from, to) => members(to - from, (a, b) => b) + from));

// Math.min and Math.max over integers answer integers, and over a fraction
// the double; neither loses -0 or NaN where one can arise.
const len = 7;
let at = -3;
console.log(Math.min(len, at + 256), Math.max(len, at), Math.min(at, at - 1, at + 1));
console.log(Math.max(-0, 0), Math.min(0, -0), Math.min(len, 0.5), Math.max(len, NaN));

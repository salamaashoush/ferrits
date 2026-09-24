// A spread argument walks any iterable, as it does in an array literal: a
// typed array, a set, a map's entries, a string's code points, a generator and
// a class of the program's own, into a rest parameter, a variadic builtin, a
// method, `Function.prototype.call`, `Array.of` and `console.log`. `unshift`
// runs its arguments in the order written, which it used to reverse, and a
// spread into `call` fills the parameters, which it used to leave to their
// defaults.

const u8 = new Uint8Array([72, 105, 33]);
console.log(String.fromCharCode(...u8), String.fromCodePoint(...[0x1f600, 65]));
console.log(String.fromCharCode(0x48, ...new Uint8Array([0x69])));
console.log(Math.max(...new Float32Array([1.5, 2.5])), Math.min(...new Set([4, -1, 9])));
console.log(Math.hypot(...new Float64Array([3, 4])), Math.hypot(...[1, 2, 3, 4, 5]), Math.hypot(1, ...new Set([2, 2])));

function sum(...xs: number[]): number {
  let s = 0;
  for (const x of xs) s += x;
  return s;
}
console.log(sum(...new Int16Array([1, -2, 3])), sum(1, ...new Set([10, 20]), 2));

function* gen() {
  yield "a";
  yield "b";
}
function join(...parts: string[]): string {
  return parts.join("-");
}
console.log(join(...gen()), join(..."h\u00e9llo\u{1F600}"), join(...new Map([["k", "v"]]).keys()));

class Bag {
  *[Symbol.iterator]() {
    yield 1;
    yield 2;
  }
}
console.log(sum(...new Bag()));

function pairs(...ps: [number, string][]): string {
  return ps.map(([n, s]) => `${n}=${s}`).join(",");
}
console.log(pairs(...new Map([[1, "one"], [2, "two"]])));

const out: number[] = [0];
out.push(...new Set([5, 6]), ...u8);
out.push(...([8, 9] as [number, number]));
console.log(out);

const order: string[] = [];
function f(tag: string, v: number): number {
  order.push(tag);
  return v;
}
const front = [9];
front.unshift(f("first", 1), f("second", 2));
console.log(front, order.join(","));
front.unshift(...new Set([7, 8]), f("third", 3), ...[4, 5]);
console.log(front, order.join(","));
const letters: string[] = ["z"];
letters.unshift(..."ab", "c");
console.log(letters, letters.length);

console.log(Array.of(...new Set([1, 2]), 3, ...[4]), Array.of(..."xy"), Array.of(...([1, 2] as [number, number])));
console.log(...new Set(["x", "y"]));
console.log(...u8);

function format(n = 7, suffix = "!"): string {
  return String(n) + suffix;
}
const pair: [number, string] = [42, "?"];
console.log(format.call(null, ...pair), format.call(null, ...([5] as [number])), sum.call(null, ...new Set([1, 2]), 3));

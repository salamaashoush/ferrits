// `Function` is every function, not one shape of one.
//
// A slot of that type holds one closure with one entry, taking the arguments
// packed into an array and answering a tagged word. A body compiled for
// `(a: number, b: number) => number` takes two doubles and answers one, so
// what goes in the slot is an adapter over it rather than the closure itself:
// handing the closure through unchanged would read the array pointer as a
// double and the first multiply would be arithmetic on an address.

function twice(n: number): number {
  return n * 2;
}

function join(a: string, b: string): string {
  return a + "|" + b;
}

function shout(s: string): void {
  console.log("!" + s);
}

const g: Function = twice;
console.log(g(21));

const j: Function = join;
console.log(j("x", "y"));

// A `void` body answers `undefined` through the tagged word.
const v: Function = shout;
console.log(v("hey"));

// More arguments than the body takes, which JavaScript drops.
console.log(g(1, 2, 3));

// A lambda over a captured value.
const base = 100;
const add: Function = (n: number) => n + base;
console.log(add(5));

// Through a parameter, a field, an array and a return.
function apply1(f: Function, x: number): unknown {
  return f(x);
}
console.log(apply1(twice, 8));

const holder: { f: Function } = { f: twice };
console.log(holder.f(3));

const fs: Function[] = [twice, join, shout];
const first = fs[0];
if (first !== undefined) console.log(first(4));

function pick(): Function {
  return join;
}
console.log(pick()("p", "q"));

// Two functions of one shape share one adapter, and the values stay apart.
const a: Function = twice;
const b: Function = (n: number) => n + 1;
console.log(a(10), b(10));

// Rebuilt and called in a loop, so the release path runs many times over.
let acc = 0;
for (let i = 0; i < 500; i++) {
  const r = g(i);
  if (typeof r === "number") acc = acc + r;
}
console.log("acc:", acc);

const strs: string[] = [];
for (let i = 0; i < 200; i++) {
  const r = j("a" + i, "b" + i);
  if (typeof r === "string") strs.push(r);
}
console.log(strs.length, strs[0], strs[199]);

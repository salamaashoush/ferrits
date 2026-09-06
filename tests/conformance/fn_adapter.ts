// A function value written into a slot whose entry is a different shape.
//
// The two are one type to the checker: a parameter list matches either way
// round, a return may be narrower than the position asked for, and a callback
// may declare fewer parameters than the slot passes. None of that is true of
// the ABI. A body compiled for `() => number` answers a double where a
// `() => unknown` slot reads a tagged word, so handing the closure through
// unchanged answered `null` for the 42 the body returned; an overload set
// widened `(number) => string` and `(string) => string` into one entry taking
// a cell, and the body compiled for a raw double read the pointer.

function forty(): number {
  return 42;
}

const wide: () => unknown = forty;
const w = wide();
console.log(typeof w, w);

function inc(x: number): number {
  return x + 1;
}

const widened: (x: number) => unknown = inc;
console.log(widened(1));

// A body taking the wider type where the slot declares the narrower, which is
// the contravariant half and what a callback written against `unknown` is.
const narrow: (x: number) => string = (x: unknown) => "x:" + String(x);
console.log(narrow(7));

// An overload set is one entry taking the union, and each body is compiled for
// what it declared.
interface Two {
  (n: number): string;
  (s: string): string;
}
const both: Two = (x: unknown) => "both:" + String(x);
console.log(both(2), both("s"));

// `A & B` over function types is the same set written another way.
type Pair = ((n: number) => string) & ((s: string) => string);
const pair: Pair = (x: unknown) => "pair:" + String(x);
console.log(pair(3), pair("t"));

// A body declaring fewer parameters than the slot passes: the extra ones are
// ignored, and the value keeps its identity so that a listener can be removed.
const target = new EventTarget();
const seen: string[] = [];
const bare = (): void => {
  seen.push("bare");
};
target.addEventListener("go", bare);
target.dispatchEvent(new Event("go"));
target.removeEventListener("go", bare);
target.dispatchEvent(new Event("go"));
console.log(seen.join(","));

// A slot that reads nothing takes a body that answers something.
const pushed: number[] = [];
const record: (n: number, m: number) => void = (n) => pushed.push(n);
record(1, 2);
record(3, 4);
console.log(pushed.join(","));

// Rebuilt in a loop, so the adapter's release path runs many times over.
let acc = 0;
for (let i = 0; i < 300; i++) {
  const f: (x: number) => unknown = inc;
  const r = f(i);
  if (typeof r === "number") acc = acc + r;
}
console.log("acc:", acc);

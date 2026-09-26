// What a function with no return annotation answers is every `return` it
// has, joined, each typed under the tests around it and with the loops' and
// the cases' bindings in scope, and `undefined` where one is bare.

type S = { k: "a"; value: string } | { k: "b"; error: number };
function narrowed(r: S) {
  if (r.k === "a") return r.value.length;
  return r.error;
}
console.log(narrowed({ k: "a", value: "four" }), narrowed({ k: "b", error: 3 }));

function either(c: boolean) {
  if (c) return 1;
  return "s";
}
console.log(either(true), either(false));

function maybe(n: number) {
  if (n > 0) return { a: n };
  return null;
}
console.log(maybe(1), maybe(0));

function find(xs: string[]) {
  for (const x of xs) if (x.length > 1) return x;
  return undefined;
}
console.log(find(["a", "bc"]), find([]));

function spelled(n: number) {
  switch (n) {
    case 1: return "one";
    default: return "many";
  }
}
console.log(spelled(1), spelled(2));

function early(n: number) {
  if (n < 0) return;
  return n * 2;
}
console.log(early(-1), early(4));

function fact(n: number): number {
  if (n <= 1) return 1;
  return n * fact(n - 1);
}
function last(xs: number[]): number | undefined {
  if (xs.length <= 1) return xs[0];
  return last(xs.slice(1));
}
console.log(fact(5), last([1, 2, 3]));

function discriminated(ok: boolean) {
  const r = ok ? { ok: true as const, value: "v" } : { ok: false as const, error: 3 };
  if (r.ok) return r.value.length;
  return r.error;
}
console.log(discriminated(true), discriminated(false));

const arrow = (n: number) => {
  if (n % 2 === 0) return "even";
  return n;
};
console.log(arrow(2), arrow(3));

class Box {
  readonly v: number | string;
  constructor(v: number | string) { this.v = v; }
  describe() {
    if (typeof this.v === "number") return this.v + 1;
    return this.v.toUpperCase();
  }
}
console.log(new Box(1).describe(), new Box("x").describe());

function fallsOff(n: number) {
  if (n > 0) return "p";
}
console.log(fallsOff(-1), fallsOff(1));

// A bare `return` from a body declared to answer something answers
// `undefined`: it used to answer nothing, and the call read a value no path
// had written, which let the whole caller be optimised away.
function declared(n: number): number | undefined {
  if (n < 0) return;
  return n * 2;
}
console.log(declared(-1), declared(4));
console.log("after");

// `(...args: any[]) => any` is TypeScript's other spelling of `Function`, and
// it has to behave like one.
//
// `any` in a parameter position is bivariant there, so `tsc` takes a typed
// function written into that type where it refuses the same function written
// into a hand-spelled `unknown` one. `any` reads as `unknown` here, which is
// exactly what loses it. `dual` in Effect is declared over this type at both
// ends, and its answer goes into an overload set at every use.

function add(a: number, b: number): number {
  return a + b;
}

const wide: (...args: Array<any>) => any = add;
console.log(wide(1, 2));

const one: (a: any) => any = (s: string) => s.length;
console.log(one("abc"));

// The other direction, which is what a value of that type written into a
// named signature is.
declare const made: (...args: Array<any>) => any;
const named: (a: number, b: number) => number = wide as (
  a: number,
  b: number,
) => number;
console.log(named(3, 4));

// Through a parameter and a field, which are the other ways one travels.
function run(f: (...args: Array<any>) => any, a: number): unknown {
  return f(a, 10);
}
console.log(run(add, 5));

const box: { f: (...args: Array<any>) => any } = { f: add };
console.log(box.f(6, 7));

// A hand-spelled `unknown` signature is not this and still matches exactly,
// which is what `tsc` does: `const f: (...args: unknown[]) => unknown = add`
// is an error there and here.
const exact: (...args: Array<unknown>) => unknown = (...xs) => xs.length;
console.log(exact(1, 2, 3));

// Called in a loop, so the adapter's release path runs many times over.
let acc = 0;
for (let i = 0; i < 200; i++) {
  const r = wide(i, 1);
  if (typeof r === "number") acc = acc + r;
}
console.log("acc:", acc);

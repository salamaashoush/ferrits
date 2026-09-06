// A call through an overload-set value answers the signature it matched.
//
// A closure is one value with one entry, so what the *value* declares is the
// widest of the set: per position the union of the parameters, and the union
// of the returns. That is what the entry really answers, and the signature the
// call matched says which member of it. The read is a tag test, so a value
// that is not the member stops rather than being taken at the widest's word.
//
// This is the shape every data-last member of Effect's surface has, `dual`
// producing exactly it: `map(xs, f)` answers the array and `map(f)` answers
// the function that takes one.

interface Dual {
  (a: number, b: number): number;
  (b: number): (a: number) => number;
}

const add: Dual = ((a: number, b?: number) =>
  b === undefined ? (x: number) => x + a : a + b) as Dual;

// The data-first form answers a number, and arithmetic on it is what proves
// the narrowing happened.
const n = add(3, 4);
console.log(n + 1);

// The data-last form answers a function, and calling it is the other half.
const later = add(10);
console.log(later(5));

// Both in a loop, so the tag test runs many times over.
let acc = 0;
for (let i = 0; i < 100; i++) {
  acc = acc + add(i, 1) + add(i)(2);
}
console.log("acc:", acc);

// A set whose returns agree narrows to nothing and costs nothing.
interface Same {
  (a: number): string;
  (a: string): string;
}
const show: Same = ((x: unknown) => String(x)) as Same;
console.log(show(1), show("a"));

// Through a field and an element, which are the other ways a value is reached.
const box: { f: Dual } = { f: add };
console.log(box.f(2, 3) * 2);

const many: Array<Dual> = [add];
const first = many[0];
if (first !== undefined) console.log(first(4, 5) - 1);

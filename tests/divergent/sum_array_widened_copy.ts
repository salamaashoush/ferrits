// irreconcilable: an array of a sum put in an `unknown` is a copy, so a write through the `unknown` does not reach it.
//
// The slots of a `(string | number)[]` hold the sum's own tags, and the
// container carries no word that could say how each reads back as an
// `unknown`. The array is rebuilt of `unknown`s where it is widened, and
// read back at its type it is rebuilt again, so what the program reads is
// right and a write through the other name lands in the copy.
const a: (string | number)[] = ["1.0.2", 303];
const u: unknown = a;
console.log(u, Array.isArray(u) ? u.length : -1);
if (Array.isArray(u)) {
  const b = u as (string | number)[];
  b.push(7);
}
console.log(a);
export {};

// A sum that holds itself is written by a function that calls itself.
type P = string | boolean | number | null;
type A = (P | O | A)[];
type O = { [key: string]: P | A | O | undefined };
type V = O | A | P;
const a: V = { a: [1, "x"], b: { c: 1 } };
console.log(JSON.stringify(a));
const t: O = { a: [1, [2, { d: "e" }]], s: "x" };
console.log(JSON.stringify(t), JSON.stringify([t, t]));
export {};

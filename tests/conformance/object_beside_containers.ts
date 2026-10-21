// A union holding `object` beside arrays and records of its own holds them
// as `object` does, so a stored array reads back and writes as one.
type P = string | boolean | number | null;
type A = (P | O | A)[];
type O = { [key: string]: P | A | O | object };
type V = O | A | P;
const a: V = { a: [1, "x"], n: { m: true } };
console.log(a, JSON.stringify(a));
const list: V = [1, { b: "salama" }, ["ashoush"]];
console.log(JSON.stringify(list), typeof a === "object");
const data: string | number | V = { z: 1 };
console.log(typeof data === "object" ? JSON.stringify(data) : data);
export {};

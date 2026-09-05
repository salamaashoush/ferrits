type A = { a: number };
type B = { b: number };
type C = { c: number };
const v: A & B & C = { a: 1, b: 2, c: 3 };
console.log(v.a + v.b + v.c);

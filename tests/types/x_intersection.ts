type A = { a: number };
type B = { b: string };
const ab: A & B = { a: 1, b: "s" };
console.log(ab.a, ab.b);

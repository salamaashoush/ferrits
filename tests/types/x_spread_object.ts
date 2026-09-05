type Base = { a: number; b: string };
const base: Base = { a: 1, b: "x" };
const more = { ...base, a: 2 };
console.log(more.a, more.b);

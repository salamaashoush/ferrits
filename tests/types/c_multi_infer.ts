type Both<T> = T extends [infer A, infer B] ? { a: A; b: B } : never;
const x: Both<[number, string]> = { a: 1, b: "s" };
console.log(x.a, x.b);

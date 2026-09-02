type T = { a?: { b?: number } };
const t: T = { a: { b: 1 } };
console.log(t.a?.b ?? 0);

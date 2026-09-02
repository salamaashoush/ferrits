interface Box { a: number }
interface Box { b: string }
const b: Box = { a: 1, b: "x" };
console.log(b.a, b.b);

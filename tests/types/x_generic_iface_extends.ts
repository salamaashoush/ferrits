interface Base { a: number }
interface Derived extends Base { b: string }
const d: Derived = { a: 1, b: "s" };
console.log(d.a, d.b);

// tsllvm-refuses: `in` is not defined for
type A = { a: number };
type B = { b: string };
function f(x: A | B): string { return "a" in x ? `${x.a}` : x.b; }
console.log(f({ a: 1 }), f({ b: "s" }));

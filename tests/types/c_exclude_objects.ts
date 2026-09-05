type A = { kind: "a"; n: number };
type B = { kind: "b"; s: string };
type OnlyA = Extract<A | B, { kind: "a" }>;
const x: OnlyA = { kind: "a", n: 1 };
console.log(x.n);

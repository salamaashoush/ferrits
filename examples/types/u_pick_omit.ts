type S = { a: number; b: string; c: boolean };
const p: Pick<S, "a" | "b"> = { a: 1, b: "s" };
const o: Omit<S, "c"> = { a: 1, b: "s" };
console.log(p.a, o.b);

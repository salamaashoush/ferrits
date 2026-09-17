const u: string | undefined = undefined;
console.log(JSON.stringify(u), JSON.stringify({ a: 1, b: u, c: [u, 1] }), JSON.stringify([u]));
const f = (): number => 1;
console.log(JSON.stringify({ f, n: 1 }), JSON.stringify([f]));
const s = Symbol("x");
console.log(JSON.stringify({ s, n: 2 }), JSON.stringify([s]));

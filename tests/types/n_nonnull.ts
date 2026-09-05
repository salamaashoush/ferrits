type T = { v?: { n: number } };
const t: T = { v: { n: 5 } };
console.log(t.v!.n);

function f(): { n: number } { return { n: 1 }; }
const r: ReturnType<typeof f> = { n: 2 };
console.log(r.n);

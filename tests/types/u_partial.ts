type P = Partial<{ a: number; b: string }>;
const p: P = { a: 1 };
console.log(p.a);

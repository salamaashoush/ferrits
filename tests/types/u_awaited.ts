async function f(): Promise<number> { return 1; }
type A = Awaited<ReturnType<typeof f>>;
const a: A = 1;
console.log(a);

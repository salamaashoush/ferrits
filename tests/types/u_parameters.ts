function f(a: number, b: string): void { console.log(a, b); }
const p: Parameters<typeof f> = [1, "s"];
f(p[0], p[1]);

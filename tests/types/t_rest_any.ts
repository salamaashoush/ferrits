// `...args: any` is `any[]` to TypeScript, and Effect writes it on every
// `Make` bound. `any` and `unknown` are one type here, and `...args: unknown`
// is an error in both compilers, so the spelling is what decides it.
type Make = ((...args: any) => number) | number;
function apply(m: Make): number {
  return typeof m === "number" ? m : m(1, 2);
}
const f = (...args: any) => args.length * 10;
const g: (...args: any) => number = (a: number, b: number) => a + b;
console.log(apply(f), apply(g), apply(7), f(1, 2, 3));

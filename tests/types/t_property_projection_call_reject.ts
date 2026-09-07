// tsc-rejects: TS2349
interface Callable { (): number; label: string; }
const projected: Omit<Callable, never> = { label: "data" };
console.log(projected());
export {};

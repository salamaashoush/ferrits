function f(a: number): string;
function f(a: string): string;
function f(a: number | string): string { return `${a}`; }

function arity(a: number): number;
function arity(a: number, b: number): number;
function arity(a: number, b?: number): number { return a + (b ?? 0); }

console.log(f(1), f("s"), arity(1), arity(1, 2));

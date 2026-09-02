// tsllvm-refuses: function needs a body
function f(a: number): number;
function f(a: string): string;
function f(a: number | string): number | string { return a; }
console.log(f(1), f("s"));

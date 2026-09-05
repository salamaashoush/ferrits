function target(a: number, b: string): string { return `${a}${b}`; }
type A = Parameters<typeof target>;
function forward(args: A): string { return target(args[0], args[1]); }
console.log(forward([1, "x"]));

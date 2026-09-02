// tsllvm-refuses: expects 2 argument(s), got 1
// The same parameter left off, through a function *type* rather than a
// signature. `b?: string` and `b: string | undefined` are one type here, both
// being `string | undefined`, so a `FnTy` carries no count of its own and what
// a value of one accepts is every parameter it declares. A signature knows the
// difference and says so, which is why the call above works and this does not.
function run(f: (a: number, b?: string) => string): string { return f(1); }
console.log(run((a, b) => `${a}${b ?? "-"}`));

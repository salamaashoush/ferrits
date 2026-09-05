function make(): { a: number; b: string } { return { a: 1, b: "x" }; }
type R = ReturnType<typeof make>;
function use(r: R): string { return `${r.a}${r.b}`; }
console.log(use(make()));

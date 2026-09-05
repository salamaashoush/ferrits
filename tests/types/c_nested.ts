type Kind<T> = T extends string ? "s" : T extends number ? "n" : "o";
const a: Kind<string> = "s";
const b: Kind<number> = "n";
const c: Kind<boolean> = "o";
console.log(a, b, c);

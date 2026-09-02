type IsStr<T> = T extends string ? "yes" : "no";
const a: IsStr<string> = "yes";
const b: IsStr<number> = "no";
console.log(a, b);

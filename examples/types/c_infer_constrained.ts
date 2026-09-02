// tsllvm-refuses: expected `never`, found `string`
type FirstStr<T> = T extends [infer A extends string, ...unknown[]] ? A : never;
const a: FirstStr<["x", 1]> = "x";
console.log(a);

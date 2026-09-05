type A = string | string;
type B = number | never;
const a: A = "x";
const b: B = 1;
console.log(a, b);

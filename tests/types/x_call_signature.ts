interface Fmt { (v: number): string }
const f: Fmt = (v) => `<${v}>`;
console.log(f(3));

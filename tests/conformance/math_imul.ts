const values = [0, -0, 1, -1, NaN, Infinity, -Infinity, 1.75, -1.75,
  2 ** 31, 2 ** 32 - 1, 2 ** 32 + 1, 2 ** 53 - 1, 1e20, -1e20, 1e100, -1e100];
for (const a of values) {
  for (const b of values) console.log(a, b, Math.imul(a, b));
}
function product(a: number, b: number): number { return Math.imul(a, b); }
console.log(product(4294967295, 4294967295), product(9007199254740991, 2147483647));
let value = 7;
function change(): number { value = 9; return 3; }
console.log(Math.imul(value, change()), value);

function sum(...xs: [number, number, ...number[]]): number {
  let total = 0;
  for (const x of xs) total += x;
  return total;
}
const values: [number, number, ...number[]] = [4, 5, 6];
const indirect: (...xs: [number, number, ...number[]]) => number = sum;
console.log(sum(1, 2), sum(...values), indirect(7, 8, 9));
function join(...xs: [string, string, ...string[]]): string;
function join(...xs: [number, number, ...number[]]): string;
function join(...xs: (string | number)[]): string { return xs.join(":"); }
console.log(join("a", "b"), join(3, 4, 5));

const fact = (n: number): number => (n <= 1 ? 1 : n * fact(n - 1));
console.log(fact(10));
const depth = (xs: number[], i: number): number => (i >= xs.length ? 0 : 1 + depth(xs, i + 1));
console.log(depth([1, 2, 3], 0));
const rep = (n: number): string => (n <= 0 ? "" : "x" + rep(n - 1));
console.log(rep(3));
const sum = (xs: number[]): number => xs.map((x) => (x > 100 ? sum([x - 100]) : x)).reduce((a, b) => a + b, 0);
console.log(sum([1, 2, 150]));
const block = (n: number): number => {
  if (n <= 1) return 1;
  return n * block(n - 1);
};
console.log(block(5));
const written = function (n: number): number {
  return n <= 0 ? 0 : n + written(n - 1);
};
console.log(written(4));

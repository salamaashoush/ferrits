function fib(n: number): number {
  if (n < 2) return n;
  return fib(n - 1) + fib(n - 2);
}

const name: string = "ferrits";
let total: number = 0;

for (let i = 0; i < 10; i++) {
  total += fib(i);
}

console.log(`hello from ${name}`);
console.log("fib(30) =", fib(30));
console.log("sum of first ten =", total);
console.log("2 ** 10 =", 2 ** 10, "sqrt(2) =", Math.sqrt(2));

const words: string[] = ["static", "types", "all", "the", "way", "down"];
let joined: string = "";
for (const w of words) {
  joined += w + " ";
}
console.log(joined.length, joined);

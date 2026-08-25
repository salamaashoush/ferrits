// Exercises the corners: short-circuit, ternary, break/continue, bitwise,
// compound assignment, nested loops, string comparison.
function classify(n: number): string {
  if (n < 0) return "negative";
  if (n === 0) return "zero";
  return n % 2 === 0 ? "even" : "odd";
}

for (let i = -2; i <= 3; i++) {
  console.log(i, classify(i));
}

let sum: number = 0;
for (let i = 0; i < 100; i++) {
  if (i % 3 === 0) continue;
  if (i > 50) break;
  sum += i;
}
console.log("sum =", sum);

const flag: boolean = sum > 100 && sum < 2000;
const other: boolean = sum < 0 || classify(sum) === "even";
console.log(flag, other, !flag);

console.log(255 & 15, 1 << 10, 255 ^ 170, 1024 >> 3);
console.log(Math.floor(-2.5), Math.round(-2.5), Math.round(2.5), Math.trunc(-2.5));
console.log(Math.min(3, 7), Math.max(3, 7), Math.abs(-9), Math.PI);

let i: number = 0;
let acc: string = "";
while (i < 5) {
  acc += `${i}:${i * i} `;
  i++;
}
console.log(acc.length, acc);

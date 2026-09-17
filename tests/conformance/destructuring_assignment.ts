let a = 1, b = 2;
[a, b] = [b, a];
console.log(a, b);
const p = { x: 10, y: 20, z: 30 };
let x = 0, y = 0;
({ x, y } = p);
console.log(x, y);
let rest: { z: number };
({ x, y, ...rest } = p);
console.log(rest);
let first = 0, others: number[] = [];
[first, ...others] = [1, 2, 3];
console.log(first, others);
const o = { v: 0 };
[o.v, a] = [5, 6];
({ x: o.v } = p);
console.log(o.v, a);
function gcd(a: number, b: number): number {
  while (b !== 0) [a, b] = [b, a % b];
  return a;
}
console.log(gcd(1071, 462));
function fib(n: number): number {
  let a = 0, b = 1;
  for (let i = 0; i < n; i++) [a, b] = [b, a + b];
  return a;
}
console.log(fib(50), fib(10));
let fx = 0.5, fy = 1.5;
[fx, fy] = [fy, fx];
console.log(fx, fy);
const swapped = [1, 2, 3, 4];
[swapped[0], swapped[3]] = [swapped[3]!, swapped[0]!];
console.log(swapped);
let ss = "a", nn = 1;
[ss, nn] = ["b", 2];
console.log(ss, nn);
let d1 = 0, d2 = 0;
[d1 = 7, d2 = 8] = [undefined, 3] as [number | undefined, number | undefined];
console.log(d1, d2);
let inner1 = 0, inner2 = "";
[[inner1], { v: inner2 }] = [[5], { v: "five" }] as [[number], { v: string }];
console.log(inner1, inner2);
const chained = ([fx, fy] = [10, 20]);
console.log(chained, fx, fy);

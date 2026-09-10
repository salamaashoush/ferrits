function add(first: number, second: number = 0.25, ...rest: number[]): number {
  let sum = first + second;
  for (const value of rest) sum += value;
  return sum;
}
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += add(i & 1023, undefined, 1.25, 2.5);
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(400000);
const start = performance.now();
const checksum = kernel(2000000);
console.log("rest_arguments:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

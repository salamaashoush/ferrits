function offset(value: number): (n: number) => number { return n => n + value; }
const functions: any[] = [offset(0.25), offset(0.5)];
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += functions[i & 1](i & 1023) as number;
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(600000);
const start = performance.now();
const checksum = kernel(3000000);
console.log("any_calls:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

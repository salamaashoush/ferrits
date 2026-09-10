const values: number[] = [];
for (let i = 0; i < 1024; i++) values.push(i + 0.25);
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += values[i & 1023];
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(2000000);
const start = performance.now();
const checksum = kernel(10000000);
console.log("array_reads:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

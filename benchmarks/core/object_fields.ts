const values: { left: number; right: number }[] = [];
for (let i = 0; i < 1024; i++) values.push({ left: i + 0.25, right: i + 0.5 });
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) { const value = values[i & 1023]; sum += value.left + value.right; }
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("object_fields:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

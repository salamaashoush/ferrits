const map = new Map<number, any>();
for (let i = 0; i < 1024; i++) map.set(i, i + 0.25);
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += (map.get(i & 1023) as number | undefined) ?? 0;
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("map_boxed_values:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

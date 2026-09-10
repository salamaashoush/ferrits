const map = new Map<number, number>();
for (let i = 0; i < 1024; i++) map.set(i, i + 0.25);
function lookup(value: unknown, n: number): number {
  let sum = 0;
  if (value instanceof Map) {
    for (let i = 0; i < n; i++) sum += (value.get(i & 1023) as number | undefined) ?? 0;
  }
  return sum;
}
function kernel(n: number): number { return lookup(map, n); }
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("map_dynamic:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

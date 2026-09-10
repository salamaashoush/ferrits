const keys: string[] = [];
const map = new Map<string, number>();
for (let i = 0; i < 1024; i++) { const key = "key" + i; keys.push(key); map.set(key, i + 0.25); }
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += map.get(keys[i & 1023]) ?? 0;
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("map_string_keys:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

function pair<T>(first: T, second: T): { first: T; second: T } { return { first, second }; }
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    const values = pair((i & 1023) + 0.25, (i & 511) + 0.5);
    sum += values.first + values.second;
  }
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("generic_helpers:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

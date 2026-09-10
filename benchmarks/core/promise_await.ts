async function kernel(n: number): Promise<number> {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += await Promise.resolve(i & 1023);
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += await kernel(40000);
const start = performance.now();
const checksum = await kernel(200000);
console.log("promise_await:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);

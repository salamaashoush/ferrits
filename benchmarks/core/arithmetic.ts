function kernel(n: number): number {
  let state = 1234567;
  for (let i = 0; i < n; i++) {
    state ^= state << 13;
    state ^= state >>> 17;
    state ^= state << 5;
  }
  return state >>> 0;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(2000000);
const start = performance.now();
const checksum = kernel(10000000);
console.log("arithmetic:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);
